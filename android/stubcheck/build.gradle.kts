// Compiles the sources of the Android module against the Android framework jar that Robolectric
// publishes on Maven Central. It finds wrong names and types. The jar is not the SDK: it has
// other nullability marks and hidden classes, and no lint.
plugins {
    kotlin("jvm")
}

sourceSets {
    main { kotlin.srcDir("../courier-mobile/src/main/kotlin") }
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}
kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
        allWarningsAsErrors.set(true)
    }
}

dependencies {
    implementation(project(":adapter"))
    compileOnly("net.java.dev.jna:jna:5.19.1")
    compileOnly("org.robolectric:android-all:16-robolectric-13921718-2")
}
