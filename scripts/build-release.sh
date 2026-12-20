#!/bin/bash
# Builds what a release offers for download, into dist/:
#
#   clawdive-macos-universal.tar.gz   the command-line program, for Apple
#                                     silicon and Intel Macs in one file
#   ClawDive-macos.zip                the app, where this tree has it
#   SHA256SUMS                        checksums of the above
#
# The file names carry no version, so that the address of the latest
# release's files stays the same from one release to the next.
#
# Nothing here is signed with an Apple Developer ID or notarized. The
# program carries the ad-hoc signature macOS requires to run it at all.
# A file fetched with curl runs as it is; one downloaded with a browser is
# held back by macOS until the user allows it. To sign with an identity of
# your own:
#   CLAWDIVE_SIGN_IDENTITY="Developer ID Application: ..." scripts/build-release.sh
set -euo pipefail
cd "$(dirname "$0")/.."

rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --locked -p clawdive --target aarch64-apple-darwin
cargo build --release --locked -p clawdive --target x86_64-apple-darwin

mkdir -p dist build/release
lipo -create -output build/release/clawdive \
    target/aarch64-apple-darwin/release/clawdive \
    target/x86_64-apple-darwin/release/clawdive
codesign --force --sign "${CLAWDIVE_SIGN_IDENTITY:--}" build/release/clawdive
codesign --verify --strict build/release/clawdive
lipo -archs build/release/clawdive
# The program as built has to start on the machine that built it.
build/release/clawdive --version

tar -czf dist/clawdive-macos-universal.tar.gz -C build/release clawdive

if [ -x scripts/build-app.sh ]; then
    CLAWDIVE_ENGINE_BINARY=build/release/clawdive CLAWDIVE_UNIVERSAL=1 scripts/build-app.sh
    ditto -c -k --keepParent build/ClawDive.app dist/ClawDive-macos.zip
fi

(cd dist && shasum -a 256 clawdive-macos-universal.tar.gz $([ -f ClawDive-macos.zip ] && echo ClawDive-macos.zip) > SHA256SUMS)
echo
cat dist/SHA256SUMS
