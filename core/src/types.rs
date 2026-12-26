//! Types of the interface to the adapters (docs/design.md, Section 3).

/// Both clocks of the phone. The adapter reads them immediately before each call.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Timestamp {
    /// Milliseconds on a monotonic clock that also counts while the phone sleeps. A value below
    /// the one of an earlier call counts as the earlier value.
    pub mono_ms: u64,
    /// Seconds since 1970-01-01 UTC. Used only for the age of the saved state, for the day of the
    /// data counter and for the times in the status.
    pub unix_s: u64,
}

/// Choices of the app developer.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Options {
    pub platform: Platform,
    pub discovery: DiscoveryFormat,
    /// Switches the address filter off for a private deployment (spec 6.1). Default false. The
    /// adapter passes the same value to `allowed_addresses`.
    pub allow_private_addresses: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Platform {
    Ios,
    Android,
}

/// Format of the advertisements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DiscoveryFormat {
    /// Interim profile of spec 4.1. Not for products. In the background on iOS it needs a
    /// device with the wake advertisement.
    ProfileL,
}

/// Limits of the user. The gateway is off by default.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Limits {
    /// The gateway works. Default false.
    pub enabled: bool,
    /// The gateway also works while the app is in the background. Default false. It has an effect
    /// only with a discovery format that supports it.
    pub background: bool,
    /// The gateway may use a metered network. Default false.
    pub metered: bool,
    /// Largest number of KiB per day (UTC) on metered networks. Default 1024. An exchange starts
    /// only if its largest possible answer fits into the rest of the day. That needs 70 KiB and
    /// the request, so a smaller value permits no exchange.
    pub metered_kib_per_day: u32,
    /// The gateway works only while the phone charges. Default false.
    pub only_while_charging: bool,
    /// The gateway pauses below this charge while the phone does not charge. Default 20, at most
    /// 100.
    pub min_battery_percent: u8,
    /// Largest number of Bluetooth connection attempts per hour. Default 60, at most 1000.
    pub sessions_per_hour: u16,
    /// Position in sightings (spec 6.3). Default `Off`.
    pub location: LocationUse,
    /// Servers that get the exact position with `LocationUse::Exact`. The core keeps at most 8
    /// valid server names and removes the rest. Default: empty.
    pub exact_servers: Vec<String>,
    /// Size of the message cache in KiB. Default 1024, from 64 to 4096.
    pub cache_kib: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum LocationUse {
    Off,
    /// Rounded to 1e-2 degrees, about 1 km, for every server (spec 6.3).
    Coarse,
    /// Exact for `Limits::exact_servers`. Rounded to 1e-2 degrees for every other server.
    Exact,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum Event {
    /// The time `Step::wake_at_mono_ms` came, or the process continues after a suspension.
    Tick,
    /// State of the phone. The adapter sends it once after `new` and after every change.
    Phone {
        state: PhoneState,
    },
    /// The scanner reported a peripheral that passed the filter of the scan plan.
    Discovered {
        /// Identifier of the peripheral: the UUID string on iOS, the address on Android. At most
        /// 64 bytes.
        peer: String,
        /// Service UUIDs of the advertisement in the 128-bit text form.
        service_uuids: Vec<String>,
        service_data: Vec<ServiceData>,
        rssi: Option<i16>,
        /// `None` if the platform does not tell. This counts as connectable.
        connectable: Option<bool>,
    },
    /// A connection requested by `Action::Connect` is ready: notifications are enabled. iOS:
    /// `att_mtu` is `maximumWriteValueLength(for: .withoutResponse) + 3`. Android: the value of
    /// `onMtuChanged`, or 23 if the request failed.
    Connected {
        peer: String,
        att_mtu: u16,
    },
    /// A connection attempt failed at any step before `Connected`.
    ConnectFailed {
        peer: String,
    },
    MtuChanged {
        peer: String,
        att_mtu: u16,
    },
    /// The device sent one notification.
    Frame {
        peer: String,
        data: Vec<u8>,
    },
    /// The write queue of this connection is empty.
    WritesDone {
        peer: String,
    },
    /// A connection ended after `Connected`.
    Disconnected {
        peer: String,
    },
    /// Result of `Action::Http`.
    Http {
        id: u64,
        result: HttpResult,
        /// Bytes that all connections of this exchange received, with TLS and also after a
        /// failure. The data counter for metered networks uses it.
        received_bytes: u64,
    },
    /// The state file could not be written. After a failed `Action::Save` the adapter executes no
    /// `Action::Write` of the same step, and this is its next event. The core tries again.
    SaveFailed,
    /// Position from the app, or `None` if it has none. The answer to `Action::RequestPosition`.
    /// `None` also deletes the positions that the core holds for sightings. Without effect if the
    /// user did not allow location.
    Position {
        position: Option<Position>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ServiceData {
    /// 128-bit text form.
    pub uuid: String,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct Position {
    /// Degrees, WGS 84.
    pub latitude: f64,
    pub longitude: f64,
    /// Radius in metres.
    pub accuracy_m: Option<u32>,
    /// Time since the phone measured the position. The core drops a position above 30 s.
    pub age_ms: u32,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PhoneState {
    pub bluetooth: BluetoothState,
    pub network: NetworkState,
    /// `None` if the platform does not tell.
    pub battery_percent: Option<u8>,
    pub charging: bool,
    /// Low Power Mode or Battery Saver.
    pub power_saver: bool,
    pub app: AppState,
    /// Time until the system can suspend the process, if the system told it. Ignored in the
    /// foreground.
    pub run_time_left_ms: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum BluetoothState {
    Ready,
    Off,
    /// The user or the system denied a permission.
    Denied,
    Unsupported,
    /// Android: the app does not declare what a scan needs. The user cannot correct this.
    NotDeclared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NetworkState {
    Offline,
    Unmetered,
    /// Mobile data, a personal hotspot, or a network on which the user asked the system to save
    /// data (Low Data Mode, Data Saver).
    Metered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AppState {
    Foreground,
    Background,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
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
    /// The exchange failed after the request was sent, the body is above `max_response_bytes`, or
    /// the time limit ended.
    Failed,
}

/// Work for the adapter after one call.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Step {
    /// The adapter executes them in this order.
    pub actions: Vec<Action>,
    /// The adapter sends `Event::Tick` at this time. It replaces the value of the step before.
    /// `None` means no timer.
    pub wake_at_mono_ms: Option<u64>,
    /// `status()` gives a new result.
    pub status_changed: bool,
    /// The core has no open work. The adapter can end a background task of the system.
    pub idle: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum Action {
    /// Starts or replaces the scan. `None` stops the scan.
    Scan { plan: Option<ScanPlan> },
    /// Connects, finds the service and the characteristic, enables notifications.
    Connect {
        peer: String,
        service_uuid: String,
        characteristic_uuid: String,
    },
    /// Sends one frame with Write Without Response.
    Write { peer: String, frame: Vec<u8> },
    /// Ends the connection or the attempt.
    Disconnect { peer: String },
    /// Runs one HTTP exchange.
    Http { id: u64, request: HttpRequest },
    /// Writes the state file before the next action. An empty `state` deletes it. See
    /// `Event::SaveFailed` for a failure.
    Save { state: Vec<u8> },
    /// The app gives one position with `Event::Position`, or `None` if it has none.
    RequestPosition,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ScanPlan {
    /// UUIDs for the filter of the system in the list of service UUIDs. Empty: no such filter.
    pub service_uuids: Vec<String>,
    /// UUIDs of service data. Android: a filter of the system. iOS: the adapter forwards a
    /// discovery only if it has service data for one of them. Empty: no such filter.
    pub service_data_uuids: Vec<String>,
    /// The adapter reports every advertisement, not only the first one of a peripheral.
    pub duplicates: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct HttpRequest {
    /// Server name for resolution, SNI, certificate check and the `Host` header. Port 443.
    pub host: String,
    pub method: HttpMethod,
    pub path: String,
    pub headers: Vec<Header>,
    pub body: Vec<u8>,
    /// Largest body of the response.
    pub max_response_bytes: u32,
    /// The adapter ends the exchange with `Failed` before its connections received more bytes
    /// than this, with TLS. No byte that a server sends is outside of this limit.
    pub max_received_bytes: u32,
    pub timeout_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum HttpMethod {
    Get,
    Post,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Http1Decoded {
    /// The response is not complete.
    More,
    Done {
        result: HttpResult,
    },
}

/// Status and counters for a user interface. They contain no server name and no identifier of a
/// device or a peripheral.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Status {
    pub state: RunState,
    /// Set if `state` is `Paused`.
    pub pause: Option<PauseReason>,
    /// The gateway sends to servers now. False: it keeps messages for later.
    pub forwarding: bool,
    pub scanning: bool,
    /// The limit `sessions_per_hour` is reached. The scan continues without connections.
    pub session_limit_reached: bool,
    pub open_sessions: u32,
    /// Devices of the protocol that the phone heard in the last 30 s, or that are connected. 0
    /// while the gateway does not scan. A device that changes its identifier can count twice for
    /// this time.
    pub devices_in_range: u32,
    pub stored_uplinks: u32,
    pub stored_downlinks: u32,
    /// Bytes of the stored messages.
    pub stored_bytes: u32,
    /// Server names with a valid consent check.
    pub servers: u32,
    /// Bytes on metered networks since 00:00 UTC. While an exchange runs, the largest possible
    /// answer counts. The bytes that the phone sends for DNS, TLS and TCP are an estimate.
    pub metered_bytes_today: u64,
    pub totals: Totals,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RunState {
    /// The user did not enable the gateway.
    Off,
    Running,
    /// A limit or the phone stops the scan. `Status::pause` gives the reason.
    Paused,
    /// The core stopped after an internal error. A new start of the app starts it again.
    Fault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PauseReason {
    BluetoothOff,
    BluetoothDenied,
    BluetoothUnsupported,
    /// Android: an error of the app. Its manifest has neither `neverForLocation` for
    /// `BLUETOOTH_SCAN` nor `ACCESS_FINE_LOCATION`, so the system hides the devices. See
    /// `docs/android.md`.
    BluetoothNotDeclared,
    Battery,
    NotCharging,
    PowerSaver,
    /// The phone cannot store messages, for example because its storage is full. The gateway takes
    /// no messages from devices. It tries again every 10 s.
    Storage,
    /// The app is in the background, and the limits or the discovery format do not allow it.
    Background,
}

/// Counters since `since_unix_s`. They are part of the saved state.
#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Totals {
    pub since_unix_s: u64,
    pub sessions: u64,
    /// Uplinks in sync requests that a server answered with a valid response.
    pub uplinks_forwarded: u64,
    /// Downlinks in sync responses.
    pub downlinks_received: u64,
    pub requests: u64,
    pub failed_requests: u64,
    /// HTTP bytes of the requests, without TLS.
    pub bytes_sent: u64,
    /// Bytes that the connections received, with TLS.
    pub bytes_received: u64,
    /// The part of `bytes_sent` and `bytes_received` that belongs to metered networks. The rest
    /// went over networks that are not metered.
    pub bytes_metered: u64,
    pub last_sync_unix_s: Option<u64>,
}
