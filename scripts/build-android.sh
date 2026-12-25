#!/bin/sh
# Builds libcourier_mobile_core.so for arm64-v8a and x86_64 into build/android-jni. Needs an
# Android NDK in ANDROID_NDK_HOME, and once:
#   rustup target add aarch64-linux-android x86_64-linux-android
# This script did not run: the computer of its author has no NDK.
. "$(dirname "$0")/common.sh"
: "${ANDROID_NDK_HOME:?set it to the directory of an Android NDK}"
tools=$(echo "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin)
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$tools/aarch64-linux-android29-clang"
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$tools/x86_64-linux-android29-clang"
# Devices with memory pages of 16 KiB need this alignment.
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384"
for pair in aarch64-linux-android:arm64-v8a x86_64-linux-android:x86_64; do
    cargo rustc --release -p courier-mobile-core --target "${pair%:*}" --lib --crate-type cdylib
    mkdir -p "build/android-jni/${pair#*:}"
    cp "$target_dir/${pair%:*}/release/libcourier_mobile_core.so" \
        "build/android-jni/${pair#*:}/"
done
