#!/bin/sh
# Writes the Kotlin files that the Gradle build compiles:
#   <out>/core     the core, for the library (loads libcourier_mobile_core)
#   <out>/testkit  the test kit, for the tests of this computer
# It builds both libraries for this computer. It needs cargo and no Android SDK.
set -eu
out=${1:?usage: android-bindings.sh <output directory>}
. "$(dirname "$0")/common.sh"
case "$(uname)" in Darwin) ext=dylib ;; *) ext=so ;; esac
cargo build --quiet -p courier-mobile-core -p courier-mobile-testkit
rm -rf "$out"
for crate in core testkit; do
    cargo run --quiet -p uniffi-bindgen -- generate \
        --library "$target_dir/debug/libcourier_mobile_$crate.$ext" \
        --language kotlin --no-format --out-dir "$out/$crate"
done
# The test kit repeats the files of the core.
rm -rf "$out/testkit/io/github/courier/mobile/core"
