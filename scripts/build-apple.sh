#!/bin/sh
# Builds the static library of the core for iPhone, for the simulator on Apple silicon and for this
# Mac into build/apple/<target>. Needs Xcode, and once:
#   rustup target add aarch64-apple-ios aarch64-apple-ios-sim
. "$(dirname "$0")/common.sh"
export IPHONEOS_DEPLOYMENT_TARGET=16.0 MACOSX_DEPLOYMENT_TARGET=13.0
for target in aarch64-apple-ios aarch64-apple-ios-sim aarch64-apple-darwin; do
    # Only the static library: `cargo build` would also link a dynamic one.
    cargo rustc --quiet --release -p courier-mobile-core --target "$target" --lib --crate-type staticlib
    mkdir -p "build/apple/$target"
    cp "target/$target/release/libcourier_mobile_core.a" "build/apple/$target/"
    ls -l "build/apple/$target/libcourier_mobile_core.a" | awk '{ print $5, $9 }'
done
