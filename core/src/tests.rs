//! Tests that need the inside of the core. The tests with a device and a server are in the crate
//! `courier-mobile-testkit`.

use crate::discovery::{Discovery, Found, Seen};
use crate::*;
use courier_core::adv::{AdvFlags, AdvPayload, Profile};
use courier_core::ids::Eid;

const SERVICE: &str = "c616955a-b6d2-418a-b730-52c9e8818982";
const DAY0: u64 = 1_800_000_000;

fn t(ms: u64) -> Timestamp {
    Timestamp {
        mono_ms: 1_000_000 + ms,
        unix_s: DAY0 + ms / 1000,
    }
}

fn options() -> Options {
    Options {
        platform: Platform::Ios,
        discovery: DiscoveryFormat::ProfileL,
        allow_private_addresses: false,
    }
}

fn phone() -> PhoneState {
    PhoneState {
        bluetooth: BluetoothState::Ready,
        network: NetworkState::Unmetered,
        battery_percent: Some(80),
        charging: false,
        power_saver: false,
        app: AppState::Foreground,
        run_time_left_ms: None,
    }
}

fn enabled() -> Limits {
    Limits {
        enabled: true,
        ..default_limits()
    }
}

fn running() -> Arc<GatewayCore> {
    let c = GatewayCore::new(options(), None, t(0));
    c.set_limits(t(0), enabled());
    c.handle(t(0), Event::Phone { state: phone() });
    assert_eq!(c.status(t(0)).state, RunState::Running);
    c
}

/// An advertisement of Profile L with an own hint and EID per `n`.
fn seen(n: u32, data_ready: bool) -> Event {
    let b = n.to_be_bytes();
    let mut data = vec![0x20 | u8::from(data_ready)];
    data.extend([b[1], b[2], b[3], 9, 9, b[0], b[1], b[2], b[3]]);
    Event::Discovered {
        peer: format!("peer-{n}"),
        service_uuids: vec![],
        service_data: vec![ServiceData {
            uuid: SERVICE.into(),
            data,
        }],
        rssi: Some(-60),
        connectable: Some(true),
    }
}

fn connects(s: &Step) -> Vec<String> {
    let peer = |a: &Action| match a {
        Action::Connect { peer, .. } => Some(peer.clone()),
        _ => None,
    };
    s.actions.iter().filter_map(peer).collect()
}

/// Runs `f` without the message of the panic hook in the output of the test.
fn silent<T>(f: impl FnOnce() -> T) -> T {
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let r = f();
    std::panic::set_hook(old);
    r
}

#[test]
fn a_panic_ends_in_the_state_fault() {
    let c = running();
    let step = c.handle(t(1), seen(1, true));
    assert_eq!(connects(&step), ["peer-1"]);
    c.lock().panic_next = true;
    let step = silent(|| c.handle(t(2), Event::Tick));
    let peer = "peer-1".to_string();
    assert_eq!(
        step.actions,
        [Action::Scan { plan: None }, Action::Disconnect { peer }]
    );
    assert!(step.status_changed && step.idle && step.wake_at_mono_ms.is_none());
    assert_eq!(c.status(t(3)).state, RunState::Fault);
    for e in [Event::Tick, seen(2, true), Event::Phone { state: phone() }] {
        assert_eq!(c.handle(t(4), e).actions, []);
    }
    // The user switches the gateway off. The next start has to respect this.
    let step = c.set_limits(t(5), default_limits());
    let [Action::Save { state }] = &step.actions[..] else {
        panic!("{step:?}")
    };
    let next = GatewayCore::new(options(), Some(state.clone()), t(6));
    assert!(!next.limits().enabled);
    // An empty state deletes the file.
    let step = c.erase(t(7));
    assert_eq!(step.actions, [Action::Save { state: vec![] }]);
    assert_eq!(c.limits(), default_limits());
}

/// `status` returns no actions. The next call returns the ones that stop the work, whatever it is.
#[test]
fn a_panic_in_status_stops_the_scan_and_the_connections() {
    type Call = fn(&GatewayCore) -> Step;
    let calls: [Call; 4] = [
        |c| c.handle(t(3), Event::Tick),
        |c| c.handle(t(3), seen(2, true)),
        |c| c.set_limits(t(3), default_limits()),
        |c| c.erase(t(3)),
    ];
    for call in calls {
        let c = running();
        assert_eq!(connects(&c.handle(t(1), seen(1, true))), ["peer-1"]);
        c.lock().panic_next = true;
        assert_eq!(silent(|| c.status(t(2))).state, RunState::Fault);
        assert_eq!(c.status(t(2)).state, RunState::Fault);
        let step = call(&c);
        let peer = "peer-1".to_string();
        assert_eq!(
            step.actions[..2],
            [Action::Scan { plan: None }, Action::Disconnect { peer }]
        );
        assert!(step.status_changed);
        assert_eq!(c.handle(t(4), Event::Tick).actions, []);
    }
}

/// A format that Profile L does not have: two UUIDs in the list of service UUIDs, one per state,
/// and a payload under another UUID. The interface needs no change for it.
struct TwoUuids;

impl Discovery for TwoUuids {
    fn plan(&self, _: Platform, app: AppState) -> Option<ScanPlan> {
        Some(ScanPlan {
            service_uuids: vec!["ready".into(), "idle".into()],
            service_data_uuids: vec![],
            duplicates: app == AppState::Foreground,
        })
    }
    fn read(&self, seen: &Seen<'_>, _: Platform, _: AppState) -> Option<Found> {
        let flags = AdvFlags {
            data_ready: seen.service_uuids.iter().any(|u| u == "ready"),
            ..AdvFlags::v1()
        };
        let d = &seen.service_data.first()?.data;
        let hint = d.get(..4)?.try_into().ok()?;
        let eid = Eid::from_slice(d.get(4..)?)?;
        let p = AdvPayload::new(Profile::S, flags, hint, eid);
        Some(Found::Payload(Profile::S, p))
    }
    fn gatt(&self) -> (String, String) {
        ("service".into(), "characteristic".into())
    }
}

#[test]
fn another_discovery_format_needs_no_change_of_the_interface() {
    let c = GatewayCore::new(options(), None, t(0));
    c.lock().set_discovery(Box::new(TwoUuids));
    let background = true;
    c.set_limits(
        t(0),
        Limits {
            background,
            ..enabled()
        },
    );
    let mut state = phone();
    state.app = AppState::Background;
    let step = c.handle(t(0), Event::Phone { state });
    let [Action::Scan { plan: Some(plan) }] = &step.actions[..] else {
        panic!("{step:?}")
    };
    assert_eq!(plan.service_uuids, ["ready", "idle"]);
    assert!(!plan.duplicates);
    let event = |data: Vec<u8>| Event::Discovered {
        peer: "p".into(),
        service_uuids: vec!["ready".into()],
        service_data: vec![ServiceData {
            uuid: "x".into(),
            data,
        }],
        rssi: None,
        connectable: None,
    };
    assert_eq!(c.handle(t(1), event(vec![1; 5])).actions, []);
    let step = c.handle(t(2), event(vec![1; 12]));
    let [Action::Save { .. }, connect] = &step.actions[..] else {
        panic!("{step:?}")
    };
    assert_eq!(
        *connect,
        Action::Connect {
            peer: "p".into(),
            service_uuid: "service".into(),
            characteristic_uuid: "characteristic".into(),
        }
    );
}

#[test]
fn table_of_peers_is_bounded_and_keeps_connections() {
    let c = running();
    assert_eq!(connects(&c.handle(t(0), seen(0, true))), ["peer-0"]);
    let peer = "peer-0".to_string();
    c.handle(t(1), Event::Connected { peer, att_mtu: 185 });
    let addr = c.lock().peers_mut().get_mut("peer-0").unwrap().addr;
    for i in 1..=600 {
        c.handle(t(2), seen(i, false));
    }
    let mut inner = c.lock();
    assert_eq!(inner.peers_mut().len(), 512);
    assert_eq!(inner.peers_mut().get_mut("peer-0").unwrap().addr, addr);
    assert_eq!(inner.peers_mut().open(), 1);
}

/// Random events with random content, a relaunch from time to time. No panic, and the invariants
/// hold.
#[test]
fn random_events() {
    let mut x = 99u64;
    let mut next = move |n: u64| {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (x >> 33) % n
    };
    let (mut clock, mut file) = (0, None);
    let mut c = running();
    let mut seen_actions = [0usize; 7];
    let mut last_id = 0;
    for i in 0..150_000 {
        clock += [0, 1, 50, 700, 5_000, 70_000][next(6) as usize] / (1 + next(4));
        let peer = format!("peer-{}", next(12));
        let step = match next(40) {
            0..=9 => c.handle(t(clock), seen(next(12) as u32, next(2) == 0)),
            10..=14 => c.handle(
                t(clock),
                Event::Connected {
                    peer,
                    att_mtu: next(600) as u16,
                },
            ),
            15 => c.handle(t(clock), Event::ConnectFailed { peer }),
            16 => c.handle(t(clock), Event::Disconnected { peer }),
            17 => c.handle(t(clock), Event::WritesDone { peer }),
            18 => c.handle(
                t(clock),
                Event::MtuChanged {
                    peer,
                    att_mtu: next(65536) as u16,
                },
            ),
            19..=27 => {
                let n = next(40);
                let mut data: Vec<u8> = (0..n).map(|_| next(256) as u8).collect();
                // Mostly the first bytes of real frame types.
                if let Some(b) = data.first_mut() {
                    *b = (next(8) as u8) << 5 | next(32) as u8;
                }
                c.handle(t(clock), Event::Frame { peer, data })
            }
            28 | 29 => {
                let id = last_id + 2 - next(4).min(last_id);
                let result = match next(4) {
                    0 => HttpResult::Failed,
                    1 => HttpResult::NoConnection,
                    2 => HttpResult::Offline,
                    _ => HttpResult::Response {
                        status: [200, 302, 400, 413, 503][next(5) as usize],
                        content_type: Some("application/cbor".into()),
                        retry_after: Some(next(1000).to_string()),
                        body: (0..next(30)).map(|_| next(256) as u8).collect(),
                    },
                };
                c.handle(
                    t(clock),
                    Event::Http {
                        id,
                        result,
                        received_bytes: next(100_000),
                    },
                )
            }
            30..=32 => {
                let background = next(3) == 0;
                let state = PhoneState {
                    bluetooth: [BluetoothState::Ready, BluetoothState::Off]
                        [usize::from(next(8) == 0)],
                    network: [
                        NetworkState::Unmetered,
                        NetworkState::Metered,
                        NetworkState::Offline,
                    ][next(3) as usize],
                    battery_percent: Some(15 + next(85) as u8),
                    app: [AppState::Foreground, AppState::Background][usize::from(background)],
                    run_time_left_ms: (next(2) == 0).then(|| next(30_000) as u32),
                    ..phone()
                };
                c.handle(t(clock), Event::Phone { state })
            }
            33 => c.set_limits(
                t(clock),
                Limits {
                    metered: next(2) == 0,
                    metered_kib_per_day: next(50) as u32,
                    sessions_per_hour: next(2000) as u16,
                    location: [LocationUse::Off, LocationUse::Exact][next(2) as usize],
                    exact_servers: vec!["a.example.com".into(); next(3) as usize],
                    cache_kib: next(200) as u32,
                    ..enabled()
                },
            ),
            34 => {
                let latitude = [f64::NAN, f64::INFINITY, 91.0, -52.123_456][next(4) as usize];
                let position = Some(Position {
                    latitude,
                    longitude: 7.0,
                    accuracy_m: Some(5),
                    age_ms: next(40_000) as u32,
                });
                c.handle(t(clock), Event::Position { position })
            }
            35 if i % 7 == 0 => c.erase(t(clock)),
            36 => {
                c = GatewayCore::new(options(), file.clone(), t(clock));
                last_id = 0;
                c.handle(t(clock), Event::Phone { state: phone() })
            }
            37 => c.handle(t(clock), Event::SaveFailed),
            _ => c.handle(t(clock), Event::Tick),
        };
        for a in step.actions {
            let kind = match a {
                Action::Scan { .. } => 0,
                Action::Connect { .. } => 1,
                Action::Write { .. } => 2,
                Action::Disconnect { .. } => 3,
                Action::Http { id, .. } => {
                    last_id = id;
                    4
                }
                Action::Save { state } => {
                    assert!(saved::decode(&state, courier_gateway::Instant(0)).is_some());
                    file = Some(state);
                    5
                }
                Action::RequestPosition => 6,
            };
            seen_actions[kind] += 1;
        }
        assert!(step.wake_at_mono_ms.is_none_or(|w| w > t(clock).mono_ms));
        assert_ne!(c.status(t(clock)).state, RunState::Fault);
        c.lock().check_invariants();
    }
    // The random events reach sessions. Requests need a valid `info`, which random bytes do not
    // give; the test kit covers them.
    assert!(seen_actions[0] > 100 && seen_actions[1] > 100 && seen_actions[3] > 100);
    assert!(seen_actions[5] > 100, "{seen_actions:?}");
}

#[test]
fn address_filter() {
    let f = |resolved: &[&str], own: &[&str], private| {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect();
        allowed_addresses(v(resolved), v(own), private)
    };
    let mixed = [
        "10.0.0.1",
        "127.0.0.1",
        "203.0.113.9",
        "::1",
        "fe80::1%en0",
        "::ffff:8.8.8.8",
        "8.8.8.8",
        "8.8.8.8",
        "no address",
        "",
        "2606:4700::1111",
    ];
    assert_eq!(f(&mixed, &[], false), ["8.8.8.8", "2606:4700::1111"]);
    // Own prefixes, also with the name of an interface.
    let own = ["192.168.1.20/24", "8.8.8.1/24", "fe80::1%en0/64"];
    assert_eq!(f(&mixed, &own, false), ["2606:4700::1111"]);
    // NAT64: the embedded IPv4 address counts.
    let nat64 = ["64:ff9b::a00:1", "64:ff9b::808:808"];
    assert_eq!(f(&nat64, &[], false), ["64:ff9b::808:808"]);
    assert_eq!(f(&["127.0.0.1"], &own, true), ["127.0.0.1"]);
    for bad in ["1.2.3.4", "1.2.3.4/33", "::1/129", "x/8", "1.2.3.4/", "/8"] {
        assert!(f(&["8.8.8.8"], &[bad], false).is_empty(), "{bad}");
    }
    let many: Vec<String> = (1..100).map(|i| format!("8.8.8.{i}")).collect();
    assert_eq!(allowed_addresses(many, vec![], false).len(), 8);
}

/// Not a test: prints how many discoveries the core handles per second. Run it with
/// `cargo test --release -p courier-mobile-core -- --ignored --nocapture discoveries`.
#[test]
#[ignore = "measurement"]
fn discoveries_per_second() {
    for (label, devices) in [("20 devices", 20), ("a new EID each time", u32::MAX)] {
        let c = running();
        let n = 20_000;
        let start = std::time::Instant::now();
        for i in 0..n {
            c.handle(t(u64::from(i)), seen(i % devices, false));
        }
        let per_s = f64::from(n) / start.elapsed().as_secs_f64();
        println!("{label}: {per_s:.0} discoveries per second");
    }
}
