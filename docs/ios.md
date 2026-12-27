# courier-mobile on iOS

State: experimental. The CoreBluetooth code of this package never ran. See
"What is measured and what is not" in [README.md](../README.md).

## Add the package

The generated Swift file and the library are build output. They are not in
Git, so an app cannot add the package by the URL of the repository. Use a
release or build the package.

With a release:

1. Load `courier-mobile-<version>-apple.zip` from the
   [releases](https://github.com/courier-protocol/courier-mobile/releases) and
   unpack it.
2. Add the directory as a local package to the app.
3. Add the product `CourierMobile` to the app target.

The package contains the core for iPhone, for the simulator on Apple silicon and
for Macs with Apple silicon. `CourierMobileCore-<version>.xcframework.zip` contains
only this library, for an app with its own adapter.

With a build:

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
| `UIBackgroundModes` with `bluetooth-central` | For `limits.background`. Without it the gateway works only while the app is on the screen |

The package has a privacy manifest (`PrivacyInfo.xcprivacy`). It declares the
file timestamp API with the reason C617.1, no tracking and no collected data.
Xcode copies it into the app with the resource bundle
`courier-mobile_CourierMobile.bundle`. The manifest does not declare the
position. An app that gives positions to the library declares this data type
itself. Upload to the store was not tried.

## Create the gateway

Create one `CourierGateway` at app start and call `resume()`. The smallest app
is in [README.md](../README.md), a complete one in `apple/Example`.

`CourierGateway.bluetoothPermission` tells the state of the permission without
a dialog and without a gateway: `notAsked`, `refused`, `restricted` or
`allowed`.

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

After a restart of the phone the state file is not readable until the first
unlock. `setLimits` and `erase` then wait, and the gateway applies them after
it read the file. It tries this every 5 s. Until then `gateway.limits` shows
the defaults. The function that you give to `setLimits` can therefore run later
and on another thread.

`meteredKibPerDay` below 70 permits no request. The gateway starts a request
only if the largest possible answer fits into the rest of the day.

## Status

```swift
for await status in gateway.statusUpdates {
    print(status.state, status.pause as Any, status.storedUplinks, status.totals.uplinksForwarded)
}
```

`status.state` is `off`, `running`, `paused` or `fault`. In the state `paused`,
`status.pause` gives the reason. `apple/Example` shows one user text for each
reason. `status.devicesInRange` is the number of Courier devices that the phone
heard in the last 30 s. It is 0 while the gateway does not scan. After `fault`, the gateway works again at the next start of the app.

## Position

The library asks for no location permission and reads no location. If the user
agrees, the app asks iOS for the permission and sets the limit. The library then
asks the app for one position when it picks up a message, at most once in
60 s. While the product stays near, it asks again when the interval of its
server ended. The interval is 15 minutes if the server gives no other one:

```swift
gateway.setLimits { $0.location = .coarse }
for await _ in gateway.positionRequests {
    let place = await oneLocation()  // Your code: `requestLocation()` with a time limit.
    gateway.setPosition(place.map {
        .init(latitude: $0.latitude, longitude: $0.longitude, accuracyM: 20, ageMs: 0)
    })
}
```

Read the stream for the whole life of the app. Answer each element, with `nil`
if the app has no position. In the background the library keeps its run time for
up to 15 s until the answer comes. `ageMs` is the time since iOS measured the
position. The library sends no position that is older than 30 s.

iOS gives an app in the background a position only with the permission "Always".
The app needs `NSLocationAlwaysAndWhenInUseUsageDescription`, the background mode
`location` and `allowsBackgroundLocationUpdates`.

`coarse` rounds to 0.01 degrees, about 1 km, for every server. `exact` sends
the position in units of 0.0001 degrees, but only to the servers in
`exactServers`. Every other server gets the rounded one:

```swift
let names = gateway.carriedServers  // The user chooses from these.
gateway.setLimits {
    $0.location = .exact
    $0.exactServers = chosen
}
```

`carriedServers` has the servers that answered a message of this phone in the
last 7 days. Do not write the names to a log. A device can name any server, so
the user must check the name ([privacy.md](privacy.md) has a text).

It is not verified that iOS gives a position after a Bluetooth wake-up with the
permission "While Using". Without one the library sends no position.

## Background

Set `limits.background` and declare the background mode `bluetooth-central`.
Create the gateway and call `resume()` at every start of the app, because iOS
can start the app for a Bluetooth event.

- iOS wakes the app when a device sends the wake advertisement of the Courier
  specification. A device sends it while a message waits.
- iOS decides how often it scans. A message can take longer than in the
  foreground.
- iOS does not wake the app after the person closed it in the app switcher.
- The gateway also sends stored messages in the run time that iOS gives.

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

If the task is cancelled, the gateway saves its state and starts nothing more
before `deliverStored` returns.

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

## Test your app without Bluetooth

With the variable `COURIER_MOBILE_TESTING=1` the product `CourierMobile` has a
second module, `CourierMobileSimulation`. It has the simulated phone, device
and server of the tests of this package. Run `scripts/build-apple.sh` and
`scripts/build-apple.sh testkit` first. A test in a debug build can then carry
a message through the real gateway:

```swift
@testable import CourierMobile
@testable import CourierMobileSimulation

let setup = Setup()
let gateway = setup.gateway()
setup.send("one")
gateway.setLimits { $0.enabled = true }
// Later: setup.server.received() == [Data("one".utf8)]
```

The names are internal and can change. Never set the variable for the build of
an app: the test kit must not be part of an app.

## Delete the data

`gateway.erase()` deletes stored messages, server names and counters. The
limits stay.
