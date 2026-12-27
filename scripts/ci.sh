#!/bin/sh
# The checks of this repository. The workflow ci.yml calls the same script, one step per job.
#
#   scripts/ci.sh [step...]        default: refs core, on macOS also apple
#
#   refs      the reference to the core is a released version
#   core      Rust core, dependency check, interface, bindings (on macOS also a type check in Swift)
#   apple     Swift package on this Mac and in a simulator, example app. Needs Xcode
#   android   tests on a Java virtual machine, library and lint. Needs JAVA_HOME (17 or later),
#             ANDROID_HOME, ANDROID_NDK_HOME and Gradle 9.1 (get-gradle.sh)
set -eu
cd "$(dirname "$0")/.."
if [ $# -eq 0 ]; then
    set -- refs core
    [ "$(uname)" != Darwin ] || set -- "$@" apple
fi
for step in "$@"; do
    echo "--- $step"
    case $step in
    refs) scripts/check-refs.sh ;;
    core) scripts/check.sh ;;
    apple)
        scripts/check-swift.sh
        scripts/test-apple.sh
        ;;
    android)
        scripts/check-android.sh
        scripts/build-android.sh
        (cd android && ${GRADLE:-gradle} --console=plain :courier-mobile:assembleRelease \
            :courier-mobile:lintRelease)
        ;;
    *)
        echo "unknown step $step" >&2
        exit 2
        ;;
    esac
done
echo "PASS $*"
