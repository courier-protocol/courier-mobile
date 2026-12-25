plugins {
    id("com.android.library")
}

val jni = rootDir.parentFile.resolve("build/android-jni")

android {
    namespace = "io.github.courier.mobile"
    compileSdk = 36
    defaultConfig {
        minSdk = 29
        consumerProguardFiles("consumer-rules.pro")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets["main"].jniLibs.directories.add(jni.path)
}

// A library without the core would fail only in the app.
val coreLibraries = tasks.register("coreLibraries") {
    doLast {
        check(jni.resolve("arm64-v8a/libcourier_mobile_core.so").isFile) {
            "Run scripts/build-android.sh first."
        }
    }
}
tasks.named("preBuild") { dependsOn(coreLibraries) }

dependencies {
    api(project(":adapter"))
    // JNA with its native part for Android.
    implementation("net.java.dev.jna:jna:5.19.1@aar")
}
