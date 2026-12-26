# courier-mobile on iOS

State: experimental. The CoreBluetooth code of this package never ran. See
"What is measured and what is not" in [README.md](../README.md).

## Add the package

The generated Swift file and the library are build output. They are not in
Git, so an app cannot add the package by the URL of the repository.

1. Put the `courier` repository beside `courier-mobile`
   ([README.md](../README.md)).
2. Run `rustup target add aarch64-apple-ios aarch64-apple-ios-sim` once.
3. Run `scripts/build-apple.sh` in `courier-mobile`.
4. Add the directory `courier-mobile` as a local package to the app.
5. Add the product `CourierMobile` to the app target.

Run step 3 again after each update of one of the two repositories. The package
supports iOS 16 and later.

## Info.plist

| Key | When |
|-----|------|
| `NSBluetoothAlwaysUsageDescription` | Always. [privacy.md](privacy.md) has a text |
| `UIBackgroundModes` with `bluetooth-central` | Not needed in this version. The gateway does not scan in the background |

The package ships no privacy manifest (`PrivacyInfo.xcprivacy`). Whether an
app needs entries for this library was not checked.

## Create the gateway

Create one `CourierGateway` at app start and call `resume()`. The smallest app
is in [README.md](../README.md), a complete one in `apple/Example`.

iOS shows the Bluetooth permission dialog when the limit `enabled` becomes true
for the first time. Show your consent text before you set it.

## Limits

```swift
gateway.setLimits {
    $0.metered = true
    $0.meteredKibPerDay = 512
    $0.onlyWhileCharging = false
    $0.minBatteryPercent = 30
    $0.sessionsPerHour = 30
    $0.cacheKib = 512
}
```

The library stores the limits. Read the values that apply with
`gateway.limits`, because the library corrects values outside the range.

Known defect: do not call `setLimits` before the first unlock of the phone
after a restart. The state file is not readable then, and `setLimits`
replaces it. The stored messages and the stored limits are lost. `resume()`
waits in this case. The README lists the other known defects.

## Status

```swift
for await status in gateway.statusUpdates {
    print(status.state, status.pause as Any, status.storedUplinks, status.totals.uplinksForwarded)
}
```

`status.state` is `off`, `running`, `paused` or `fault`. In the state `paused`,
`status.pause` gives the reason. `apple/Example` shows one user text for each
reason. After `fault`, the gateway works again at the next start of the app.

## Position

The library asks for no location permission and reads no location. If the user
agrees, the app asks iOS for the permission, sets the limit and gives positions
to the library:

```swift
gateway.setLimits { $0.location = .coarse }
gateway.setPosition(.init(latitude: 52.5, longitude: 13.4, accuracyM: 20))
```

`coarse` rounds to 0.01 degrees, about 1 km. `exact` sends the position that
the app gives, in units of 0.0001 degrees. Call `setPosition(nil)` when the app
has no present position.

## Background

A gateway in the background does not work in this version:

- With Profile L the core has no scan plan for the background on iOS. The
  status is `paused` with the reason `background`, also with
  `limits.background`.
- When the app goes to the background, the gateway tries to send stored
  messages in the run time that iOS gives. This was tested with a simulated
  run time only.

An app can send stored messages from its own background task. The app declares
and registers the task. The handler can look like this:

```swift
func handle(_ task: BGAppRefreshTask, _ gateway: CourierGateway) {
    // The system gives a task object that is not `Sendable`. Only this code uses it.
    nonisolated(unsafe) let task = task
    let work = Task {
        let empty = await gateway.deliverStored(within: .seconds(20))
        task.setTaskCompleted(success: empty)
    }
    task.expirationHandler = { work.cancel() }
}
```

This handler passed a type check for the simulator. It did not run.

## Private deployment or test

```swift
var configuration = CourierGateway.Configuration()
configuration.trustAnchors = [certificate]  // DER, in addition to the system
configuration.addresses = ["courier.example.com": .init(ips: ["192.0.2.10"])]
configuration.allowPrivateAddresses = true
let gateway = CourierGateway(configuration: configuration)
```

`allowPrivateAddresses` switches the address filter off (spec 6.1, step 2). Do
not set it in an app for the public: a Bluetooth device could then make the
phone connect to hosts in its own network.

## Delete the data

`gateway.erase()` deletes stored messages, server names and counters. The
limits stay.
