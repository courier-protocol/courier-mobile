# courier-mobile

courier-mobile turns a phone app into a Courier gateway. Courier is an open
protocol: Bluetooth devices send end-to-end encrypted messages through any
nearby gateway to their server. The protocol and its Rust implementation are
at <https://github.com/courier-protocol/courier>.

This repository is a library. It is not an app and it has no user interface.
It consists of:

| Part | Content |
|------|---------|
| `core/` | Rust crate `courier-mobile-core`: the gateway state machine of Courier, the limits of the user, the saved state, the HTTP mapping. No I/O |
| `Package.swift`, `apple/` | Swift package `CourierMobile` for iOS, and an example app |
| `android/` | Kotlin adapter and Android module |
| `testkit/` | Simulated device and server for the tests. Not part of the library |

## State: experimental

**Do not use it in a product.**

- On 2026-12-26 the iOS library ran on one phone (iPhone 14 Pro) and carried
  messages of one device (Thingy:53) to a public server.
- In the background on iOS the device must send the wake advertisement
  (Section 4.1 of the Courier specification). iOS decides how often it scans.
- The only discovery format is Profile L, which the Courier specification
  calls an interim profile.
- The Android library was never built with an Android SDK and never ran.
- The interface can change.
- A review found defects. They are corrected and have tests on a computer
  only (next section).

## Known defects

No known defect is open. [docs/design.md](docs/design.md), Section 9.6, lists
the limits that stay. The most important ones:

- The counter for mobile data does not have the headers of TCP and IP and
  repeated packets. It was not compared with the count of an operator.
- After a restart of the app the phone can connect to the same device within
  60 s if the device advertises another identifier.
- While the phone cannot write the state file, for example with a full storage,
  the gateway takes no messages and sends nothing on a metered network. Messages
  for a server that the phone did not check yet wait, too.
- The gateway writes the whole state file several times for each device that it
  serves. The effect on the battery and the storage of a phone is not measured.

## What is measured and what is not

Measured on 2026-12-26 on a Mac with Apple silicon (rustc 1.100.1,
Xcode 27.2). Other builds ran at the same time.

| What | Result |
|------|--------|
| `scripts/check.sh` | Passed. 71 Rust tests passed, 1 ignored (the measurement below) |
| `scripts/test-apple.sh` | Passed. 33 Swift tests on macOS and 33 in the iOS 27.0 simulator |
| `scripts/check-android.sh` | Passed. 38 tests on a Java virtual machine (JDK 21), and a type check of the Android classes. No Android SDK |
| Example app | Starts in the iOS 27.0 simulator with the gateway off |
| Discoveries that the core handles per second (release build) | 498279 with 20 devices, 63711 with a new EID each time |
| Executable of the example app (release, arm64 simulator, with the ad hoc signature) | 1.4 MB |
| Static library per Apple target, before the link step | 21 MB |

Not measured and not tested:

- Everything with a radio: discovery, connections, range, duration of a
  session, both on iOS and on Android. The iOS simulator has no Bluetooth.
- The background on a phone: more than one model, restart by the system, Low
  Power Mode, and several devices at the same time.
- Battery use and mobile data use.
- The transport on the Internet, on a mobile network, or with NAT64. The
  tests use the loopback interface.
- iOS versions other than 27.0. Macs with an Intel processor are not
  supported.
- The app size with the library in a build for a phone.
- App store review.

## First start in the simulator

You need Rust (the tests used 1.100.1, the minimum in `Cargo.toml` is 1.88)
and Xcode with an iOS simulator runtime. You need no phone and no signing
identity.

The Courier repository must be beside this one, in a directory with the name
`courier`. This repository must be in a directory with the name
`courier-mobile`.

```sh
git clone https://github.com/courier-protocol/courier courier
cd courier-mobile
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
scripts/build-apple.sh
DEVICE=$(xcrun simctl create courier-example "iPhone 17")
apple/Example/build.sh "$DEVICE"
```

`apple/Example/build.sh` starts the app, checks that it stays alive, takes a
screenshot and stops the app. Its last line is:

```text
The example app started.
```

Start the app again and take a screenshot, or open the Simulator app to see
it:

```sh
xcrun simctl launch "$DEVICE" io.github.courier.mobile.example
xcrun simctl io "$DEVICE" screenshot screen.png
```

The screen shows the switch "Forward messages of devices near me" in the
position off, the state "Off" and two counters with 0. A slow computer needs
some seconds after the launch before the screen is complete. The simulator
has no Bluetooth, so the gateway finds no device there.

Remove the simulator:

```sh
xcrun simctl shutdown "$DEVICE"
xcrun simctl delete "$DEVICE"
rm screen.png
```

## The smallest app

iOS, with `NSBluetoothAlwaysUsageDescription` in `Info.plist`:

```swift
import CourierMobile
import SwiftUI

@main
struct DemoApp: App {
    // Create the gateway at app start. It continues with the stored choice of the user.
    private let gateway = CourierGateway()

    init() { gateway.resume() }

    var body: some Scene {
        WindowGroup { GatewaySwitch(gateway: gateway) }
    }
}

struct GatewaySwitch: View {
    let gateway: CourierGateway
    @State private var on = false

    var body: some View {
        Toggle("Forward messages of devices near me", isOn: Binding(
            get: { on },
            set: { value in
                on = value
                gateway.setLimits { $0.enabled = value }
            }))
            .onAppear { on = gateway.limits.enabled }
    }
}
```

Android (type check only, never run):

```kotlin
class DemoApp : Application() {
    lateinit var gateway: CourierGateway

    override fun onCreate() {
        super.onCreate()
        // Create the gateway at app start. It continues with the stored choice of the user.
        gateway = CourierGateway(this)
        gateway.resume()
    }
}

fun onSwitch(app: DemoApp, on: Boolean) {
    app.gateway.setLimits { it.copy(enabled = on) }
}
```

The Android app also needs runtime permissions and one manifest line
([docs/android.md](docs/android.md)).

A real app must inform the user and get consent before it switches the gateway
on. [docs/privacy.md](docs/privacy.md) has text for this.

## The user decides

The gateway is off until the app switches it on. Position is off unless the app
switches it on. Mobile data is off unless the app switches it on.

| Limit | Default |
|-------|---------|
| `enabled` | off |
| `background` | off |
| `metered` (mobile data) | off |
| `meteredKibPerDay` | 1024 |
| `onlyWhileCharging` | off |
| `minBatteryPercent` | 20 |
| `sessionsPerHour` | 60 |
| `location` | off |
| `exactServers` (servers that get the exact position) | none |
| `cacheKib` | 1024 |

The gateway also pauses while the power saving mode of the phone is on.

## Documents

- [docs/ios.md](docs/ios.md): use in an iOS app
- [docs/android.md](docs/android.md): use in an Android app
- [docs/privacy.md](docs/privacy.md): what leaves the phone, and text for users
- [docs/design.md](docs/design.md): design, sources and test plan
- [CONTRIBUTING.md](CONTRIBUTING.md)

## License

Apache-2.0, see [LICENSE](LICENSE).
