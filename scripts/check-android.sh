#!/bin/sh
# All checks of the Android directory that need no Android SDK and no phone: the JVM tests of the
# plain Kotlin module, and a type check of the Android classes.
#
# JAVA_HOME a JDK, version 17 or later
# GRADLE    command of Gradle 9.1 or later (default: gradle)
# This does not test Android. android/TESTING.md has the commands for a computer with an SDK.
set -eu
cd "$(dirname "$0")/../android"
${GRADLE:-gradle} --console=plain -Pstubcheck :adapter:test :stubcheck:compileKotlin
