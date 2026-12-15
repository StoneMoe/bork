#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
app=build/bin/Bork.app
icons=build/Bork.iconset
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"
cp "${CARGO_TARGET_DIR:-target}/release/bork" "$app/Contents/MacOS/bork"
cp packaging/macos/Info.plist "$app/Contents/Info.plist"
version=${BUNDLE_VERSION:-$(git rev-list --count HEAD)}
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "${BUNDLE_SHORT_VERSION:-0.0.0}" "$app/Contents/Info.plist"
for n in 16 32 128 256 512; do
    sips -z "$n" "$n" assets/brand/appicon.png --out "$icons/icon_${n}x${n}.png" >/dev/null
    sips -z "$((n*2))" "$((n*2))" assets/brand/appicon.png --out "$icons/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/Bork.icns"
codesign --force --sign "${CODESIGN_IDENTITY:--}" "$app"
codesign --verify --strict "$app"
