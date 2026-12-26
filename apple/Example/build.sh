#!/bin/sh
# Builds the example app for the simulator without a signing identity. With the identifier of a
# simulator it also starts the app there and checks that it stays alive.
set -eu
cd "$(dirname "$0")"
out=$(cd ../.. && pwd)/build/apple/example
destination=${1:+id=$1}
xcodebuild build -quiet -scheme CourierExample -configuration Release \
    -destination "${destination:-generic/platform=iOS Simulator}" \
    -derivedDataPath "$out/derived" ARCHS=arm64 CODE_SIGNING_ALLOWED=NO \
    SWIFT_TREAT_WARNINGS_AS_ERRORS=YES
app=$out/CourierExample.app
rm -rf "$app"; mkdir -p "$app"
cp "$out/derived/Build/Products/Release-iphonesimulator/CourierExample" Info.plist "$app/"
# The privacy manifest of the package.
cp -R "$out/derived/Build/Products/Release-iphonesimulator/courier-mobile_CourierMobile.bundle" "$app/"
# Ad hoc, without an identity. The simulator accepts no app without a signature.
codesign --force --sign - "$app"
echo "$app"
[ -n "${1:-}" ] || exit 0

xcrun simctl bootstatus "$1" -b > /dev/null
xcrun simctl install "$1" "$app"
xcrun simctl launch "$1" io.github.courier.mobile.example
sleep 5
xcrun simctl spawn "$1" launchctl list | grep io.github.courier.mobile.example > /dev/null
xcrun simctl io "$1" screenshot "$out/screen.png" 2> /dev/null
xcrun simctl terminate "$1" io.github.courier.mobile.example
echo "The example app started."
