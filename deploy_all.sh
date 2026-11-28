#!/usr/bin/env bash
#
# Build production-ready 0xchat releases for every supported desktop
# platform in one pass: macOS (this host's own arch), Linux arm64, Linux
# x64, and Windows x64. Creates dist/0xchat-<version>-<os>-<arch>/ in the
# checkout (and a matching archive) for each target, overwriting anything
# already there. Intermediate build output stays outside the checkout (see
# tools/build-env.sh).
#
# macOS's two apps (0xchat.app with egui, 0xchat-swift.app with the native
# Swift frontend) are produced by delegating to deploy.sh, which must run
# natively on a Mac (Apple's SDK/linker, ad-hoc codesign and iconutil don't
# cross-compile). The other three targets are built and packaged here inside
# the shared Containerfile image (podman preferred, docker fallback):
# linux-arm64/linux-x64 cross-compile with the crossbuild-essential-<arch>
# toolchain Containerfile installs (real cross-compilation, not QEMU
# emulation); windows-x64 cross-compiles with mingw-w64, same as deploy.ps1,
# but reads the exe's PE import table with objdump here and bundles anything
# not on a fixed list of well-known Windows system DLLs — deploy.ps1 checks a
# live Windows System32 instead, unavailable when cross-packaging, so this
# list is a conservative stand-in (bundling extra is harmless; skipping a
# needed one breaks the app).
#
# The macOS build runs in the background while the container builds, since
# the two share nothing but the dist dir (its output is prefixed [macos]).
# The three container targets build in one cargo invocation, so their
# crates compile side by side instead of one target after another.
#
# Builds are incremental (pass --clean to start from empty target dirs). The
# test gate runs once: natively on macOS when that is built (it exercises the
# same source whatever the target), leaving the container a compile-only
# check of the tests for Linux; without the macOS build, the container runs
# the full gate, as deploy.ps1 does.
#
# Usage:
#   ./deploy_all.sh
#   ./deploy_all.sh --skip-tests
#   ./deploy_all.sh --only=linux-x64,windows-x64
#
# Flags:
#   --skip-tests   Skip both test gates (native macOS gate and the shared container gate).
#   --no-sign      Forwarded to deploy.sh: skip ad-hoc codesigning of the macOS .app.
#   --clean        Start from empty target dirs instead of building incrementally.
#   --keep-version Leave version.json at the version just built instead of moving it to the next patch.
#   --only=LIST    Comma-separated subset of: macos,linux-arm64,linux-x64,windows-x64 (default: all four).

set -euo pipefail

SKIP_TESTS=0
NO_SIGN=0
CLEAN=0
KEEP_VERSION=0
ONLY="macos,linux-arm64,linux-x64,windows-x64"

for arg in "$@"; do
    case "$arg" in
        --skip-tests) SKIP_TESTS=1 ;;
        --no-sign) NO_SIGN=1 ;;
        --clean) CLEAN=1 ;;
        --keep-version) KEEP_VERSION=1 ;;
        --only=*) ONLY="${arg#--only=}" ;;
        *)
            echo "Unknown argument: $arg" >&2
            echo "Usage: $0 [--skip-tests] [--no-sign] [--clean] [--keep-version] [--only=macos,linux-arm64,linux-x64,windows-x64]" >&2
            exit 1
            ;;
    esac
done

want() {
    case ",$ONLY," in
        *",$1,"*) return 0 ;;
        *) return 1 ;;
    esac
}

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
echo "Project root : $PROJECT_ROOT"
# shellcheck source=tools/build-env.sh
. "$PROJECT_ROOT/tools/build-env.sh"
echo "Build dir    : $OXCHAT_BUILD_DIR"

# The background macOS build (see below), stopped if this script fails or is
# interrupted before it finishes. Background jobs ignore Ctrl-C in a script,
# so it has to be stopped explicitly, children (cargo, swift) included.
MACOS_PID=""
CONTAINER_PID=""
kill_tree() {
    local child
    for child in $(pgrep -P "$1" 2>/dev/null || true); do
        kill_tree "$child"
    done
    kill "$1" 2>/dev/null || true
}
on_exit() {
    if [ -n "$MACOS_PID" ] && kill -0 "$MACOS_PID" 2>/dev/null; then
        echo "Stopping the macOS build..." >&2
        kill_tree "$MACOS_PID"
    fi
    # the engine forwards the signal to the container (see container_run)
    if [ -n "$CONTAINER_PID" ] && kill -0 "$CONTAINER_PID" 2>/dev/null; then
        echo "Stopping the container build..." >&2
        kill "$CONTAINER_PID" 2>/dev/null || true
        wait "$CONTAINER_PID" 2>/dev/null || true
    fi
    sweep_checkout_build_dirs
}
trap on_exit EXIT
trap 'exit 130' INT TERM

prepare_version
echo "Version      : $VERSION"
echo "Targets      : $ONLY"

mkdir -p "$DIST_ROOT"

BUILT=()
SKIPPED=()
FAILED=()
# whether the macOS build runs the test gate, so the container needn't
MACOS_TESTS=0

if want macos; then
    if [ "$(uname -s)" = "Darwin" ]; then
        echo
        echo "=== macOS ($(uname -m)): building in the background ==="
        # every target ships the same number; this script advances it once
        DEPLOY_SH_ARGS=(--keep-version)
        [ "$SKIP_TESTS" -eq 1 ] && DEPLOY_SH_ARGS+=(--skip-tests)
        [ "$NO_SIGN" -eq 1 ] && DEPLOY_SH_ARGS+=(--no-sign)
        [ "$CLEAN" -eq 1 ] && DEPLOY_SH_ARGS+=(--clean)
        [ "$SKIP_TESTS" -eq 0 ] && MACOS_TESTS=1
        # through bash: the repo doesn't track exec bits. The subshell's
        # status is deploy.sh's (pipefail), and it ends only once awk has
        # printed the last line.
        (
            bash "$PROJECT_ROOT/deploy.sh" "${DEPLOY_SH_ARGS[@]+"${DEPLOY_SH_ARGS[@]}"}" 2>&1 \
                | awk '{ print "[macos] " $0; fflush() }'
        ) &
        MACOS_PID=$!
    else
        echo
        echo "=== macOS: skipped (this host is $(uname -s), not Darwin) ==="
        SKIPPED+=("macos (needs a Mac host)")
    fi
fi

NEED_CONTAINER=0
for t in linux-arm64 linux-x64 windows-x64; do
    if want "$t"; then NEED_CONTAINER=1; fi
done

if [ "$NEED_CONTAINER" -eq 1 ]; then
    if ! find_container_engine; then
        echo
        echo "Warning: neither podman nor docker is available (set CONTAINER_ENGINE to override)." >&2
        echo "Skipping linux-arm64, linux-x64 and windows-x64." >&2
        for t in linux-arm64 linux-x64 windows-x64; do
            want "$t" && SKIPPED+=("$t (no container engine)")
        done
        NEED_CONTAINER=0
    elif ! ensure_container_engine_running; then
        # the macOS build may already be done: skip, don't abort
        echo "Skipping linux-arm64, linux-x64 and windows-x64." >&2
        for t in linux-arm64 linux-x64 windows-x64; do
            want "$t" && SKIPPED+=("$t (container engine not running)")
        done
        NEED_CONTAINER=0
    fi
fi

if [ "$NEED_CONTAINER" -eq 1 ]; then
    echo
    prepare_container

    SCRIPT="set -euo pipefail"$'\n'

    if [ "$CLEAN" -eq 1 ]; then
        SCRIPT="$SCRIPT
echo '=== clean: cargo clean ==='
cargo clean
"
    fi

    if [ "$MACOS_TESTS" -eq 1 ]; then
        # the macOS build runs the tests; this catches Linux-only code that
        # doesn't compile, without running the suite a second time
        SCRIPT="$SCRIPT
echo '=== compile check: cargo check --workspace --tests (tests run on macOS) ==='
cargo check --workspace --tests
echo '=== compile check: core no-default-features check ==='
cargo check -p oxchat-core --no-default-features --tests
"
    elif [ "$SKIP_TESTS" -eq 0 ]; then
        SCRIPT="$SCRIPT
echo '=== test gate: cargo test --workspace ==='
cargo test --workspace -- --skip net_tests
echo '=== test gate: core no-default-features test ==='
cargo test -p oxchat-core --no-default-features -- --skip net_tests
echo '=== test gate: core no-default-features check ==='
cargo check -p oxchat-core --no-default-features --tests
"
    fi

    TRIPLES=""
    want linux-arm64 && TRIPLES="$TRIPLES aarch64-unknown-linux-gnu"
    want linux-x64 && TRIPLES="$TRIPLES x86_64-unknown-linux-gnu"
    want windows-x64 && TRIPLES="$TRIPLES x86_64-pc-windows-gnu"
    TARGET_FLAGS=""
    for triple in $TRIPLES; do
        TARGET_FLAGS="$TARGET_FLAGS --target $triple"
    done
    # One cargo run for every target: they share the jobserver, so one
    # target's slow crates (and final link) overlap another's. rustup target
    # add is idempotent and guards against the workspace's pinned
    # rust-toolchain.toml resolving to a toolchain that doesn't have the
    # cross targets attached yet (the image's default toolchain does).
    SCRIPT="$SCRIPT
echo '=== build:$TRIPLES ==='
rustup target add$TRIPLES
cargo build -p oxchat-egui --release --locked$TARGET_FLAGS
"

    echo
    echo "=== Running container build ==="
    # waited on in the background, so a signal runs the trap straight away
    # instead of once the build is over
    container_run bash -c "$SCRIPT" &
    CONTAINER_PID=$!
    wait "$CONTAINER_PID"
    CONTAINER_PID=""

    package_linux() {
        local arch="$1" triple="$2"
        local app="0xchat-$VERSION-linux-$arch"
        local dir="$DIST_ROOT/$app"
        local exe="$CONTAINER_TARGET_DIR/$triple/release/0xchat"

        [ -f "$exe" ] || { echo "Error: $exe not found" >&2; exit 1; }

        rm -rf "$dir"
        mkdir -p "$dir"
        cp "$exe" "$dir/0xchat"
        chmod +x "$dir/0xchat"
        [ -f "$PROJECT_ROOT/README.md" ] && cp "$PROJECT_ROOT/README.md" "$dir/README.md"
        cp "$PROJECT_ROOT/LICENSE" "$dir/LICENSE"
        # the checkout may sit in a synced folder that strips group/other
        # read bits; ship ordinary file modes
        chmod 644 "$dir/LICENSE" "$dir/README.md" 2>/dev/null || true

        rm -f "$DIST_ROOT/$app.tar.gz"
        # macOS tar would add AppleDouble ._ files and xattr headers that
        # Linux tar unpacks as junk files and warnings
        (cd "$DIST_ROOT" && COPYFILE_DISABLE=1 tar --no-xattrs -czf "$app.tar.gz" "$app")
        echo "Packaged: $DIST_ROOT/$app.tar.gz"
    }

    if want linux-arm64; then
        package_linux arm64 aarch64-unknown-linux-gnu
        BUILT+=("linux-arm64")
    fi
    if want linux-x64; then
        package_linux x64 x86_64-unknown-linux-gnu
        BUILT+=("linux-x64")
    fi

    if want windows-x64; then
        APP="0xchat-$VERSION-windows-x64"
        DIR="$DIST_ROOT/$APP"
        EXE="$CONTAINER_TARGET_DIR/x86_64-pc-windows-gnu/release/0xchat.exe"

        [ -f "$EXE" ] || { echo "Error: $EXE not found" >&2; exit 1; }

        rm -rf "$DIR"
        mkdir -p "$DIR"
        cp "$EXE" "$DIR/0xchat.exe"

        echo
        # Deliberately not stripped: Cargo already dropped the debug info,
        # and the panic hook's backtrace in crash.log needs the symbol table.
        echo "=== Scanning windows-x64 imports ==="

        # Never bundle these even though they show up in the import table.
        SYSTEM_DLL_RE='^(KERNEL32|KERNELBASE|USER32|GDI32|GDI32FULL|WIN32U|ADVAPI32|SHELL32|SHLWAPI|SHCORE|OLE32|OLEAUT32|COMBASE|COMCTL32|COMDLG32|RPCRT4|SECHOST|WS2_32|WINMM|IMM32|MSVCRT|MSVCP_WIN|UCRTBASE|NTDLL|SETUPAPI|VERSION|DWMAPI|UXTHEME|CRYPT32|SECUR32|BCRYPT|BCRYPTPRIMITIVES|NCRYPT|OPENGL32|GLU32|GDIPLUS|POWRPROF|USERENV|NETAPI32|IPHLPAPI|WININET|WINHTTP|WTSAPI32|PSAPI|DBGHELP|CFGMGR32|HID|DXGI|D3D9|D3D11|D3D12|DWRITE|UIAUTOMATIONCORE|OLEACC)\.DLL$'

        IMPORTS="$(container_run x86_64-w64-mingw32-objdump -p "/workspace/dist/$APP/0xchat.exe" \
            | grep -oiE 'DLL Name: [^[:space:]]+' || true)"

        NEEDED=()
        while IFS= read -r line; do
            [ -n "$line" ] || continue
            dll="${line#*: }"
            upper="$(printf '%s' "$dll" | tr '[:lower:]' '[:upper:]')"
            case "$upper" in
                API-MS-*.DLL|EXT-MS-*.DLL) continue ;;
            esac
            if [[ "$upper" =~ $SYSTEM_DLL_RE ]]; then continue; fi
            NEEDED+=("$dll")
        done <<< "$IMPORTS"

        if [ "${#NEEDED[@]}" -gt 0 ]; then
            CACHE="$CONTAINER_TARGET_DIR/_dll-cache"
            FETCH="mkdir -p /build/container-target/_dll-cache"
            for dll in "${NEEDED[@]}"; do
                FETCH="$FETCH; cp \"\$(x86_64-w64-mingw32-gcc -print-file-name=$dll)\" /build/container-target/_dll-cache/ 2>/dev/null || true"
            done
            container_run bash -c "$FETCH"

            for dll in "${NEEDED[@]}"; do
                if [ -f "$CACHE/$dll" ]; then
                    cp "$CACHE/$dll" "$DIR/$dll"
                    echo "Bundling DLL: $dll"
                else
                    echo "Warning: imported DLL '$dll' was not found in the MinGW toolchain. If it is not a system DLL, the app will not start on clean machines." >&2
                fi
            done
            rm -rf "$CACHE"
        fi

        [ -f "$PROJECT_ROOT/README.md" ] && cp "$PROJECT_ROOT/README.md" "$DIR/README.md"
        cp "$PROJECT_ROOT/LICENSE" "$DIR/LICENSE"
        # same portable package as deploy.ps1
        echo "0xchat keeps its settings and downloads in this folder while this file is here. Delete it to use your user profile instead." > "$DIR/portable.txt"

        rm -f "$DIST_ROOT/$APP.zip" "$DIST_ROOT/$APP.tar.gz"
        if command -v zip >/dev/null 2>&1; then
            (cd "$DIST_ROOT" && zip -rqX "$APP.zip" "$APP")
            echo "Packaged: $DIST_ROOT/$APP.zip"
        else
            (cd "$DIST_ROOT" && COPYFILE_DISABLE=1 tar --no-xattrs -czf "$APP.tar.gz" "$APP")
            echo "Warning: 'zip' not found on this host; packaged as .tar.gz instead." >&2
            echo "Packaged: $DIST_ROOT/$APP.tar.gz"
        fi
        BUILT+=("windows-x64")
    fi
fi

if [ -n "$MACOS_PID" ]; then
    echo
    echo "=== Waiting for the macOS build ==="
    if wait "$MACOS_PID"; then
        BUILT+=("macos")
    else
        FAILED+=("macos")
    fi
    MACOS_PID=""
fi

# a failed target leaves the number unshipped, so it isn't advanced
if [ "${#BUILT[@]}" -gt 0 ] && [ "${#FAILED[@]}" -eq 0 ] && [ "$KEEP_VERSION" -eq 0 ]; then
    echo
    advance_version
fi

echo
echo "=== deploy_all complete ==="
echo "Built  : ${BUILT[*]:-none}"
if [ "${#SKIPPED[@]}" -gt 0 ]; then
    printf 'Skipped: %s\n' "${SKIPPED[*]}"
fi
echo "Output : $DIST_ROOT"
if [ "${#FAILED[@]}" -gt 0 ]; then
    echo "Failed : ${FAILED[*]} (see the [macos] lines above)" >&2
    exit 1
fi
