#!/usr/bin/env bash
# Builds the egui frontend (crates/ui-egui) natively on macOS and wraps it
# in a .app bundle, alongside the Swift one tools/build-swift.sh makes.
#
#   tools/build-egui-app.sh            debug build
#   tools/build-egui-app.sh --release  optimised build
#   tools/build-egui-app.sh --locked   fail instead of updating Cargo.lock (deploy.sh)
#
# Output goes to $OXCHAT_BUILD_DIR/egui/0xchat.app (see tools/build-env.sh),
# never into the checkout.
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=build-env.sh
source "$PROJECT_ROOT/tools/build-env.sh"

PROFILE=debug
CARGO_FLAGS=()
for arg in "$@"; do
    case "$arg" in
        --release)
            PROFILE=release
            CARGO_FLAGS+=(--release)
            ;;
        --locked) CARGO_FLAGS+=(--locked) ;;
        *)
            echo "Usage: $0 [--release] [--locked]" >&2
            exit 1
            ;;
    esac
done

prepare_version

native_cargo build -p oxchat-egui ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}

BIN="$CARGO_TARGET_DIR/$PROFILE/0xchat"
APP="$OXCHAT_BUILD_DIR/egui/0xchat.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/0xchat"
chmod +x "$APP/Contents/MacOS/0xchat"

# fonts and icon are compiled into the binary, so the bundle needs only the .icns
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>0xchat</string>
    <key>CFBundleDisplayName</key><string>0xchat</string>
    <key>CFBundleIdentifier</key><string>com.0xchat.app</string>
    <key>CFBundleExecutable</key><string>0xchat</string>
    <key>CFBundleIconFile</key><string>icon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key><string>0xchat connects to IRC servers and DCC peers on your local network, such as a server or bouncer you run at home.</string>
</dict>
</plist>
PLIST

make_macos_icns "$OXCHAT_BUILD_DIR/egui" "$APP/Contents/Resources/icon.icns"

echo "Built $APP"
