# courier-mobile for Android

The Kotlin adapter of courier-mobile (`docs/design.md`, work package C). The
protocol and the rules of the gateway are in the Rust core. This directory
moves values between the core and the platform.

**This library never ran on Android.** No part of it was built with an
Android SDK, and no part ran on a phone or an emulator.

## Modules

| Module | Content | State |
|--------|---------|-------|
| `adapter` | Plain Kotlin: `CourierGateway`, the order of the calls, the GATT steps of a connection, the limits for scan starts, the OkHttp transport, the state file | Compiled and tested on a Java virtual machine of a computer |
| `courier-mobile` | Android: the factory, `HandlerThread`, scanner, `BluetoothGatt`, sensors, manifest, R8 rules | The Kotlin sources pass a type check against a framework jar (below). Never built as a library, never run |
| `stubcheck` | Type check of `courier-mobile` and of a sample app | Only with `-Pstubcheck` |

`docs/design.md` names one module. There are two, so that the logic builds and
tests without an SDK.

Never compiled or never run:

- `courier-mobile/build.gradle.kts`: the Android Gradle plugin reads it and
  then stops because no SDK exists. No task of this module ran.
- `AndroidManifest.xml` and `consumer-rules.pro`: never processed.
- `scripts/build-android.sh`: never run. No `.so` file for Android exists.
- The Kotlin classes of `courier-mobile`: compiled against
  `org.robolectric:android-all`, which is not the SDK. No lint ran. Their code
  never executed.

## Use in an app

```kotlin
class DemoApp : Application() {
    lateinit var gateway: CourierGateway

    override fun onCreate() {
        super.onCreate()
        gateway = CourierGateway(this)
        gateway.resume()
    }
}

// After the user gave the Bluetooth permissions:
(application as DemoApp).gateway.setLimits { it.copy(enabled = on) }
```

Rules for the app:

- Create one gateway per process, in `Application.onCreate`. The library
  counts the started activities from this moment. A gateway that is created
  later counts the app as in the background.
- Ask for `BLUETOOTH_SCAN` and `BLUETOOTH_CONNECT` (Android 12 and later).
  Call `setLimits` or `resume` after the answer. The library reads the
  permissions again then.
- Android 12 and later: declare `BLUETOOTH_SCAN` with the flag
  `neverForLocation`, or declare and ask for `ACCESS_FINE_LOCATION`. Without
  one of the two Android gives no scan results, and the status is
  `Paused(BluetoothNotDeclared)` (`docs/android.md`).
- Android 10 and 11: declare and ask for `ACCESS_FINE_LOCATION`. The library
  does not declare it. Without the declaration the status is
  `Paused(BluetoothNotDeclared)`, without the permission
  `Paused(BluetoothDenied)`.
- The library starts no foreground service. An app that wants a gateway with
  the screen off needs its own service of the type `connectedDevice`, and
  `Limits.background`.
- `deliverStored` returns `true` if no stored uplink is left. In the
  background it needs more than 6 s to open a connection and more than 3 s to
  send a request.

## Choices that differ from the design

| Design | Here | Reason |
|--------|------|--------|
| `AtomicFile` | A new file, then `Files.move` | Plain Java, tested on a computer |
| Own prefixes from `LinkProperties` | `java.net.NetworkInterface` | Plain Java. Not verified on Android |
| Manifest with three permissions | Also `ACCESS_NETWORK_STATE`, and `BLUETOOTH`, `BLUETOOTH_ADMIN` up to API 30 | `ConnectivityManager` and the scan of Android 10 and 11 need them |

`close()` exists in addition to the surface of Section 1.4. It is for tests
and needs the opt-in `CourierPlatformApi`.

## Dependencies

| Library | Reason |
|---------|--------|
| `net.java.dev.jna:jna` | The bindings of UniFFI call the core through it |
| `com.squareup.okhttp3:okhttp` | HTTP client with a hook for the resolution of names |
| `org.jetbrains.kotlinx:kotlinx-coroutines-core` | `StateFlow` and `suspend` in the public interface |

## Known gaps

- The timer is `Handler.postDelayed`. Its delay does not count while the phone
  sleeps. The next event then finds the passed time.
- A scan filter on service data with a 128-bit UUID and empty data is not
  verified on any controller.
- The limits of 5 scan starts in 30 s and of 30 min per scan come from
  reports, not from documentation.
- No retry after GATT error 133. The core sees a failed attempt.
- The transport uses a relay on the loopback interface to count the received
  bytes (`docs/design.md`, Section 6.2). It never ran on Android.
