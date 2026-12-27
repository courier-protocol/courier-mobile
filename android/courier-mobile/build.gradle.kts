plugins {
    id("com.android.library")
    `maven-publish`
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
    publishing { singleVariant("release") { withSourcesJar() } }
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

// A Maven repository in a directory. scripts/package-android.sh puts it into a release.
publishing {
    repositories { maven { url = uri(rootDir.parentFile.resolve("build/maven")) } }
    publications {
        create<MavenPublication>("release") {
            artifactId = "courier-mobile"
            afterEvaluate { from(components["release"]) }
            pom {
                name = "courier-mobile"
                description = "Courier gateway for Android apps"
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

// The libraries that an app gets with this one, for the SBOM: one "group:name:version" per line.
tasks.register("printDependencies") {
    val artifacts = configurations.named("releaseRuntimeClasspath").flatMap { it.incoming.resolutionResult.rootComponent }
    doLast {
        val seen = sortedSetOf<String>()
        fun visit(node: org.gradle.api.artifacts.result.ResolvedComponentResult) {
            val id = node.id
            if (id is org.gradle.api.artifacts.component.ModuleComponentIdentifier &&
                !seen.add("${id.group}:${id.module}:${id.version}")
            ) return
            node.dependencies.filterIsInstance<org.gradle.api.artifacts.result.ResolvedDependencyResult>()
                .forEach { visit(it.selected) }
        }
        visit(artifacts.get())
        seen.forEach { println(it) }
    }
}
