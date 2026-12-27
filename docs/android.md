# courier-mobile on Android

State: experimental. **This library never ran on Android.** It builds with the
Android SDK, and lint and the tests on a Java virtual machine pass. [android/README.md](../android/README.md)
says what was compiled. [android/TESTING.md](../android/TESTING.md) has the
commands for a computer with an SDK.

## Add the library

With a release: load `courier-mobile-<version>-android-maven.zip` from the
[releases](https://github.com/courier-protocol/courier-mobile/releases) and unpack it.
The directory is a Maven repository. Add it in `settings.gradle.kts`:

```kotlin
dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
        maven { url = uri("<path>/courier-mobile-<version>-android-maven") }
    }
}
```

Then add the library to the app:

```kotlin
dependencies { implementation("io.github.courier-protocol:courier-mobile:<version>") }
```

With a build: you need an Android SDK, an
NDK, Rust, a JDK 17 or later and Gradle 9.1 or later. The `courier` repository
must be beside `courier-mobile`.

1. Run `scripts/build-android.sh`. It builds the core for `arm64-v8a` and
   `x86_64`.
2. Build the module `android/courier-mobile` with Gradle.

`scripts/package-android.sh <directory>` makes the Maven repository. Android 10 (API 29) is the lowest version.

## Permissions

The manifest of the library declares `BLUETOOTH_SCAN`, `BLUETOOTH_CONNECT`,
`INTERNET`, `ACCESS_NETWORK_STATE`, and `BLUETOOTH` and `BLUETOOTH_ADMIN` up to
API 30.

**Android 12 and later: the app must add one of two declarations.** Without
one of them Android gives no scan results to the app
([Bluetooth permissions](https://developer.android.com/develop/connectivity/bluetooth/bt-permissions),
read on 2026-12-26). The library reads the merged manifest. If both are
missing, its status is `Paused` with the reason `BLUETOOTH_NOT_DECLARED`. This
is an error of the app. The user cannot correct it.

If the app never sends a position (`LocationUse.OFF`) and does not use scan
results for location in another way:

```xml
<uses-permission
    android:name="android.permission.BLUETOOTH_SCAN"
    android:usesPermissionFlags="neverForLocation" />
```

Android then removes some Bluetooth beacons from the scan results. Whether
this affects Courier devices was not tested.

In all other cases, declare `ACCESS_FINE_LOCATION` and ask the user for it.

Android 10 and 11: declare `ACCESS_FINE_LOCATION` and ask for it. Android also
documents `ACCESS_BACKGROUND_LOCATION` for a scan from a service on these
versions.

Ask for the runtime permissions, then call `setLimits` or `resume`:

```kotlin
activity.requestPermissions(
    arrayOf(Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT),
    1,
)
```

Without them the status is `Paused` with the reason `BLUETOOTH_DENIED`. This
also applies to `ACCESS_FINE_LOCATION` if the app needs it.

## Create the gateway

Create one `CourierGateway` in `Application.onCreate` and call `resume()`
(smallest code in [README.md](../README.md)). The library counts started
activities from this moment.

## Limits, position, status

```kotlin
gateway.setLimits {
    it.copy(
        metered = true,
        meteredKibPerDay = 512u,
        minBatteryPercent = 30u.toUByte(),
        sessionsPerHour = 30u.toUShort(),
        cacheKib = 512u,
    )
}

// Only after the user agreed. The app reads the position itself.
gateway.setLimits { it.copy(location = LocationUse.COARSE) }
// In a coroutine. One element after a pickup, at most one in 60 s. Answer each one, with null
// if the app has no position. The last value is the age in milliseconds.
gateway.positionRequests.collect {
    gateway.setPosition(Position(52.5, 13.4, 20u, 0u))
}

// In a coroutine. `status` is a StateFlow.
gateway.status.collect {
    println("${it.state} ${it.pause} ${it.storedUplinks} ${it.totals.uplinksForwarded}")
}
```

`it.devicesInRange` is the number of Courier devices that the phone heard in the
last 30 s.

`meteredKibPerDay` below 70 permits no request. The gateway starts a request
only if the largest possible answer fits into the rest of the day.

`LocationUse.COARSE` rounds to about 1 km for every server. `EXACT` sends the
exact position only to the servers in `Limits.exactServers`. The user chooses
them from `gateway.carriedServers`: the servers that answered a message of this
phone in the last 7 days. Do not write these names to a log.

`Limits`, `LocationUse`, `Position` and `Status` are in the package
`io.github.courier.mobile.core`.

## Background and screen off

The library starts no service and shows no notification. It works while the
process is alive. An app that wants a gateway with the screen off runs its own
foreground service of the type `connectedDevice` and sets
`Limits.background`:

```kotlin
class GatewayService : Service() {
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val channel = NotificationChannel("gateway", "Gateway", NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val notification = Notification.Builder(this, "gateway")
            .setContentTitle("Forwarding messages of devices near you")
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .build()
        startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        (application as DemoApp).gateway.setLimits { it.copy(background = true) }
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null
}
```

The app declares the service with `android:foregroundServiceType="connectedDevice"`
and the permissions `FOREGROUND_SERVICE` and
`FOREGROUND_SERVICE_CONNECTED_DEVICE`. The code passed a type check only.
Android restricts the start of such a service from the background. Some vendors
slow or stop scans with the screen off.

`deliverStored(within)` sends stored messages from a background job of the app:

```kotlin
suspend fun sendNow(gateway: CourierGateway): Boolean = gateway.deliverStored(20.seconds)
```

## Private deployment or test

```kotlin
CourierGateway(
    context,
    Configuration(
        additionalTrustAnchors = listOf(certificate), // DER
        fixedAddresses = mapOf("courier.example.com" to FixedAddress("192.0.2.10")),
        allowPrivateAddresses = true,
    ),
)
```

Do not set `allowPrivateAddresses` in an app for the public.

## Delete the data

`gateway.erase()` deletes stored messages and server names. The limits stay.
