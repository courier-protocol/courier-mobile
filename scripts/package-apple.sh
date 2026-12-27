#!/bin/sh
# Makes the files of a release for iOS and macOS. Needs Xcode and the targets of build-apple.sh.
#
#   scripts/package-apple.sh <output directory>
#
#   courier-mobile-<version>-apple.zip            the complete Swift package, for "Add Local Package"
#   CourierMobileCore-<version>.xcframework.zip   only the library with the Rust core
set -eu
cd "$(dirname "$0")/.."
mkdir -p "${1:?output directory}"
out=$(cd "$1" && pwd)
version=$(scripts/release.sh version)
export CARGO_PROFILE_RELEASE_STRIP=debuginfo
scripts/build-apple.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
name=courier-mobile-$version-apple
mkdir -p "$work/$name/build/apple/swift" "$work/$name/apple"
cp Package.swift LICENSE README.md "$work/$name/"
cp -R apple/Sources "$work/$name/apple/"
cp -R build/apple/swift/CourierMobileCore "$work/$name/build/apple/swift/"
cp -R build/apple/CourierMobileCore.xcframework "$work/$name/build/apple/"
# The package must build as an app gets it.
swift build --package-path "$work/$name" --scratch-path "$work/build" -c release
(cd "$work" && zip -qry -X "$out/$name.zip" "$name")
(cd build/apple && zip -qry -X "$out/CourierMobileCore-$version.xcframework.zip" CourierMobileCore.xcframework)
ls -l "$out"
