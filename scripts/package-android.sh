#!/bin/sh
# Makes the file of a release for Android: a Maven repository in a directory, with the library, the
# adapter, their sources and the list of their dependencies. Needs the tools of the step android
# of ci.sh.
#
#   scripts/package-android.sh <output directory>
#
#   courier-mobile-<version>-android-maven.zip
#   android-dependencies.txt                     for the SBOM, not a file of the release
set -eu
cd "$(dirname "$0")/.."
mkdir -p "${1:?output directory}"
out=$(cd "$1" && pwd)
version=$(scripts/release.sh version)
export CARGO_PROFILE_RELEASE_STRIP=symbols
scripts/build-android.sh
rm -rf build/maven
(cd android && ${GRADLE:-gradle} --console=plain :adapter:publish :courier-mobile:publish)
(cd android && ${GRADLE:-gradle} --console=plain -q :courier-mobile:printDependencies) \
    >"$out/android-dependencies.txt"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
name=courier-mobile-$version-android-maven
mkdir "$work/$name"
cp -R build/maven/. LICENSE "$work/$name/"
find "$work/$name" -name 'maven-metadata*' -delete
(cd "$work" && zip -qry -X "$out/$name.zip" "$name")
unzip -l "$out/$name.zip"
