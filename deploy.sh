#!/usr/bin/env bash
#
# Build a production-ready macOS or Linux release of 0xchat and package it.
#
# Creates dist/0xchat-<version>-<os>-<arch>/ in the checkout (and a matching
# archive); intermediate build output stays outside it (see tools/build-env.sh):
#   macOS: 0xchat.app, the egui frontend (tools/build-egui-app.sh), and
#          0xchat-swift.app, the native Swift one (tools/build-swift.sh),
#          each ad-hoc signed so Gatekeeper doesn't flag it as damaged on
#          the machine that built it (redistribution needs a Developer ID
#          signature + notarization, not attempted here) + README.md
#   Linux: 0xchat binary, compiled inside the Containerfile builder image
#          (podman preferred, docker fallback) so the host needs neither
#          Rust nor the GUI toolkit's dev headers + README.md
#
# Pipeline: (--clean) -> test gate -> release build -> binary/arch check
# -> assemble package -> (macOS: ad-hoc codesign) -> archive. macOS builds
# both apps natively (Apple's SDK/linker are required); Linux builds the
# egui binary inside the container, mirroring run.sh. Mirrors deploy.ps1,
# the Windows equivalent.
#
# Usage:
#   ./deploy.sh
#   ./deploy.sh --skip-tests   # fast build-only package
#
# Flags:
#   --skip-build   Skip the build; package whatever release binaries are already built.
#   --clean        Start from an empty target dir instead of building incrementally (ignored with --skip-build).
#   --skip-tests   Skip the pre-build test gate (cargo test, live-network tests excluded).
#   --skip-zip     Assemble the folder/.app but do not create the archive.
#   --no-sign      Skip ad-hoc codesigning of the .app bundles (macOS only).
#   --keep-version Leave version.json at the version just built instead of
#                  moving it to the next patch (deploy_all.sh passes this and
#                  advances once for all its targets).

set -euo pipefail

SKIP_BUILD=0
SKIP_TESTS=0
SKIP_ZIP=0
NO_SIGN=0
CLEAN=0
KEEP_VERSION=0

for arg in "$@"; do
    case "$arg" in
        --skip-build) SKIP_BUILD=1 ;;
        --skip-tests) SKIP_TESTS=1 ;;
        --skip-zip) SKIP_ZIP=1 ;;
        --no-sign) NO_SIGN=1 ;;
        --clean) CLEAN=1 ;;
        --keep-version) KEEP_VERSION=1 ;;
        *)
            echo "Unknown argument: $arg" >&2
            echo "Usage: $0 [--skip-build] [--skip-tests] [--skip-zip] [--no-sign] [--clean] [--keep-version]" >&2
            exit 1
            ;;
    esac
done

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
echo "Project root : $PROJECT_ROOT"
# shellcheck source=tools/build-env.sh
. "$PROJECT_ROOT/tools/build-env.sh"
echo "Build dir    : $OXCHAT_BUILD_DIR"
trap sweep_checkout_build_dirs EXIT

HOST_OS="$(uname -s)"
PACKAGE="oxchat-egui"

# Single source of truth for the shipped version: also read by run.sh and
# embedded into the binary at compile time (crates/core/build.rs sets
# OXCHAT_VERSION), so the packaged archive name and the binary's own
# reported version always match.
prepare_version
echo "Version      : $VERSION"

UNAME_ARCH="$(uname -m)"
case "$UNAME_ARCH" in
    arm64|aarch64) ARCH_LABEL="arm64" ;;
    x86_64) ARCH_LABEL="x64" ;;
    *) ARCH_LABEL="$UNAME_ARCH" ;;
esac

if [ "$HOST_OS" = "Darwin" ]; then
    OS_LABEL="macos"
else
    OS_LABEL="linux"
fi

APP_NAME="0xchat-$VERSION-$OS_LABEL-$ARCH_LABEL"
DIST_DIR="$DIST_ROOT/$APP_NAME"
if [ "$HOST_OS" = "Darwin" ]; then
    SWIFT_BUILD="$OXCHAT_BUILD_DIR/swift"
    SWIFT_APP="$SWIFT_BUILD/0xchat-swift.app"
    EGUI_BUILD="$OXCHAT_BUILD_DIR/egui"
    EGUI_APP="$EGUI_BUILD/0xchat.app"
    # each app's binary as built, checked against the copy in its bundle
    RELEASE_EXES=("$SWIFT_BUILD/release/0xchat" "$CARGO_TARGET_DIR/release/0xchat")
    BUILT_APPS=("$SWIFT_APP" "$EGUI_APP")
else
    RELEASE_EXES=("$CONTAINER_TARGET_DIR/release/0xchat")
fi

if [ "$HOST_OS" = "Darwin" ]; then
    ZIP_PATH="$DIST_ROOT/$APP_NAME.zip"
else
    ZIP_PATH="$DIST_ROOT/$APP_NAME.tar.gz"
fi

if [ "$HOST_OS" = "Darwin" ]; then
    # Native build: Apple's SDK/linker are required.
    CARGO_BIN="$HOME/.cargo/bin"
    if [ -x "$CARGO_BIN/cargo" ]; then
        export PATH="$CARGO_BIN:$PATH"
        echo "Rust toolchain: $CARGO_BIN"
    elif ! command -v cargo >/dev/null 2>&1; then
        echo "Warning: cargo not found in $CARGO_BIN or on PATH. Is Rust installed?" >&2
    fi
elif [ "$SKIP_BUILD" -eq 0 ] || [ "$SKIP_TESTS" -eq 0 ]; then
    if ! find_container_engine; then
        echo "Error: neither podman nor docker is available. Install one, or set CONTAINER_ENGINE." >&2
        exit 1
    fi
    prepare_container
fi

run_cargo() {
    if [ "$HOST_OS" = "Darwin" ]; then
        native_cargo "$@"
    else
        container_run cargo "$@"
    fi
}

# Releases build incrementally: cargo's fingerprints (and swift build's)
# already rebuild whatever changed, and the package copies only the binaries
# just checked below. --clean starts from an empty target dir anyway.
if [ "$SKIP_BUILD" -eq 0 ] && [ "$CLEAN" -eq 1 ]; then
    echo
    if [ "$HOST_OS" = "Darwin" ]; then
        clean_native
        echo "Cleaning $SWIFT_BUILD $EGUI_BUILD"
        rm -rf "$SWIFT_BUILD" "$EGUI_BUILD"
    else
        clean_container
    fi
fi

# Three checks: the default build (desktop, DCC on), the no-default-features
# build actually running its tests (proves the DCC stub is behaviorally
# correct, not just present), and a --tests compile check of the same
# (catches a stub/call-site mismatch even in code no test happens to touch).
if [ "$SKIP_TESTS" -eq 0 ]; then
    echo
    echo "Running test gate (cargo test --workspace -- --skip net_tests)..."
    run_cargo test --workspace -- --skip net_tests

    echo
    echo "Running test gate (cargo test -p oxchat-core --no-default-features -- --skip net_tests)..."
    run_cargo test -p oxchat-core --no-default-features -- --skip net_tests

    echo
    echo "Running test gate (cargo check -p oxchat-core --no-default-features --tests)..."
    run_cargo check -p oxchat-core --no-default-features --tests

    echo "Test gate passed."
fi

if [ "$SKIP_BUILD" -eq 0 ]; then
    echo
    if [ "$HOST_OS" = "Darwin" ]; then
        echo "Building release (tools/build-swift.sh --release --locked)..."
        bash "$PROJECT_ROOT/tools/build-swift.sh" --release --locked
        echo "Building release (tools/build-egui-app.sh --release --locked)..."
        bash "$PROJECT_ROOT/tools/build-egui-app.sh" --release --locked
    else
        echo "Building release (cargo build -p $PACKAGE --release --locked)..."
        container_run cargo build -p "$PACKAGE" --release --locked
    fi
    echo "Build finished."
else
    echo
    echo "Skipping build (using existing ${RELEASE_EXES[*]})."
fi

for i in "${!RELEASE_EXES[@]}"; do
    RELEASE_EXE="${RELEASE_EXES[$i]}"
    if [ ! -f "$RELEASE_EXE" ]; then
        echo "Error: built binary not found at $RELEASE_EXE. Run without --skip-build." >&2
        exit 1
    fi

    if [ "$HOST_OS" = "Darwin" ]; then
        BUILT_APP="${BUILT_APPS[$i]}"
        if ! cmp -s "$RELEASE_EXE" "$BUILT_APP/Contents/MacOS/0xchat"; then
            echo "Error: $BUILT_APP does not hold the release binary (a debug run.sh build?). Run without --skip-build." >&2
            exit 1
        fi
        FILE_INFO="$(file -b "$RELEASE_EXE")"
        case "$FILE_INFO" in
            *Mach-O*) ;;
            *) echo "Error: $RELEASE_EXE is not a Mach-O executable ($FILE_INFO)." >&2; exit 1 ;;
        esac
        if command -v lipo >/dev/null 2>&1; then
            BIN_ARCHS="$(lipo -archs "$RELEASE_EXE" 2>/dev/null || true)"
            case " $BIN_ARCHS " in
                *" $UNAME_ARCH "*) ;;
                *)
                    echo "Error: expected a $UNAME_ARCH binary, lipo reports archs: $BIN_ARCHS" >&2
                    exit 1
                    ;;
            esac
        fi
    else
        FILE_INFO="$(file -b "$RELEASE_EXE")"
        case "$FILE_INFO" in
            *ELF*) ;;
            *) echo "Error: $RELEASE_EXE is not an ELF executable ($FILE_INFO)." >&2; exit 1 ;;
        esac
    fi
    SIZE_MB="$(du -m "$RELEASE_EXE" | cut -f1)"
    echo "Binary OK: $RELEASE_EXE (${SIZE_MB} MB)."
done

if command -v pgrep >/dev/null 2>&1; then
    for pid in $(pgrep -f "$DIST_DIR/" 2>/dev/null || true); do
        echo "Stopping running 0xchat (pid $pid) to release file locks..."
        kill "$pid" 2>/dev/null || true
    done
fi

rm -rf "$DIST_DIR"

if [ "$HOST_OS" = "Darwin" ]; then
    # tools/build-swift.sh and tools/build-egui-app.sh already assembled the
    # bundles (Info.plist, icon, fonts); ditto keeps them intact.
    mkdir -p "$DIST_DIR"
    for BUILT_APP in "${BUILT_APPS[@]}"; do
        APP_BUNDLE="$DIST_DIR/$(basename "$BUILT_APP")"
        ditto "$BUILT_APP" "$APP_BUNDLE"
        # a config an older run.sh seeded into the bundle may hold passwords
        rm -f "$APP_BUNDLE/Contents/MacOS/config.json"

        # Ad-hoc codesign lets the app run on the machine that built it.
        if [ "$NO_SIGN" -eq 0 ] && command -v codesign >/dev/null 2>&1; then
            codesign --force --deep --sign - "$APP_BUNDLE"
            echo "Ad-hoc signed $APP_BUNDLE."
        else
            echo "Skipping codesign."
        fi
    done
else
    mkdir -p "$DIST_DIR"
    cp "${RELEASE_EXES[0]}" "$DIST_DIR/0xchat"
    chmod +x "$DIST_DIR/0xchat"
fi

README="$PROJECT_ROOT/README.md"
if [ -f "$README" ]; then
    cp "$README" "$DIST_DIR/README.md"
fi
# GPL-3.0: the license travels with every binary distribution
cp "$PROJECT_ROOT/LICENSE" "$DIST_DIR/LICENSE"

if [ "$SKIP_ZIP" -eq 0 ]; then
    rm -f "$ZIP_PATH"
    echo
    echo "Creating $ZIP_PATH ..."
    if [ "$HOST_OS" = "Darwin" ]; then
        # ditto (not zip) preserves the .app bundle structure and resource forks correctly.
        (cd "$DIST_ROOT" && ditto -c -k --sequesterRsrc --keepParent "$APP_NAME" "$ZIP_PATH")
    else
        (cd "$DIST_ROOT" && tar -czf "$ZIP_PATH" "$APP_NAME")
    fi
else
    echo
    echo "Skipping zip (--skip-zip)."
fi

# a build ships each number once; a repackaging (--skip-build) ships the same one
if [ "$SKIP_BUILD" -eq 0 ] && [ "$KEEP_VERSION" -eq 0 ]; then
    echo
    advance_version
fi

echo
echo "=== Deploy complete ==="
du -sh "$DIST_DIR"/* 2>/dev/null | while read -r size name; do
    printf "  %-40s %s\n" "$(basename "$name")" "$size"
done
echo "Folder : $DIST_DIR"
if [ -f "$ZIP_PATH" ]; then
    ZIP_SIZE="$(du -h "$ZIP_PATH" | cut -f1)"
    echo "Archive: $ZIP_PATH ($ZIP_SIZE)"
fi

if [ "$HOST_OS" = "Darwin" ]; then
    echo
    echo "Note: these apps are only ad-hoc signed. Distributing them to other Macs will"
    echo "still trigger Gatekeeper's 'unidentified developer' warning unless they are"
    echo "signed with a Developer ID certificate and notarized."
else
    echo
    echo "The archive can be extracted on any $ARCH_LABEL Linux machine; no Rust"
    echo "install is required. The desktop GUI runtime libraries (libxkbcommon,"
    echo "Wayland or X11, Vulkan or OpenGL ES) must still be present, as on any"
    echo "desktop distro."
fi
