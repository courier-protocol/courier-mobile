pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}
dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
    }
}
rootProject.name = "courier-mobile-android"

// Plain Kotlin: all logic of the adapter. It builds and tests without an Android SDK.
include(":adapter")

// The Android library needs an Android SDK.
if (System.getenv("ANDROID_HOME") != null || file("local.properties").exists()) {
    include(":courier-mobile")
}

// Type check of the Android classes against the framework jar of Robolectric, for a computer
// without an SDK. It builds no library.
if (providers.gradleProperty("stubcheck").isPresent) {
    include(":stubcheck")
}
