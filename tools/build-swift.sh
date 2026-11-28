#!/usr/bin/env bash
# Builds the native Swift frontend: the Rust engine as a static library
# (crates/ffi), then the SwiftPM package that links it, then a .app bundle
# named 0xchat-swift.app, so it sits beside the egui 0xchat.app
# (tools/build-egui-app.sh).
#
#   tools/build-swift.sh            debug build
#   tools/build-swift.sh --release  optimised build
#   tools/build-swift.sh --locked   fail instead of updating Cargo.lock (deploy.sh)
#
# Output goes to $OXCHAT_BUILD_DIR/swift (see tools/build-env.sh), never into
# the checkout.
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=build-env.sh
source "$PROJECT_ROOT/tools/build-env.sh"

PROFILE=debug
CARGO_FLAGS=()
SWIFT_FLAGS=()
for arg in "$@"; do
    case "$arg" in
        --release)
            PROFILE=release
            CARGO_FLAGS+=(--release)
            SWIFT_FLAGS=(-c release)
            ;;
        --locked) CARGO_FLAGS+=(--locked) ;;
        *)
            echo "Usage: $0 [--release] [--locked]" >&2
            exit 1
            ;;
    esac
done

# build-env.sh's prepare_version keeps Cargo.toml's version in step with version.json
if declare -f prepare_version >/dev/null; then prepare_version; fi

(cd "$PROJECT_ROOT" && cargo build -p oxchat-ffi ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"})

SWIFT_BUILD="$OXCHAT_BUILD_DIR/swift"
mkdir -p "$SWIFT_BUILD"
# SwiftPM doesn't see the static library as an input, so a Rust-only change
# wouldn't relink; removing the product forces the link step.
rm -f "$SWIFT_BUILD/$PROFILE/0xchat"
(
    cd "$PROJECT_ROOT/swift"
    swift build ${SWIFT_FLAGS[@]+"${SWIFT_FLAGS[@]}"} \
        --scratch-path "$SWIFT_BUILD" \
        -Xlinker -L"$CARGO_TARGET_DIR/$PROFILE"
)

BIN="$SWIFT_BUILD/$PROFILE/0xchat"
APP="$SWIFT_BUILD/0xchat-swift.app"
# the Swift bundle's name before the egui app took 0xchat.app
rm -rf "$APP" "$SWIFT_BUILD/0xchat.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/0xchat"
# fonts and logo straight into Contents/Resources (see resourceURL in Theme.swift)
cp "$PROJECT_ROOT"/swift/Sources/OxChat/Resources/* "$APP/Contents/Resources/"

VERSION="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["version"])' "$PROJECT_ROOT/version.json")"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>0xchat-swift</string>
    <key>CFBundleDisplayName</key><string>0xchat-swift</string>
    <key>CFBundleIdentifier</key><string>org.0xchat.app.swift</string>
    <key>CFBundleExecutable</key><string>0xchat</string>
    <key>CFBundleIconFile</key><string>icon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key><string>0xchat connects to IRC servers and DCC peers on your local network, such as a server or bouncer you run at home.</string>
    <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

make_macos_icns "$SWIFT_BUILD" "$APP/Contents/Resources/icon.icns"

echo "Built $APP"
