//! The mobile gateway: one `courier_gateway::Gateway` with the policy of the phone around it.

use crate::discovery::{self, Discovery, Found, Seen};
use crate::guard::{Check, Guard};
use crate::http::{self, Kind};
use crate::peers::{self, Link, Peers};
use crate::saved::{self, Saved};
use crate::types::*;
use crate::{default_limits, types};
use courier_core::adv;
use courier_core::consts::LOCATION_MAX_AGE;
use courier_core::frame::Frame;
use courier_core::time::earliest;
use courier_gateway::{
    Action as GwAction, Config, ConnId, Duration, Event as GwEvent, Fix, Gateway, Instant,
    Location, NetError, NetRequest, NetResponse, NetResult, Profile, RequestId, ServerName,
    Snapshot,
};
use rand_core::RngCore;
use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher};

/// CoreBluetooth ends no connection attempt on its own.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest time between a change of the content and the save. Also the time from a save that failed
/// to the next attempt.
const SAVE_DELAY: Duration = Duration::from_secs(10);
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// An exchange without a result from the adapter. The state machine uses the same time.
const HTTP_LOST: Duration = Duration::from_secs(60);

// Time before the end of the run time (docs/design.md, Section 4.3). First values, not measured.
const LAST_CONNECT: Duration = Duration::from_secs(6);
const LAST_REQUEST: Duration = Duration::from_secs(3);
const LAST_SAVE: Duration = Duration::from_secs(2);
const HTTP_MARGIN: Duration = Duration::from_secs(1);

/// Estimate for what one connection sends in addition to the request: DNS, TLS, and the packets of
/// TCP. The adapter measures what a connection receives.
const CONNECTION_BYTES: u64 = 3 * 1024;
/// Largest body of a sync response on a metered network. A failed exchange counts completely, so
/// this is smaller than on other networks.
const METERED_SYNC_MAX: u32 = 64 * 1024;
/// The same if the rest of the day is small. A response with the default downlink budget of 16 KiB
/// in messages of the largest size, with 98 tags each, has 29 KiB.
const METERED_SYNC_MIN: u32 = 32 * 1024;
/// Without this rest of the day the gateway is offline on a metered network.
const METERED_REST_MIN: u64 = CONNECTION_BYTES + http::received_max(METERED_SYNC_MIN) as u64;
const DAY_S: u64 = 86_400;

/// Shortest time between two requests for a position.
const POSITION_PAUSE: Duration = Duration::from_secs(60);
/// The core waits for a position for this time.
const POSITION_WAIT: Duration = Duration::from_secs(15);
const EXACT_SERVERS_MAX: usize = 8;
const CARRIED_MAX: usize = 32;
const CARRIED_DAYS: u64 = 7;

/// SplitMix64. The state machine selects among waiting names with it. This needs no cryptographic
/// quality.
pub(crate) struct Rng(u64);

impl Rng {
    fn new() -> Self {
        // The standard library seeds this hasher from the random numbers of the system.
        Rng(std::hash::RandomState::new().build_hasher().finish())
    }
}

impl RngCore for Rng {
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for c in dest.chunks_mut(8) {
            c.copy_from_slice(&self.next_u64().to_le_bytes()[..c.len()]);
        }
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

/// An HTTP exchange that runs in the adapter.
struct Exchange {
    request: RequestId,
    kind: Kind,
    name: ServerName,
    uplinks: u64,
    /// Uplinks and sightings of a sync.
    items: usize,
    max: u32,
    /// Bytes that count in any case: the request and the estimate for the connection.
    sent: u64,
    /// Bytes that the data counter holds for this exchange, and their day. 0 on a network that is
    /// not metered.
    reserved: u64,
    day: u64,
    deadline: Instant,
}

/// The parts of the status that need no copy of the cache.
#[derive(Clone, PartialEq)]
struct Shown {
    state: RunState,
    pause: Option<PauseReason>,
    forwarding: bool,
    scanning: bool,
    session_limit_reached: bool,
    open_sessions: usize,
    devices_in_range: usize,
    metered_bytes: u64,
    totals: Totals,
}

pub(crate) struct Inner {
    options: Options,
    limits: Limits,
    discovery: Box<dyn Discovery>,
    phone: PhoneState,
    /// The adapter sent the state of the phone.
    phone_known: bool,
    now: Instant,
    unix_s: u64,
    gateway: Gateway<Rng>,
    peers: Peers,
    next_conn: u64,
    /// The numbers of the adapter. The state machine starts its own numbers again when it is
    /// replaced, so a late result could meet a new request.
    exchanges: BTreeMap<u64, Exchange>,
    next_exchange: u64,
    guard: Guard,
    totals: Totals,
    metered_day: u64,
    metered_bytes: u64,
    /// The last `Action::RequestPosition`.
    position_asked: Option<Instant>,
    /// The core waits for the answer until this time.
    position_until: Option<Instant>,
    /// Servers that answered an uplink, with the day, newest first.
    carried: Vec<(ServerName, u64)>,

    /// What the state machine and the adapter know.
    online: bool,
    plan: Option<ScanPlan>,
    /// The system can suspend the process at this time.
    suspend_at: Option<Instant>,

    /// The content changed since the last save.
    dirty: bool,
    save_at: Option<Instant>,
    save_now: bool,
    /// An entry of the saved file expires at this time. The core writes the file again then.
    purge_at: Option<Instant>,
    limits_unsaved: bool,
    /// The file is not writable. The gateway takes no messages, because an ACK says that the phone
    /// keeps the message.
    save_failed: bool,
    /// A save after a failure went out. The next call of the adapter tells its result.
    save_unconfirmed: bool,

    /// Values of one step.
    acked: bool,
    changed: bool,
    shown: Option<Shown>,

    fault: bool,
    /// The step after a panic in a call that returns no step.
    pub unsent_stop: Option<Step>,
    #[cfg(test)]
    pub panic_next: bool,
}

fn config(options: &Options, limits: &Limits) -> Config {
    Config {
        // The discovery format decides which payloads reach the state machine.
        profiles: vec![Profile::S, Profile::L],
        // `Discovery::read` reports it only where a phone gets no payload.
        wake: true,
        cache_bytes: limits.cache_kib as usize * 1024,
        send_location: limits.location != LocationUse::Off,
        // A phone never sends the exact position to all servers.
        coarse_location: true,
        exact_location_for: match limits.location {
            LocationUse::Exact => server_names(&limits.exact_servers),
            _ => Vec::new(),
        },
        location_max_age: Some(LOCATION_MAX_AGE),
        allow_private_addresses: options.allow_private_addresses,
        ..Config::default()
    }
}

/// The valid names, each one once.
fn server_names(names: &[String]) -> Vec<ServerName> {
    let mut valid = Vec::new();
    for n in names.iter().filter_map(|n| ServerName::new(n).ok()) {
        if valid.len() < EXACT_SERVERS_MAX && !valid.contains(&n) {
            valid.push(n);
        }
    }
    valid
}

fn permitted(mut l: Limits) -> Limits {
    let exact = server_names(&l.exact_servers);
    l.exact_servers = exact.iter().map(|n| n.as_str().into()).collect();
    l.min_battery_percent = l.min_battery_percent.min(100);
    l.sessions_per_hour = l.sessions_per_hour.min(1000);
    l.cache_kib = l.cache_kib.clamp(64, 4096);
    l
}

/// The time at which the first entry of a snapshot expires.
fn first_expiry(s: &Snapshot, now: Instant) -> Option<Instant> {
    let ttl = courier_core::consts::GATEWAY_UPLINK_TTL.0;
    let ups = s.uplinks.iter().map(|u| ttl.saturating_sub(u.age.0));
    let downs = s.downlinks.iter().map(|d| d.valid_for.0);
    let names = s.names.iter().map(|n| n.valid_for.0);
    let first = ups.chain(downs).chain(names).min()?;
    Some(now.plus(Duration(first)))
}

impl Inner {
    /// A core without a saved state.
    pub fn new(options: Options, now: Timestamp) -> Self {
        let limits = default_limits();
        Inner {
            gateway: Gateway::new(config(&options, &limits), Rng::new()),
            discovery: discovery::format(options.discovery),
            options,
            limits,
            // Nothing runs before the adapter sends the state of the phone.
            phone: PhoneState {
                bluetooth: BluetoothState::Off,
                network: NetworkState::Offline,
                battery_percent: None,
                charging: false,
                power_saver: false,
                app: AppState::Background,
                run_time_left_ms: None,
            },
            phone_known: false,
            now: Instant(now.mono_ms),
            unix_s: now.unix_s,
            peers: Peers::default(),
            next_conn: 0,
            exchanges: BTreeMap::new(),
            next_exchange: 0,
            guard: Guard::default(),
            totals: Totals {
                since_unix_s: now.unix_s,
                ..Totals::default()
            },
            metered_day: now.unix_s / DAY_S,
            metered_bytes: 0,
            position_asked: None,
            position_until: None,
            carried: Vec::new(),
            online: false,
            plan: None,
            suspend_at: None,
            dirty: false,
            save_at: None,
            save_now: false,
            purge_at: None,
            limits_unsaved: false,
            save_failed: false,
            save_unconfirmed: false,
            acked: false,
            changed: false,
            shown: None,
            fault: false,
            unsent_stop: None,
            #[cfg(test)]
            panic_next: false,
        }
    }

    /// Takes over the content of the state file.
    pub fn load(&mut self, bytes: &[u8]) {
        let Some(mut s) = saved::decode(bytes, self.now) else {
            return;
        };
        let elapsed = s.elapsed(self.unix_s);
        // The wall clock moved back: the age is not known. The messages count as too old, and the
        // limits as fresh.
        let off_for = elapsed.unwrap_or(Duration::from_hours(24));
        // The wall clock has whole seconds, so up to 1 s of `elapsed` did not pass. Many starts of the
        // app within a second would otherwise end the limits early.
        let passed = elapsed.map_or(0, |e| e.0.saturating_sub(1000));
        saved::shift(&mut s.guard, self.now, Duration(passed));
        self.limits = permitted(s.limits);
        self.guard = s.guard;
        self.totals = s.totals;
        self.metered_day = s.metered_day;
        self.metered_bytes = s.metered_bytes;
        self.carried = s.carried;
        let forgot = self.forget_carried();
        let count = |c: &Snapshot| (c.names.len(), c.uplinks.len(), c.downlinks.len());
        let before = count(&s.cache);
        self.gateway = Gateway::new(config(&self.options, &self.limits), Rng::new());
        self.gateway.restore(self.now, s.cache, off_for);
        let cache = self.gateway.snapshot(self.now);
        self.purge_at = self.first_expiry(&cache);
        // Expired messages leave the file, too.
        self.dirty = count(&cache) != before || forgot;
    }

    #[cfg(test)]
    pub fn set_discovery(&mut self, d: Box<dyn Discovery>) {
        self.discovery = d;
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    // --- Calls of the adapter -----------------------------------------------------------------

    pub fn handle(&mut self, now: Timestamp, event: Event) -> Step {
        if self.fault {
            return Step::empty();
        }
        self.begin(now);
        self.save_result(event == Event::SaveFailed);
        #[cfg(test)]
        assert!(!self.panic_next, "panic of a test");
        let mut out = Vec::new();
        // The time can have passed the end of the run time. The event must not start new work then.
        self.apply_policy(&mut out);
        match event {
            Event::Tick => self.feed(GwEvent::Tick, &mut out),
            Event::Phone { state } => self.on_phone(state),
            Event::Discovered {
                peer,
                service_uuids,
                service_data,
                rssi,
                connectable,
            } => {
                let seen = Seen {
                    service_uuids: &service_uuids,
                    service_data: &service_data,
                };
                self.on_discovered(&peer, &seen, rssi, connectable, &mut out);
            }
            Event::Connected { peer, att_mtu } => self.on_connected(peer, att_mtu, &mut out),
            Event::ConnectFailed { peer } => {
                if let Some(p) = self.peers.get_mut(&peer) {
                    if matches!(p.link, Link::Connecting(_)) {
                        p.link = Link::None;
                        let addr = p.addr;
                        self.feed(GwEvent::ConnectFailed { addr }, &mut out);
                    }
                }
            }
            Event::MtuChanged { peer, att_mtu } => {
                if let Some(conn) = self.peers.conn(&peer) {
                    let att_mtu = permitted_mtu(att_mtu);
                    self.feed(GwEvent::MtuChanged { conn, att_mtu }, &mut out);
                }
            }
            Event::Frame { peer, data } => {
                if let Some(conn) = self.peers.conn(&peer) {
                    self.feed(GwEvent::Frame { conn, data: &data }, &mut out);
                }
            }
            Event::WritesDone { peer } => {
                if let Some(conn) = self.peers.conn(&peer) {
                    self.feed(GwEvent::WritesDone { conn }, &mut out);
                }
            }
            // While an attempt runs, the event belongs to an earlier connection.
            Event::Disconnected { peer } => {
                if let Some(conn) = self.peers.conn(&peer) {
                    self.close(conn);
                    self.feed(GwEvent::Disconnected { conn }, &mut out);
                }
            }
            Event::Http {
                id,
                result,
                received_bytes,
            } => self.on_http(id, result, received_bytes, &mut out),
            // `save_result` has the effect.
            Event::SaveFailed => {}
            Event::Position { position } => {
                self.position_until = None;
                if self.limits.location != LocationUse::Off {
                    // The core keeps no copy.
                    self.feed(GwEvent::Position(position.and_then(fix)), &mut out);
                }
            }
        }
        self.finish(out)
    }

    pub fn set_limits(&mut self, now: Timestamp, limits: Limits) -> Step {
        let old = std::mem::replace(&mut self.limits, permitted(limits));
        self.limits_unsaved = true;
        if self.fault {
            return self.save_in_fault();
        }
        self.begin(now);
        self.save_result(false);
        let mut out = Vec::new();
        let of_machine = |l: &Limits| (l.cache_kib, l.location, l.exact_servers.clone());
        if of_machine(&old) != of_machine(&self.limits) {
            self.end_links(&mut out);
            let cache = self.gateway.snapshot(self.now);
            self.replace_gateway();
            self.gateway.restore(self.now, cache, Duration::ZERO);
            self.guard.new_machine();
        }
        self.mark_dirty();
        self.save_now = true;
        self.finish(out)
    }

    pub fn erase(&mut self, now: Timestamp) -> Step {
        if self.fault {
            self.limits = default_limits();
            self.limits_unsaved = false;
            let mut step = Step::empty();
            step.actions.push(Action::Save { state: Vec::new() });
            return step;
        }
        self.begin(now);
        self.save_result(false);
        let mut out = Vec::new();
        self.end_links(&mut out);
        self.replace_gateway();
        // These tables name devices and servers. The windows only have times.
        self.guard.holds.clear();
        self.guard.failed_names.clear();
        self.guard.waits.clear();
        self.totals = Totals {
            since_unix_s: self.unix_s,
            ..Totals::default()
        };
        self.carried.clear();
        self.mark_dirty();
        self.save_now = true;
        self.finish(out)
    }

    pub fn carried_servers(&mut self, now: Timestamp) -> Vec<String> {
        self.unix_s = now.unix_s;
        self.forget_carried();
        let names = self.carried.iter().map(|(n, _)| n.as_str().into());
        names.collect()
    }

    pub fn status(&mut self, now: Timestamp) -> Status {
        if self.fault {
            return self.fault_status();
        }
        #[cfg(test)]
        assert!(!self.panic_next, "panic of a test");
        let s = self.gateway.snapshot(self.now.max(Instant(now.mono_ms)));
        let bytes = s.uplinks.iter().map(|u| u.msg.len()).sum::<usize>()
            + s.downlinks.iter().map(|d| d.msg.len()).sum::<usize>();
        let shown = self.present();
        Status {
            state: shown.state,
            pause: shown.pause,
            forwarding: shown.forwarding,
            scanning: shown.scanning,
            session_limit_reached: shown.session_limit_reached,
            open_sessions: shown.open_sessions as u32,
            devices_in_range: shown.devices_in_range as u32,
            stored_uplinks: s.uplinks.len() as u32,
            stored_downlinks: s.downlinks.len() as u32,
            stored_bytes: bytes as u32,
            servers: s.names.len() as u32,
            metered_bytes_today: shown.metered_bytes,
            totals: shown.totals,
        }
    }

    // --- Internal errors ----------------------------------------------------------------------

    pub fn stop_after_panic(&mut self) -> Step {
        self.fault = true;
        self.plan = None;
        let mut step = Step::empty();
        step.status_changed = true;
        step.actions.push(Action::Scan { plan: None });
        for (peer, _) in std::mem::take(&mut self.peers).linked() {
            step.actions.push(Action::Disconnect { peer: peer.clone() });
        }
        if self.limits_unsaved {
            step.actions.extend(self.save_in_fault().actions);
        }
        step
    }

    /// The choice of the user counts in this state, too. The messages are lost, because the state
    /// machine is not usable.
    fn save_in_fault(&mut self) -> Step {
        self.limits_unsaved = false;
        let mut step = Step::empty();
        let state = self.encode(Snapshot::default());
        step.actions.push(Action::Save { state });
        step
    }

    pub fn fault_status(&self) -> Status {
        Status {
            state: RunState::Fault,
            pause: None,
            forwarding: false,
            scanning: false,
            session_limit_reached: false,
            open_sessions: 0,
            devices_in_range: 0,
            stored_uplinks: 0,
            stored_downlinks: 0,
            stored_bytes: 0,
            servers: 0,
            metered_bytes_today: self.metered_bytes,
            totals: self.totals.clone(),
        }
    }

    // --- Start and end of a step --------------------------------------------------------------

    fn begin(&mut self, now: Timestamp) {
        self.now = self.now.max(Instant(now.mono_ms));
        self.unix_s = now.unix_s;
        self.acked = false;
        self.changed = false;
        let day = now.unix_s / DAY_S;
        if day != self.metered_day {
            self.metered_day = day;
            self.metered_bytes = 0;
        }
        self.guard.prune(self.now);
    }

    /// The adapter reports a failure as the next event. Any other call means that the save worked.
    fn save_result(&mut self, failed: bool) {
        if failed {
            self.save_failed = true;
            self.limits_unsaved = true;
            self.mark_dirty();
            self.save_at = Some(self.now.plus(SAVE_DELAY));
        } else if self.save_unconfirmed {
            self.save_failed = false;
        }
        self.save_unconfirmed = false;
    }

    fn finish(&mut self, mut out: Vec<Action>) -> Step {
        let now = self.now;
        self.end_late_attempts(&mut out);
        self.end_lost_exchanges();
        if self.gateway.next_deadline().is_some_and(|t| now.reached(t)) {
            self.feed(GwEvent::Tick, &mut out);
        }
        self.apply_policy(&mut out);
        if self.purge_at.is_some_and(|t| now.reached(t)) {
            self.purge_at = None;
            self.mark_dirty();
        }
        self.request_position(&mut out);
        let quiet = self.is_quiet();
        if self.must_save(quiet) {
            // The adapter does not execute what needs the file after a save that failed: an ACK
            // means that the file has the message, and the limits of the guard and the count of
            // the metered bytes must survive the end of the process.
            // If the file is known as not writable, the step has no such action. The other
            // requests must not fail with each new attempt.
            let at = if self.save_failed { out.len() } else { 0 };
            let save = self.save();
            out.insert(at, save);
        }
        let shown = self.present();
        let changed = self.shown.as_ref() != Some(&shown);
        self.shown = Some(shown);
        Step {
            actions: out,
            wake_at_mono_ms: self.wake_at().map(|t| t.max(now.plus(Duration(1))).0),
            status_changed: changed || self.changed,
            idle: quiet && !self.awaits_position() && (!self.dirty || self.save_failed),
        }
    }

    /// One position is of use now: a sighting could carry it.
    fn request_position(&mut self, out: &mut Vec<Action>) {
        let now = self.now;
        self.position_until = self.position_until.filter(|t| !now.reached(*t));
        let asked = |t: Instant| !now.reached(t.plus(POSITION_PAUSE));
        if self.limits.enabled
            && !self.position_asked.is_some_and(asked)
            && self.gateway.take_position_request()
        {
            self.position_asked = Some(now);
            self.position_until = Some(now.plus(POSITION_WAIT));
            out.push(Action::RequestPosition);
        }
    }

    /// Without time for a request to a server the position is of no use.
    fn awaits_position(&self) -> bool {
        self.position_until.is_some() && !self.is_late(LAST_REQUEST)
    }

    fn present(&self) -> Shown {
        let pause = self.pause();
        Shown {
            state: match pause {
                _ if !self.limits.enabled => RunState::Off,
                None => RunState::Running,
                Some(_) => RunState::Paused,
            },
            pause: pause.filter(|_| self.limits.enabled),
            forwarding: self.online,
            scanning: self.plan.is_some(),
            session_limit_reached: self.session_limit_reached(),
            open_sessions: self.peers.open(),
            devices_in_range: match self.plan {
                Some(_) => self.peers.in_range(self.now),
                None => 0,
            },
            metered_bytes: self.metered_bytes,
            totals: self.totals.clone(),
        }
    }

    fn wake_at(&self) -> Option<Instant> {
        let now = self.now;
        let mut t = self.gateway.next_deadline();
        let mut add = |x: Option<Instant>| t = earliest(t, x);
        for (_, p) in self.peers.linked() {
            if let Link::Connecting(until) = p.link {
                add(Some(until));
            }
        }
        add(self.exchanges.values().map(|x| x.deadline).min());
        if self.plan.is_some() {
            add(self.peers.range_ends(now));
        }
        add(self.save_at);
        add(self.purge_at);
        add(self.position_until);
        add(self.save_unconfirmed.then_some(now));
        for before in [LAST_REQUEST, LAST_SAVE] {
            add(self.before_suspend(before).filter(|t| !now.reached(*t)));
        }
        if self.limits.enabled
            && self.limits.metered
            && self.phone.network == NetworkState::Metered
            && self.metered_rest() < METERED_REST_MIN
        {
            let rest = DAY_S - self.unix_s % DAY_S;
            add(Some(now.plus(Duration::from_secs(rest))));
        }
        t
    }

    // --- Policy of the phone ------------------------------------------------------------------

    fn on_phone(&mut self, state: PhoneState) {
        let background = state.app == AppState::Background;
        if background && self.phone.app == AppState::Foreground {
            // The system can end the process from now on.
            self.save_now = true;
        }
        self.suspend_at = state
            .run_time_left_ms
            .filter(|_| background)
            .map(|ms| self.now.plus(Duration(u64::from(ms))));
        // The first state after a start is no new network.
        let offline = |p: &PhoneState| p.network == NetworkState::Offline;
        if self.phone_known && offline(&self.phone) && !offline(&state) {
            self.guard.new_network();
        }
        self.phone_known = true;
        self.phone = state;
    }

    fn pause(&self) -> Option<PauseReason> {
        let (p, l) = (&self.phone, &self.limits);
        match p.bluetooth {
            BluetoothState::Unsupported => return Some(PauseReason::BluetoothUnsupported),
            BluetoothState::Denied => return Some(PauseReason::BluetoothDenied),
            BluetoothState::NotDeclared => return Some(PauseReason::BluetoothNotDeclared),
            BluetoothState::Off => return Some(PauseReason::BluetoothOff),
            BluetoothState::Ready => {}
        }
        if let Some(r) = self.power_pause() {
            return Some(r);
        }
        if self.save_failed {
            return Some(PauseReason::Storage);
        }
        let platform = self.options.platform;
        let background = p.app == AppState::Background
            && (!l.background || self.discovery.plan(platform, p.app).is_none());
        background.then_some(PauseReason::Background)
    }

    /// These reasons stop the requests to servers as well.
    fn power_pause(&self) -> Option<PauseReason> {
        let (p, l) = (&self.phone, &self.limits);
        if l.only_while_charging && !p.charging {
            Some(PauseReason::NotCharging)
        } else if !p.charging && p.battery_percent.is_some_and(|b| b < l.min_battery_percent) {
            Some(PauseReason::Battery)
        } else if p.power_saver {
            Some(PauseReason::PowerSaver)
        } else {
            None
        }
    }

    fn before_suspend(&self, before: Duration) -> Option<Instant> {
        let t = self.suspend_at?;
        Some(Instant(t.0.saturating_sub(before.0)))
    }
    /// Less than `before` is left of the run time.
    fn is_late(&self, before: Duration) -> bool {
        self.before_suspend(before)
            .is_some_and(|t| self.now.reached(t))
    }

    fn metered_left(&self) -> u64 {
        (u64::from(self.limits.metered_kib_per_day) * 1024).saturating_sub(self.metered_bytes)
    }

    /// The rest of the day if the running exchanges give back everything. An exchange that runs must
    /// not switch the gateway to offline, because that ends the session that waits for it.
    fn metered_rest(&self) -> u64 {
        let running = self
            .exchanges
            .values()
            .filter(|x| x.day == self.metered_day);
        self.metered_left() + running.map(|x| x.reserved).sum::<u64>()
    }

    /// Lowers the limits of `http` so that its largest answer fits into the rest of the day. Returns
    /// the bytes to reserve. `None`: the exchange must not start.
    fn fit_metered(&self, kind: Kind, http: &mut HttpRequest, sent: u64) -> Option<u64> {
        let sizes: &[u32] = match kind {
            Kind::Consent => &[http.max_response_bytes],
            Kind::Sync => &[METERED_SYNC_MAX, METERED_SYNC_MIN],
        };
        let need = |body: &u32| sent + u64::from(http::received_max(*body));
        let body = *sizes.iter().find(|b| need(b) <= self.metered_left())?;
        http.max_response_bytes = body;
        http.max_received_bytes = http::received_max(body);
        Some(need(&body))
    }

    fn may_send(&self) -> bool {
        self.limits.enabled
            && self.power_pause().is_none()
            && !self.is_late(LAST_REQUEST)
            && match self.phone.network {
                NetworkState::Offline => false,
                NetworkState::Unmetered => true,
                // Without the file the count of the day starts again with each process.
                NetworkState::Metered => {
                    self.limits.metered
                        && !self.save_failed
                        && self.metered_rest() >= METERED_REST_MIN
                }
            }
    }

    fn session_limit_reached(&self) -> bool {
        self.guard
            .session_limit_reached(self.limits.sessions_per_hour, self.now)
    }

    fn apply_policy(&mut self, out: &mut Vec<Action>) {
        // Offline first: a request that ended with the suspension must not count as a failed
        // consent check of its name.
        if self.online && !self.may_send() {
            self.online = false;
            self.feed(GwEvent::Online(false), out);
        }
        let active = self.limits.enabled && self.pause().is_none();
        if !active || self.is_late(LAST_SAVE) {
            self.end_links(out);
        }
        // Requests that start in this call can use up the data limit.
        while self.online != self.may_send() {
            self.online = !self.online;
            self.feed(GwEvent::Online(self.online), out);
        }
        let plan = active
            .then(|| self.discovery.plan(self.options.platform, self.phone.app))
            .flatten();
        if plan != self.plan {
            self.plan = plan.clone();
            out.push(Action::Scan { plan });
        }
    }

    // --- Bluetooth ----------------------------------------------------------------------------

    fn on_discovered(
        &mut self,
        peer: &str,
        seen: &Seen<'_>,
        rssi: Option<i16>,
        connectable: Option<bool>,
        out: &mut Vec<Action>,
    ) {
        if self.plan.is_none() {
            return;
        }
        let (platform, app) = (self.options.platform, self.phone.app);
        let Some(found) = self.discovery.read(seen, platform, app) else {
            return;
        };
        let mut data = [0; 31];
        let (eid, n) = match &found {
            Found::Payload(profile, p) => (p.eid, adv::encode(*profile, p, &mut data)),
            Found::Wake => (peers::stand_in(peer), adv::encode_wake(&mut data)),
        };
        let Some(p) = self.peers.seen(peer, eid, self.now) else {
            return;
        };
        let (addr, free) = (p.addr, p.link == Link::None);
        let connectable = connectable.unwrap_or(true)
            && free
            && !self.guard.is_held(&eid, self.now)
            && !self.session_limit_reached()
            && !self.is_late(LAST_CONNECT);
        let event = GwEvent::Advertisement {
            addr,
            data: &data[..n],
            // iOS reports 127 if it has no value.
            rssi: rssi.filter(|r| (-127..=20).contains(r)),
            connectable,
        };
        self.feed(event, out);
    }

    fn on_connected(&mut self, peer: String, att_mtu: u16, out: &mut Vec<Action>) {
        let p = self.peers.get_mut(&peer);
        match p {
            Some(p) if matches!(p.link, Link::Connecting(_)) => {
                self.next_conn += 1;
                let conn = ConnId(self.next_conn);
                p.link = Link::Open(conn);
                let addr = p.addr;
                self.totals.sessions += 1;
                let att_mtu = permitted_mtu(att_mtu);
                let event = GwEvent::Connected {
                    addr,
                    conn,
                    att_mtu,
                };
                self.feed(event, out);
            }
            Some(p) if matches!(p.link, Link::Open(_)) => {}
            // The core ended this attempt, or it never asked for it.
            _ => out.push(Action::Disconnect { peer }),
        }
    }

    /// Records the end of a session. Returns the identifier of the peripheral.
    fn close(&mut self, conn: ConnId) -> Option<String> {
        let (peer, p) = self.peers.by_conn(conn)?;
        p.link = Link::None;
        let (peer, eid) = (peer.clone(), p.eid);
        self.guard.session_ended(eid, self.now);
        self.save_guard();
        Some(peer)
    }

    fn end_links(&mut self, out: &mut Vec<Action>) {
        let links: Vec<_> = self
            .peers
            .linked()
            .map(|(n, p)| (n.clone(), p.addr, p.link))
            .collect();
        for (peer, addr, link) in links {
            match link {
                Link::Open(conn) => {
                    self.close(conn);
                    out.push(Action::Disconnect { peer });
                    self.feed(GwEvent::Disconnected { conn }, out);
                }
                _ => self.end_attempt(peer, addr, out),
            }
        }
    }

    fn end_attempt(&mut self, peer: String, addr: courier_gateway::BleAddr, out: &mut Vec<Action>) {
        if let Some(p) = self.peers.get_mut(&peer) {
            p.link = Link::None;
        }
        out.push(Action::Disconnect { peer });
        self.feed(GwEvent::ConnectFailed { addr }, out);
    }

    fn end_late_attempts(&mut self, out: &mut Vec<Action>) {
        let now = self.now;
        let late = |l: Link| matches!(l, Link::Connecting(t) if now.reached(t));
        let late: Vec<_> = self
            .peers
            .linked()
            .filter(|(_, p)| late(p.link))
            .map(|(n, p)| (n.clone(), p.addr))
            .collect();
        for (peer, addr) in late {
            self.end_attempt(peer, addr, out);
        }
    }

    // --- State machine ------------------------------------------------------------------------

    /// Gives an event to the state machine and translates its actions.
    fn feed(&mut self, event: GwEvent<'_>, out: &mut Vec<Action>) {
        let mut actions = Vec::new();
        // Results that need no request.
        let mut answers = Vec::new();
        self.gateway.handle(self.now, event, &mut actions);
        loop {
            for a in actions.drain(..) {
                if let Some(answer) = self.translate(a, out) {
                    answers.push(answer);
                }
            }
            let Some((id, result)) = answers.pop() else {
                return;
            };
            let event = GwEvent::Net { id, result };
            self.gateway.handle(self.now, event, &mut actions);
        }
    }

    fn translate(&mut self, a: GwAction, out: &mut Vec<Action>) -> Option<(RequestId, NetResult)> {
        match a {
            GwAction::Connect { addr } => {
                let until = self.now.plus(CONNECT_TIMEOUT);
                if let Some((peer, p)) = self.peers.by_addr(addr) {
                    p.link = Link::Connecting(until);
                    let (service_uuid, characteristic_uuid) = self.discovery.gatt();
                    out.push(Action::Connect {
                        peer: peer.clone(),
                        service_uuid,
                        characteristic_uuid,
                    });
                    self.guard.session_started(self.now);
                    self.save_guard();
                }
            }
            GwAction::Write { conn, frame } => {
                if let Some((peer, _)) = self.peers.by_conn(conn) {
                    let peer = peer.clone();
                    self.acked |= matches!(Frame::parse(&frame), Ok(Frame::Ack { .. }));
                    out.push(Action::Write { peer, frame });
                }
                if self.acked {
                    self.mark_dirty();
                }
            }
            GwAction::Disconnect { conn } => {
                if let Some(peer) = self.close(conn) {
                    out.push(Action::Disconnect { peer });
                }
            }
            GwAction::Net { id, request } => return self.start_exchange(id, request, out),
        }
        None
    }

    // --- Requests to servers ------------------------------------------------------------------

    /// Returns the result if the request does not run.
    fn start_exchange(
        &mut self,
        request: RequestId,
        net: NetRequest,
        out: &mut Vec<Action>,
    ) -> Option<(RequestId, NetResult)> {
        let refuse = |e| Some((request, Err(e)));
        let left = self.before_suspend(HTTP_MARGIN).map(|t| t.since(self.now));
        let timeout = left.map_or(HTTP_TIMEOUT, |t| t.min(HTTP_TIMEOUT));
        let Some((kind, mut http)) = http::request(&net, timeout.0 as u32) else {
            return refuse(NetError::Failed);
        };
        let bytes = http::request_bytes(&http);
        let sent = bytes + CONNECTION_BYTES;
        let reserved = match self.phone.network {
            NetworkState::Metered => match self.fit_metered(kind, &mut http, sent) {
                Some(n) => n,
                None => return refuse(NetError::Offline),
            },
            _ => 0,
        };
        let (name, uplinks, items) = match &net {
            NetRequest::Consent { name } => {
                // The limits for the checks must survive the end of the process.
                if self.save_failed {
                    return refuse(NetError::Offline);
                }
                let checks = self.exchanges.values().filter(|x| x.kind == Kind::Consent);
                match self.guard.check(name, checks.count(), self.now) {
                    Check::Run => self.save_guard(),
                    Check::Failed => return refuse(NetError::Failed),
                    Check::Later => return refuse(NetError::Offline),
                }
                (name.clone(), 0, 0)
            }
            NetRequest::Sync { name, body } => {
                // The state machine knows the waits since its start only.
                if let Some(w) = self.guard.sync_wait(name, self.now) {
                    let rest = w.until.since(self.now).0.div_ceil(1000);
                    let retry_after_s = u32::try_from(rest).ok();
                    return refuse(match w.overloaded {
                        true => NetError::Overloaded { retry_after_s },
                        // A new network ends this wait in the state machine, too.
                        false => NetError::Failed,
                    });
                }
                let uplinks = body.uplinks.len();
                (name.clone(), uplinks as u64, uplinks + body.sightings.len())
            }
            NetRequest::BlobMap { .. } | NetRequest::BlobData { .. } => {
                return refuse(NetError::Failed)
            }
        };
        self.totals.requests += 1;
        self.totals.bytes_sent += bytes;
        if reserved > 0 {
            self.totals.bytes_metered += bytes;
            self.metered_bytes += reserved;
            // The save comes before the request, so the count survives the end of the process.
            self.mark_dirty();
            self.save_now = true;
        }
        self.next_exchange += 1;
        self.exchanges.insert(
            self.next_exchange,
            Exchange {
                request,
                kind,
                name,
                uplinks,
                items,
                max: http.max_response_bytes,
                sent,
                reserved,
                day: self.metered_day,
                deadline: self.now.plus(HTTP_LOST),
            },
        );
        out.push(Action::Http {
            id: self.next_exchange,
            request: http,
        });
        None
    }

    fn on_http(&mut self, id: u64, result: HttpResult, received: u64, out: &mut Vec<Action>) {
        let Some(x) = self.exchanges.remove(&id) else {
            return;
        };
        // The core does not rely on the adapter for the lower bound.
        let received = match &result {
            HttpResult::Response { body, .. } => received.max(body.len() as u64),
            _ => received,
        };
        self.totals.bytes_received += received;
        if x.reserved > 0 {
            self.totals.bytes_metered += received;
            // At 00:00 UTC the count started again, without the reserved bytes.
            if x.day == self.metered_day {
                self.metered_bytes = self.metered_bytes.saturating_sub(x.reserved);
            }
            let used = x.sent + received;
            self.metered_bytes += match result {
                HttpResult::Failed => used.max(x.reserved),
                _ => used,
            };
            self.mark_dirty();
        }
        let result = http::result(x.kind, x.max, result);
        match &result {
            Ok(NetResponse::Sync(r)) => {
                self.guard.sync_passed(&x.name);
                self.totals.uplinks_forwarded += x.uplinks;
                self.totals.downlinks_received += r.downlinks.len() as u64;
                self.totals.last_sync_unix_s = Some(self.unix_s);
                if x.uplinks > 0 {
                    self.record_carried(x.name.clone());
                }
                if x.uplinks > 0 || !r.downlinks.is_empty() {
                    self.mark_dirty();
                }
            }
            Ok(NetResponse::Consent(c)) if c.accepts(&x.name) => {
                self.guard.check_passed(&x.name);
                self.mark_dirty();
            }
            other => {
                self.totals.failed_requests += 1;
                self.mark_dirty();
                // The state machine has the same rule: without Internet access the check says
                // nothing about the name.
                let offline = *other == Err(NetError::Offline) || !self.online;
                match x.kind {
                    Kind::Consent if other.is_err() && offline => {}
                    Kind::Consent => {
                        self.guard.check_failed(&x.name, self.now);
                        self.save_guard();
                    }
                    Kind::Sync => self.sync_failed(&x, other.as_ref().err()),
                }
            }
        }
        let id = x.request;
        self.feed(GwEvent::Net { id, result }, out);
    }

    /// The adapter gave no result. The state machine counts a failure at the same time.
    fn end_lost_exchanges(&mut self) {
        let now = self.now;
        let lost: Vec<_> = self
            .exchanges
            .iter()
            .filter(|(_, x)| now.reached(x.deadline))
            .map(|(id, _)| *id)
            .collect();
        for id in lost {
            let x = self.exchanges.remove(&id);
            if let Some(x) = x.filter(|x| x.kind == Kind::Sync) {
                self.sync_failed(&x, None);
            }
        }
    }

    /// Records the wait that the state machine begins after this result.
    fn sync_failed(&mut self, x: &Exchange, error: Option<&NetError>) {
        let asked = match error {
            // The state machine sends the items again in other requests.
            Some(NetError::Rejected) => return,
            Some(NetError::TooLarge) if x.items > 1 => return,
            Some(NetError::Overloaded { retry_after_s }) => Some(*retry_after_s),
            _ => None,
        };
        self.guard.sync_failed(&x.name, asked, self.now);
        // A process that ends within the next seconds must not lose the wait.
        self.mark_dirty();
        self.save_now = true;
    }

    // --- Saved state --------------------------------------------------------------------------

    /// Starts an empty state machine. The adapter can still work for the old one: the table of
    /// exchanges no longer has these numbers.
    fn replace_gateway(&mut self) {
        self.gateway = Gateway::new(config(&self.options, &self.limits), Rng::new());
        self.exchanges.clear();
        self.online = false;
        self.position_until = None;
    }

    fn record_carried(&mut self, name: ServerName) {
        self.carried.retain(|(n, _)| *n != name);
        self.carried.insert(0, (name, self.unix_s / DAY_S));
        self.carried.truncate(CARRIED_MAX);
    }

    /// Removes the names that are too old. Returns true if one was.
    fn forget_carried(&mut self) -> bool {
        let (today, before) = (self.unix_s / DAY_S, self.carried.len());
        // The age of an entry is not known if the wall clock moved back.
        let age = |day: u64| today.checked_sub(day);
        self.carried
            .retain(|(_, day)| age(*day).is_some_and(|d| d < CARRIED_DAYS));
        self.carried.len() != before
    }

    /// The time at which the first entry of the saved state expires.
    fn first_expiry(&self, cache: &Snapshot) -> Option<Instant> {
        let first = self.carried.iter().map(|(_, day)| *day).min();
        let names = first.map(|day| {
            let end = (day + CARRIED_DAYS) * DAY_S;
            self.now
                .plus(Duration::from_secs(end.saturating_sub(self.unix_s)))
        });
        earliest(first_expiry(cache, self.now), names)
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.changed = true;
    }

    /// The guard changed. The system can start the app again every few seconds, so the save does not
    /// wait. A file that is not writable gets one attempt every `SAVE_DELAY` only.
    fn save_guard(&mut self) {
        self.mark_dirty();
        self.save_now |= !self.save_failed;
    }

    /// No session, no request, and nothing that starts within the next seconds.
    fn is_quiet(&self) -> bool {
        let soon = self.now.plus(LAST_REQUEST);
        self.peers.linked().next().is_none()
            && self.exchanges.is_empty()
            && !(self.online
                && self
                    .gateway
                    .next_deadline()
                    .is_some_and(|t| soon.reached(t)))
    }

    fn must_save(&mut self, quiet: bool) -> bool {
        let forced = std::mem::take(&mut self.save_now);
        if !self.dirty {
            return false;
        }
        let at = *self.save_at.get_or_insert(self.now.plus(SAVE_DELAY));
        let has_budget = self.suspend_at.is_some();
        forced
            || self.now.reached(at)
            || (!self.save_failed
                && (self.acked || has_budget && (quiet || self.is_late(LAST_SAVE))))
    }

    fn save(&mut self) -> Action {
        self.dirty = false;
        self.save_at = None;
        self.limits_unsaved = false;
        self.save_unconfirmed = self.save_failed;
        let cache = self.gateway.snapshot(self.now);
        self.forget_carried();
        self.purge_at = self.first_expiry(&cache);
        Action::Save {
            state: self.encode(cache),
        }
    }

    fn encode(&self, cache: Snapshot) -> Vec<u8> {
        let s = Saved {
            unix_s: self.unix_s,
            limits: self.limits.clone(),
            cache,
            guard: self.guard.clone(),
            totals: self.totals.clone(),
            metered_day: self.metered_day,
            metered_bytes: self.metered_bytes,
            carried: self.carried.clone(),
        };
        saved::encode(&s, self.now)
    }

    #[cfg(test)]
    pub fn peers_mut(&mut self) -> &mut Peers {
        &mut self.peers
    }

    #[cfg(test)]
    pub fn check_invariants(&self) {
        assert!(self.peers.len() <= crate::peers::PEERS_MAX);
        assert!(self.peers.linked().count() <= self.gateway.config().max_connections);
        assert!(self.online == self.may_send() && self.online == self.present().forwarding);
    }
}

impl Step {
    fn empty() -> Step {
        Step {
            actions: Vec::new(),
            wake_at_mono_ms: None,
            status_changed: false,
            idle: true,
        }
    }
}

/// ATT permits 23 to 517.
fn permitted_mtu(m: u16) -> u16 {
    m.clamp(courier_core::consts::ATT_MTU_MIN, 517)
}

/// Degrees to the unit of spec 6.3, 1e-4 degrees. `None`: the position is too old or no position.
fn fix(p: types::Position) -> Option<Fix> {
    let age = Duration(u64::from(p.age_ms));
    let valid = p.latitude.abs() <= 90.0 && p.longitude.abs() <= 180.0 && age <= LOCATION_MAX_AGE;
    valid.then(|| Fix {
        location: Location {
            lat: (p.latitude * 1e4).round() as i32,
            lon: (p.longitude * 1e4).round() as i32,
            accuracy: p.accuracy_m,
        },
        age,
    })
}
