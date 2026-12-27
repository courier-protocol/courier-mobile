# courier-mobile: design

Status: design for version 1. The Rust core and the scripts for the bindings
exist (work package A, results in Section 9.1). The Swift package exists
(package B, results in Section 9.2). The Kotlin code exists in `android/`
(package C, results in Section 9.3). Where the code of a package showed that
the design was wrong, this document has the corrected statement. A review
found defects of the code. They are corrected. Section 9.6 lists the limits
that stay.

courier-mobile is a library. It turns a phone app into a Courier gateway.
It is the shared core for iOS and Android. It is not an app and it has no
user interface.

Section numbers such as "spec 6.1" refer to `spec.md` of the Courier
repository. Issue numbers such as R-16 refer to `issues.md` of that
repository.

## 0. State of the facts

The gateway works in the foreground and, on iOS, in the background with
devices that send the wake advertisement of spec 4.1. The advertisement of
Profile L has no list of service UUIDs, and iOS filters by this list in the
background. The wake advertisement has only this list. A device sends it
while an uplink waits. On 2026-12-26 this ran on one iPhone 14 Pro with one
Thingy:53. All other statements about the background are a design.

Marks for platform facts in this document:

| Mark | Meaning |
|------|---------|
| [O] | Official documentation of the platform owner, read on 2026-12-25 (Section 10 says how) |
| [R] | Reported by developers or by engineers of the platform owner in a forum. Not a guarantee |
| [N] | Not verified. An assumption of this design |

Section 10 lists the sources.

## 1. What the library does for an app

### 1.1. In the words of an app developer

You add one package to your app. Your app shows one switch to the user.
While the switch is on, the phone does this:

1. It looks for Courier devices near the phone with Bluetooth.
2. It connects to a device that has a message, and takes the message.
3. It sends the message to the server that the device names, over HTTPS.
4. It brings the answer of the server back to the device.
5. Without Internet access it keeps the messages and sends them later.

The phone cannot read the messages. They are encrypted between the device
and its server. The library holds no keys of devices.

The library decides nothing for the user. It is off until your app switches
it on. Your app sets limits for battery, mobile data and location. The
library reports a status and counters, so your app can show what happens.

What you must do in the app:

- Ask the user before you switch the gateway on (Section 7.5).
- Add the Bluetooth usage text (iOS) or the Bluetooth permissions (Android).
- Create the gateway object at app start. The system can start the app
  again for a Bluetooth event.

What the library does not do:

- It shows no user interface and no notification.
- It asks for no location permission. If the user allows location, the
  library asks your app for one position after a pickup, and your app gives it.
- It registers no background tasks and starts no foreground service.

### 1.2. Smallest app code for iOS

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

`Info.plist` needs `NSBluetoothAlwaysUsageDescription`. It needs the
background mode `bluetooth-central` only if the app lets the user enable
`Limits.background`.

iOS shows the Bluetooth permission dialog when the library creates its
`CBCentralManager`. The library creates it when `enabled` becomes true for
the first time. The dialog is therefore a result of the action of the user.

### 1.3. Smallest app code for Android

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

// In the activity, after the user gave BLUETOOTH_SCAN and BLUETOOTH_CONNECT:
fun onSwitch(on: Boolean) {
    (application as DemoApp).gateway.setLimits { it.copy(enabled = on) }
}
```

The manifest of the library declares `BLUETOOTH_SCAN`, `BLUETOOTH_CONNECT`,
`INTERNET` and `ACCESS_NETWORK_STATE`, and `BLUETOOTH` and `BLUETOOTH_ADMIN`
up to API 30. `ConnectivityManager` and the scan of Android 10 and 11 need
the last three. The app asks for the runtime permissions, because a request
needs an activity. Without the permissions the status is
`Paused(BluetoothDenied)`. The app also declares how it uses scan results
(`docs/android.md`). The library does not declare this.

### 1.4. Public interface of the two adapters

Both adapters have the same small surface. The names follow the language.

| Member | Use |
|--------|-----|
| `CourierGateway(configuration)` | Creates the gateway. Reads the stored state. Starts nothing |
| `resume()` | Continues with the stored limits. Call it at every app start |
| `limits`, `setLimits { }` | Reads and changes the limits of the user (Section 3.4) |
| `status`, `statusUpdates` | Status and counters (Section 3.7). A stream on iOS, a `StateFlow` on Android |
| `positionRequests` | One element each time the gateway wants a position. A stream on iOS, a `SharedFlow` on Android |
| `setPosition(position)` | Position from the app, used only if the user allows location. `nil`: the app has none |
| `carriedServers` | Names of the servers that answered a message of this phone in the last 7 days, for the choice of `Limits.exactServers` |
| `deliverStored(within:)` | Sends stored messages now. For a background task of the app (Section 6.5) |
| `erase()` | Deletes all stored messages and names |
| `bluetoothPermission` (iOS) | The Bluetooth permission of the app, without a dialog and without a start of Bluetooth: not asked, refused, restricted, allowed |

`configuration` holds the choices of the app developer: additional trust
anchors and a table of fixed addresses for a private deployment or a test,
and the switch `allowPrivateAddresses` (spec 6.1, step 2).

On iOS the state file is not readable between a restart of the phone and the
first unlock. `setLimits` and `erase` then wait. The adapter tries to read the
file every 5 s, applies the waiting calls in their order after that, and never
writes a file that it did not read. Until then `limits` shows the defaults.

## 2. Division of work

```
+----------------------- app --------------------------+
|  switch, limits, status view, consent text           |
+-------------------------+----------------------------+
                          |
+-------------------------v----------------------------+
|  adapter: Swift package / Kotlin module              |
|  one serial queue, Bluetooth, HTTPS, file, sensors   |
+-------------------------+----------------------------+
                          |  UniFFI: events in, actions out
+-------------------------v----------------------------+
|  courier-mobile-core (Rust)                          |
|  policy of the phone, discovery format, HTTP mapping,|
|  saved state, counters                               |
|  +------------------------------------------------+  |
|  |  courier-gateway (Rust, unchanged)             |  |
|  |  sessions, consent, sync, caches               |  |
|  +------------------------------------------------+  |
+------------------------------------------------------+
```

### 2.1. Rust core (`courier-mobile-core`)

The core owns every decision. It has no I/O, no clock and no thread.

- It owns one `courier_gateway::Gateway` and translates between the
  interface of Section 3 and `Event` and `Action` of that crate.
- It maps the peer identifiers of the platform to `BleAddr` and `ConnId`
  (Section 2.4).
- It holds the discovery format: the scan plan and the parser of
  discoveries (Section 5).
- It maps `NetRequest` to an HTTP request and an HTTP response to
  `NetResult`: paths, headers, CBOR, status codes, size limits (spec 6,
  6.4). The adapters contain no Courier paths and no CBOR.
- It applies the limits of the user: on and off, battery, metered data,
  location, sessions per hour, cache size.
- It decides the order of work with a short run time (Section 4).
- It encodes and decodes the saved state, and counts for the status.
- It catches panics at every exported function (Section 3.8).

### 2.2. Swift adapter (package `CourierMobile`)

The adapter executes actions and reports events. It contains no protocol
logic. Its parts:

| Part | API of the platform | Task |
|------|---------------------|------|
| Queue | one serial `DispatchQueue` | Every call into the core comes from this queue |
| Radio | CoreBluetooth: `CBCentralManager`, `CBPeripheral` | Scan by plan, connect, discover the service and the characteristic, enable notifications, write without response, report frames |
| Transport | Network.framework: `NWConnection` with TLS | One HTTP exchange per action (Section 6.2). Not `URLSession`: Section 6.2 gives the reason |
| Store | `FileManager`, `Data.write` | One file, written atomically, protected, excluded from backups (Section 7.2) |
| Sensors | `NWPathMonitor`, `UIDevice` battery, `ProcessInfo` low power mode, `UIApplication` state | Build `PhoneState` and report changes |
| Timer | one `DispatchSourceTimer` | Calls `Tick` at `wake_at_mono_ms` |
| Clock | `mach_continuous_time`, `Date` | A monotonic time that counts during sleep, and the wall clock |

### 2.3. Kotlin adapter (modules `adapter` and `courier-mobile`)

The module `adapter` is plain Kotlin: `CourierGateway`, the order of the
calls, the GATT steps, the transport and the store. It builds and runs on a
Java virtual machine without an Android SDK. The module `courier-mobile` has
the classes that use Android.

| Part | API of the platform | Task |
|------|---------------------|------|
| Queue | one `HandlerThread` | Every call into the core comes from this thread |
| Radio | `BluetoothLeScanner`, `BluetoothGatt` | As on iOS. Requests the ATT MTU. Writes one frame at a time and waits for `onCharacteristicWrite` |
| Transport | OkHttp with an own `Dns` | One HTTP exchange per action (Section 6.2). Not `HttpURLConnection`: it has no hook for the address filter |
| Store | `Context.noBackupFilesDir`, a new file and then `Files.move` with `ATOMIC_MOVE` | One file, not in backups. Not `AtomicFile`: plain Java runs in the tests on a computer |
| Sensors | `ConnectivityManager.NetworkCallback`, `BatteryManager`, `PowerManager`, `ProcessLifecycleOwner` or an activity callback | Build `PhoneState` and report changes |
| Timer | `Handler.postDelayed` on the queue | Calls `Tick` at `wake_at_mono_ms` |
| Clock | `SystemClock.elapsedRealtime()`, `System.currentTimeMillis()` | As on iOS |

Lowest versions: iOS 16 and Android 10 (API 29). Android 10 is the first
release with TLS 1.3 enabled by default [N]. The Kotlin bindings of UniFFI
need the library JNA at run time.

### 2.4. Handles

CoreBluetooth gives an identifier (a UUID) and no Bluetooth address.
Android gives an address. The interface uses a string `peer` for both: the
UUID string on iOS, the address string on Android. The adapter uses it as
the key of its table of platform objects.

The core maps each `peer` to a `BleAddr` with a counter. `BleAddr` is only a
handle in `courier-gateway`. The core keeps at most 512 mappings and removes
the least recently used one that has no connection. A phone holds one
connection per peer, so the core also chooses the `ConnId`. The adapters
never see `BleAddr` or `ConnId`.

The adapter keeps a platform object (`CBPeripheral`, `BluetoothDevice`) only
from the discovery to the return of `handle`. If the returned actions
contain no `Connect` for this peer, the adapter drops the object. The table
of the adapter therefore holds only peers with a connection or an attempt.
`peer` has at most 64 bytes. The core ignores a discovery with a longer one.

## 3. Interface of the Rust core

The crate uses UniFFI 0.33.0 with procedural macros, without a UDL file.
The interface has no callbacks from Rust to the platform. Every exported
function takes values and returns values. This removes re-entrance and
lifetime questions at the border.

All types below derive `Clone`, `Debug` and `PartialEq` in addition to the
UniFFI derive. The definition is `core/src/types.rs`. The file
`core/interface.txt` lists every generated Swift declaration, and
`scripts/generate-bindings.sh` fails if the interface differs from it.

The names avoid types that the adapters import: `Timestamp` and not `Clock`
(protocol in the Swift standard library), `PhoneState` and not
`Environment` (SwiftUI), `NetworkState` and `BluetoothState` and not
`Network` and `Bluetooth` (names of a framework or close to one).
`scripts/check-swift.sh` compiles the names together with SwiftUI, Network
and CoreBluetooth.

The generated types are public in their module. An app that imports the
adapter does not need them, except `Limits`, `LocationUse`, `Status` and the
types in it. In the Swift package the generated file is the target
`CourierMobileCore`. `CourierGateway` has type aliases for the types that an
app needs, for example `CourierGateway.Limits`. `import CourierMobile` does
not show the other types. An app that enables the Swift feature
`MemberImportVisibility` must also import `CourierMobileCore`.

### 3.1. Object and functions

```rust
uniffi::setup_scaffolding!();

#[derive(uniffi::Object)]
pub struct GatewayCore { /* Mutex<Inner> */ }

#[uniffi::export]
impl GatewayCore {
    /// Creates the core. `saved` is the content of the state file, if one exists. A state
    /// that does not parse counts as no state. Without a state the limits are the defaults:
    /// the gateway is off.
    #[uniffi::constructor]
    pub fn new(options: Options, saved: Option<Vec<u8>>, now: Timestamp) -> Arc<Self>;

    /// Handles one event and returns the work for the adapter.
    pub fn handle(&self, now: Timestamp, event: Event) -> Step;

    /// Replaces the limits of the user. The core corrects values outside the range and stores the
    /// limits in the saved state. `limits` gives the values that apply.
    pub fn set_limits(&self, now: Timestamp, limits: Limits) -> Step;

    pub fn limits(&self) -> Limits;

    /// Names of the servers that answered an uplink of this phone in the last 7 days, newest
    /// first, at most 32. For the choice of `Limits::exact_servers` only. The adapter and the
    /// app do not write them to a log.
    pub fn carried_servers(&self, now: Timestamp) -> Vec<String>;

    /// Status and counters for a user interface. After an internal error the state is `Fault`, and
    /// the next call that returns a step has the actions that stop the work.
    pub fn status(&self, now: Timestamp) -> Status;

    /// Deletes stored messages, names and counters. The limits stay.
    pub fn erase(&self, now: Timestamp) -> Step;
}

/// The limits of a new installation: everything off.
#[uniffi::export]
pub fn default_limits() -> Limits;

/// Address filter of spec 6.1, step 2. `resolved` and the result are IP address literals.
/// `own_prefixes` has the form "address/length" for every address of an own interface.
/// The result has at most 8 addresses. An empty result means: do not connect.
#[uniffi::export]
pub fn allowed_addresses(
    resolved: Vec<String>,
    own_prefixes: Vec<String>,
    allow_private: bool,
) -> Vec<String>;

/// The bytes of `request` as an HTTP/1.1 request with `Connection: close`.
#[uniffi::export]
pub fn http1_encode(request: HttpRequest) -> Vec<u8>;

/// Parses the bytes that a connection delivered. `closed` is true when the peer closed the
/// connection. `max_body` is `HttpRequest::max_response_bytes`.
#[uniffi::export]
pub fn http1_decode(received: Vec<u8>, closed: bool, max_body: u32) -> Http1Decoded;
```

The last two functions serve the transport of the Swift adapter
(Section 6.2). The Kotlin adapter does not use them.

### 3.2. Time

```rust
#[derive(uniffi::Record)]
pub struct Timestamp {
    /// Milliseconds on a monotonic clock that also counts while the phone sleeps.
    pub mono_ms: u64,
    /// Seconds since 1970-01-01 UTC. The core uses it only for the age of the saved state,
    /// for the day of the data counter and for the times in the status.
    pub unix_s: u64,
}
```

The adapter reads both clocks immediately before each call. The core never
reads a clock. A `mono_ms` below the value of an earlier call counts as the
earlier value.

### 3.3. Options of the app developer

```rust
#[derive(uniffi::Record)]
pub struct Options {
    pub platform: Platform,
    /// Discovery format (Section 5).
    pub discovery: DiscoveryFormat,
    /// Switches the address filter off for a private deployment (spec 6.1). Default false.
    pub allow_private_addresses: bool,
}

#[derive(uniffi::Enum)]
pub enum Platform { Ios, Android }

#[derive(uniffi::Enum)]
pub enum DiscoveryFormat {
    /// Interim profile of spec 4.1. Not for products. Foreground only on iOS.
    ProfileL,
}
```

### 3.4. Limits of the user

```rust
#[derive(uniffi::Record)]
pub struct Limits {
    /// The gateway works. Default false.
    pub enabled: bool,
    /// The gateway also works while the app is in the background. Default false.
    /// It has an effect only with a discovery format that supports it (Section 5).
    pub background: bool,
    /// The gateway may use a metered network. Default false.
    pub metered: bool,
    /// Largest number of KiB per day (UTC) on metered networks. Default 1024. An exchange starts
    /// only if its largest possible answer fits into the rest of the day (Section 6.4).
    pub metered_kib_per_day: u32,
    /// The gateway works only while the phone charges. Default false.
    pub only_while_charging: bool,
    /// The gateway pauses below this charge while the phone does not charge. Default 20.
    pub min_battery_percent: u8,
    /// Largest number of Bluetooth connections per hour, with attempts that failed. At most
    /// 1000. Default 60.
    pub sessions_per_hour: u16,
    /// Position in sightings (spec 6.3). Default `Off`.
    pub location: LocationUse,
    /// Servers that get the exact position with `LocationUse::Exact`. The core keeps at most 8
    /// valid server names and removes the rest. Default: empty.
    pub exact_servers: Vec<String>,
    /// Size of the message cache in KiB. Default 1024. The core uses a value from 64 to 4096.
    pub cache_kib: u32,
}

#[derive(uniffi::Enum)]
pub enum LocationUse {
    Off,
    /// Rounded to 1e-2 degrees, about 1 km, for every server (spec 6.3).
    Coarse,
    /// Exact for `exact_servers`. Rounded to 1e-2 degrees for every other server.
    Exact,
}
```

The gateway pauses while the power saving mode of the phone is on. This is
a fixed rule and no limit.

The core stores the limits in the saved state. An app that loses the file
gets the defaults. A lost or damaged file therefore switches the gateway
off, never on.

`courier-gateway` applies the precision for each server when it builds a
request (spec 6.3). The core never gives it the setting "exact for all
servers". The names in `exact_servers` are a choice of the user: `erase` keeps
them.

A change of `cache_kib`, `location` or `exact_servers` builds the state machine again,
because these values are part of its `Config`: the core takes a `Snapshot`,
creates a `Gateway` with the new `Config` and restores the snapshot. This is
the same path as a start of the app. It ends open sessions and drops
positions that the machine held for sightings. The other limits are policy
of the core and need no new state machine.

### 3.5. Events

```rust
#[derive(uniffi::Enum)]
pub enum Event {
    /// The time `Step::wake_at_mono_ms` came, or the process continues after a suspension.
    Tick,
    /// State of the phone. The adapter sends it once after `new` and after every change.
    Phone { state: PhoneState },
    /// The scanner reported a peripheral that passed the filter of the scan plan.
    Discovered {
        peer: String,
        /// Service UUIDs of the advertisement, lower case, 128-bit form.
        service_uuids: Vec<String>,
        service_data: Vec<ServiceData>,
        rssi: Option<i16>,
        /// `None` if the platform does not tell. The core then tries to connect.
        connectable: Option<bool>,
    },
    /// A connection requested by `Action::Connect` is ready: notifications are enabled.
    /// iOS: `att_mtu` is `maximumWriteValueLength(for: .withoutResponse) + 3`.
    /// Android: the value of `onMtuChanged`, or 23 if the request failed.
    Connected { peer: String, att_mtu: u16 },
    /// A connection attempt failed at any step before `Connected`.
    ConnectFailed { peer: String },
    MtuChanged { peer: String, att_mtu: u16 },
    /// The device sent one notification.
    Frame { peer: String, data: Vec<u8> },
    /// The write queue of this connection is empty.
    WritesDone { peer: String },
    Disconnected { peer: String },
    /// Result of `Action::Http`.
    /// `received_bytes`: all connections of the exchange, with TLS, also after a failure.
    Http { id: u64, result: HttpResult, received_bytes: u64 },
    /// The state file could not be written. After a failed `Action::Save` this is the next event.
    SaveFailed,
    /// Position from the app, or `None` if it has none. The answer to
    /// `Action::RequestPosition`.
    Position { position: Option<Position> },
}

#[derive(uniffi::Record)]
pub struct ServiceData { pub uuid: String, pub data: Vec<u8> }

#[derive(uniffi::Record)]
pub struct Position {
    /// Degrees, WGS 84.
    pub latitude: f64,
    pub longitude: f64,
    /// Radius in metres.
    pub accuracy_m: Option<u32>,
    /// Time since the phone measured the position.
    pub age_ms: u32,
}

#[derive(uniffi::Record)]
pub struct PhoneState {
    pub bluetooth: BluetoothState,
    pub network: NetworkState,
    pub battery_percent: Option<u8>,
    pub charging: bool,
    pub power_saver: bool,
    pub app: AppState,
    /// Time until the system can suspend the process, if the system told it.
    /// `None` in the foreground.
    pub run_time_left_ms: Option<u32>,
}

#[derive(uniffi::Enum)]
pub enum BluetoothState {
    Ready,
    Off,
    Denied,
    Unsupported,
    /// Android: the app does not declare what a scan needs.
    NotDeclared,
}

#[derive(uniffi::Enum)]
pub enum NetworkState {
    Offline,
    Unmetered,
    /// Mobile data, a personal hotspot, or a network on which the user asked the system to
    /// save data (Low Data Mode, Data Saver).
    Metered,
}

#[derive(uniffi::Enum)]
pub enum AppState { Foreground, Background }

#[derive(uniffi::Enum)]
pub enum HttpResult {
    Response {
        status: u16,
        content_type: Option<String>,
        retry_after: Option<String>,
        body: Vec<u8>,
    },
    /// Resolution, address filter, TLS or certificate check failed. No request was sent.
    NoConnection,
    /// The phone has no route to the Internet.
    Offline,
    /// The exchange failed after the request was sent, the body is above
    /// `max_response_bytes`, or the time limit ended.
    Failed,
}
```

`Discovered` carries what both platforms give: a list of UUIDs and service
data per UUID. It carries no raw advertisement, because CoreBluetooth has
none. The meaning of the fields is in the core (Section 5).

`Position` has no effect with `LocationUse::Off`. A position that is older
than 30 s, or that has no valid coordinates, counts as `None`. `None` deletes
the positions that the state machine holds for sightings. The core gives the
position to the state machine and keeps no copy.

### 3.6. Step and actions

```rust
#[derive(uniffi::Record)]
pub struct Step {
    /// The adapter executes them in this order.
    pub actions: Vec<Action>,
    /// The adapter calls `Event::Tick` at this time. It replaces the value of the step before.
    /// `None` means no timer.
    pub wake_at_mono_ms: Option<u64>,
    /// `status()` gives a new result.
    pub status_changed: bool,
    /// The core has no open work. The adapter can end a background task of the system.
    pub idle: bool,
}

#[derive(uniffi::Enum)]
pub enum Action {
    /// Starts or replaces the scan. `None` stops the scan.
    Scan { plan: Option<ScanPlan> },
    /// Connects, finds the service and the characteristic, enables notifications.
    Connect { peer: String, service_uuid: String, characteristic_uuid: String },
    /// Sends one frame with Write Without Response.
    Write { peer: String, frame: Vec<u8> },
    /// Ends the connection or the attempt.
    Disconnect { peer: String },
    /// Runs one HTTP exchange with the rules of Section 6.
    Http { id: u64, request: HttpRequest },
    /// Writes the state file. An empty `state` deletes it.
    Save { state: Vec<u8> },
    /// The app gives one position with `Event::Position`, or `None` if it has none.
    RequestPosition,
}

#[derive(uniffi::Record)]
pub struct ScanPlan {
    /// UUIDs for the filter of the system in the list of service UUIDs.
    pub service_uuids: Vec<String>,
    /// UUIDs of service data. Android: a second filter of the system. iOS: the adapter
    /// forwards a discovery if it has service data for one of them, or if it lists one of
    /// `service_uuids`. A discovery in the background can have a UUID and no service data.
    pub service_data_uuids: Vec<String>,
    /// The adapter reports every advertisement, not only the first one of a peripheral.
    pub duplicates: bool,
}

#[derive(uniffi::Record)]
pub struct HttpRequest {
    /// Server name. The name for resolution, SNI, certificate check and the `Host` header.
    pub host: String,
    pub method: HttpMethod,
    pub path: String,
    pub headers: Vec<Header>,
    pub body: Vec<u8>,
    pub max_response_bytes: u32,
    /// The adapter ends the exchange before its connections received more bytes, with TLS.
    pub max_received_bytes: u32,
    pub timeout_ms: u32,
}

#[derive(uniffi::Enum)]
pub enum HttpMethod { Get, Post }

#[derive(uniffi::Record)]
pub struct Header { pub name: String, pub value: String }

#[derive(uniffi::Enum)]
pub enum Http1Decoded {
    /// The response is not complete.
    More,
    Done { result: HttpResult },
}
```

Timers: the core has one deadline. It is the earliest of
`Gateway::next_deadline`, the end of a connection attempt, the end of an
exchange without a result (60 s), the next save, the end of the time in
which a device counts as in range, the first expiry of a
stored message or of the name of a server, 3 s and 2 s before the end of the
run time, the end of the wait for a position, and 00:00 UTC if the data limit
of the day is reached. The adapter holds one timer.

`RequestPosition`: after each event the core asks
`Gateway::take_position_request`. The answer is true if a device named a server
in a session in the last 30 s, the precision of this server is not "none", and
this server got no location for the EID of the device in the interval that the
server gave (key 3 of the sync response, 15 minutes by default). The answer is true
once per session. The core then asks the app for one position, at most once in
60 s. If the device stays in range, the next request follows with the first
session after the interval. The state machine keeps the position of the pickup together
with the time of the reception, and the sighting has this time. A stream of positions does not exist. `Step::idle` is false until
the answer, so that a background task of the system stays open. After 15 s, or
3 s before the end of the run time, the core stops waiting. A position that
comes later is still used if it is not older than 30 s. The sighting with the
position then goes to the server in a request of its own.

The core numbers the exchanges itself. The state machine starts its own
numbers again when the core replaces it, and a late result of an old
exchange would then belong to a new one.

The core ends a connection attempt after 10 s with `Action::Disconnect` and
reports `ConnectFailed` to the state machine. CoreBluetooth has no time
limit for a connection attempt [N].

### 3.7. Status and counters

```rust
#[derive(uniffi::Record)]
pub struct Status {
    pub state: RunState,
    pub pause: Option<PauseReason>,
    /// The gateway sends to servers now. False: it keeps messages for later.
    pub forwarding: bool,
    pub scanning: bool,
    /// `Limits::sessions_per_hour` is reached. The scan and the sightings continue.
    pub session_limit_reached: bool,
    pub open_sessions: u32,
    /// Devices heard in the last 30 s, or connected. 0 while the gateway does not scan.
    pub devices_in_range: u32,
    pub stored_uplinks: u32,
    pub stored_downlinks: u32,
    pub stored_bytes: u32,
    /// Server names with a valid consent check.
    pub servers: u32,
    /// Bytes on metered networks since 00:00 UTC, with the reservations of open exchanges.
    pub metered_bytes_today: u64,
    pub totals: Totals,
}

#[derive(uniffi::Enum)]
pub enum RunState {
    /// The user did not enable the gateway.
    Off,
    Running,
    /// A limit or the phone stops the gateway. `Status::pause` gives the reason.
    Paused,
    /// The core stopped after an internal error (Section 3.8).
    Fault,
}

#[derive(uniffi::Enum)]
pub enum PauseReason {
    BluetoothOff,
    BluetoothDenied,
    BluetoothUnsupported,
    /// Android: the manifest of the app has neither `neverForLocation` nor `ACCESS_FINE_LOCATION`.
    BluetoothNotDeclared,
    Battery,
    NotCharging,
    PowerSaver,
    /// The state file could not be written. The gateway takes no messages from devices.
    Storage,
    /// The app is in the background, and the limits or the discovery format do not allow it.
    Background,
}

/// Counters since `since_unix_s`. They are part of the saved state.
#[derive(uniffi::Record)]
pub struct Totals {
    pub since_unix_s: u64,
    pub sessions: u64,
    /// Uplinks in sync requests that a server answered with status 200.
    pub uplinks_forwarded: u64,
    /// Downlinks in sync responses.
    pub downlinks_received: u64,
    pub requests: u64,
    pub failed_requests: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    /// The part of `bytes_sent` and `bytes_received` that belongs to metered networks.
    pub bytes_metered: u64,
    pub last_sync_unix_s: Option<u64>,
}
```

If several reasons to pause exist, `pause` has the first one in this order:
Bluetooth, not charging, battery, power saving mode, storage, background. A
full `sessions_per_hour` is no reason to pause: the gateway still scans,
records sightings and talks to servers.

`devices_in_range` counts different EIDs, so a device that changes only its
address counts once. A device that changes the EID and the address at the same
time counts twice for up to 30 s. The specification permits an advertising
interval of up to 10.24 s, so a device has at least two events in this time.
The table of peers has 512 entries, which is also the largest count.

The status contains no EID, no hint, no server name and no peer
identifier. An app cannot use it to track devices.

`carried_servers` is separate for this reason. It has only names of servers
that answered a sync with at least one uplink. A name that a device presented
is not in it before that. The user chooses from this list and types no name.

The core takes the counters from the events and actions that pass through
it. It takes the cache numbers from `Gateway::snapshot` when `status` is
called. `courier-gateway` needs no change for this.

### 3.8. Errors and panics

No exported function returns an error. Wrong input from the platform, for
example an unknown `peer` or an `id` without a request, has no effect.

UniFFI catches a panic at the border and reports it as an internal error.
In a function that does not throw, the generated Swift and Kotlin code then
stops the process. This was checked in the code that UniFFI 0.33.0
generates. The core therefore wraps the body of every exported function in
`std::panic::catch_unwind`. After a panic the core does this:

1. It drops the state machine.
2. It returns `Scan { plan: None }` and a `Disconnect` for every peer.
3. It reports `RunState::Fault` and ignores later events.

The state file keeps the content of the last `Save`. The next start of the
app reads it. Two functions still work in the state `Fault`: `set_limits`
saves the new limits without messages, so the user can switch the gateway
off, and `erase` returns `Save` with an empty state. All profiles of the
workspace keep `panic = "unwind"`.

`status` returns no actions. After a panic there the core keeps the step of
point 2 and gives it to the adapter with the next call that returns a step.
Both adapters send `Tick` when they see the state `Fault`, so this call occurs
at once.

### 3.9. Persistence

The saved state is one byte string: 8 bytes of a SHA-256 checksum, then
CBOR with a format version. The checksum finds damage. It is no protection
against a person who can write the file. The state contains:

- the limits of the user,
- the `Snapshot` of `courier-gateway`: names with a passed consent check,
  uplinks, downlinks,
- the guard (below),
- the totals and the data counter of the day,
- `unix_s` of the save,
- the table of `carried_servers`: at most 32 names, each with the day of the
  last answer. A name leaves the table and the file after 7 days.

A position is never part of the state.

A state with a wrong checksum, another version or a missing part counts as
no state. The version is 4. The core also reads version 3, which has no
`exact_servers` and no table of servers. The user of version 3 chose no server,
so its value `Exact` is read as `Coarse`. All other limits stay. The file
`core/src/state_v3.bin` has a state that version 3 wrote, for the test.

The core returns `Action::Save`:

- immediately after `set_limits` and `erase`, and when the app goes to the
  background,
- in the step of an ACK,
- in the step of a connection, of a consent check and of a request on a metered
  network, and when a session ends or a request fails,
- at most 10 s after any other change, for example the counters after a sync,
- when a stored message expires, so the file does not keep it,
- with a budget of the system (Section 4.3): when the core has no more work,
  and 2 s before the end.

`Save` is the first action of its step. The adapter executes the actions in
order and writes the file before it goes on. An ACK then means that the file
has the message, and a connection or a request goes out only after the file has
it in its count.

If the write fails, the adapter executes no `Write` and no `Connect` of this
step, and starts no `Http`. It sends `Event::SaveFailed` as its next event, and
then the result `Offline` for each `Http` of the step. The core ends the
sessions, stops the scan and reports `PauseReason::Storage`. It returns the next
`Save` after 10 s, and again every 10 s. A `Save` without a following
`SaveFailed` ends the pause.

During this pause:

- Nothing goes out on a metered network, because the count of the day would be
  lost with the process.
- The core starts no consent check, because the limit for the checks would be
  lost. Messages for a server without a valid check wait.
- Syncs with a known server on another network continue. The step has no action
  that needs the file, so a repeated `Save` is its last action. A failure then
  does not stop a sync of the same step.

Each `Save` writes the whole file. In the simulation the first exchange with a
device has 7 saves, and a later one has 4. The time and the energy for them on a
phone are not measured.

At a start the core computes `off_for` from `unix_s` of the save and the
present `unix_s`. If the present value is lower, the wall clock moved back
and the age is not known. The core then uses 24 h, which drops all messages
(`Gateway::restore`). The limits and the totals stay. The times of the guard
count as if no time passed. The wall clock has whole seconds, so the guard counts
1 s less than the difference. Many starts of the app within a second then do not
end the limits early.

The guard keeps the limits of the specification over a relaunch. `Snapshot`
has the caches only. A process that the system starts again every few
seconds would otherwise get new hourly limits each time, and a device with
many names could make the phone open any number of connections. The guard
has:

- hold-downs: EIDs of ended sessions, for the rest of the 60 s of spec 4.6,
- the connections of the last hour, for `sessions_per_hour`,
- the consent checks of the last hour, 30 in total and 10 that failed
  (spec 6.1). The core counts every check, also the renewal for a known
  name. A check that runs counts as one that can fail. Both are stricter
  than the specification,
- names with a failed check: 300 s, doubled for each further failure, up to
  24 h (spec 6.1),
- the wait before the next sync, per server name (spec 6.4): the time that the
  server asked for with `Retry-After`, at most 24 h, and the backoff after
  failures, 60 s doubled up to 1 h.

Its tables have at most 1024 EIDs, 512 names with a failed check and 512 names
that wait. If the last table is full, the wait that ends first goes. For a held EID the core
reports the advertisement to the state machine as not connectable. The
sighting is still recorded.

The core refuses a sync before the end of its wait and sends nothing. The rules
for the wait are the ones of the state machine. A new network ends the wait
after a failure and not the wait that a server asked for. The first state of
the phone after a start is not a new network. A connection, the end of a session,
a consent check and a failed request lead to a `Save` in the same step, so the
limits also hold if the process ends directly after it.

These gaps stay:

- The core knows only the EID of the advertisement, not the other EIDs that a
  device gave in `info`. After a relaunch the phone can therefore connect to
  the same device within 60 s if it advertises another of its EIDs.
  `sessions_per_hour` bounds this.
- If the process ends during a session, the saved state has the connection but
  no hold-down for the device. `sessions_per_hour` bounds this, too.
- The limit of 10 unknown hints per hour (spec 4.6) starts again at a
  relaunch. `sessions_per_hour` and the limit for consent checks bound this.
- The time of the last sync of sightings is lost. Sightings are not in the
  saved state, so a new process sends one only for a device that it heard.

### 3.10. Rules for the adapter

1. Call the core only from the one queue. Deliver Bluetooth callbacks,
   transport results, the timer and the sensors to this queue.
2. Execute all actions of a step before the next call of `handle`.
3. One notification is one `Frame`. Do not join and do not split.
4. Keep a queue of writes per connection. Send `WritesDone` each time it
   becomes empty.
5. Report `ConnectFailed` for every failure before `Connected`, and cancel
   the attempt of the platform.
6. Send no credentials, no cookies and no identifier in an HTTP exchange.
   Add no header to the request of the core.
7. After a wake-up send `Phone` with the new run time before any other
   event.
8. After a failed `Save` execute no `Write`, no `Connect` and no `Http` of the
   same step that comes after it. Send `SaveFailed` before any other event, and
   then `Http` with the result `Offline` for each request that did not start.
9. Count the bytes of an exchange below TLS, and end it at
   `max_received_bytes`.
10. If `status` reports `Fault`, send `Tick` once.
11. Write nothing about peers, EIDs or server names to the log of the system
   in a release build.

### 3.11. Dependencies of the core

| Crate | Reason |
|-------|--------|
| `courier-gateway`, `courier-core` | The protocol. Path dependency on the Courier repository |
| `uniffi` 0.33.0 | Bindings for Swift and Kotlin from one definition |
| `minicbor` | Saved state. It is already in the tree through `courier-core` |
| `rand_core` | The trait of the random number generator that `Gateway` takes. It is already in the tree through `courier-gateway` |
| `httparse` | Parser for HTTP/1.1 responses for the iOS transport. No dependencies |

The random number generator of the state machine needs no cryptographic
quality (it selects among waiting names). The core uses a small generator
(SplitMix64) with a seed from `std::collections::hash_map::RandomState`.

The command line tool of UniFFI is a second crate in the workspace
(`uniffi-bindgen`, feature `cli`). The library does not depend on it.

Facts from a test build on 2026-12-25 (macOS, rustc 1.100.1):

- A crate with proc-macro exports of UniFFI 0.33.0 compiles with
  `unsafe_code = "forbid"` in `[lints.rust]`. The lint is active: an own
  `unsafe` block in the same crate is an error. The core can therefore use
  the lints of the Courier repository without an exception.
- The generated Swift file passes `swiftc -swift-version 6 -typecheck`
  with warnings as errors for macOS, iOS and the simulator. Records and
  enums are `Sendable`.
- The generated Kotlin file imports `com.sun.jna`. It compiles with Kotlin
  2.3.20 and runs on a Java virtual machine with JDK 21 and JNA 5.17.0. An
  Android build was not done.
- `uniffi` without `cli` brings about 58 crates into the tree, most of them
  for the build. `courier-gateway` has 5.

### 3.12. Changes in the Courier repository

The precision per server, the age of a position and the request for one
are in `courier-gateway` (spec 6.2, 6.3). Nothing else needs a change there.

Candidates for later, each small:

| Change | Reason |
|--------|--------|
| An event for a discovery without payload | R-16 proposes that a gateway reads the entries from `info` when the advertisement has no payload. This needs a decision in the specification first |
| Hold-downs, hourly limits, failed names and the waits before a sync in `Snapshot` | Removes the guard of Section 3.9 and its gaps |
| The HTTP mapping of `courier-net` as a function without `reqwest` | The core repeats about 60 lines: paths, status codes, size limits |

## 4. Foreground, background, relaunch, short run time

### 4.1. What the platforms allow

iOS:

| Fact | Mark |
|------|------|
| A scan in the background needs the mode `bluetooth-central` and a list of service UUIDs | [O] |
| In the background the option for duplicates is ignored, and several discoveries of a peripheral become one event | [O] |
| If all scanning apps are in the background, the scan interval grows | [O] |
| An app that the system woke has about 10 s | [O] |
| The system preserves scans, connections and subscriptions of a central manager with a restore identifier, and starts the app again for an event | [O] |
| No relaunch after a force quit by the user, and none after Bluetooth was switched off and on | [O] |
| After a restart of the phone a relaunch happens only after the first unlock | [O] |
| In the background, or with the screen off, iOS can scan passively: it sends no scan request and ignores scan responses | [R] |
| A service UUID that is only in the scan response is not found in the background | [R] |
| Service data of the advertisement is delivered in the background | [N] |
| A new discovery event arrives after the address and the payload of a device changed | [N] |
| Background scans stop on some phone models of 2025 with iOS 26 | [R] |
| The iOS simulator has no Bluetooth | [N], long-standing behaviour |

Android:

| Fact | Mark |
|------|------|
| Scanning and connecting have no limit of their own in the background, but the process must be alive | [O] |
| A scan with a `PendingIntent` starts the process when a device matches the filter | [O] |
| A scan without a filter stops while the screen is off | [O] |
| A foreground service of the type `connectedDevice` keeps the process alive. It can start only while the app is visible, with exceptions (Android 12 and later) | [O] |
| An app can start at most 5 scans in 30 s | [R] |
| A scan that runs longer than 30 min becomes an opportunistic scan | [R] |
| Some vendors deliver results of a filtered scan with the screen off only every few minutes | [R] |
| A filter on service data with a 128-bit UUID works in the controller | [N] |

### 4.2. Modes of the core

The core has one rule set. The state of the app changes two inputs: the
scan plan and the run time.

| State | Scan | Connections | Requests to servers |
|-------|------|-------------|---------------------|
| Foreground | Plan for the foreground, with duplicates | By spec 4.6 and `sessions_per_hour` | Yes, if the network limit allows |
| Background, `Limits.background` false | None | Open sessions end. No new ones | Stored messages and results of open work, until the run time ends |
| Background, allowed, format has a background plan | Plan for the background | As below | As below |
| Background, allowed, format has no background plan | None. `PauseReason::Background` | None | Stored uplinks only |

A pause for battery, charging or power saving also stops the requests to
servers. A pause for Bluetooth, storage or the background does not.

On iOS the plan for the background is the UUID of Profile L in the list of
service UUIDs. The system reports a peripheral once for each scan, so the
adapter starts the scan again after each connection. On Android the format has a background plan (a filter on service data), and the app
must keep the process alive with its own foreground service. That path is
not tested.

### 4.3. Work with a budget of seconds

`PhoneState::run_time_left_ms` gives the budget. The adapter sets it when
the system wakes the app in the background, and updates it when the system
tells a new value. The iOS adapter starts a background task of the system
at each wake-up and ends it when `Step::idle` is true. If the app cancels
`deliverStored`, the budget is the rest of the longest other delivery, or 0.
On iOS the core has saved and ended its work before `deliverStored` returns.
On Android the adapter reports a run time that is not known, and the status
is then the one of the background.

The core computes `suspend_at = now + run_time_left_ms`. Order of work:

1. Messages that a device already gave to the gateway come first. The
   state machine sends ACK for an uplink when the uplink is in the cache.
   The core returns `Save` in the same step as this ACK, with and without a
   budget. A message with an ACK is then on disk before anything else
   happens.
2. Open sessions continue. A session needs no decision of the core.
3. Stored uplinks go to their servers, if the network limit allows.
4. A new connection starts only if more than 6 s are left. The core
   reports an advertisement as not connectable otherwise. The sighting is
   still recorded.
5. An HTTP exchange starts only if more than 3 s are left. Its time limit
   is the rest of the budget minus 1 s, at most 30 s. With 3 s left the
   core tells the state machine that it is offline. Sessions that wait for
   a server then end in order.
6. At `suspend_at - 2 s` the core returns `Disconnect` for every open
   session that is left, and a final `Save`. A device with an open connection would wait
   for its timeout of 5 s otherwise.
7. Messages that were not sent stay in the cache. They go out at the next
   wake-up, at the next start of the app, or in `deliverStored`.

The values 6 s, 3 s and 2 s are first values. Section 9.5 lists the
measurements that set them.

After a suspension the next call has a later `mono_ms`. The state machine
handles the passed time in one step: timeouts end, entries expire. The core
applies its rules before and after each event. The old budget is then over,
and an event after a suspension starts no new work with it. The adapter
sends `Phone` with the new run time as the first event after each wake-up,
then `Tick`.

### 4.4. Relaunch by the system (iOS)

The process is new. The state machine has no sessions. Order of work:

1. The app creates `CourierGateway` in its start code and calls `resume()`.
2. The adapter reads the state file and creates the core.
3. If the limits have `enabled`, the adapter creates the `CBCentralManager`.
   It sets the fixed restore identifier if the app has the background mode
   `bluetooth-central`, because the system permits the identifier only then.
4. `willRestoreState` gives the peripherals that the system kept. The
   adapter cancels each connection. A session cannot continue, because the
   frames before the relaunch are lost. The device offers its uplinks
   again in the next session (spec 4.5).
5. The adapter sends `Phone` with `app: Background` and the run time.
6. When Bluetooth is ready, the core returns `Scan` with the present plan.
   The adapter replaces the restored scan with it.
7. The discovery that caused the relaunch arrives as `Discovered`.

The system does not relaunch the app after a force quit [O]. The gateway
then stays off until the user opens the app. The library cannot change
this and does not try to.

### 4.5. Android

Version 1 of the Kotlin module works while the process is alive. It starts
no service. An app that wants a gateway with the screen off hosts
`CourierGateway` in its own foreground service of the type
`connectedDevice` and shows the notification that Android requires. The
scan with a `PendingIntent` is not part of version 1.

## 5. Replaceable discovery (R-16)

The format of the advertisement is the open point. Three things depend on
it: the filter of the scan, the meaning of a discovery, and the UUIDs of
the GATT service. All three are in the core, behind one trait. The
interface of Section 3 does not name a profile.

```rust
/// One discovery format. Internal to the core.
pub(crate) trait Discovery {
    /// The scan for this platform and app state. `None`: the format cannot scan there.
    fn plan(&self, platform: Platform, app: AppState) -> Option<ScanPlan>;

    /// The payload of one discovery. `None`: no Courier device, or not usable.
    fn read(&self, seen: &Seen<'_>) -> Option<(Profile, AdvPayload)>;

    /// Service and characteristic for `Action::Connect`.
    fn gatt(&self) -> (String, String);
}

pub(crate) struct Seen<'a> {
    pub service_uuids: &'a [String],
    pub service_data: &'a [ServiceData],
}
```

The core gives the payload to the state machine as advertising data in the
encoding of `courier_core::adv`. A test of the core replaces `ProfileL` by a
format with another UUID, a list of service UUIDs and a plan for iOS in the
background. The rest of the core and the interface stay the same.

What the adapters know: a scan plan is two lists of UUIDs and one flag. A
discovery is a list of UUIDs and service data. `Connect` names the service
and the characteristic. No adapter has a UUID constant of Courier.

Formats:

| Format | State | iOS foreground | iOS background | Android |
|--------|-------|----------------|----------------|---------|
| `ProfileL` | Version 1 | Scan without a system filter. The adapter filters by the UUID of the service data | Wake advertisement: system filter on the list of service UUIDs | System filter on service data [N] |
| Profile S | Not on air: the 16-bit UUID is not assigned (spec 10). The core does not offer it | | | |

`ProfileL` on iOS in the foreground scans all peripherals, because
Profile L has no list of service UUIDs. The adapter drops every discovery
without service data of a UUID in the plan before it calls the core.

What a new format needs:

1. An implementation of `Discovery` and a new value of `DiscoveryFormat`.
2. If the format has discoveries without a payload: `Found::Wake`. The state
   machine then connects without an EID and reads the entries from `info`
   (spec 4.6).
3. No change in `Event`, `Action`, `ScanPlan` or in an adapter.

The merge of discoveries in the background [O] has one more effect: a
peripheral that iOS reported does not wake the app again. The device
therefore uses a new address after each connection, and the adapter starts
the scan again.

## 6. Networking

### 6.1. Rules of the specification on a phone

| Rule (spec 6, 6.1) | Realization |
|--------------------|-------------|
| HTTP over TLS 1.3, port 443 | The transport refuses a lower TLS version |
| Resolve, discard addresses that are not globally reachable or in an own prefix, connect to a checked address without a second resolution | The adapter resolves. `allowed_addresses` of the core filters. The transport connects to the IP address and sets the name for SNI and the certificate check |
| Certificate chain against the trust store of the platform, name per RFC 9525 | Trust evaluation of the platform with the server name |
| No credentials, cookies, client certificate or identifier | The transport has no cookie store, no cache and no credential store |
| No redirects | A status 3xx is a response. The core maps it to a failure |
| No sync as TLS early data | The transport does not enable early data |
| Limits for new names, cache times of the consent check | In `courier-gateway`, unchanged |

A TLS session ticket lets a server recognize a client across networks. It
is an identifier of the gateway. The transports do not resume TLS sessions
across a change of the network. On iOS the transport switches session
tickets and resumption off. On Android the adapter drops the session cache of
the client when the network changes. The API
calls for both are not verified.

The own prefixes come from the interfaces of the phone: `getifaddrs` on
iOS, `java.net.NetworkInterface` on Android. The Android call is plain Java
and is not verified on Android. If the list cannot be read, the result is
`NoConnection`.

A mobile network with IPv6 only gives synthesized addresses (NAT64) for
servers with IPv4 only. The address filter of `courier-gateway` checks the
embedded IPv4 address of the well-known prefix. This path is not tested on
a mobile network.

### 6.2. Transport per platform

The interface is one HTTP exchange: `Action::Http` in, `Event::Http` out.
The adapters choose the client.

Android uses OkHttp. Its `Dns` hook returns only the addresses that passed
`allowed_addresses`, and OkHttp connects to these addresses without a
second resolution. The client has `followRedirects(false)`,
`followSslRedirects(false)`, no cookie jar, no cache, no proxy, and a
connection specification with TLS 1.3 only. It uses HTTP/1.1 and one
connection for each exchange, so the bytes of a connection belong to one
exchange. `HttpURLConnection` and `HttpEngine` have no hook for the
resolution.

Both transports count the received bytes below TLS (Section 6.4). OkHttp hides
interim responses, chunk sizes and the records of TLS. A socket that counts in
`getInputStream` is not sufficient on Android, because its TLS code can read
from the file descriptor [N]. The adapter therefore gives OkHttp a socket that
is connected to a relay on the loopback interface. The relay copies the
encrypted bytes, counts them and closes at the limit. It costs two threads for
each exchange. Another app can connect to the port of the relay before OkHttp
does. The relay accepts only the port of its own socket.

On iOS an own framer (`NWProtocolFramer`) below TLS counts the bytes.

iOS uses `NWConnection` of Network.framework and not `URLSession`. The
reasons:

- `URLSession` has no hook for the resolution. It resolves the name
  itself, after any check of the adapter. Step 2 of spec 6.1 ("without a
  second resolution") cannot be met.
- A background session of `URLSession` follows redirects without a call
  of the delegate [O]. Spec 6 forbids that. Background sessions are
  therefore not usable for Courier.

The iOS transport does this for one exchange:

1. Resolve the name with `getaddrinfo` on a utility queue.
2. Filter with `allowed_addresses`.
3. Open an `NWConnection` to the first address, port 443, with TLS
   options: lowest version TLS 1.3, server name for SNI, no session
   tickets, and a verify block that evaluates the trust with the SSL
   policy for the server name.
4. Send the bytes of `http1_encode`.
5. Give all received bytes to `http1_decode` until it returns `Done`.
6. Close the connection.

The HTTP/1.1 code is in the core, once, with tests. Spec 6 requires
HTTP/1.1 from every server. The cost of this choice: iOS opens one
connection per exchange in version 1, with no reuse and no HTTP/2.

Package B verified step 3 on macOS 26 and in the iOS 27.0 simulator, on the
loopback interface. The endpoint is an IP address, and the first message of
the client contains the server name. A certificate for another name, an
unknown CA and a server with TLS 1.2 only give `NoConnection`. A fallback to
`URLSession` is not necessary.

More rules of the iOS transport:

- If an address is not reachable, it tries the next one (10 s for each, in
  the time limit of the exchange). After a TLS error it tries no other.
- It uses no proxy of the system.
- Without `Limits.metered` it prohibits expensive and constrained paths.
  The network can change after the decision of the core.
- The check of a certificate loads nothing from the network. A server must
  send its complete chain.
- Session tickets and resumption are switched off through the API. No test
  looks at the bytes for this.

### 6.3. Mapping in the core

| `NetRequest` | Request |
|--------------|---------|
| `Consent` | `GET /.well-known/courier`, `Accept: application/cbor`, at most 4096 bytes back |
| `Sync` | `POST /.well-known/courier/sync`, CBOR body, at most 256 KiB back |
| `BlobMap`, `BlobData` | Not in version 1 (Section 9.4) |

| `HttpResult` | `NetResult` |
|--------------|-------------|
| 200 with `application/cbor` and a body that decodes | `Ok` |
| 3xx on the consent resource | `NetError::Connect` |
| 400 | `Rejected` |
| 413 | `TooLarge` |
| 429, 503 | `Overloaded`, with `Retry-After` in seconds if it has that form |
| `NoConnection` | `Connect` |
| `Offline` | `Offline` |
| Everything else | `Failed` |

This is the mapping of `courier-net/src/client.rs`.

### 6.4. Metered networks

The adapter reports `NetworkState::Metered` for mobile data, for a personal
hotspot, and for a network on which the user asked the system to save data.
iOS gives this as `isExpensive` and `isConstrained` of the path [N].
Android gives it as the missing capability `NOT_METERED` and as the state
of Data Saver [N].

On a metered network the core does this:

- With `Limits.metered` false it tells the state machine that the gateway
  is offline. The gateway still takes messages and keeps them.
- With `Limits.metered` true it counts the bytes of each exchange and
  compares the count with `metered_kib_per_day`.

The count must hold against a server that wants to use up the mobile data of
the phone. The rules:

1. When an exchange starts, the core reserves its largest possible size: the
   request, 3 KiB for DNS, TLS and TCP in the direction of the server, and
   `max_received_bytes`.
2. An exchange that does not fit into the rest of the day does not start. If
   less than 70 KiB are left, the core tells the state machine that the
   gateway is offline until 00:00 UTC. A limit below 70 KiB therefore permits
   no exchange.
3. The adapter counts what the connections received, with TLS and all failed
   attempts, and ends the exchange at `max_received_bytes`.
4. After a response, `NoConnection` or `Offline` the core gives the unused
   part back, by the count of the adapter. A result `Failed` counts
   completely, at least with the reserved size. An exchange without a result
   also counts completely.
5. The saved state has the reservation before the request goes out. The end
   of the process does not give it back. If the file is not writable, no request
   goes out (Section 3.9).

The count of the day can stay the same although bytes arrived, because a failed
exchange counts with its reserved size. An app that shows the use of other
networks takes `bytes_sent + bytes_received - bytes_metered` of the totals. An
exchange belongs to the network on which it started.

`NoConnection` counts by the bytes and not completely. No request went out, and
the count is exact. Otherwise a device with server names that do not resolve
could use up the day without traffic.

| Value | Size | Reason |
|-------|------|--------|
| Body of a consent response | 4 KiB | As on other networks |
| Body of a sync response, metered | 64 KiB, or 32 KiB if 64 KiB do not fit | A failed exchange counts completely, so the limit of 256 KiB of other networks would use the day after four failures. A response with the default downlink budget of 16 KiB has at most 29 KiB |
| Head or trailers of a response | 8 KiB | Usual servers send less than 1 KiB |
| All bytes around the body | 16 KiB | Heads, interim responses, chunk sizes. 256 KiB in chunks of 512 bytes have 4 KiB of chunk sizes. The decoder refused at 64 KiB plus the double body before |
| TLS handshake and tickets | 16 KiB | Usual certificate chains have 2 to 6 KiB |
| TLS records | 1/16 of the content | 22 bytes for each record of 352 bytes or more |

`max_received_bytes` is the sum of the last three rows and the body. A server
outside of these sizes does not work with this gateway on any network.

The counter does not have the headers of TCP and IP, repeated packets, and
bytes that arrived in the buffer of the system and that the transport did not
read. The bytes that the phone sends for DNS, TLS and TCP are an estimate. The
count of the operator was not compared.

Tests: four servers in the simulation send for 15 h as many bytes as the
transport lets through, with four kinds of results. The sum stays below the
limit of the day. Before the correction they sent 16 MB at a limit of
1 MiB. In both transports a TLS server with records of one
byte, with interim responses without an end, and with a handshake that is too
large ends at `max_received_bytes`.

### 6.5. Offline carry

A gateway without a usable network is an offline gateway of spec 6.5. It
ends sessions at once, stores uplinks up to 24 h and sends them when it is
online again. The state machine does this already. The core adds the saved
state, so the messages survive the end of the process (Section 3.9).

Limits of version 1:

- No system event wakes a suspended app when the network comes back. On
  iOS the stored messages go out at the next Bluetooth wake-up or when the
  user opens the app.
- `deliverStored(within:)` lets the app send stored messages from its own
  background task (`BGAppRefreshTask` on iOS, a WorkManager job with a
  network constraint on Android). The library registers no task itself.
- The gateway does not ask for downlinks to carry before it goes offline
  (`Event::PrepareOffline`). A phone does not know in advance that its
  network ends.

A lost uplink is not lost for the device. The device offers an uplink
again until it verified a response (spec 4.5).

## 7. Privacy and security

### 7.1. What a gateway learns

A gateway holds no keys of devices and cannot read or change messages
(spec 2.2, 8.8). It sees what spec 8.9 lists for a party without a
context: hints, EIDs that change every 900 s, server names, sizes and
times of messages, signal strength, and tags of downlinks for at most
24 h.

What other parties learn about the user of the phone:

- Each server of a device near the phone sees the IP address of the phone
  and the time. An IP address gives a coarse place and the network
  operator.
- Any Bluetooth node can present a server name. The phone then opens one
  TLS connection to that name for the consent check. A node can therefore
  make phones near it show their IP address to a host of its choice. The
  limit is 30 checks per hour (spec 6.1).
- A network observer sees the server names in DNS and in SNI.
- A server learns the position of the phone only if the user allowed it,
  rounded to about 1 km. It learns the exact position only if the user chose
  this server by name. Only servers that the device named in `info` get a
  position (spec 6.2, 6.3).
- A Bluetooth sender can name a server whose name looks like the one of the
  employer of the user. `carried_servers` has only servers that passed the
  consent check and answered an uplink. This does not prove who operates the
  server. The user must check the name, and the app must say so.
- The gateway sends no identifier of itself. A server can link two
  requests of one phone by the IP address only.

The app developer must tell the user these points (Section 7.5).

### 7.2. Storage

The cache is on the phone of a person who has no relation to the devices.

| Property | Value |
|----------|-------|
| Content | Encrypted messages, EIDs, tags, server names, limits, counters. No keys |
| Size | `Limits.cache_kib`, default 1 MiB, at most 4 MiB. Shares per server name of spec 6.7 |
| Position | None. It is in the memory of the process until the state machine forgets the EID or gets another position |
| Lifetime | Uplinks 24 h. Downlinks as the server says, at most 24 h. Names at most 7 days. Names in `exact_servers` until the user removes them. The core drops older content at each start |
| iOS place | `Library/Application Support/<bundle>/courier/state`, protection class `completeUntilFirstUserAuthentication`, directory excluded from backups (`isExcludedFromBackup`) |
| Android place | `noBackupFilesDir/courier/state`. The storage of the app is encrypted by the system |
| Write | Atomic: a new file, then a rename |
| Delete | `erase()`, and the removal of the app |

The protection class `complete` is not usable: a gateway in the background
must read the file while the phone is locked.

The state file is input like any other. The core parses it with limits and
`Gateway::restore` applies the limits of spec 6.7 again.

### 7.3. Abuse by a hostile device

| Attack | Limit |
|--------|-------|
| Fill the cache | Shares per server name (25 %), 16 uplinks per session, 8 per EID (spec 6.7) |
| Present many server names | 10 unknown hints and 30 consent checks per hour, 10 of them failed (spec 4.6, 6.1). The limit for the checks survives a relaunch (Section 3.9). Each check costs one TLS connection and shows the IP address |
| Cause many connections to drain the battery | `sessions_per_hour`, hold-down of 60 s, at most 4 connections at a time |
| Hold a connection open | The state machine ends a session after 30 s. The core ends an attempt after 10 s |
| Send frames that are malformed | Parsed in `courier-gateway`, which has tests with random input. A panic ends in `RunState::Fault`, not in a crash of the app |
| Offer messages often to learn the way of the phone | One position request in 60 s, one per session, and `sessions_per_hour`. Every server other than the chosen ones gets rounded values |
| Advertise at a high rate | The table of heard EIDs has 4096 entries. Each discovery is one call into the core. Section 9.1 has the measured cost of this path |
| Use the phone to send traffic to a host | The consent check and the address filter (spec 6.1, Section 6.1) |

### 7.4. Abuse by a hostile server

| Attack | Limit |
|--------|-------|
| Large responses | 4096 bytes for consent, 256 KiB for sync, for each response. On a metered network 64 KiB, and the limit of the day (Section 6.4) |
| Bytes around the response: TLS padding, interim responses, chunk sizes, certificates | `max_received_bytes`, counted below TLS (Section 6.4) |
| Many downlinks to store | The cache shares. A server reaches only its own share |
| Slow responses | Time limit of 30 s, less with a budget |
| Many requests through 429 or 503 | The gateway waits for the time in `Retry-After`, also after a relaunch (Section 3.9) |
| Redirect to another host | Not followed |
| Point its name at an address in the network of the phone | Address filter |
| Recognize the phone | No cookie, no identifier, no TLS session ticket across networks. The IP address stays |
| Wake devices of another server | Not possible (spec 6.4), in `courier-gateway` |

### 7.5. Consent of the user

The library is off after installation and after a loss of its file. It has
no user interface. The app must get the consent, and the text must say
these points in the words of the app:

1. The phone forwards encrypted messages of devices of other people. It
   cannot read them.
2. It uses Bluetooth and battery. The app names the limits.
3. It uses the Internet connection. Mobile data is off unless the user
   allows it, with a limit per day.
4. Servers of the devices see the IP address of the phone.
5. The position is not sent. A second choice allows it: rounded to about 1 km
   for every server, or in addition exact for servers that the user chose by
   name. The app says that a device can name any server and that the user must
   check the name.
6. The user can switch the gateway off and delete the stored messages at
   any time.

Rules of the app stores for the background mode and for the permission
texts were not checked for this design.

Android: with `LocationUse::Off` the app can declare `BLUETOOTH_SCAN` with
the flag `neverForLocation`. An app that lets the user send positions with
sightings derives a place from scan results and must not use the flag.
The two Bluetooth permissions exist from Android 12 (API 31). On API 29
and 30 a scan needs the location permission [N].

## 8. Test plan without hardware

No test uses a phone, a signing identity or the Bluetooth of the
development computer.

### 8.1. Test kit

A crate `courier-mobile-testkit` (not published, not part of the library)
builds a simulated device and a simulated server from the Courier crates:

- `SimDevice`: a `courier_device::Device` with storage in memory, as
  `courier-demo/src/virtual_device.rs` does it. It gives its
  advertisement as UUIDs and service data, takes `connect`, `write` and
  `disconnect`, and returns the frames that it notifies.
- `SimServer`: a `courier_server::Server`. It answers a request as
  (method, path, body) with (status, headers, body), with the status codes
  of spec 6.4. It records the uplinks that it verified.
- `World` (Rust only): executes the actions of a `GatewayCore` on both and
  moves a simulated clock to `wake_at_mono_ms`. No test with it sleeps. It
  can end the process before each call of the core and before each action.
- `TlsServer`: the HTTPS front end of `courier-net` on the loopback
  interface with a certificate of a test CA (`rcgen`). Its modes: a normal
  server, a redirect, a body above the limit, TLS 1.2 only, records of one
  byte, interim responses without an end, a handshake that is too large.

The test kit exports the first two and the last one through UniFFI as
well, so the Swift tests use the same device and server.

The library of the test kit contains the core and exports it again. A test
program links `courier_mobile_testkit` only, not both libraries. The test kit
also builds as a static library for `aarch64-apple-ios-sim`. The Swift tests
run it there.

The workspace copies the profile entries of the Courier repository for
`lakers-shared` (`overflow-checks = false`). The Courier repository
requires this for every workspace that builds this crate.

### 8.2. Tests of the Rust core

`scripts/check.sh` runs all of them. Each line is at least one test, in
`core/src` or `testkit/tests`. `cargo test` alone runs the core only,
`cargo test --workspace` runs all Rust tests.

| Area | Test |
|------|------|
| End to end | A device with an uplink is discovered. The server verifies the uplink. The device verifies the response in the same session |
| Off by default | A new core returns no action for any event. A damaged state gives the default limits |
| Limits | Each `PauseReason` stops the scan and gives the right status. Metered off: the uplink is stored and sent on an unmetered network. The data counter stops requests at the limit and starts again on the next day. Exchanges at the same time reserve their bytes |
| Location | `testkit/tests/location.rs`: no position and no request for one with `Off`. Rounded values with `Coarse`. With `Exact` a chosen server gets exact values and another server gets rounded ones in the same run. One request for a position per session in 60 minutes with one uplink, at most one in 60 s, also offline, on a network that the limits do not permit, and with a server that fails or hangs. The position of an offline pickup goes out later with its time. `courier-gateway` has the test with two servers of one device. `idle` waits for the answer, at most 15 s. A position older than 30 s is dropped. No position in any `Save`. `carried_servers` has only servers that answered an uplink, for 7 days. At most 8 valid names in `exact_servers` |
| State of version 3 | The bytes of the earlier code: all limits stay, `Exact` becomes `Coarse`, the lists are empty. Version 5 and a damaged version 4 count as no state |
| Sessions per hour | No `Connect` above the limit, also after a relaunch. The scan continues |
| Stop at every point | The process ends before each call of the core and before each action of two exchanges, in the foreground and with a budget. The server gets each uplink once, the device gets its response, the limits stay. The `Save` is in the step of the ACK: after a stop at this point the uplink reaches the server without the device |
| Budget | With 5 s left there is no `Connect`. At the end of the budget the core returns `Save` and `Disconnect` for every open session |
| Relaunch | Save, new core, restore: the stored uplink reaches the server. A device with a hold-down gets no `Connect` for the rest of the 60 s. A wall clock that moved back drops the messages and keeps the limits |
| Waits | A server that answers 503 with `Retry-After: 3600`, and a server that fails, with a relaunch every 30 s: the requests keep the distance. A new network ends only the wait after a failure |
| Failed save | No ACK, no session and no scan while the file is not writable, in the foreground and with a budget. One attempt every 10 s. Stored messages for a known server still go out on a network that is not metered. On a metered network 10 starts of the app send nothing |
| Counters | A failed exchange on a metered network and on another one: `bytes_metered` has all bytes or none |
| Devices in range | The count with address changes, after the end of the advertisements, and with the gateway off |
| Handles | 600 peers: the table stays at 512 and a connected peer keeps its mapping. Events for an unknown peer have no effect |
| Discovery | `ProfileL`: plan per platform and app state, a foreign discovery, a payload with a wrong length. Another format in place of `ProfileL` works without a change of the interface |
| HTTP mapping | Each row of the tables in Section 6.3. Bodies above the limit |
| HTTP/1.1 | Content-Length, chunked, end at close, a body above the limit, a status line that is malformed, partial input at every byte position |
| Address filter | `allowed_addresses` with private, loopback, own prefix and NAT64 addresses, and with text that is no address |
| Panic | A test hook makes the core panic. The call returns, the status is `Fault`, the scan stops. After a panic in `status` the next step has the actions that stop the work |
| Hostile device | Sessions with 8 new names each: at most 30 consent checks per hour and 10 failed ones, without relaunches and with relaunches after 0 s, 0.1 s, 5 s, 9 s and 11 s. The limit of sessions and the hold-down with relaunches at once. Uplinks for 400 names: the cache shares hold and the file stays small. Random frames in a session. An attempt without a result ends after 10 s |
| Hostile server | Consent for another name, damaged CBOR, a wrong content type, redirect, body above the limit: no device data goes out. The largest answers on a metered network stay below the limit of the day. 100 downlinks per response: the server stays in its share. A late or repeated result has no effect |
| HTTPS | A client with the codec of the core against `TlsServer`: a complete exchange, redirect, large body, TLS 1.2 only, wrong name |
| Random input | Random events and random bytes for the saved state and for `http1_decode`. No panic, the invariants hold |
| Border | `scripts/generate-bindings.sh` generates the bindings and compares the interface with `core/interface.txt`. `scripts/check-swift.sh` and `scripts/check-kotlin.sh` run a program in each language: device, core, server and back, then a relaunch from the file and from a damaged file |

### 8.3. Tests of the Swift package

The adapter has three protocols inside: `Central` (with `Peripheral`),
`Transport` and `Phone` (sensors and run time). The classes for
CoreBluetooth, Network.framework and UIKit implement them. The tests use
other implementations. The class `Radio` has the logic between the core and
`Central`: links, write queues and the filter of discoveries. The tests run
it with fakes.

| Test | Central | Transport | Runs on |
|------|-------|-----------|---------|
| End to end through the real queue, timer and store | `SimDevice` | `SimServer` | macOS host with `swift test`, iOS simulator with `xcodebuild test` |
| Restart: a new `CourierGateway` on the same directory sends the stored uplink | `SimDevice` | `SimServer` | Both |
| `Radio`: order of events, waiting writes, Bluetooth off, late events, the dictionary of an advertisement | fake | none | Both |
| Mobile data off, run time in the background, `deliverStored`, `erase`, an attempt without a result | `SimDevice` | `SimServer` | Both |
| A state file that is not readable yet stays as it is, and the gateway reads it later. `setLimits` and `erase` before that apply after it | `SimDevice` | none | Both |
| A cancelled `deliverStored`: the core saved and forwards nothing more. Another delivery continues | `SimDevice` | without a result | Both |
| A write of the state file that fails in the step of the first ACK, with the app open: no further frame to the device, and the pause `storage` | `SimDevice` | `SimServer` | Both |
| A state file that is not writable on a metered network: three starts send no request | `SimDevice` | `SimServer` | Both |
| An internal error in `status`: the adapter gets the stop actions | none | none | Both |
| The values of the Bluetooth permission, and the privacy manifest in the bundle | none | none | Both |
| The state file has the backup flag. The simulator reports no protection class, so the class is not verified | none | none | Both |
| `NWConnection` transport against `TlsServer`: success, wrong name, unknown CA, TLS 1.2 only, redirect, body above the limit, bytes below TLS, address that the filter refuses | none | real | macOS host, iOS simulator |
| Calls into the core come from one queue | `SimDevice` | `SimServer` | Both. A debug check in the adapter fails the test |

`scripts/test-apple.sh` runs all of them. The tests never create a
`CBCentralManager`. The class that does is
compiled for the simulator and is not executed. The CoreBluetooth code is
therefore the part of the Swift package without any test before a phone
exists. It is kept small for this reason: it only moves values between
delegate calls and the queue.

### 8.4. Tests of the Kotlin module

The development computer has a JDK 21 and no Android SDK. The tests run on
a Java virtual machine with the core built for the host and loaded through
JNA. `scripts/check-android.sh` runs them. It needs a JDK 17 or later and
Gradle 9.1 or later.

| Test | It uses | Runs on |
|------|---------|---------|
| `GatewayTest`: end to end, also over HTTPS, restart with a stored uplink, a damaged file, `deliverStored`, a write of the file that fails, an internal error in `status` | `SimDevice`, `SimServer`, `TlsServer` | JVM |
| `TransportTest`: OkHttp against `TlsServer`: TLS 1.3 only, wrong name, unknown CA, address filter, redirect, body above the limit, bytes below TLS, no extra headers | real transport | JVM |
| `LinksTest`, `ScanScheduleTest`, `PhoneRulesTest`: order of the GATT steps and writes, limits for scan starts, network state, foreground state, state file | fakes | JVM |
| `BluetoothStateTest`: declared and granted permissions per version of Android | none | JVM |
| Type check of the Android classes and of a sample app (`stubcheck`) | the jar `org.robolectric:android-all`, which is not the SDK | Compiler only |

The classes that use `BluetoothLeScanner`, `BluetoothGatt` and the sensors
of Android are compiled by the type check and never executed. They have no
test before a phone exists. `android/TESTING.md` lists what a computer with
an SDK and a phone must run.

## 9. Work plan

Package A comes first. B and C start when A meets its criteria and work at
the same time. They share no files.

Repository layout:

```
Cargo.toml              workspace
core/                   crate courier-mobile-core
testkit/                crate courier-mobile-testkit
bindgen/                crate uniffi-bindgen (command line tool)
Package.swift           Swift package CourierMobile
apple/Sources, apple/Simulation, apple/Tests
android/adapter         Gradle module, plain Kotlin
android/courier-mobile  Gradle module, Android library
android/stubcheck       type check without an Android SDK
scripts/                build of the libraries and of the bindings
docs/
```

Generated bindings and compiled libraries are build output. They are not
in Git.

### 9.1. Package A: Rust core and bindings

Content: the crates `core`, `testkit` and `bindgen`, the interface of
Section 3, the tests of Section 8.2, and scripts that build the static
library for the iOS and simulator targets and generate the Swift and
Kotlin files.

Acceptance criteria:

1. `cargo test` passes for the workspace. Every row of Section 8.2 has a
   test.
2. `cargo clippy --all-targets -- -D warnings` passes with
   `unsafe_code = "forbid"` in the core and in the test kit.
3. `cargo tree -p courier-mobile-core -e normal` shows no crate of the
   security layer (`courier-security`, `lakers`, `liboscore`).
4. The core builds for `aarch64-apple-ios`, `aarch64-apple-ios-sim` and
   the host.
5. The script generates the Swift and Kotlin bindings. The Swift file
   passes a type check in Swift 6 mode.
6. The exported interface equals Section 3, or this document is updated in
   the same commit.
7. One measurement: calls of `handle` with `Discovered` per second on the
   host.

Results on 2026-12-26 (macOS, rustc 1.100.1, Xcode 27.2):

1. `scripts/check.sh` passes: format, clippy, all Rust tests, the dependency
   check, the comparison of the interface, the Swift checks and the
   libraries for the three Apple targets.
2. `scripts/check-kotlin.sh` passes on a Java virtual machine with JDK 21,
   Kotlin 2.3.20 and JNA 5.17.0.
3. `handle` with `Discovered`, release build on the host, two runs with
   other builds at the same time: 335 000 and 498 000 calls per second with
   20 devices, 63 000 and 64 000 per second when each call has a new EID.
   Command: `cargo test --release -- --ignored --nocapture`.
4. The static library has 21 MB per target. This is an archive with all
   dependencies. The size in an app was not measured.
5. `courier-gateway` and `courier-core` needed no change.

Not tested in A: Android targets (no NDK), the bindings on Android, any
code on an iPhone or in the simulator.

Notes for B: `scripts/build-apple.sh` writes the XCFramework to `build/apple`.
The tests link the library of the test kit instead (Section 8.1).
Notes for C: generated packages are `io.github.courier.mobile.core` and
`io.github.courier.mobile.testkit`, set in `core/uniffi.toml` and
`testkit/uniffi.toml`.

### 9.2. Package B: Swift package

Content: `CourierGateway`, the queue, the store, the sensors, the timer,
the `NWConnection` transport, the CoreBluetooth radio, the tests of
Section 8.3, and a script that builds an XCFramework from the core.

Acceptance criteria:

1. The first result is the check of Section 6.2, step 3: SNI with an IP
   endpoint and a failed check for a wrong name. The result is written into
   this document.
2. `swift test` passes on the macOS host.
3. `xcodebuild test` passes on an iOS simulator. The simulator is shut
   down after the run.
4. The package builds in Swift 6 mode without warnings about concurrency.
5. The public interface equals Section 1.4.
6. No file contains a Courier UUID, a Courier path or CBOR code.
7. The report says plainly that the CoreBluetooth class did not run.

Results on 2026-12-26 (Xcode 27.2, Swift 6.4.2, simulator with iOS 27.0):

1. `scripts/test-apple.sh` passes: 33 tests on macOS and the same 33 in the
   simulator, the build for iPhone without signing, and the lint. Swift 6
   mode, warnings are errors.
2. The XCFramework has the slices `ios-arm64`, `ios-arm64-simulator` and
   `macos-arm64`. Computers with an Intel processor are not supported.
3. `apple/Example` is an app with one switch. It uses the package as an app
   does. It starts in the simulator with the gateway off. The executable has
   1.4 MB with the core (release build, arm64).
4. The tests link the library of the test kit. The variable
   `COURIER_MOBILE_TESTING=1` selects it in `Package.swift`.

Not run: `SystemCentral.swift` (CoreBluetooth), the end of the run time that
iOS gives, state restoration, the transport on the Internet or on a mobile
network, and every version of iOS other than 27.0.

The package has a privacy manifest (`PrivacyInfo.xcprivacy`): no tracking, no
collected data, and the file timestamp API with the reason C617.1. The linked
example app has `fstat`, which is on the list of Apple. The other functions of
this list that were searched in it (`stat`, `lstat`, `getattrlist`, `statfs`,
`mach_absolute_time`, `NSUserDefaults`) are not in it. The manifest declares no
position, because the app gives it. The privacy report of Xcode and the
upload to the store were not tried.

Use: run `scripts/build-apple.sh`, then add the directory of the repository
as a local package. The generated Swift file and the library are not in Git,
so an app cannot use the URL of the repository.

### 9.3. Package C: Kotlin module

Content: `CourierGateway`, the queue, the store, the sensors, the OkHttp
transport, the radio with `BluetoothLeScanner` and `BluetoothGatt`, the
Gradle files, the manifest, and the tests of Section 8.4 as source code.

Acceptance criteria on this computer:

1. The Kotlin bindings are generated from the core of package A.
2. The sources of the module are complete and follow Sections 1.4, 2.3 and
   3.10.
3. No file contains a Courier UUID, a Courier path or CBOR code.
4. A file `android/TESTING.md` lists the commands for a computer with an
   SDK, and what each one proves.
5. The report says plainly what was not compiled and not run.

Acceptance criteria on a computer with an Android SDK, later: the module
compiles, the JVM tests pass, and the core builds for `arm64-v8a` and
`x86_64`.

Results on 2026-12-26 (JDK 21, Gradle 9.1.0, no Android SDK):

1. `scripts/check-android.sh` passes: 38 tests of the module `adapter` on a
   Java virtual machine, and the type check of the module `courier-mobile`
   and of a sample app against `org.robolectric:android-all`.
2. The code has two modules, not one (Section 2.3). The logic is in
   `adapter`, so that it builds and runs without an SDK.
3. The store, the source of the own prefixes and the manifest differ from
   the first design. Sections 1.3, 2.3 and 6.1 have the present state.
4. `CourierGateway.close()` exists in addition to Section 1.4. It is for
   tests and needs the opt-in `CourierPlatformApi`.

Not built and not run: the Android library (`courier-mobile/build.gradle.kts`,
the manifest, the R8 rules), lint, `scripts/build-android.sh` and with it
the core for Android targets, and every class that uses Android. Nothing
ran on a phone or an emulator.

On Android 12 and later an app must declare `BLUETOOTH_SCAN` with
`neverForLocation`, or declare and request `ACCESS_FINE_LOCATION`. The library
reads the merged manifest and reports `BluetoothNotDeclared` if both are
missing. Android 10 and 11 need the location permission in every case. The
rule has tests. The code that reads the manifest passed the type check and
never ran.

### 9.4. Left out of version 1

| Left out | Reason |
|----------|--------|
| Profile S | The UUID is not assigned |
| Blob transfer (spec 7) | Megabytes on a phone of a stranger, a second cache, and consent for metered networks. The gateway answers BLOB-WANT with state 3 |
| Local claim tool (spec 8.7) | Another product |
| Ranging profile (spec, Appendix C) | Not implemented in the core crates |
| Downlinks to carry before the phone goes offline | The phone does not know in advance |
| Reuse of connections and HTTP/2 on iOS | One exchange per connection is sufficient for the load of a phone |
| The public suffix list for the limit per domain | The platforms give no API for it. The limit of 30 names per hour stays |
| A foreground service and a `PendingIntent` scan on Android | Needs a notification and decisions of the app |
| A registration of background tasks | Needs identifiers in the files of the app. `deliverStored` is the hook |
| A user interface and texts | The app owns them |
| A package on a registry (CocoaPods, Maven Central), binary releases | After the first test on a phone |

### 9.5. To be measured on a real phone

Nothing in this list is known. Each point can change a value or a rule in
this document.

iOS, with the measurement app of the Courier project first:

1. Does the app get a discovery in the background for each candidate
   format of R-16: service data only, UUID list plus scan response, 16-bit
   UUID in one packet?
2. Is service data delivered in the background, or only the UUID?
3. Does a new discovery arrive after a change of the address, and after a
   change of the UUID or of the data at the same address?
4. How long is the delay from the first advertisement to the discovery,
   with the screen on and off?
5. How much run time does the app get after a wake-up, with and without a
   background task of the system?
6. Does the system relaunch the app after it removed the app from memory,
   and how long does the relaunch take?
7. How long do connect, service discovery and the first notification take?
   The limit of 6 s in Section 4.3 depends on it.
8. Which ATT MTU do current phones negotiate? Is it final when the service
   discovery ends? CoreBluetooth reports no change, and the adapter reads
   the value once. Is `canSendWriteWithoutResponse` true before the first
   write? The adapter waits for it.
9. Does the scan in the background work on the phone models of 2025 [R]?

Android:

10. Does a filter on service data with a 128-bit UUID deliver results with
    the screen off, on phones of at least three vendors?
11. How long does a foreground service keep the scan alive?
12. How often does `connectGatt` fail with status 133, and does one retry
    help?

Both:

13. Energy per hour in the foreground with no device, with one device, and
    with 20 devices in range.
14. Bytes per sync on a mobile network as the system counts them, against
    the estimate of Section 6.4.
15. Resolution and address filter on a mobile network with IPv6 only.
16. The whole path with a real device and a real server.
17. Does iOS deliver `requestLocation()` with the permission "While Using"
    after a Bluetooth wake-up in the background? Count requests, answers and
    errors per wake-up. Without a position the sighting goes out without one.
18. How long does a position take after the pickup, in the foreground and in
    the background, for both accuracies? The core waits 15 s and drops a
    position that is older than 30 s.
19. Does the background task stay alive until the request with the position
    ended? Compare the positions that the app gave with those that the server
    got.
20. Energy of one position request per pickup.
21. A phone in a vehicle: distance between the reception of the EID and the
    position. The accuracy does not include it.

### 9.6. Limits of the present code

A review on 2026-12-26 found defects in the data counter, the pacing of syncs,
the status call, `setLimits` and `deliverStored` on iOS, the ACK after a failed
write, and the scan permission on Android. They are corrected, each with a
test that failed before or fails without the correction. Sections 3.8, 3.9,
4.3, 6.4 and 9.3 describe the present behaviour.

A second review on the same day showed that the correction of the ACK worked
only with a budget of the system, so not while the app is open. It also found
that the count of metered bytes and the hourly limits did not hold if the file is
not writable or if the process ends within 10 s. Both are corrected with tests.

These limits stay:

- The gaps of the guard (Section 3.9).
- While the state file is not writable, messages for a server without a valid
  consent check wait, and nothing goes out on a metered network (Section 3.9).
- The data counter does not have the bytes named at the end of Section 6.4.
- The relay of the Android transport ran on a Java virtual machine only.
- `Totals::downlinks_received` counts what a server sent, not what a device
  received.
- One permission covers mobile data and Low Data Mode.
- iOS: the status is `BluetoothOff` from the start until the system tells the
  state of Bluetooth.
- Changes that are no message, no limit and no failure reach the file up to 10 s
  later (Section 3.9). If the process ends in this time, the gateway can send a
  message again that a server already has, and loses a downlink that it just
  received.

## 10. Sources

Official documentation [O], read on 2026-12-25. The first, second and
fifth page were read in full. The other three were read as quotations in
search results:

- Apple, Core Bluetooth Programming Guide, "Core Bluetooth Background
  Processing for iOS Apps":
  https://developer.apple.com/library/archive/documentation/NetworkingInternetWeb/Conceptual/CoreBluetooth_concepts/CoreBluetoothBackgroundProcessingForIOSApps/PerformingTasksWhileYourAppIsInTheBackground.html
- Apple, Technical Q&A QA1962, "Conditions Under Which Bluetooth State
  Restoration Will Relaunch An App":
  https://developer.apple.com/library/archive/qa/qa1962/_index.html
- Apple, `scanForPeripherals(withServices:options:)`:
  https://developer.apple.com/documentation/corebluetooth/cbcentralmanager/scanforperipherals(withservices:options:)
- Apple, `urlSession(_:task:willPerformHTTPRedirection:newRequest:completionHandler:)`:
  https://developer.apple.com/documentation/foundation/urlsessiontaskdelegate/urlsession(_:task:willperformhttpredirection:newrequest:completionhandler:)
- Android, "Communicate in the background" (Bluetooth Low Energy):
  https://developer.android.com/develop/connectivity/bluetooth/ble/background
- Android, `BluetoothLeScanner`:
  https://developer.android.com/reference/android/bluetooth/le/BluetoothLeScanner

Reports [R]. The statements were taken from search results. The threads
were not read in full:

- Apple Developer Forums, answers of an Apple engineer about passive scans
  in the background: https://developer.apple.com/forums/thread/764031 and
  https://developer.apple.com/forums/thread/787075
- Apple Developer Forums, background scans on phone models of 2025:
  https://developer.apple.com/forums/thread/801723
- Punch Through, limits of Android scans (5 starts in 30 s, 30 min):
  https://punchthrough.com/android-ble-scan-errors/
- Nordic DevZone, scans with the screen off on newer phones:
  https://devzone.nordicsemi.com/f/nordic-q-a/117280/android-problem-with-ble-scanning-stopped-while-screen-is-off-on-newer-phones

Not verified [N]: every statement with this mark, and all API names of
Network.framework, OkHttp and the Android SDK in Sections 2 and 6. They
come from knowledge of the APIs and were not compiled.
