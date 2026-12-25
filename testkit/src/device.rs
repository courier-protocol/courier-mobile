use courier_core::cbor::HomeRecord;
use courier_core::coap::{Body, CODE_POST};
use courier_core::io::{Advertising, BlePeripheral};
use courier_core::time::Instant;
use courier_device::{BindingId, Config, Device, Event, Identity};
use courier_mobile_core::ServiceData;
use courier_security::cred::{StaticKey, CRED_MAX};
use courier_sim::apps::{body, DeviceApp};
use courier_sim::{rng, MemStorage, Outcome, SimRng};
use rand_core::RngCore;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct Radio {
    sets: Vec<Advertising>,
    address: u32,
    out: DeviceOutput,
}

impl BlePeripheral for Radio {
    type Error = ();
    fn advertise(&mut self, sets: &[Advertising]) -> Result<(), ()> {
        self.sets = sets.to_vec();
        Ok(())
    }
    fn rotate_address(&mut self) -> Result<(), ()> {
        self.address += 1;
        Ok(())
    }
    fn notify(&mut self, frame: &[u8]) -> Result<(), ()> {
        self.out.frames.push(frame.to_vec());
        Ok(())
    }
    fn disconnect(&mut self) -> Result<(), ()> {
        self.out.disconnect = true;
        Ok(())
    }
}

/// What the device did in one call.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct DeviceOutput {
    /// Notifications, in this order.
    pub frames: Vec<Vec<u8>>,
    /// The device ends the connection after the frames.
    pub disconnect: bool,
}

/// One advertisement in the form that a phone reports.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Advertisement {
    /// Changes with the Bluetooth address of the device.
    pub peer: String,
    pub service_uuids: Vec<String>,
    pub service_data: Vec<ServiceData>,
    pub connectable: bool,
    /// Time until the next one.
    pub interval_ms: u32,
}

struct Node {
    dev: Device<MemStorage, SimRng>,
    app: DeviceApp,
    radio: Radio,
    seed: u64,
    cred_i: Vec<u8>,
    booted: u64,
    turn: usize,
    connected: bool,
}

/// A device with its storage in memory. All times are milliseconds on one clock of the caller.
#[derive(uniffi::Object)]
pub struct SimDevice {
    node: Mutex<Node>,
}

impl SimDevice {
    fn node(&self) -> MutexGuard<'_, Node> {
        self.node.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn credential(&self) -> Vec<u8> {
        self.node().cred_i.clone()
    }

    pub fn bind(&self, now_ms: u64, home: &HomeRecord) {
        let mut n = self.node();
        let up = n.uptime(now_ms);
        n.dev.provision_binding(up, home).expect("a free binding");
        n.event(now_ms, Event::Tick);
    }
}

impl Node {
    fn uptime(&self, now_ms: u64) -> Instant {
        Instant(now_ms.saturating_sub(self.booted))
    }
    fn event(&mut self, now_ms: u64, e: Event<'_>) -> DeviceOutput {
        let up = self.uptime(now_ms);
        self.dev.handle(up, e, &mut self.radio, &mut self.app);
        std::mem::take(&mut self.radio.out)
    }
    fn peer(&self) -> String {
        let id = self.seed as u16;
        format!("00000000-0000-4000-8000-{id:04x}{:08x}", self.radio.address)
    }
}

/// Splits advertising data into the parts that a phone reports.
fn split(ad: &[u8]) -> (Vec<String>, Vec<ServiceData>) {
    let uuid = |le: &[u8]| {
        let h: String = le.iter().rev().map(|b| format!("{b:02x}")).collect();
        let p = |a, b| &h[a..b];
        format!(
            "{}-{}-{}-{}-{}",
            p(0, 8),
            p(8, 12),
            p(12, 16),
            p(16, 20),
            p(20, 32)
        )
    };
    let (mut uuids, mut data) = (Vec::new(), Vec::new());
    let mut rest = ad;
    while let [len, tail @ ..] = rest {
        let Some((field, next)) = tail.split_at_checked(*len as usize) else {
            break;
        };
        rest = next;
        match field {
            [0x06 | 0x07, list @ ..] => {
                uuids.extend(list.as_chunks::<16>().0.iter().map(|u| uuid(u)))
            }
            [0x21, d @ ..] if d.len() >= 16 => data.push(ServiceData {
                uuid: uuid(&d[..16]),
                data: d[16..].to_vec(),
            }),
            _ => {}
        }
    }
    (uuids, data)
}

#[uniffi::export]
impl SimDevice {
    /// A device with an identity from `seed` and without a server. See [`crate::pair`].
    #[uniffi::constructor]
    pub fn new(seed: u64, now_ms: u64) -> Arc<Self> {
        let mut r = rng(seed ^ 0xdeu64 << 56);
        let static_key = StaticKey::generate(&mut r);
        let mut kid = [0u8; 8];
        r.fill_bytes(&mut kid);
        let mut cred_i = vec![0; CRED_MAX];
        let n = static_key
            .ccs("device", &kid, &mut cred_i)
            .expect("the credential fits");
        cred_i.truncate(n);
        let identity = Identity {
            static_key,
            cred_i: heapless::Vec::from_slice(&cred_i).expect("the credential fits"),
            claim_code_hash: [0; 32],
            claim_permission: false,
        };
        let mut dev = Device::new(Config::default(), MemStorage::new(), r);
        dev.provision_identity(&identity).expect("empty storage");
        let mut node = Node {
            dev,
            app: DeviceApp::default(),
            radio: Radio::default(),
            seed,
            cred_i,
            booted: now_ms,
            turn: 0,
            connected: false,
        };
        node.event(now_ms, Event::Boot);
        let node = Mutex::new(node);
        Arc::new(SimDevice { node })
    }

    /// The application of the device sends a request. `false`: the queue is full.
    pub fn uplink(&self, now_ms: u64, payload: Vec<u8>) -> bool {
        let mut n = self.node();
        let b = body("m", &payload);
        let b = Body::parse(&b).expect("own encoding");
        let up = n.uptime(now_ms);
        let Ok(id) = n.dev.send(up, BindingId(0), CODE_POST, &b, None) else {
            return false;
        };
        n.app.sent.insert(id, payload);
        n.event(now_ms, Event::Tick);
        true
    }

    /// The next advertisement, or `None` if the device does not advertise.
    pub fn advertisement(&self) -> Option<Advertisement> {
        let mut n = self.node();
        n.turn += 1;
        let set = *n.radio.sets.get(n.turn % n.radio.sets.len().max(1))?;
        let (service_uuids, service_data) = split(&set.data[..set.len as usize]);
        Some(Advertisement {
            peer: n.peer(),
            service_uuids,
            service_data,
            connectable: set.connectable,
            interval_ms: set.interval_us / 1000,
        })
    }

    /// A phone connects and enables notifications. `None`: the connection fails.
    pub fn connect(&self, now_ms: u64, peer: String, att_mtu: u16) -> Option<DeviceOutput> {
        let mut n = self.node();
        let open = n.radio.sets.iter().any(|s| s.connectable);
        if n.connected || !open || peer != n.peer() {
            return None;
        }
        n.connected = true;
        let mut out = n.event(now_ms, Event::Connected);
        let more = n.event(now_ms, Event::NotificationsEnabled { att_mtu });
        out.frames.extend(more.frames);
        out.disconnect |= more.disconnect;
        Some(out)
    }

    /// The phone wrote one frame.
    pub fn write(&self, now_ms: u64, frame: Vec<u8>) -> DeviceOutput {
        let mut n = self.node();
        if !n.connected {
            return DeviceOutput::default();
        }
        n.event(now_ms, Event::Frame(&frame))
    }

    /// The connection ended, by the phone or after [`DeviceOutput::disconnect`].
    pub fn disconnected(&self, now_ms: u64) {
        let mut n = self.node();
        if std::mem::take(&mut n.connected) {
            n.event(now_ms, Event::Disconnected);
        }
    }

    /// Call it at the time of [`SimDevice::next_deadline`].
    pub fn tick(&self, now_ms: u64) -> DeviceOutput {
        self.node().event(now_ms, Event::Tick)
    }

    pub fn next_deadline(&self) -> Option<u64> {
        let n = self.node();
        n.dev.next_deadline().map(|t| n.booted + t.0)
    }

    /// Payloads of the verified responses to this uplink. The server answers with `re:` and the
    /// payload.
    pub fn responses(&self, payload: Vec<u8>) -> Vec<Vec<u8>> {
        let n = self.node();
        let of_payload = n.app.results.iter().filter(|(p, _)| *p == payload);
        of_payload
            .filter_map(|(_, r)| match r {
                Outcome::Response(_, body) => Some(body.clone()),
                _ => None,
            })
            .collect()
    }

    /// Payloads of the requests of the server that the device executed.
    pub fn executed(&self) -> Vec<Vec<u8>> {
        let n = self.node();
        n.app.executed.iter().map(|(_, p)| p.clone()).collect()
    }
}
