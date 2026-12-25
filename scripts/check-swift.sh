#!/bin/sh
# Type check of the generated Swift files in Swift 6 mode, and one run of the bindings on this Mac
# with the simulated device and server of the test kit. Needs Xcode.
. "$(dirname "$0")/common.sh"
generate courier-mobile-testkit courier_mobile_testkit
dir="$bindings/courier-mobile-testkit"
out=build/check-swift
rm -rf "$out"; mkdir -p "$out"
flags="-swift-version 6 -warnings-as-errors"
maps="-Xcc -fmodule-map-file=$dir/courier_mobile_coreFFI.modulemap -Xcc -fmodule-map-file=$dir/courier_mobile_testkitFFI.modulemap"

# The names of the interface must not collide with the frameworks that the adapter uses.
cat > "$out/names.swift" <<'S'
import CoreBluetooth
import Network
import SwiftUI
func names(_: Options, _: Limits, _: Event, _: Action, _: Step, _: Status, _: Timestamp) {}
func names(_: PhoneState, _: NetworkState, _: BluetoothState, _: AppState, _: Position) {}
func names(_: HttpRequest, _: HttpResult, _: Header, _: ScanPlan, _: ServiceData, _: Platform) {}
S
for sdk in macosx:arm64-apple-macos13 iphoneos:arm64-apple-ios16 iphonesimulator:arm64-apple-ios16-simulator; do
    xcrun --sdk "${sdk%%:*}" swiftc -typecheck $flags -target "${sdk#*:}" $maps \
        "$dir/courier_mobile_core.swift" "$out/names.swift"
    echo "type check: ${sdk#*:}"
done

xcrun swiftc $flags $maps -o "$out/run" testkit/swift/main.swift "$dir"/*.swift \
    "$target_dir/debug/libcourier_mobile_testkit.a" -framework Security -framework CoreFoundation \
    -Xlinker -w # The Rust objects name the SDK as the oldest version of macOS.
"$out/run"
