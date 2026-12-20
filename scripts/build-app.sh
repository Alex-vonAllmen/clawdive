#!/bin/bash
# Builds ClawDive.app: the Swift app with the Rust engine inside it.
#
# macOS ties the Screen Recording and Accessibility grants to the app's
# signature. With the default ad-hoc signature they must be granted again
# after every rebuild. To keep them, sign with a stable identity:
#   CLAWDIVE_SIGN_IDENTITY="Apple Development: you@example.com (TEAMID)" scripts/build-app.sh
set -euo pipefail
cd "$(dirname "$0")/.."

# For a release, the engine is built beforehand for both kinds of Mac and
# passed in, and the app is built for both as well:
#   CLAWDIVE_ENGINE_BINARY=build/release/clawdive CLAWDIVE_UNIVERSAL=1 scripts/build-app.sh
ENGINE="${CLAWDIVE_ENGINE_BINARY:-}"
if [ -z "$ENGINE" ]; then
    cargo build --release -p clawdive
    ENGINE=target/release/clawdive
fi
if [ -n "${CLAWDIVE_UNIVERSAL:-}" ]; then
    (cd app && swift build -c release --arch arm64 --arch x86_64)
    APP_BINARY=app/.build/apple/Products/Release/ClawDive
else
    (cd app && swift build -c release)
    APP_BINARY=app/.build/release/ClawDive
fi

APP=build/ClawDive.app
rm -rf build/ClawDive.app
mkdir -p "$APP/Contents/MacOS"
cp "$APP_BINARY" "$APP/Contents/MacOS/ClawDive"
# Not named "clawdive": the default macOS file system ignores case, so it
# would collide with the app's own executable.
cp "$ENGINE" "$APP/Contents/MacOS/clawdive-engine"

cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>dev.clawdive.app</string>
    <key>CFBundleName</key><string>ClawDive</string>
    <key>CFBundleDisplayName</key><string>ClawDive</string>
    <key>CFBundleExecutable</key><string>ClawDive</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>ClawDive listens when you choose to say a task instead of typing it.</string>
    <key>NSSpeechRecognitionUsageDescription</key><string>ClawDive turns a task you say into text, on this Mac.</string>
</dict>
</plist>
PLIST

codesign --force --sign "${CLAWDIVE_SIGN_IDENTITY:--}" "$APP/Contents/MacOS/clawdive-engine"
codesign --force --sign "${CLAWDIVE_SIGN_IDENTITY:--}" "$APP"
echo "built $APP"
