//! A phone on simulated time. It executes the actions of the core on simulated devices and
//! servers, as an adapter does it. No test sleeps.

use crate::device::{DeviceOutput, SimDevice};
use crate::server::{pair, SimServer};
use courier_mobile_core::*;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Name of the server that [`World::new`] creates.
pub const NAME: &str = "iot.example.com";
/// Wall clock at the start: 2027-01-15 08:00 UTC.
pub const START_UNIX_S: u64 = 1_800_000_000;
const START_MS: u64 = 1_000_000;

const CONNECT_MS: u64 = 120;
const FRAME_MS: u64 = 10;
const NET_MS: u64 = 60;
const POSITION_MS: u64 = 1_000;
const ATT_MTU: u16 = 185;
/// Time from the end of the process to the next start.
const RESTART_MS: u64 = 3_000;

type Hook = Box<dyn FnMut(&HttpRequest) -> Option<HttpResult>>;

enum Ev {
    Advertise(usize),
    /// The number of the process that waits for the result.
    Ready(u32, String),
    ToPhone(u64, Vec<u8>),
    ToDevice(u64, Vec<u8>),
    /// The device ended the connection.
    Down(u64),
    Request(u32, u64, HttpRequest),
    Reply(u32, u64, HttpResult),
    Position(u32, Option<Position>),
    Restart,
}

struct Link {
    peer: String,
    dev: usize,
}

pub struct World {
    pub now: u64,
    /// Difference between the wall clock and its value at the start, for tests that change it.
    pub clock_change_s: i64,
    pub options: Options,
    pub phone: PhoneState,
    pub core: Option<Arc<GatewayCore>>,
    /// Content of the state file.
    pub file: Option<Vec<u8>>,
    pub devices: Vec<Arc<SimDevice>>,
    pub servers: BTreeMap<String, Arc<SimServer>>,
    /// All actions with their times.
    pub log: Vec<(u64, Action)>,
    /// The last step of the core.
    pub step: Option<Step>,
    /// Devices in range.
    pub in_range: bool,
    /// Answers a request in place of the server.
    pub on_request: Option<Hook>,
    /// Connection attempts give no result.
    pub connect_hangs: bool,
    /// Requests give no result.
    pub server_hangs: bool,
    /// The state file is not writable.
    pub save_fails: bool,
    /// The answer of the app to a request for a position, 1 s later. `None`: it gives no answer.
    pub position: Option<Option<Position>>,

    /// The process ends at this point. A point is before each call of the core and before each
    /// action.
    pub kill_at: Option<usize>,
    /// Number of points until now.
    pub points: usize,
    process: u32,
    queue: BTreeMap<(u64, u64), Ev>,
    seq: u64,
    links: BTreeMap<u64, Link>,
    plan: Option<ScanPlan>,
    wake: Option<u64>,
}

impl World {
    /// A phone with a gateway that is off, one server and no device.
    pub fn new() -> World {
        let mut w = World {
            now: START_MS,
            clock_change_s: 0,
            options: Options {
                platform: Platform::Ios,
                discovery: DiscoveryFormat::ProfileL,
                allow_private_addresses: false,
            },
            phone: PhoneState {
                bluetooth: BluetoothState::Ready,
                network: NetworkState::Unmetered,
                battery_percent: Some(80),
                charging: false,
                power_saver: false,
                app: AppState::Foreground,
                run_time_left_ms: None,
            },
            core: None,
            file: None,
            devices: Vec::new(),
            servers: BTreeMap::new(),
            log: Vec::new(),
            step: None,
            in_range: true,
            on_request: None,
            connect_hangs: false,
            server_hangs: false,
            save_fails: false,
            position: None,
            kill_at: None,
            points: 0,
            process: 0,
            queue: BTreeMap::new(),
            seq: 0,
            links: BTreeMap::new(),
            plan: None,
            wake: None,
        };
        w.add_server(NAME);
        w.start();
        w
    }

    /// A gateway that is on, and one device of the server.
    pub fn running() -> World {
        let mut w = World::new();
        w.limits(|l| l.enabled = true);
        w.add_device(NAME);
        w
    }

    pub fn add_server(&mut self, name: &str) {
        let s = SimServer::new(name.into(), self.servers.len() as u64);
        self.servers.insert(name.into(), s);
    }

    pub fn add_device(&mut self, server: &str) -> usize {
        let i = self.devices.len();
        let d = SimDevice::new(i as u64, self.now);
        pair(d.clone(), self.servers[server].clone(), self.now);
        self.devices.push(d);
        self.push(1, Ev::Advertise(i));
        i
    }

    pub fn server(&self) -> &Arc<SimServer> {
        &self.servers[NAME]
    }

    pub fn time(&self) -> Timestamp {
        let s = START_UNIX_S + (self.now - START_MS) / 1000;
        Timestamp {
            mono_ms: self.now,
            unix_s: s.saturating_add_signed(self.clock_change_s),
        }
    }

    pub fn status(&self) -> Status {
        let core = self.core.as_ref().expect("the process runs");
        core.status(self.time())
    }

    // --- Process ------------------------------------------------------------------------------

    /// Starts the process: the core from the file, then the state of the phone.
    pub fn start(&mut self) {
        self.process += 1;
        let c = GatewayCore::new(self.options.clone(), self.file.clone(), self.time());
        self.core = Some(c);
        let state = self.phone.clone();
        self.event(Event::Phone { state });
    }

    /// The system ends the process. The file stays. Requests that left the phone reach their
    /// server.
    pub fn kill(&mut self) {
        self.core = None;
        self.plan = None;
        self.wake = None;
        for (_, l) in std::mem::take(&mut self.links) {
            self.devices[l.dev].disconnected(self.now);
        }
    }

    pub fn restart(&mut self) {
        self.kill();
        self.start();
    }

    fn point(&mut self) -> bool {
        self.points += 1;
        if self.kill_at != Some(self.points) {
            return self.core.is_some();
        }
        self.kill();
        self.push(RESTART_MS, Ev::Restart);
        false
    }

    // --- Calls of the core --------------------------------------------------------------------

    pub fn event(&mut self, event: Event) {
        if self.point() {
            let c = self.core.clone().expect("the process runs");
            self.execute(c.handle(self.time(), event));
        }
    }

    pub fn limits(&mut self, f: impl FnOnce(&mut Limits)) {
        let c = self.core.clone().expect("the process runs");
        let mut l = c.limits();
        f(&mut l);
        self.execute(c.set_limits(self.time(), l));
    }

    pub fn erase(&mut self) {
        let c = self.core.clone().expect("the process runs");
        self.execute(c.erase(self.time()));
    }

    pub fn phone(&mut self, f: impl FnOnce(&mut PhoneState)) {
        f(&mut self.phone);
        let state = self.phone.clone();
        self.event(Event::Phone { state });
    }

    fn execute(&mut self, step: Step) {
        assert!(step.wake_at_mono_ms.is_none_or(|t| t > self.now));
        self.wake = step.wake_at_mono_ms;
        self.step = Some(step.clone());
        let mut written = Vec::new();
        let mut failed = false;
        let mut not_sent = Vec::new();
        for a in step.actions {
            if !self.point() {
                return;
            }
            self.log.push((self.now, a.clone()));
            match a {
                Action::Scan { plan } => self.plan = plan,
                // The rule of the adapters after a save that failed (docs/design.md, 3.10).
                Action::Write { .. } | Action::Connect { .. } if failed => {
                    self.log.pop();
                }
                Action::Http { id, .. } if failed => {
                    self.log.pop();
                    not_sent.push(id);
                }
                Action::Connect { peer, .. } => {
                    if !self.connect_hangs {
                        self.push(CONNECT_MS, Ev::Ready(self.process, peer));
                    }
                }
                Action::Save { .. } if self.save_fails => failed = true,
                Action::Write { peer, frame } => {
                    if let Some(id) = self.link(&peer) {
                        self.push(FRAME_MS, Ev::ToDevice(id, frame));
                        written.push(peer);
                    }
                }
                Action::Disconnect { peer } => {
                    if let Some(id) = self.link(&peer) {
                        // The frames that the phone wrote before go out first.
                        let now = self.now;
                        self.deliver_writes(id);
                        if let Some(l) = self.links.remove(&id) {
                            self.devices[l.dev].disconnected(now);
                        }
                    }
                }
                Action::Http { id, request } => {
                    self.push(NET_MS, Ev::Request(self.process, id, request));
                }
                Action::Save { state } => self.file = (!state.is_empty()).then_some(state),
                Action::RequestPosition => {
                    if let Some(p) = self.position {
                        self.push(POSITION_MS, Ev::Position(self.process, p));
                    }
                }
            }
        }
        if failed && self.core.is_some() {
            self.event(Event::SaveFailed);
        }
        for id in not_sent {
            if self.core.is_some() {
                self.event(Event::Http {
                    id,
                    result: HttpResult::Offline,
                    received_bytes: 0,
                });
            }
        }
        written.dedup();
        for peer in written {
            if self.core.is_some() {
                self.event(Event::WritesDone { peer });
            }
        }
    }

    fn link(&self, peer: &str) -> Option<u64> {
        let l = self.links.iter().find(|(_, l)| l.peer == peer);
        l.map(|(id, _)| *id)
    }

    fn deliver_writes(&mut self, link: u64) {
        let of_link = |e: &Ev| matches!(e, Ev::ToDevice(l, _) if *l == link);
        let keys: Vec<_> = self
            .queue
            .iter()
            .filter(|(_, e)| of_link(e))
            .map(|(k, _)| *k)
            .collect();
        for k in keys {
            if let Some(Ev::ToDevice(_, frame)) = self.queue.remove(&k) {
                let dev = self.links[&link].dev;
                self.devices[dev].write(self.now, frame);
            }
        }
    }

    // --- Time ---------------------------------------------------------------------------------

    fn push(&mut self, after: u64, e: Ev) {
        self.seq += 1;
        self.queue.insert((self.now + after, self.seq), e);
    }

    pub fn run(&mut self, ms: u64) {
        self.run_until(ms, |_| false);
    }

    /// Runs until `f` is true, for at most `ms`. Returns `false` at the limit.
    pub fn run_until(&mut self, ms: u64, f: impl Fn(&World) -> bool) -> bool {
        let end = self.now + ms;
        let mut same = 0;
        loop {
            if f(self) {
                return true;
            }
            let queue = self.queue.first_key_value().map(|((t, _), _)| *t);
            let device = self.devices.iter().filter_map(|d| d.next_deadline()).min();
            let next = [queue, device, self.wake].into_iter().flatten().min();
            let Some(t) = next.filter(|t| *t <= end) else {
                self.now = end;
                return false;
            };
            same = if t <= self.now { same + 1 } else { 0 };
            assert!(same < 10_000, "no progress at {}", self.now);
            self.now = self.now.max(t);
            let due = |t: Option<u64>| t.is_some_and(|t| t <= self.now);
            if due(queue) {
                let (_, e) = self.queue.pop_first().expect("an event");
                self.queued(e);
            } else if due(device) {
                let i = self.devices.iter().position(|d| due(d.next_deadline()));
                let i = i.expect("a device");
                let out = self.devices[i].tick(self.now);
                self.device_output(i, out);
            } else {
                self.wake = None;
                self.event(Event::Tick);
            }
        }
    }

    fn device_output(&mut self, dev: usize, out: DeviceOutput) {
        let id = self.links.iter().find(|(_, l)| l.dev == dev);
        let Some(id) = id.map(|(id, _)| *id) else {
            return;
        };
        for f in out.frames {
            self.push(FRAME_MS, Ev::ToPhone(id, f));
        }
        if out.disconnect {
            self.push(FRAME_MS + 1, Ev::Down(id));
        }
    }

    fn queued(&mut self, e: Ev) {
        let now = self.now;
        match e {
            Ev::Advertise(dev) => {
                let Some(a) = self.devices[dev].advertisement() else {
                    return self.push(1000, Ev::Advertise(dev));
                };
                self.push(u64::from(a.interval_ms).max(20), Ev::Advertise(dev));
                let visible = self.plan.as_ref().is_some_and(|p| {
                    let data = |d: &ServiceData| p.service_data_uuids.contains(&d.uuid);
                    a.service_data.iter().any(data)
                        || a.service_uuids.iter().any(|u| p.service_uuids.contains(u))
                });
                if visible && self.in_range {
                    self.event(Event::Discovered {
                        peer: a.peer,
                        service_uuids: a.service_uuids,
                        service_data: a.service_data,
                        rssi: Some(-70),
                        connectable: Some(a.connectable),
                    });
                }
            }
            Ev::Ready(process, peer) => {
                if process != self.process || self.core.is_none() {
                    return;
                }
                let mut found = None;
                for (i, d) in self.devices.iter().enumerate().filter(|_| self.in_range) {
                    if let Some(out) = d.connect(now, peer.clone(), ATT_MTU) {
                        found = Some((i, out));
                        break;
                    }
                }
                let Some((dev, out)) = found else {
                    return self.event(Event::ConnectFailed { peer });
                };
                self.seq += 1;
                let link = Link {
                    peer: peer.clone(),
                    dev,
                };
                self.links.insert(self.seq, link);
                self.device_output(dev, out);
                self.event(Event::Connected {
                    peer,
                    att_mtu: ATT_MTU,
                });
            }
            Ev::ToPhone(link, data) => {
                if let Some(l) = self.links.get(&link) {
                    let peer = l.peer.clone();
                    self.event(Event::Frame { peer, data });
                }
            }
            Ev::ToDevice(link, frame) => {
                if let Some(dev) = self.links.get(&link).map(|l| l.dev) {
                    let out = self.devices[dev].write(now, frame);
                    self.device_output(dev, out);
                }
            }
            Ev::Down(link) => {
                if let Some(l) = self.links.remove(&link) {
                    self.devices[l.dev].disconnected(now);
                    self.event(Event::Disconnected { peer: l.peer });
                }
            }
            Ev::Request(..) if self.server_hangs => {}
            Ev::Request(process, id, request) => {
                let special = self.on_request.as_mut().and_then(|f| f(&request));
                let result = match (special, self.servers.get(&request.host)) {
                    (Some(r), _) => r,
                    (None, Some(s)) => s.exchange(now, request),
                    (None, None) => HttpResult::NoConnection,
                };
                self.push(NET_MS, Ev::Reply(process, id, result));
            }
            Ev::Reply(process, id, result) => {
                if process == self.process && self.core.is_some() {
                    let received_bytes = received_bytes(&result);
                    self.event(Event::Http {
                        id,
                        result,
                        received_bytes,
                    });
                }
            }
            Ev::Position(process, position) => {
                if process == self.process && self.core.is_some() {
                    self.event(Event::Position { position });
                }
            }
            Ev::Restart => self.start(),
        }
    }

    // --- Questions of the tests ---------------------------------------------------------------

    pub fn count(&self, f: impl Fn(&Action) -> bool) -> usize {
        self.log.iter().filter(|(_, a)| f(a)).count()
    }
    pub fn connects(&self) -> usize {
        self.count(|a| matches!(a, Action::Connect { .. }))
    }
    pub fn requests(&self) -> usize {
        self.count(|a| matches!(a, Action::Http { .. }))
    }
    pub fn position_requests(&self) -> usize {
        self.count(|a| matches!(a, Action::RequestPosition))
    }
    pub fn uplink(&self, dev: usize, payload: &[u8]) {
        assert!(self.devices[dev].uplink(self.now, payload.to_vec()));
    }
    /// The device verified a response to this uplink.
    pub fn answered(&self, dev: usize, payload: &[u8]) -> bool {
        !self.devices[dev].responses(payload.to_vec()).is_empty()
    }
}

/// A usual size on the wire: the handshake with the certificates, the head and the body.
pub fn received_bytes(result: &HttpResult) -> u64 {
    match result {
        HttpResult::Response { body, .. } => 4_000 + body.len() as u64,
        _ => 0,
    }
}

impl Default for World {
    fn default() -> Self {
        World::new()
    }
}
