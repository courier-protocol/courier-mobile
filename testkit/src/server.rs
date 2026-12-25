use crate::device::SimDevice;
use courier_core::cbor::{HomeRecord, ServerName};
use courier_core::coap::CODE_POST;
use courier_core::consts::{WELL_KNOWN_PATH_TBD, WELL_KNOWN_SYNC_PATH_TBD};
use courier_core::sync::{Consent, SyncRequest};
use courier_core::time::Instant;
use courier_mobile_core::{HttpMethod, HttpRequest, HttpResult};
use courier_net::server::Service;
use courier_security::cred::{StaticKey, CRED_MAX};
use courier_server::{Config, DeviceId, Identity, SendOptions, Server, SyncReply};
use courier_sim::apps::{body, ServerApp, PATH_READ};
use courier_sim::{rng, SimRng};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The clock of the server has another origin than the clock of the devices.
const EPOCH_MS: u64 = 500_000 * 3_600_000;

struct Node {
    server: Server<SimRng>,
    app: ServerApp,
    requests: Vec<SyncRequest>,
    /// Clock of the last call, for the requests of [`crate::TlsServer`].
    last: (u64, std::time::Instant),
}

/// A server with its store in memory. It answers each uplink with `re:` and the payload.
#[derive(uniffi::Object)]
pub struct SimServer {
    node: Mutex<Node>,
}

fn at(now_ms: u64) -> Instant {
    Instant(EPOCH_MS + now_ms)
}

impl SimServer {
    fn node(&self) -> MutexGuard<'_, Node> {
        self.node.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn node_at(&self, now_ms: u64) -> MutexGuard<'_, Node> {
        let mut n = self.node();
        n.last = (now_ms, std::time::Instant::now());
        n
    }

    pub fn register(&self, credential: &[u8]) -> DeviceId {
        let mut n = self.node();
        n.server.add_device(credential).expect("a valid credential")
    }

    pub fn home(&self) -> HomeRecord {
        let n = self.node();
        let cred = &n.server.identity().cred_r;
        let mut cred_r = heapless::Vec::new();
        let _ = cred_r.push(heapless::Vec::from_slice(cred).expect("size"));
        HomeRecord {
            version: 1,
            name: n.server.config().name.clone(),
            cred_r,
        }
    }

    /// The sync requests that the server decoded.
    pub fn sync_requests(&self) -> Vec<SyncRequest> {
        self.node().requests.clone()
    }

    fn sync_at(&self, now_ms: u64, source: IpAddr, body: &[u8]) -> SyncReply {
        let mut n = self.node();
        n.requests.extend(SyncRequest::decode(body).ok());
        let n = &mut *n;
        n.server.sync(at(now_ms), source, body, &mut n.app)
    }
}

#[uniffi::export]
impl SimServer {
    #[uniffi::constructor]
    pub fn new(name: String, seed: u64) -> Arc<Self> {
        let name = ServerName::new(&name).expect("a valid server name");
        let mut r = rng(seed ^ 0x5eu64 << 56);
        let static_key = StaticKey::generate(&mut r);
        let mut cred_r = vec![0; CRED_MAX];
        let n = static_key
            .ccs(name.as_str(), &[1], &mut cred_r)
            .expect("the credential fits");
        cred_r.truncate(n);
        let identity = Identity { static_key, cred_r };
        let mut config = Config::new(name);
        // The default of 900 s is the time after which a device changes its EID. A shorter
        // interval shows more of the traffic.
        config.sighting_interval_s = 60;
        let node = Node {
            server: Server::new(config, identity, r),
            app: ServerApp::default(),
            requests: Vec::new(),
            last: (0, std::time::Instant::now()),
        };
        let node = Mutex::new(node);
        Arc::new(SimServer { node })
    }

    /// Answers one exchange without a network.
    pub fn exchange(&self, now_ms: u64, request: HttpRequest) -> HttpResult {
        drop(self.node_at(now_ms));
        let response = |status, body| HttpResult::Response {
            status,
            content_type: Some("application/cbor".into()),
            retry_after: None,
            body,
        };
        match (request.method, request.path.as_str()) {
            (HttpMethod::Get, WELL_KNOWN_PATH_TBD) => {
                let c = Service::consent(self);
                response(200, c.encode().expect("own encoding"))
            }
            (HttpMethod::Post, WELL_KNOWN_SYNC_PATH_TBD) => {
                let source = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7));
                match self.sync_at(now_ms, source, &request.body) {
                    SyncReply::Ok(r) => response(200, r.encode().expect("own encoding")),
                    SyncReply::Rejected => response(400, vec![]),
                    SyncReply::TooLarge => response(413, vec![]),
                    SyncReply::Overloaded { retry_after_s } => HttpResult::Response {
                        status: 503,
                        content_type: None,
                        retry_after: Some(retry_after_s.to_string()),
                        body: vec![],
                    },
                }
            }
            _ => response(404, vec![]),
        }
    }

    /// Payloads of all uplinks that the server verified, in their order.
    pub fn received(&self) -> Vec<Vec<u8>> {
        let n = self.node();
        n.app.uplinks.iter().map(|(_, p)| p.clone()).collect()
    }

    /// The application sends a request to a device. `false`: the server has no context for it
    /// yet.
    pub fn downlink(&self, now_ms: u64, device: Arc<SimDevice>, payload: Vec<u8>) -> bool {
        let id = self.register(&device.credential());
        let mut n = self.node_at(now_ms);
        let b = body(PATH_READ, &payload);
        let o = SendOptions::default();
        n.server
            .send_request(at(now_ms), &id, CODE_POST, &b, o)
            .is_ok()
    }
}

/// Registers the device on the server and gives the server to the device.
#[uniffi::export]
pub fn pair(device: Arc<SimDevice>, server: Arc<SimServer>, now_ms: u64) {
    drop(server.node_at(now_ms));
    server.register(&device.credential());
    device.bind(now_ms, &server.home());
}

/// The front end of `courier-net` for the HTTPS server. The time continues from the last call.
impl Service for SimServer {
    fn consent(&self) -> Consent {
        self.node().server.consent()
    }
    fn sync(&self, source: IpAddr, body: &[u8]) -> SyncReply {
        let (ms, since) = self.node().last;
        self.sync_at(ms + since.elapsed().as_millis() as u64, source, body)
    }
    fn sync_body_max(&self) -> usize {
        courier_core::consts::SYNC_BODY_MIN_ACCEPTED
    }
    fn blob_map(&self, _: &[u8; 16]) -> Option<Vec<u8>> {
        None
    }
    fn blob_data(&self, _: &[u8; 16], _: usize, _: usize) -> Option<(usize, Vec<u8>)> {
        None
    }
}
