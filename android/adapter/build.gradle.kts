plugins {
    kotlin("jvm")
    `java-library`
    `maven-publish`
}

val repository = rootDir.parentFile
val generated = layout.buildDirectory.dir("generated/uniffi")

// The Kotlin bindings are build output. The script also builds the libraries for this computer.
val bindings = tasks.register<Exec>("bindings") {
    commandLine("$repository/scripts/android-bindings.sh", generated.get().asFile.path)
}

sourceSets {
    main { kotlin.srcDir(generated.map { it.dir("core") }) }
    test { kotlin.srcDir(generated.map { it.dir("testkit") }) }
}
tasks.named("compileKotlin") { dependsOn(bindings) }
tasks.named("compileTestKotlin") { dependsOn(bindings) }
tasks.matching { it.name == "sourcesJar" }.configureEach { dependsOn(bindings) }

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
    withSourcesJar()
}
kotlin {
    compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) }
}

val jna = "net.java.dev.jna:jna:5.19.1"

dependencies {
    // HTTP client with a hook for the resolution of names (docs/design.md, Section 6.2).
    implementation("com.squareup.okhttp3:okhttp:5.5.1")
    // `StateFlow` and `suspend` in the public interface.
    api("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.11.0")
    // The generated bindings call the core through JNA. An Android app needs the `aar` form of
    // the same library, so the module that uses this one adds it.
    compileOnly(jna)

    testImplementation(jna)
    testImplementation(kotlin("test"))
}

tasks.test {
    useJUnitPlatform()
    // A test that hangs fails.
    systemProperty("junit.jupiter.execution.timeout.default", "60s")
    val target = System.getenv("CARGO_TARGET_DIR") ?: "$repository/target"
    systemProperty("jna.library.path", "$target/debug")
    // The library of the test kit contains the core. Only one of the two can be loaded.
    systemProperty("uniffi.component.courier_mobile_core.libraryOverride", "courier_mobile_testkit")
    outputs.upToDateWhen { false }
    testLogging { events("failed", "passed", "skipped") }
}

// A Maven repository in a directory. scripts/package-android.sh puts it into a release.
publishing {
    repositories { maven { url = uri(repository.resolve("build/maven")) } }
    publications {
        create<MavenPublication>("release") {
            artifactId = "courier-mobile-adapter"
            from(components["java"])
            pom {
                name = "courier-mobile-adapter"
                description = "Courier gateway for phone apps: Kotlin part without Android classes"
                url = "https://github.com/courier-protocol/courier-mobile"
                licenses {
                    license {
                        name = "Apache-2.0"
                        url = "https://www.apache.org/licenses/LICENSE-2.0"
                    }
                }
            }
        }
    }
}
