#!/bin/sh
# Compiles the generated Kotlin files, and runs them on a Java virtual machine of this computer
# with the simulated device and server of the test kit. This does not test Android.
#
# KOTLINC   command of the Kotlin compiler (default: kotlinc)
# JAVA_HOME a JDK, version 17 or later
# JNA_JAR   jna.jar, version 5.12 or later (Maven: net.java.dev.jna:jna)
. "$(dirname "$0")/common.sh"
generate courier-mobile-testkit courier_mobile_testkit
out=build/check-kotlin
rm -rf "$out"; mkdir -p "$out"
${KOTLINC:-kotlinc} -Werror -nowarn -classpath "$JNA_JAR" -include-runtime -d "$out/run.jar" \
    $(find "$bindings/courier-mobile-testkit/io" -name '*.kt') testkit/kotlin/Main.kt
"$JAVA_HOME/bin/java" -Djna.library.path="$target_dir/debug" -cp "$out/run.jar:$JNA_JAR" MainKt
