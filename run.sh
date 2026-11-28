#!/usr/bin/env bash
#
# On macOS, builds both frontends as apps - 0xchat-swift.app, the native
# Swift one (tools/build-swift.sh), and 0xchat.app, the egui one
# (tools/build-egui-app.sh) - and launches the Swift app (--egui: the egui
# app). On Linux, compiles the egui frontend in the Rust builder image declared in
# Containerfile (Podman preferred, Docker fallback) and launches that.
# Intermediate build output goes outside the checkout (see
# tools/build-env.sh); the finished app(s) or binary are copied into bin/ in
# the checkout and launched from there.
#
# Usage:
#   ./run.sh
#   ./run.sh --release
#   ./run.sh --no-clean   # incremental build: keep the previous build output
#   ./run.sh --egui       # macOS: launch the egui app instead of the Swift one

set -euo pipefail

# the Linux build; macOS builds both frontends via tools/
PACKAGE="oxchat-egui"
EXE_NAME="0xchat"
RELEASE=0
NO_CLEAN=0
EGUI=0

for arg in "$@"; do
    case "$arg" in
        --release) RELEASE=1 ;;
        --no-clean) NO_CLEAN=1 ;;
        --egui) EGUI=1 ;;
        *)
            echo "Unknown argument: $arg" >&2
            echo "Usage: $0 [--release] [--no-clean] [--egui]" >&2
            exit 1
            ;;
    esac
done

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
echo "Project root : $PROJECT_ROOT"
# shellcheck source=tools/build-env.sh
. "$PROJECT_ROOT/tools/build-env.sh"
echo "Build dir    : $OXCHAT_BUILD_DIR"
# Up front rather than on exit: the script ends by exec'ing the app.
sweep_checkout_build_dirs

# Single source of truth for the shipped version: also read by deploy.sh and
# embedded into the binary at compile time (crates/core/build.rs sets
# OXCHAT_VERSION, used by the CTCP VERSION reply in src/conn/ctcp.rs).
# Copied into the Cargo files here too, but only a deploy advances it.
prepare_version
echo "Version      : $VERSION"

HOST_OS="$(uname -s)"

BUILD_ARGS=(build -p "$PACKAGE")
if [ "$RELEASE" -eq 1 ]; then
    BUILD_ARGS+=(--release)
fi

if [ "$HOST_OS" = "Darwin" ]; then
    # macOS app frameworks can only be linked with Apple's local SDK/toolchain.
    CARGO_BIN="$HOME/.cargo/bin"
    if [ -x "$CARGO_BIN/cargo" ]; then
        export PATH="$CARGO_BIN:$PATH"
    elif ! command -v cargo >/dev/null 2>&1; then
        echo "Error: cargo was not found in $CARGO_BIN or on PATH." >&2
        exit 1
    fi

    if [ "$NO_CLEAN" -eq 0 ]; then
        clean_native
        echo "Cleaning $OXCHAT_BUILD_DIR/swift $OXCHAT_BUILD_DIR/egui"
        rm -rf "$OXCHAT_BUILD_DIR/swift" "$OXCHAT_BUILD_DIR/egui"
    fi
    APP_ARGS=()
    [ "$RELEASE" -eq 0 ] || APP_ARGS=(--release)
    echo "Building the native Swift frontend..."
    bash "$PROJECT_ROOT/tools/build-swift.sh" ${APP_ARGS[@]+"${APP_ARGS[@]}"}
    echo "Building the egui frontend..."
    bash "$PROJECT_ROOT/tools/build-egui-app.sh" ${APP_ARGS[@]+"${APP_ARGS[@]}"}
    BUILT_APPS=("$OXCHAT_BUILD_DIR/swift/0xchat-swift.app" "$OXCHAT_BUILD_DIR/egui/0xchat.app")
    if [ "$EGUI" -eq 1 ]; then
        EXE_DIR="$RUN_BIN_DIR/0xchat.app/Contents/MacOS"
    else
        EXE_DIR="$RUN_BIN_DIR/0xchat-swift.app/Contents/MacOS"
    fi
else
    if ! find_container_engine; then
        echo "Error: neither podman nor docker is available. Install one, or set CONTAINER_ENGINE." >&2
        exit 1
    fi
    prepare_container
    [ "$NO_CLEAN" -eq 1 ] || clean_container

    echo "Building $PACKAGE in $IMAGE..."
    container_run cargo "${BUILD_ARGS[@]}"
    if [ "$RELEASE" -eq 1 ]; then
        BUILT_EXE="$CONTAINER_TARGET_DIR/release/$EXE_NAME"
    else
        BUILT_EXE="$CONTAINER_TARGET_DIR/debug/$EXE_NAME"
    fi
    EXE_DIR="$RUN_BIN_DIR"
fi

# Copy the finished build into bin/ in the checkout, replacing the last one.
mkdir -p "$RUN_BIN_DIR"
if [ "$HOST_OS" = "Darwin" ]; then
    for BUILT_APP in "${BUILT_APPS[@]}"; do
        if [ ! -d "$BUILT_APP" ]; then
            echo "Error: built app not found at $BUILT_APP" >&2
            exit 1
        fi
        rm -rf "$RUN_BIN_DIR/$(basename "$BUILT_APP")"
        # ditto keeps the bundle (symlinks, signature) intact
        ditto "$BUILT_APP" "$RUN_BIN_DIR/$(basename "$BUILT_APP")"
    done
else
    if [ ! -x "$BUILT_EXE" ]; then
        echo "Error: built binary not found at $BUILT_EXE" >&2
        exit 1
    fi
    rm -f "$RUN_BIN_DIR/$EXE_NAME"
    cp "$BUILT_EXE" "$RUN_BIN_DIR/$EXE_NAME"
    chmod +x "$RUN_BIN_DIR/$EXE_NAME"
fi
echo "Copied to    : $RUN_BIN_DIR"

EXE="$EXE_DIR/$EXE_NAME"

if [ ! -x "$EXE" ]; then
    echo "Error: built binary not found at $EXE" >&2
    exit 1
fi

# Seed the example config next to the binary so the app launches pre-configured.
# Not into a macOS .app: the app ignores a config inside its bundle
# (crates/core/src/paths.rs), and deploy.sh would ship the copy.
if [ "$HOST_OS" != "Darwin" ] && [ -f "$PROJECT_ROOT/config.json" ]; then
    cp "$PROJECT_ROOT/config.json" "$EXE_DIR/config.json"
fi

echo "Launching $EXE"
exec "$EXE"
