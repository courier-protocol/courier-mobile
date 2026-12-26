//! The HTTP/1.1 codec of the core over a real TLS connection on the loopback interface. The
//! client here stands for the transport of the iOS adapter.

use courier_mobile_core::*;
use courier_mobile_testkit::*;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn connection(server: &TlsServer, name: &str) -> rustls::ClientConnection {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(server.ca_certificate().into()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = name.to_string().try_into().unwrap();
    rustls::ClientConnection::new(Arc::new(config), name).unwrap()
}

fn exchange(server: &TlsServer, r: &HttpRequest) -> HttpResult {
    let mut tls = connection(server, &r.host);
    let mut tcp = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    while tls.is_handshaking() {
        if tls.complete_io(&mut tcp).is_err() {
            return HttpResult::NoConnection;
        }
    }
    let mut stream = rustls::Stream::new(&mut tls, &mut tcp);
    stream.write_all(&http1_encode(r.clone())).unwrap();
    let mut received = Vec::new();
    let mut part = [0; 1500];
    loop {
        let closed = match stream.read(&mut part) {
            Ok(0) => true,
            Ok(n) => {
                received.extend(&part[..n]);
                false
            }
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => true,
            Err(e) => panic!("{e}"),
        };
        match http1_decode(received.clone(), closed, r.max_response_bytes) {
            Http1Decoded::More => assert!(!closed),
            Http1Decoded::Done { result } => return result,
        }
    }
}

fn consent_request() -> HttpRequest {
    HttpRequest {
        host: NAME.into(),
        method: HttpMethod::Get,
        path: "/.well-known/courier".into(),
        headers: vec![],
        body: vec![],
        max_response_bytes: 4096,
        max_received_bytes: 65_536,
        timeout_ms: 10_000,
    }
}

fn status(r: HttpResult) -> Option<u16> {
    match r {
        HttpResult::Response { status, .. } => Some(status),
        _ => None,
    }
}

#[test]
fn modes_of_the_server() {
    let serve = |name: &str, mode| {
        let s = SimServer::new(NAME.into(), 1);
        exchange(&TlsServer::new(s, name.into(), mode), &consent_request())
    };
    assert_eq!(status(serve(NAME, ServerMode::Courier)), Some(200));
    assert_eq!(status(serve(NAME, ServerMode::Redirect)), Some(302));
    assert_eq!(serve(NAME, ServerMode::LargeBody), HttpResult::Failed);
    assert_eq!(serve(NAME, ServerMode::Tls12), HttpResult::NoConnection);
    assert_eq!(status(serve(NAME, ServerMode::SmallRecords)), Some(200));
    assert_eq!(serve(NAME, ServerMode::EndlessInterim), HttpResult::Failed);
    let other = serve("other.example.com", ServerMode::Courier);
    assert_eq!(other, HttpResult::NoConnection);
}

/// Device, core, HTTPS, server and back, in real time. The handshake of the first contact and
/// the response of the server need two sessions, and the hold-down between them is 60 s, so the
/// clock of the phone and of the device jumps over this time.
#[test]
fn uplink_over_https() {
    let server = SimServer::new(NAME.into(), 1);
    let https = TlsServer::new(server.clone(), NAME.into(), ServerMode::Courier);
    let start = Instant::now();
    let mut skipped = 0;
    let now = |skipped: u64| 1_000_000 + skipped + start.elapsed().as_millis() as u64;
    let time = |mono_ms: u64| Timestamp {
        mono_ms,
        unix_s: START_UNIX_S + mono_ms / 1000,
    };
    let device = SimDevice::new(1, now(0));
    pair(device.clone(), server.clone(), now(0));
    assert!(device.uplink(now(0), b"over tls".to_vec()));

    let options = Options {
        platform: Platform::Ios,
        discovery: DiscoveryFormat::ProfileL,
        allow_private_addresses: true,
    };
    let core = GatewayCore::new(options, None, time(now(0)));
    let mut limits = default_limits();
    limits.enabled = true;
    core.set_limits(time(now(0)), limits);
    let state = PhoneState {
        bluetooth: BluetoothState::Ready,
        network: NetworkState::Unmetered,
        battery_percent: None,
        charging: false,
        power_saver: false,
        app: AppState::Foreground,
        run_time_left_ms: None,
    };
    let mut events = std::collections::VecDeque::from([Event::Phone { state }]);
    let mut connected = None;
    let mut exchanges = 0;
    let answered = || !device.responses(b"over tls".to_vec()).is_empty();
    while !answered() {
        assert!(start.elapsed() < Duration::from_secs(60));
        let t = now(skipped);
        let event = events.pop_front().unwrap_or(Event::Tick);
        for a in core.handle(time(t), event).actions {
            let mut out = DeviceOutput::default();
            let mut of = connected.clone();
            match a {
                Action::Connect { peer, .. } => {
                    match device.connect(t, peer.clone(), 185) {
                        Some(o) => {
                            out = o;
                            connected = Some(peer.clone());
                            of = connected.clone();
                            let att_mtu = 185;
                            events.push_back(Event::Connected { peer, att_mtu });
                        }
                        None => events.push_back(Event::ConnectFailed { peer }),
                    };
                }
                Action::Write { frame, .. } => out = device.write(t, frame),
                Action::Disconnect { .. } => {
                    device.disconnected(t);
                    connected = None;
                }
                Action::Http { id, request } => {
                    let result = exchange(&https, &request);
                    exchanges += 1;
                    events.push_back(Event::Http {
                        id,
                        received_bytes: received_bytes(&result),
                        result,
                    });
                }
                Action::Scan { .. } | Action::Save { .. } | Action::RequestPosition => {}
            }
            if let Some(peer) = of {
                let peer = || peer.clone();
                let frame = |data| Event::Frame { peer: peer(), data };
                events.extend(out.frames.into_iter().map(frame));
                if out.disconnect {
                    events.push_back(Event::Disconnected { peer: peer() });
                    device.disconnected(t);
                    connected = None;
                }
            }
        }
        if events.is_empty() {
            device.tick(t);
            if connected.is_none() {
                skipped += 1_000;
                if let Some(a) = device.advertisement() {
                    events.push_back(Event::Discovered {
                        peer: a.peer,
                        service_uuids: a.service_uuids,
                        service_data: a.service_data,
                        rssi: None,
                        connectable: Some(a.connectable),
                    });
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    assert_eq!(server.received(), [b"over tls"]);
    assert!(exchanges >= 2, "{exchanges}");
}
