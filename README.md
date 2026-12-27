<p align="center">
  <img src=".github/assets/banner.png" alt="Courier Mobile" width="100%">
</p>

<p align="center">
  <a href="docs/ios.md">iOS</a>
  · <a href="docs/android.md">Android</a>
  · <a href="docs/privacy.md">Privacy</a>
  · <a href="docs/design.md">Design</a>
  · <a href="https://github.com/courier-protocol/courier">Protocol</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/license-Apache--2.0-00747a" alt="License: Apache-2.0">
  <img src="https://img.shields.io/badge/status-alpha-b83219" alt="Status: alpha">
  <img src="https://img.shields.io/badge/iOS-Swift-1f3148" alt="iOS: Swift">
  <img src="https://img.shields.io/badge/Android-not%20tested-6b7280" alt="Android: not tested">
</p>

Courier Mobile is a library. It lets a phone app operate as a
[Courier](https://github.com/courier-protocol/courier) gateway. The phone carries
the encrypted messages of Bluetooth devices near it to their server. The app
cannot read these messages.

> [!WARNING]
> This library is alpha software. Do not use it in a product. The Android part
> builds and passes lint, but it never operated on a phone.

## Features

- **The user decides.** The gateway is off until the app switches it on. The
  position and mobile data have their own switches.
- **Operation in the background.** On iOS the gateway continues while the app is
  not open. The device must send the wake advertisement of the specification.
- **Limits for battery and data.** The app can set a limit for mobile data, the
  battery level and the number of sessions.
- **One core.** The logic is in Rust. The adapters for Swift and Kotlin contain
  only the functions of the operating system.

## Use in an iOS app

The app must have `NSBluetoothAlwaysUsageDescription` in `Info.plist`.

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

The [releases](https://github.com/courier-protocol/courier-mobile/releases) contain
the Swift package with the built core. [Use in an iOS app](docs/ios.md) explains the installation and the background
mode. An app must inform the user and get consent before it switches the gateway
on. [Privacy](docs/privacy.md) contains texts for this purpose.

## Use in an Android app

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

The app also needs runtime permissions and one line in the manifest.
[Use in an Android app](docs/android.md) gives the details.

## Start the example app

You need a Mac with Apple silicon, Xcode with an iOS simulator, and Rust 1.89 or
newer.

1. Get the code. The script puts the protocol core beside this repository.

   ```sh
   git clone https://github.com/courier-protocol/courier-mobile
   cd courier-mobile
   scripts/get-courier.sh
   ```

2. Build the library.

   ```sh
   rustup target add aarch64-apple-ios aarch64-apple-ios-sim
   scripts/build-apple.sh
   ```

3. Start the app in a simulator.

   ```sh
   DEVICE=$(xcrun simctl create courier-example "iPhone 17")
   apple/Example/build.sh "$DEVICE"
   ```

The last line of the output is `The example app started.` The simulator has no
Bluetooth, so the gateway does not find a device there. To remove the simulator,
use `xcrun simctl delete "$DEVICE"`.

## Limits of the user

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

The gateway also stops for a time while the phone is in its power saving mode.

## Project status

| Part | State |
|------|-------|
| iOS | Operates on one iPhone 14 Pro with one Thingy:53 and a public server |
| iOS in the background | Operates on the same phone. iOS decides how frequently it scans, so a message can be late |
| Android | The library builds, and its tests on a Java virtual machine pass. No test on a phone |

These points have no test and no measurement:

- the use of the battery and of mobile data
- other iPhone models, and more than one device at the same time
- a mobile network with NAT64
- the review of the App Store

### Known limits

- The counter for mobile data does not include the headers of TCP and IP or
  repeated packets.
- After a restart of the app, the phone can connect to the same device again
  within 60 seconds.
- If the phone cannot write the state file, the gateway does not accept messages.
- The gateway writes the full state file more than one time for each device.

[Design](docs/design.md), Section 9.6, gives all known limits.

## Repository layout

| Path | Content |
|------|---------|
| `core/` | Rust crate `courier-mobile-core`: logic, limits and saved state |
| `Package.swift`, `apple/` | Swift package `CourierMobile` and an example app |
| `android/` | Kotlin adapter and Android module |
| `testkit/` | Simulated device and simulated server for the tests |

## Tests

```sh
scripts/check.sh          # Rust core
scripts/test-apple.sh     # Swift package on the Mac and in a simulator
scripts/check-android.sh  # Kotlin adapter on a Java virtual machine
```

`scripts/ci.sh` runs all checks of a system. [RELEASING.md](RELEASING.md) describes a
release, and [CHANGELOG.md](CHANGELOG.md) lists the changes.

## Related projects

| Project | Function |
|---------|----------|
| [courier](https://github.com/courier-protocol/courier) | Protocol specification, server and gateway in Rust |
| [courier-zephyr](https://github.com/courier-protocol/courier-zephyr) | Library for devices with the Zephyr RTOS |
| [courier-inspector](https://github.com/courier-protocol/courier-inspector) | Records and shows Courier traffic |
| [dovecave-zephyr-sdk](https://github.com/dovecave-io/dovecave-zephyr-sdk) | Adds firmware updates, crash reports and measurements to the Zephyr library |

## Contribute

Read [CONTRIBUTING.md](CONTRIBUTING.md) and the
[contribution guide](https://github.com/courier-protocol/.github/blob/main/CONTRIBUTING.md) before you
open a pull request. To report a vulnerability, follow the
[security policy](https://github.com/courier-protocol/.github/blob/main/SECURITY.md). Do not open a public issue
for a vulnerability.

## License

This repository has the license [Apache-2.0](LICENSE).
