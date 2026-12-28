#!/bin/sh
# Builds an empty app with the library of package-android.sh, as an app gets it from a release.
# The app does not start. Needs the tools of the step android of ci.sh.
#
#   scripts/test-android-package.sh <directory with the zip file>
set -eu
cd "$(dirname "$0")/.."
version=$(scripts/release.sh version)
name=courier-mobile-$version-android-maven
zip=$(cd "${1:?directory}" && pwd)/$name.zip
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
unzip -q "$zip" -d "$work"
agp=$(sed -n 's/.*id("com.android.library") version "\([^"]*\)".*/\1/p' android/build.gradle.kts)
cat >"$work/settings.gradle.kts" <<T
pluginManagement { repositories { google(); mavenCentral(); gradlePluginPortal() } }
dependencyResolutionManagement {
    repositories { google(); mavenCentral(); maven { url = uri("$name") } }
}
T
cat >"$work/build.gradle.kts" <<T
plugins { id("com.android.application") version "$agp" }
android {
    namespace = "example.app"
    compileSdk = 36
    defaultConfig { minSdk = 29 }
    buildTypes { release { isMinifyEnabled = true } }
}
dependencies { implementation("io.github.courier-protocol:courier-mobile:$version") }
T
echo "android.useAndroidX=true" >"$work/gradle.properties"
mkdir -p "$work/src/main/kotlin/example/app"
cat >"$work/src/main/AndroidManifest.xml" <<T
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application android:name=".DemoApp" />
</manifest>
T
# The code of the README.
{
    printf 'package example.app\n\nimport android.app.Application\nimport io.github.courier.mobile.CourierGateway\n\n'
    awk '/^class DemoApp/ { on = 1 } on && /^```/ { exit } on' README.md
} >"$work/src/main/kotlin/example/app/DemoApp.kt"
(cd "$work" && ${GRADLE:-gradle} --console=plain assembleDebug assembleRelease)
unzip -l "$work"/build/outputs/apk/debug/*.apk | grep libcourier_mobile_core.so
echo "PASS"
