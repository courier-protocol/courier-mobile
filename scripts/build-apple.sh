#!/bin/sh
# Builds what Package.swift needs into build/apple: the Swift file of the core and an XCFramework
# with a static library for iPhone, for the simulator on Apple silicon and for Macs with Apple
# silicon. With the argument "testkit" it builds the test kit in the same form, without iPhone.
# Needs Xcode, and once:
#   rustup target add aarch64-apple-ios aarch64-apple-ios-sim
export COURIER_BINDINGS=${COURIER_BINDINGS:-build/apple/bindings}
. "$(dirname "$0")/common.sh"
export IPHONEOS_DEPLOYMENT_TARGET=16.0 MACOSX_DEPLOYMENT_TARGET=13.0
if [ "${1:-}" = testkit ]; then
    name=CourierMobileTestKit crate=courier-mobile-testkit library=courier_mobile_testkit
    # Without optimization of the own crates, so the checks of the debug profile are active.
    profile=dev directory=debug targets="aarch64-apple-ios-sim aarch64-apple-darwin"
else
    name=CourierMobileCore crate=courier-mobile-core library=courier_mobile_core
    profile=release directory=release
    targets="aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin"
fi

generate "$crate" "$library"
headers=build/apple/headers/$name
rm -rf "$headers"
for file in "$bindings/$crate"/*.swift; do
    module=$(basename "$file" .swift)
    case $module in
    courier_mobile_core) target=CourierMobileCore ;;
    *) target=CourierMobileTestKit ;;
    esac
    # One directory for each C module: an app can contain other libraries with a module map.
    mkdir -p "$headers/${module}FFI" "build/apple/swift/$target"
    cp "$bindings/$crate/${module}FFI.h" "$headers/${module}FFI/"
    cp "$bindings/$crate/${module}FFI.modulemap" "$headers/${module}FFI/module.modulemap"
    { [ "$target" = CourierMobileCore ] || echo "import CourierMobileCore"; cat "$file"; } \
        > "build/apple/swift/$target/$module.swift"
done

set --
for target in $targets; do
    # Only the static library: `cargo build` would also link a dynamic one.
    cargo rustc --quiet --profile "$profile" -p "$crate" --target "$target" --lib --crate-type staticlib
    set -- "$@" -library "$target_dir/$target/$directory/lib$library.a" -headers "$headers"
done
rm -rf "build/apple/$name.xcframework"
xcodebuild -create-xcframework "$@" -output "build/apple/$name.xcframework"
