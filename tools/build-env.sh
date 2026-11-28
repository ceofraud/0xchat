# Shared build settings for run.sh, deploy.sh and deploy_all.sh.
#
# Keeps intermediate build output out of the checkout, which may live in a
# synced folder (OneDrive, Dropbox, iCloud): syncing gigabytes of target/ is
# slow, and a sync client locking files mid-build breaks Cargo. That goes
# under one build directory instead:
#
#   $OXCHAT_BUILD_DIR/target            native cargo (macOS builds)
#   $OXCHAT_BUILD_DIR/container-target  cargo inside the builder image
#   $OXCHAT_BUILD_DIR/swift             0xchat-swift.app (tools/build-swift.sh)
#   $OXCHAT_BUILD_DIR/egui              0xchat.app, egui (tools/build-egui-app.sh)
#
# Only the finished binaries land in the checkout (both gitignored):
#
#   $PROJECT_ROOT/bin                   what run.sh built and launches
#   $PROJECT_ROOT/dist                  packaged releases (deploy scripts)
#
# Native and container builds get separate target dirs: they produce
# binaries for different OSes (or a different libc), and sharing one would
# make each rebuild everything the other built - or run the other's build
# scripts.
#
# OXCHAT_BUILD_DIR defaults to the OS cache folder; set it to put builds
# elsewhere (CI sets it to the checkout). A CARGO_TARGET_DIR already in the
# environment wins over the native default.
#
# Can also be sourced from an interactive shell so plain `cargo` commands
# (and an editor started from that shell) build outside the checkout:
#   source tools/build-env.sh
#
# Callers set PROJECT_ROOT first; sourced from a shell, it is derived from
# this file's location.

if [ -z "${PROJECT_ROOT:-}" ]; then
    PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"
fi

if [ -z "${OXCHAT_BUILD_DIR:-}" ]; then
    case "$(uname -s)" in
        Darwin) OXCHAT_BUILD_DIR="$HOME/Library/Caches/0xchat-build" ;;
        *) OXCHAT_BUILD_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/0xchat-build" ;;
    esac
fi
mkdir -p "$OXCHAT_BUILD_DIR"
OXCHAT_BUILD_DIR="$(cd "$OXCHAT_BUILD_DIR" && pwd)"
export OXCHAT_BUILD_DIR

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$OXCHAT_BUILD_DIR/target}"

# One deployment target for every native macOS build: the Swift package's
# (swift/Package.swift), which both app bundles also declare. Cargo
# fingerprints it, so the egui app and the Swift app's static library would
# otherwise rebuild each other's shared dependencies (ring, core) each time.
if [ "$(uname -s)" = "Darwin" ]; then
    export MACOSX_DEPLOYMENT_TARGET=13.0
fi
CONTAINER_TARGET_DIR="$OXCHAT_BUILD_DIR/container-target"
DIST_ROOT="$PROJECT_ROOT/dist"
RUN_BIN_DIR="$PROJECT_ROOT/bin"

# Data dir for tests and `cargo run`, passed to cargo only (not exported, so
# an app launched from this shell still uses its real or portable data dir).
# Overrides .cargo/config.toml's fallback, which points inside the checkout.
DEV_DATA_DIR="$CARGO_TARGET_DIR/dev-data"

# Native cargo with the test data dir kept out of the checkout.
native_cargo() {
    (cd "$PROJECT_ROOT" && OXCHAT_DATA_DIR="$DEV_DATA_DIR" cargo "$@")
}

# Deletes the native target dir so the next build starts from scratch. A
# plain `cargo clean` in the checkout no longer reaches it.
clean_native() {
    echo "Cleaning $CARGO_TARGET_DIR"
    native_cargo clean
}

# Deletes build output that still ended up in the checkout - a plain `cargo`
# run without this file sourced, or a sync client's conflict copy of one
# ("target 2") - so the synced folder stops carrying gigabytes of it. Leaves
# bin/ and dist/, where the finished binaries are meant to be. Does nothing
# when the active build dir is itself inside the checkout (CI).
sweep_checkout_build_dirs() {
    local dir
    case "$OXCHAT_BUILD_DIR/" in "$PROJECT_ROOT"/*) return 0 ;; esac
    case "$CARGO_TARGET_DIR" in /*) ;; *) return 0 ;; esac
    case "$CARGO_TARGET_DIR/" in "$PROJECT_ROOT"/*) return 0 ;; esac
    for dir in "$PROJECT_ROOT"/target* "$PROJECT_ROOT"/container-target; do
        [ -d "$dir" ] || continue
        echo "Removing stray build output in the checkout: $dir"
        # Retried once: Finder or a sync client can drop a .DS_Store or
        # similar into a folder while it is being emptied.
        rm -rf "$dir" 2>/dev/null || rm -rf "$dir"
    done
}

# version.json is the one place the version is set: write "0.2" (or "0.2.0")
# there to start a new line. prepare_version completes it to
# major.minor.patch and copies it into Cargo.toml and Cargo.lock, which
# crates/core/build.rs checks it against; after a deploy has built it,
# advance_version moves it to the next patch, so every deployed build
# carries a number of its own.
VERSION_JSON="$PROJECT_ROOT/version.json"

# Sets VERSION from version.json (a bare major.minor gets .0) and writes it
# to every file that carries it.
prepare_version() {
    VERSION="$(grep -o '"version"[[:space:]]*:[[:space:]]*"[^"]*"' "$VERSION_JSON" | sed -E 's/.*:[[:space:]]*"([^"]*)"/\1/')"
    case "$VERSION" in
        *.*.*) ;;
        *.*) VERSION="$VERSION.0" ;;
    esac
    if ! printf '%s\n' "$VERSION" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'; then
        echo "Error: $VERSION_JSON has version \"$VERSION\"; expected major.minor or major.minor.patch" >&2
        return 1
    fi
    write_version "$VERSION"
}

# Moves version.json (and the Cargo files) one patch past VERSION, the
# version just built.
advance_version() {
    local next="${VERSION%.*}.$((${VERSION##*.} + 1))"
    write_version "$next"
    echo "Next build   : $next (version.json)"
}

write_version() {
    local v="$1"
    printf '{\n  "version": "%s"\n}\n' "$v" > "$VERSION_JSON.tmp"
    replace_if_changed "$VERSION_JSON.tmp" "$VERSION_JSON"

    awk -v v="$v" '
        /^\[/ { in_pkg = ($0 == "[workspace.package]") }
        in_pkg && /^version = / { $0 = "version = \"" v "\"" }
        { print }
    ' "$PROJECT_ROOT/Cargo.toml" > "$PROJECT_ROOT/Cargo.toml.tmp"
    replace_if_changed "$PROJECT_ROOT/Cargo.toml.tmp" "$PROJECT_ROOT/Cargo.toml"

    # the workspace's own crates are the lock entries without a source line
    awk -v v="$v" '
        held != "" {
            if ($0 !~ /^source = /) held = "version = \"" v "\""
            print held
            held = ""
        }
        after_name && /^version = / { held = $0; after_name = 0; next }
        { after_name = ($0 ~ /^name = /); print }
        END { if (held != "") print held }
    ' "$PROJECT_ROOT/Cargo.lock" > "$PROJECT_ROOT/Cargo.lock.tmp"
    replace_if_changed "$PROJECT_ROOT/Cargo.lock.tmp" "$PROJECT_ROOT/Cargo.lock"
}

# Leaves an unchanged file alone, so cargo doesn't rebuild over a new mtime.
replace_if_changed() {
    if cmp -s "$1" "$2"; then
        rm -f "$1"
    else
        mv "$1" "$2"
    fi
}

# Writes OUT (an .icns) from assets/icon-macos.png, using WORK_DIR for the
# intermediate iconset. macOS only (sips, iconutil).
make_macos_icns() {
    local work_dir="$1" out="$2" size
    local iconset="$work_dir/icon.iconset"
    rm -rf "$iconset"; mkdir -p "$iconset"
    for size in 16 32 128 256 512; do
        sips -z $size $size "$PROJECT_ROOT/assets/icon-macos.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
        sips -z $((size * 2)) $((size * 2)) "$PROJECT_ROOT/assets/icon-macos.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$iconset" -o "$out"
    rm -rf "$iconset"
}

# Picks the container engine into ENGINE: CONTAINER_ENGINE if set, else
# podman, else docker. Returns 1 if none is available.
find_container_engine() {
    if [ -n "${CONTAINER_ENGINE:-}" ]; then
        ENGINE="$CONTAINER_ENGINE"
    elif command -v podman >/dev/null 2>&1; then
        ENGINE="podman"
    elif command -v docker >/dev/null 2>&1; then
        ENGINE="docker"
    else
        ENGINE=""
    fi
    [ -n "$ENGINE" ] && command -v "$ENGINE" >/dev/null 2>&1
}

# Podman on macOS and Windows runs containers in a VM (a "podman machine")
# that doesn't come back by itself after a reboot or sleep, so every build
# then failed with "cannot connect". When podman can't reach its service,
# start the default machine and wait for it. Docker, and podman on Linux
# (which has no machine and normally answers straight away), are left alone.
ensure_container_engine_running() {
    case "$(basename "$ENGINE")" in
        podman | podman.exe) ;;
        *) return 0 ;;
    esac
    "$ENGINE" info >/dev/null 2>&1 && return 0

    local machines line name running
    machines="$("$ENGINE" machine list --format $'{{.Name}}\t{{.Default}}\t{{.Running}}' 2>/dev/null || true)"
    if [ -z "$machines" ]; then
        echo "Error: podman can't reach its service, and there is no podman machine to start." >&2
        echo "Create one with 'podman machine init', or start the podman service." >&2
        return 1
    fi
    # the default machine, else the only/first one; the list marks the
    # default with a trailing '*'
    line="$(printf '%s\n' "$machines" | awk -F'\t' '$2 == "true" { print; exit }')"
    [ -n "$line" ] || line="$(printf '%s\n' "$machines" | head -n 1)"
    name="$(printf '%s' "$line" | cut -f 1)"
    name="${name%\*}"
    running="$(printf '%s' "$line" | cut -f 3)"

    if [ "$running" = "true" ]; then
        # still booting, or podman points at another connection: starting
        # it again would only fail, so just give it time
        echo "Podman machine '$name' is running but not answering yet; waiting..."
    else
        echo "Podman machine '$name' is not running; starting it..."
        # also fails when it is already starting; the wait below decides
        "$ENGINE" machine start "$name" || true
    fi
    for _ in $(seq 1 60); do
        "$ENGINE" info >/dev/null 2>&1 && return 0
        sleep 1
    done
    echo "Error: podman machine '$name' did not become reachable. Check 'podman machine list' and 'podman system connection list'." >&2
    return 1
}

# Builds (or refreshes) the builder image. Call after find_container_engine.
prepare_container() {
    IMAGE="${OXCHAT_RUST_IMAGE:-0xchat-rust-builder}"
    REGISTRY_VOLUME="${OXCHAT_CARGO_REGISTRY_VOLUME:-0xchat-cargo-registry}"
    GIT_VOLUME="${OXCHAT_CARGO_GIT_VOLUME:-0xchat-cargo-git}"
    mkdir -p "$CONTAINER_TARGET_DIR"

    echo "Container engine: $ENGINE"
    ensure_container_engine_running || exit 1
    echo "Ensuring Rust builder image: $IMAGE"
    "$ENGINE" build --tag "$IMAGE" --file "$PROJECT_ROOT/Containerfile" "$PROJECT_ROOT"
}

# Runs a command in the builder image. The checkout is /workspace and the
# build directory is /build, so cargo writes to /build/container-target and
# packaging steps reach /workspace/dist. --init puts a real init in as PID 1,
# which a signal to the engine reaches: the command itself as PID 1 would
# ignore it, so Ctrl-C or a kill only took effect once cargo finished.
container_run() {
    "$ENGINE" run --rm --init \
        --mount "type=bind,source=$PROJECT_ROOT,target=/workspace" \
        --mount "type=bind,source=$OXCHAT_BUILD_DIR,target=/build" \
        --mount "type=volume,source=$REGISTRY_VOLUME,target=/usr/local/cargo/registry" \
        --mount "type=volume,source=$GIT_VOLUME,target=/usr/local/cargo/git" \
        --env CARGO_TARGET_DIR=/build/container-target \
        --env OXCHAT_DATA_DIR=/build/container-target/dev-data \
        --workdir /workspace \
        "$IMAGE" "$@"
}

# Deletes the container target dir. Runs inside the image so it also removes
# files a rootful engine left owned by root. Call after prepare_container.
clean_container() {
    echo "Cleaning $CONTAINER_TARGET_DIR"
    container_run cargo clean
}
