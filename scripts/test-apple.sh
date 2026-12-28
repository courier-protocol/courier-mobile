#!/bin/sh
# Tests the Swift package on this Mac and in a simulator of its own, and builds the example app
# with the library that an app gets. Needs Xcode with an iOS simulator runtime. It uses no phone,
# no signing identity and no Bluetooth.
. "$(dirname "$0")/common.sh"
scripts/build-apple.sh
scripts/build-apple.sh testkit
scratch=build/apple/swiftpm

xcrun swift-format lint --strict --recursive --configuration apple/swift-format.json \
    Package.swift apple/Sources apple/Simulation apple/Tests apple/Example/Package.swift apple/Example/Sources
if grep -rnEi 'well-known|cbor|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}' apple/Sources; then
    echo "The adapter contains a part of the protocol." >&2
    exit 1
fi

swift build --quiet --scratch-path "$scratch/release" -c release -Xswiftc -warnings-as-errors
xcodebuild build -quiet -scheme courier-mobile -destination 'generic/platform=iOS' \
    -derivedDataPath "$scratch/phone" ARCHS=arm64 CODE_SIGNING_ALLOWED=NO \
    SWIFT_TREAT_WARNINGS_AS_ERRORS=YES
echo "Mac and iPhone builds passed."
export COURIER_MOBILE_TESTING=1
swift test --quiet --scratch-path "$scratch/testing" -Xswiftc -warnings-as-errors
echo "Mac tests passed."

device=$(xcrun simctl create courier-mobile-test "${SIMULATOR:-iPhone 17}")
trap 'xcrun simctl shutdown "$device" 2>/dev/null || true; xcrun simctl delete "$device"' EXIT
# The start of a new simulator uses all processors for some minutes. The tests have time limits.
xcrun simctl bootstatus "$device" -b >/dev/null
result=$scratch/simulator.xcresult
rm -rf "$result"
xcodebuild test -quiet -scheme courier-mobile -destination "id=$device" \
    -derivedDataPath "$scratch/simulator" -parallel-testing-enabled NO \
    -resultBundlePath "$result" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES || {
    # The output of xcodebuild has only the names of the failed tests.
    xcrun xcresulttool get test-results summary --path "$result" |
        grep -E '"(testName|failureText)"' >&2
    exit 1
}
echo "Simulator tests passed."
unset COURIER_MOBILE_TESTING

apple/Example/build.sh "$device"
