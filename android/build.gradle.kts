plugins {
    kotlin("jvm") version "2.3.20" apply false
    // AGP 9 compiles Kotlin itself. It takes the compiler version of the line above.
    id("com.android.library") version "9.0.1" apply false
}

// The version of all parts is in Cargo.toml.
val libraryVersion = rootDir.parentFile.resolve("Cargo.toml").readLines()
    .dropWhile { it != "[workspace.package]" }
    .first { it.startsWith("version = ") }.split('"')[1]
subprojects {
    group = "io.github.courier-protocol"
    version = libraryVersion
}
