#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
sdk=${IOS_SDK:-iphonesimulator}
case "$sdk" in
    iphonesimulator)
        # Kotlin 模拟器框架中的 ICU 数据对象使用 17.2 目标。
        export IPHONEOS_DEPLOYMENT_TARGET=17.2
        rust=aarch64-apple-ios-sim
        swift=arm64-apple-ios$IPHONEOS_DEPLOYMENT_TARGET-simulator
        framework=iosSimulatorArm64/debugFramework
        task=linkDebugFrameworkIosSimulatorArm64 ;;
    iphoneos)
        export IPHONEOS_DEPLOYMENT_TARGET=16.0
        rust=aarch64-apple-ios
        swift=arm64-apple-ios$IPHONEOS_DEPLOYMENT_TARGET
        framework=iosArm64/releaseFramework
        task=linkReleaseFrameworkIosArm64 ;;
    *) echo "IOS_SDK 仅支持 iphonesimulator 和 iphoneos" >&2; exit 2 ;;
esac

cargo build --locked --release --target "$rust" -p bork-ffi --lib
gradle -p mobile -Pplatform=ios "$task"

bindings=build/bindings
out=build/bin/$sdk
app=$out/Bork.app
mkdir -p "$app"
cp mobile/ios/Info.plist "$app/"
cp -R mobile/ios/zh-Hans.lproj "$app/"
plutil -replace CFBundleVersion -string "${BUNDLE_VERSION:-1}" "$app/Info.plist"
plutil -replace CFBundleShortVersionString -string "${BUNDLE_SHORT_VERSION:-0.0.0}" "$app/Info.plist"
plutil -insert MinimumOSVersion -string "$IPHONEOS_DEPLOYMENT_TARGET" "$app/Info.plist"

cp -R mobile/ios/Assets.xcassets "$out/"
cp assets/brand/appicon.png "$out/Assets.xcassets/AppIcon.appiconset/"
xcrun actool --platform "$sdk" --target-device iphone --target-device ipad \
    --minimum-deployment-target "$IPHONEOS_DEPLOYMENT_TARGET" --app-icon AppIcon \
    --output-partial-info-plist "$out/icons.plist" --compile "$app" "$out/Assets.xcassets"
/usr/libexec/PlistBuddy -c "Merge $out/icons.plist" "$app/Info.plist"

xcrun --sdk "$sdk" swiftc -swift-version 5 -O -target "$swift" \
    -Xcc "-fmodule-map-file=$PWD/$bindings/BorkEngineFFI.modulemap" -I "$bindings" \
    "$bindings/BorkEngine.swift" mobile/ios/*.swift \
    -F "mobile/build/bin/$framework" -framework BorkUI \
    "${CARGO_TARGET_DIR:-target}/$rust/release/libbork_ffi.a" \
    -framework AVFoundation -framework AudioToolbox -framework Network -framework Security \
    -lresolv -liconv -lc++ -Xlinker -dead_strip -o "$app/Bork"

if [ "$sdk" = iphonesimulator ]; then
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
fi
echo "$app"
