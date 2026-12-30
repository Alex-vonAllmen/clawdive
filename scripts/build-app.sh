#!/bin/bash
# Builds ClawDive.app: the Swift app with the Rust engine inside it.
#
# macOS ties the Screen Recording and Accessibility grants to the app's
# signature. With the default ad-hoc signature they must be granted again
# after every rebuild, and the old entry in System Settings stays switched on
# while granting nothing. To keep them, sign with a stable identity:
#   CLAWDIVE_SIGN_IDENTITY="Apple Development: you@example.com (TEAMID)" scripts/build-app.sh
# A code-signing certificate in your keychain named "ClawDive Dev" is used
# without being asked for. To make one: Keychain Access > Certificate
# Assistant > Create a Certificate, with the name ClawDive Dev, identity type
# Self-Signed Root and certificate type Code Signing.
set -euo pipefail
cd "$(dirname "$0")/.."

# For a release, the engine is built beforehand for both kinds of Mac and
# passed in, and the app is built for both as well:
#   CLAWDIVE_ENGINE_BINARY=build/release/clawdive CLAWDIVE_UNIVERSAL=1 scripts/build-app.sh
# The app carries the version of the engine inside it.
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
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

# The app's icon, for Spotlight, the Finder and the prompts macOS shows in
# the app's name. It is drawn by scripts/make-icon.py and kept in the
# repository. Without it the app showed as a blank sheet.
mkdir -p "$APP/Contents/Resources"
cp app/Resources/ClawDive.icns "$APP/Contents/Resources/ClawDive.icns"

cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>dev.clawdive.app</string>
    <key>CFBundleName</key><string>ClawDive</string>
    <key>CFBundleDisplayName</key><string>ClawDive</string>
    <key>CFBundleExecutable</key><string>ClawDive</string>
    <key>CFBundleIconFile</key><string>ClawDive</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>__VERSION__</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppleEventsUsageDescription</key><string>ClawDive runs a script to ask an app for something or have it do something, after you approved that script.</string>
    <key>NSMicrophoneUsageDescription</key><string>ClawDive listens when you choose to say a task instead of typing it.</string>
    <key>NSSpeechRecognitionUsageDescription</key><string>ClawDive turns a task you say into text, on this Mac.</string>
</dict>
</plist>
PLIST
# The text above is written as it stands, so the version is put in here.
sed "s/__VERSION__/$VERSION/" "$APP/Contents/Info.plist" > "$APP/Contents/Info.plist.new"
mv "$APP/Contents/Info.plist.new" "$APP/Contents/Info.plist"

IDENTITY="${CLAWDIVE_SIGN_IDENTITY:-}"
if [ -z "$IDENTITY" ]; then
    # Without -v, so that a certificate made on this Mac is found as well:
    # macOS does not count one as "valid" until it has been marked as trusted,
    # and codesign signs with it either way.
    KNOWN="$(security find-identity -p codesigning 2>/dev/null || true)"
    case "$KNOWN" in *'"ClawDive Dev"'*) IDENTITY="ClawDive Dev" ;; esac
fi
codesign --force --sign "${IDENTITY:--}" "$APP/Contents/MacOS/clawdive-engine"
codesign --force --sign "${IDENTITY:--}" "$APP"
echo "built $APP"
if [ -z "$IDENTITY" ]; then
    cat <<'NOTE'

This build has a new ad-hoc signature, so the Screen Recording and
Accessibility grants of an earlier build no longer apply, although their
switches still show as on. Remove the old entries, then open the app and
allow both again:
  tccutil reset ScreenCapture dev.clawdive.app
  tccutil reset Accessibility dev.clawdive.app
Signing with a stable identity avoids this; see the top of this script.
NOTE
else
    echo "signed as: $IDENTITY"
fi
echo "A copy of ClawDive that is running from here restarts with this build by itself, once it is idle."
