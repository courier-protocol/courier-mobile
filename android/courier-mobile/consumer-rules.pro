# JNA and the generated bindings find classes and fields by their names.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class io.github.courier.mobile.core.** { *; }
-dontwarn java.awt.**
