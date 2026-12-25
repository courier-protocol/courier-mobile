plugins {
    kotlin("jvm") version "2.3.20" apply false
    // AGP 9 compiles Kotlin itself. It takes the compiler version of the line above.
    id("com.android.library") version "9.0.1" apply false
}
