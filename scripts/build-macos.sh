#!/usr/bin/env bash
set -euo pipefail

export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=12.0
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

UNIVERSAL=0
if [[ "${1:-}" == "--universal" ]]; then
  UNIVERSAL=1
fi

APP_DIR="$ROOT_DIR/dist/TokenQuotaBar.app"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

if [[ "$UNIVERSAL" -eq 1 ]]; then
  echo "Building universal macOS release binary (arm64 + x86_64)..."
  cargo build --release --target aarch64-apple-darwin
  cargo build --release --target x86_64-apple-darwin
  lipo -create \
    "$ROOT_DIR/target/aarch64-apple-darwin/release/token-quota-bar" \
    "$ROOT_DIR/target/x86_64-apple-darwin/release/token-quota-bar" \
    -output "$APP_DIR/Contents/MacOS/token-quota-bar"
else
  echo "Building release binary..."
  cargo build --release
  cp "$ROOT_DIR/target/release/token-quota-bar" "$APP_DIR/Contents/MacOS/token-quota-bar"
fi

chmod +x "$APP_DIR/Contents/MacOS/token-quota-bar"
cp "$ROOT_DIR/assets/AppIcon.icns" "$APP_DIR/Contents/Resources/AppIcon.icns"

cat > "$APP_DIR/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>TokenQuotaBar</string>
  <key>CFBundleDisplayName</key>
  <string>Token 额度</string>
  <key>CFBundleIdentifier</key>
  <string>io.longer96.token-quota-bar</string>
  <key>CFBundleVersion</key>
  <string>0.2.1</string>
  <key>CFBundleShortVersionString</key>
  <string>0.2.1</string>
  <key>CFBundleExecutable</key>
  <string>token-quota-bar</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST

SIGN_IDENTITY="${CODESIGN_IDENTITY:--}"
echo "Signing $APP_DIR (identity: $SIGN_IDENTITY)..."
codesign --force --deep --sign "$SIGN_IDENTITY" "$APP_DIR"
codesign --verify --deep --strict --verbose=2 "$APP_DIR"

echo "Done: $APP_DIR"
