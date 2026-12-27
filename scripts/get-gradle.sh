#!/bin/sh
# Loads Gradle, compares its sum and prints the directory with the command.
#
#   scripts/get-gradle.sh <directory>
set -eu
version=9.1.0
sum=a17ddd85a26b6a7f5ddb71ff8b05fc5104c0202c6e64782429790c933686c806
dir=${1:?directory}
mkdir -p "$dir"
if [ ! -x "$dir/gradle-$version/bin/gradle" ]; then
    curl -sSfL "https://services.gradle.org/distributions/gradle-$version-bin.zip" -o "$dir/gradle.zip"
    echo "$sum  $dir/gradle.zip" | shasum -a 256 -c - >&2
    unzip -q "$dir/gradle.zip" -d "$dir"
    rm "$dir/gradle.zip"
fi
echo "$dir/gradle-$version/bin"
