//! Hostile devices and servers. The tests drive the core directly.

use courier_core::adv::{self, AdvFlags, AdvPayload, Profile};
use courier_core::cbor::{Info, InfoEntry, ServerName};
use courier_core::consts::*;
use courier_core::frame::{Frame, Segmenter};
use courier_core::ids::{msg_id, Eid};
use courier_core::sync::{Consent, Downlink, SyncResponse, UpResult, UpStatus};
use courier_mobile_core::*;
use courier_mobile_testkit::{received_bytes, START_UNIX_S};
use std::sync::Arc;

const SERVICE: &str = "c616955a-b6d2-418a-b730-52c9e8818982";
const PEER: &str = "attacker";
const HOUR: u64 = 3_600_000;

struct Phone {
    core: Arc<GatewayCore>,
    now: u64,
    file: Option<Vec<u8>>,
    /// The storage is full.
    save_fails: bool,
    network: NetworkState,
    /// Requests without an answer.
    http: Vec<(u64, HttpRequest)>,
    requests: usize,
    /// Consent checks among the requests.
    checks: usize,
    connects: usize,
    /// Frames to the device.
    frames: Vec<Vec<u8>>,
}

fn options() -> Options {
    Options {
        platform: Platform::Android,
        discovery: DiscoveryFormat::ProfileL,
        allow_private_addresses: false,
    }
}

fn state(network: NetworkState) -> PhoneState {
    PhoneState {
        bluetooth: BluetoothState::Ready,
        network,
        battery_percent: None,
        charging: true,
        power_saver: false,
        app: AppState::Foreground,
        run_time_left_ms: None,
    }
}

/// A name and an EID for number `i`.
fn entry(i: usize) -> (ServerName, Eid) {
    let mut eid = [7; 8];
    eid[..4].copy_from_slice(&(i as u32).to_be_bytes());
    let name = ServerName::new(&format!("host{i}.example")).unwrap();
    (name, Eid::full(eid))
}

fn cbor(status: u16, body: Vec<u8>) -> HttpResult {
    HttpResult::Response {
        status,
        content_type: Some("application/cbor".into()),
        retry_after: None,
        body,
    }
}

fn consent(host: &str) -> HttpResult {
    let c = Consent {
        versions: vec![1],
        name: ServerName::new(host).unwrap(),
        validity: Some(u32::MAX),
        blobs: true,
    };
    cbor(200, c.encode().unwrap())
}

impl Phone {
    fn new(change: impl FnOnce(&mut Limits)) -> Phone {
        let now = 1_000_000;
        let mut p = Phone {
            core: GatewayCore::new(options(), None, Self::time(now)),
            now,
            file: None,
            save_fails: false,
            network: NetworkState::Unmetered,
            http: Vec::new(),
            requests: 0,
            checks: 0,
            connects: 0,
            frames: Vec::new(),
        };
        let mut limits = Limits {
            enabled: true,
            sessions_per_hour: 1000,
            ..default_limits()
        };
        change(&mut limits);
        p.run(p.core.set_limits(Self::time(now), limits));
        p.network(NetworkState::Unmetered);
        p
    }

    fn time(now: u64) -> Timestamp {
        Timestamp {
            mono_ms: now,
            unix_s: START_UNIX_S + now / 1000,
        }
    }

    fn network(&mut self, n: NetworkState) {
        self.network = n;
        self.event(Event::Phone { state: state(n) });
    }

    /// Runs the timers for `ms` and ends the process, then starts it from the file.
    fn relaunch(&mut self, ms: u64) {
        self.advance(ms);
        self.http.clear();
        self.core = GatewayCore::new(options(), self.file.clone(), Self::time(self.now));
        self.network(self.network);
    }

    fn event(&mut self, e: Event) {
        self.run(self.core.handle(Self::time(self.now), e));
    }

    fn advance(&mut self, ms: u64) {
        self.now += ms;
        self.event(Event::Tick);
    }

    fn run(&mut self, s: Step) {
        let mut failed = false;
        let mut not_sent = Vec::new();
        for a in s.actions {
            match a {
                Action::Save { .. } if self.save_fails => failed = true,
                // The rule of the adapters after a save that failed (docs/design.md, 3.10).
                Action::Connect { .. } | Action::Write { .. } if failed => {}
                Action::Http { id, .. } if failed => not_sent.push(id),
                Action::Connect { .. } => self.connects += 1,
                Action::Write { frame, .. } => self.frames.push(frame),
                Action::Http { id, request } => {
                    self.requests += 1;
                    self.checks += usize::from(request.method == HttpMethod::Get);
                    self.http.push((id, request));
                }
                Action::Save { state } => self.file = Some(state),
                Action::Scan { .. } | Action::Disconnect { .. } | Action::RequestPosition => {}
            }
        }
        if failed {
            self.event(Event::SaveFailed);
        }
        for id in not_sent {
            let result = HttpResult::Offline;
            let received_bytes = 0;
            self.event(Event::Http {
                id,
                result,
                received_bytes,
            });
        }
    }

    fn status(&self) -> Status {
        self.core.status(Self::time(self.now))
    }

    fn answer(&mut self, f: impl Fn(&HttpRequest) -> HttpResult) {
        for (id, r) in std::mem::take(&mut self.http) {
            let result = f(&r);
            self.event(Event::Http {
                id,
                received_bytes: received_bytes(&result),
                result,
            });
        }
    }

    /// A device with these entries connects. `false`: the core does not want the connection.
    fn session(&mut self, entries: &[(ServerName, Eid)]) -> bool {
        let (name, eid) = &entries[0];
        let flags = AdvFlags {
            data_ready: true,
            ..AdvFlags::v1()
        };
        let p = AdvPayload::new(Profile::L, flags, name.hint(), *eid);
        let mut ad = [0; 31];
        adv::encode(Profile::L, &p, &mut ad);
        let before = self.connects;
        self.event(Event::Discovered {
            peer: PEER.into(),
            service_uuids: vec![],
            service_data: vec![ServiceData {
                uuid: SERVICE.into(),
                data: ad[21..].to_vec(),
            }],
            rssi: Some(-40),
            connectable: Some(true),
        });
        if self.connects == before {
            return false;
        }
        self.event(Event::Connected {
            peer: PEER.into(),
            att_mtu: 247,
        });
        let entries = entries.iter().map(|(name, eid)| InfoEntry {
            name: name.clone(),
            eid: *eid,
        });
        let info = Info {
            entries: entries.collect(),
            max_msg: 1152,
            blob: true,
            claim: false,
        };
        let mut b = [0; 1152];
        let n = info.encode(&mut b).unwrap();
        self.message(ENTRY_INFO, 0, &b[..n]);
        true
    }

    fn message(&mut self, entry: u8, num: u8, msg: &[u8]) {
        let mut s = Segmenter::new(msg, entry, num, 247).unwrap();
        let mut b = [0; FRAME_MAX];
        while let Some(n) = s.next_frame(&mut b) {
            self.frame(b[..n].to_vec());
        }
    }

    fn frame(&mut self, data: Vec<u8>) {
        let peer = PEER.into();
        self.event(Event::Frame { peer, data });
    }

    fn end(&mut self) {
        self.event(Event::Disconnected { peer: PEER.into() });
    }

    /// Numbers of ACK and NACK frames since the last call.
    fn acks(&mut self) -> (usize, usize) {
        let frames = std::mem::take(&mut self.frames);
        let count = |f: fn(&Frame<'_>) -> bool| {
            let parsed = frames.iter().map(|b| Frame::parse(b).unwrap());
            parsed.filter(f).count()
        };
        (
            count(|f| matches!(f, Frame::Ack { .. })),
            count(|f| matches!(f, Frame::Nack { .. })),
        )
    }
}

fn message(i: usize, len: usize) -> Vec<u8> {
    let mut m = vec![9; len];
    m[..8].copy_from_slice(&(i as u64).to_be_bytes());
    m
}

/// Each session presents 8 new names. The phone opens at most 30 connections per hour for them,
/// and at most 10 with a failure (spec 6.1), also if the system starts the app again each time.
#[test]
fn many_names_cannot_make_the_phone_a_scanner() {
    let relaunches = [
        None,
        Some(0),
        Some(100),
        Some(5_000),
        Some(9_000),
        Some(11_000),
    ];
    for (relaunch, fails) in relaunches.into_iter().flat_map(|r| [(r, false), (r, true)]) {
        let mut p = Phone::new(|_| {});
        let mut i = 0;
        let start = p.now;
        // 10 unknown hints per hour and process permit a connection.
        while p.now < start + HOUR - 60_000 {
            let entries: Vec<_> = (i..i + 8).map(entry).collect();
            i += 8;
            if p.session(&entries) {
                p.advance(100);
                p.answer(|r| match fails {
                    true => HttpResult::NoConnection,
                    false => consent(&r.host),
                });
                p.end();
            }
            match relaunch {
                Some(ms) => p.relaunch(ms),
                None => p.advance(11_000),
            }
            p.now += 1_000;
        }
        let most = if fails { 10 } else { 30 };
        assert_eq!(p.checks, most, "relaunch {relaunch:?}, fails {fails}");
        p.advance(2 * 60_000);
        assert!(p.checks <= 2 * most);
    }
}

/// The process ends right after each connection, before any timer.
#[test]
fn sessions_per_hour_and_the_hold_down_survive_a_relaunch_at_once() {
    let mut p = Phone::new(|l| l.sessions_per_hour = 20);
    assert!(p.session(&[entry(0)]));
    p.end();
    p.relaunch(0);
    assert!(!p.session(&[entry(0)]), "connection within the hold-down");
    for i in 1..200 {
        p.session(&[entry(i)]);
        p.relaunch(5_000);
    }
    assert_eq!(p.connects, 20);
}

/// The storage is full and the system starts the app again and again. Each process reads the old
/// file with the old count. No request goes out on a metered network, because its bytes would not
/// be in the count.
#[test]
fn no_metered_bytes_without_a_file_for_the_count() {
    let mut p = Phone::new(|l| {
        l.metered = true;
        l.metered_kib_per_day = 200;
    });
    p.network(NetworkState::Offline);
    assert!(p.session(&[entry(0)]));
    p.message(0, 1, &message(0, 100));
    p.end();
    p.save_fails = true;
    p.network = NetworkState::Metered;
    for _ in 0..10 {
        p.relaunch(11_000);
        for _ in 0..100 {
            p.advance(1_000);
        }
        let s = p.status();
        assert_eq!(s.pause, Some(PauseReason::Storage));
        assert!(!s.forwarding && s.stored_uplinks == 1);
    }
    assert_eq!(p.requests, 0);
    // The same process continues when the file is writable.
    p.save_fails = false;
    for _ in 0..100 {
        p.advance(1_000);
    }
    assert_eq!(p.requests, 1);
    assert!(p.status().metered_bytes_today > 0);
}

/// The next attempt to write the file fails, too. A sync in the same step still goes out.
#[test]
fn a_new_attempt_to_save_does_not_stop_a_sync() {
    let mut p = Phone::new(|_| {});
    assert!(p.session(&[entry(0)]));
    p.advance(100);
    p.answer(|r| consent(&r.host));
    p.network(NetworkState::Offline);
    p.message(0, 1, &message(0, 100));
    p.end();
    p.save_fails = true;
    p.run(p.core.set_limits(Phone::time(p.now), p.core.limits()));
    assert_eq!(p.status().pause, Some(PauseReason::Storage));
    p.now += 10_000;
    let checks = p.checks;
    p.network(NetworkState::Unmetered);
    assert_eq!((p.http.len(), p.checks), (1, checks));
}

/// The app is open and the system gave no time limit. The device keeps a message that the file
/// does not have.
#[test]
fn no_ack_in_the_foreground_without_the_file() {
    let mut p = Phone::new(|_| {});
    p.network(NetworkState::Offline);
    p.advance(11_000);
    assert!(p.session(&[entry(0)]));
    p.acks();
    p.save_fails = true;
    p.message(0, 1, &message(0, 100));
    assert_eq!(p.acks(), (0, 0));
    assert_eq!(p.status().pause, Some(PauseReason::Storage));
    // With a writable file the ACK is true at once.
    p.save_fails = false;
    p.relaunch(61_000);
    assert!(p.session(&[entry(0)]));
    p.acks();
    p.message(0, 1, &message(0, 100));
    assert_eq!(p.acks(), (1, 0));
    p.relaunch(0);
    assert_eq!(p.status().stored_uplinks, 1);
}

/// A failed exchange counts with the reserved size, so the count of the day does not show what the
/// phone received. The totals do.
#[test]
fn totals_separate_metered_and_other_networks() {
    for (network, metered) in [
        (NetworkState::Metered, true),
        (NetworkState::Unmetered, false),
    ] {
        let mut p = Phone::new(|l| l.metered = true);
        p.network(network);
        assert!(p.session(&[entry(0)]));
        p.message(0, 1, &message(0, 100));
        p.advance(100);
        p.answer(|r| consent(&r.host));
        p.advance(100);
        assert_eq!(p.http.len(), 1);
        let before = p.status();
        let (id, _) = p.http.remove(0);
        // The network changes during the exchange. It counts for the one on which it started.
        p.network(NetworkState::Offline);
        p.event(Event::Http {
            id,
            result: HttpResult::Failed,
            received_bytes: 50_000,
        });
        let after = p.status();
        assert_eq!(after.metered_bytes_today, before.metered_bytes_today);
        let (a, b) = (after.totals, before.totals);
        assert_eq!(a.bytes_received - b.bytes_received, 50_000);
        let all = a.bytes_sent + a.bytes_received;
        assert_eq!(a.bytes_metered, if metered { all } else { 0 });
        p.relaunch(11_000);
        assert_eq!(p.status().totals.bytes_metered, a.bytes_metered);
    }
}

#[test]
fn a_failed_name_stays_failed_after_a_relaunch() {
    let mut p = Phone::new(|_| {});
    assert!(p.session(&[entry(0)]));
    p.message(0, 1, &message(0, 100));
    p.advance(100);
    assert_eq!(p.requests, 1);
    // A captive portal or a hostile host answers with a redirect.
    p.answer(|_| cbor(302, vec![]));
    p.end();
    p.relaunch(11_000);
    p.advance(60_000);
    p.relaunch(11_000);
    assert_eq!(p.requests, 1, "one check per cached failure time");
    p.advance(300_000);
    // The state machine counts its own time from the refused check.
    p.advance(300_000);
    assert_eq!(p.requests, 2);
}

#[test]
fn a_device_cannot_fill_the_cache_or_the_file() {
    let mut p = Phone::new(|l| l.cache_kib = 256);
    p.network(NetworkState::Offline);
    let (mut acks, mut nacks) = (0, 0);
    for i in 0..400 {
        if p.session(&[entry(i)]) {
            for m in 0..20 {
                p.message(0, m as u8 & 15, &message(i * 100 + m, 1152));
            }
            p.end();
            let (a, n) = p.acks();
            acks += a;
            nacks += n;
        }
        p.relaunch(11_000);
    }
    let s = p.status();
    // Names without a consent check share 10 % of the cache.
    assert!(s.stored_bytes <= 256 * 1024 / 10, "{}", s.stored_bytes);
    assert!(s.stored_uplinks > 10 && acks > 10 && nacks > 100);
    assert!(p.file.as_ref().unwrap().len() < 40 * 1024);
}

#[test]
fn a_server_cannot_fill_the_cache() {
    let mut p = Phone::new(|l| l.cache_kib = 256);
    assert!(p.session(&[entry(0)]));
    p.answer(|r| consent(&r.host));
    for round in 0..40u8 {
        p.message(0, round & 15, &message(usize::from(round), 50));
        p.advance(150);
        p.answer(|r| {
            let sync = courier_core::sync::SyncRequest::decode(&r.body).unwrap();
            let results = sync.uplinks.iter().map(|u| UpResult {
                msg_id: msg_id(&u.msg),
                status: UpStatus::Done,
            });
            // Far more than the budget of the request.
            let downlinks = (0..100).map(|i| Downlink {
                tags: vec![[round; 8]; 98],
                msg: message(usize::from(round) * 1000 + i, 1000),
                ttl: 86_400,
                wake: true,
                response_to: None,
            });
            let r = SyncResponse {
                results: results.collect(),
                downlinks: downlinks.collect(),
                ..SyncResponse::default()
            };
            cbor(200, r.encode().unwrap())
        });
        if round % 14 == 13 {
            p.end();
            p.advance(61_000);
            p.session(&[entry(0)]);
        }
    }
    let s = p.status();
    assert!(s.totals.downlinks_received > 100);
    // One name uses at most 25 %.
    assert!(s.stored_downlinks > 10 && s.stored_bytes <= 256 * 1024 / 4);
    p.end();
    p.advance(11_000);
    assert!(p.file.as_ref().unwrap().len() < 100 * 1024);
}

#[test]
fn answers_of_a_hostile_server() {
    type Answer = fn(&HttpRequest) -> HttpResult;
    let answers: [Answer; 7] = [
        |_| cbor(200, vec![0; 4097]),
        |_| cbor(200, vec![0xbf; 4000]),
        |_| {
            cbor(
                200,
                vec![0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            )
        },
        |_| consent("another.example"),
        |_| cbor(65535, vec![]),
        |r| match consent(&r.host) {
            HttpResult::Response { body, .. } => HttpResult::Response {
                status: 200,
                content_type: Some("text/html".into()),
                retry_after: None,
                body,
            },
            r => r,
        },
        |_| HttpResult::NoConnection,
    ];
    for answer in answers {
        let mut p = Phone::new(|_| {});
        assert!(p.session(&[entry(0)]));
        p.message(0, 1, &message(0, 100));
        p.advance(100);
        p.answer(answer);
        p.advance(1_000);
        // No device data goes to a host without a valid consent.
        assert_eq!((p.requests, p.status().servers), (1, 0));
        assert_eq!(p.status().stored_uplinks, 1);
    }
}

#[test]
fn unknown_and_repeated_results_have_no_effect() {
    let mut p = Phone::new(|_| {});
    assert!(p.session(&[entry(0)]));
    p.advance(100);
    let (id, r) = p.http[0].clone();
    let result = consent(&r.host);
    p.answer(|r| consent(&r.host));
    let before = p.status();
    for id in [id, 0, 99, u64::MAX] {
        p.event(Event::Http {
            id,
            result: result.clone(),
            received_bytes: 1 << 30,
        });
    }
    assert_eq!(p.status(), before);
}

/// The number of bytes that a server can send on a metered network is limited.
#[test]
fn response_limit_on_a_metered_network() {
    let mut p = Phone::new(|l| {
        l.metered = true;
        l.metered_kib_per_day = 130;
    });
    p.network(NetworkState::Metered);
    assert!(p.session(&[entry(0)]));
    p.advance(100);
    assert_eq!(p.http[0].1.max_response_bytes, 4096);
    p.answer(|r| consent(&r.host));
    p.message(0, 1, &message(0, 100));
    p.advance(100);
    let max = p.http[0].1.max_response_bytes;
    assert_eq!(max, 64 * 1024);
    // A failed exchange counts completely. The rest of the day is too small for another one.
    p.answer(|_| HttpResult::Failed);
    let s = p.status();
    assert!(!s.forwarding && s.metered_bytes_today > 100 * 1024);
    assert!(s.metered_bytes_today <= 130 * 1024);
}

/// Four servers send as many bytes as the adapter lets through, with every form of a result. The
/// count of the day holds, also if the system starts the app again and again.
#[test]
fn a_hostile_server_cannot_exceed_the_limit_of_the_day() {
    type Answer = fn(&HttpRequest) -> (HttpResult, u32);
    let answers: [(&str, Answer); 4] = [
        ("body above the limit", |r| {
            (HttpResult::Failed, r.max_received_bytes)
        }),
        ("bytes around a small body", |r| {
            (cbor(200, vec![0xa0]), r.max_received_bytes)
        }),
        ("overload with a large head", |r| {
            (cbor(503, vec![]), r.max_received_bytes)
        }),
        ("bytes in the handshake", |r| {
            (HttpResult::NoConnection, r.max_received_bytes)
        }),
    ];
    for relaunch in [false, true] {
        for (label, answer) in answers {
            let mut p = Phone::new(|l| l.metered = true);
            p.network(NetworkState::Metered);
            let limit = u64::from(p.core.limits().metered_kib_per_day) * 1024;
            let (mut bytes, mut consents, mut syncs) = (0, 0, 0);
            // The clock of the test starts at 08:16 UTC.
            for round in 0..15 * 60 {
                let name = entry(round % 4);
                if p.session(&[(name.0, entry(round).1)]) {
                    p.message(0, 1, &message(round, 1000));
                    p.advance(150);
                }
                for _ in 0..3 {
                    for (id, r) in std::mem::take(&mut p.http) {
                        bytes += http1_encode(r.clone()).len() as u64;
                        let (result, received) = match r.method {
                            HttpMethod::Get => (consent(&r.host), 4_000),
                            HttpMethod::Post => answer(&r),
                        };
                        consents += usize::from(r.method == HttpMethod::Get);
                        syncs += usize::from(r.method == HttpMethod::Post);
                        let received_bytes = u64::from(received);
                        bytes += received_bytes;
                        p.event(Event::Http {
                            id,
                            result,
                            received_bytes,
                        });
                    }
                    p.advance(150);
                }
                p.end();
                match relaunch && round % 5 == 0 {
                    true => p.relaunch(60_000),
                    false => p.advance(60_000),
                }
            }
            let counted = p.status().metered_bytes_today;
            assert!(consents >= 4 && syncs >= 5, "{label}: {consents} {syncs}");
            assert!(bytes <= limit, "{label}, {relaunch}: {bytes} of {limit}");
            assert!((bytes..=limit).contains(&counted), "{label}: {counted}");
        }
    }
}

/// Several exchanges at the same time share the limit.
#[test]
fn exchanges_at_the_same_time_reserve_their_bytes() {
    let mut p = Phone::new(|l| {
        l.metered = true;
        l.metered_kib_per_day = 200;
    });
    p.network(NetworkState::Metered);
    let entries: Vec<_> = (0..8).map(entry).collect();
    assert!(p.session(&entries));
    p.advance(100);
    let most = |p: &Phone| -> u64 {
        let bytes = |(_, r): &(u64, HttpRequest)| {
            http1_encode(r.clone()).len() as u64 + u64::from(r.max_received_bytes)
        };
        p.http.iter().map(bytes).sum()
    };
    assert!(p.http.len() > 1, "{}", p.http.len());
    assert!(most(&p) <= 200 * 1024, "{}", most(&p));
    assert!(p.status().metered_bytes_today >= most(&p));
    // The session goes on: the reserved bytes come back.
    assert!(p.status().forwarding && p.status().open_sessions == 1);
    p.answer(|r| consent(&r.host));
    let used = p.status().metered_bytes_today;
    assert!((8_000..100 * 1024).contains(&used), "{used}");
}

/// The times of the sync requests in minutes, in 5 h with a relaunch every 30 s.
fn syncs_with_relaunches(answer: impl Fn() -> HttpResult) -> Vec<u64> {
    let mut p = Phone::new(|_| {});
    assert!(p.session(&[entry(0)]));
    p.message(0, 1, &message(0, 100));
    p.advance(100);
    p.answer(|r| consent(&r.host));
    p.end();
    let start = p.now;
    let mut syncs = Vec::new();
    for _ in 0..600 {
        p.advance(100);
        if !p.http.is_empty() {
            syncs.push((p.now - start) / 60_000);
            p.answer(|_| answer());
        }
        // Longer than the time to the next save.
        p.advance(10_000);
        p.relaunch(19_900);
    }
    assert_eq!(p.status().stored_uplinks, 1);
    syncs
}

#[test]
fn the_wait_that_a_server_asks_for_survives_a_relaunch() {
    let syncs = syncs_with_relaunches(|| HttpResult::Response {
        status: 503,
        content_type: None,
        retry_after: Some("3600".into()),
        body: vec![],
    });
    assert_eq!(syncs.len(), 5, "{syncs:?}");
    assert!(
        syncs.windows(2).all(|w| (59..=62).contains(&(w[1] - w[0]))),
        "{syncs:?}"
    );
}

/// 60 s, doubled up to 1 h.
#[test]
fn the_wait_after_failures_survives_a_relaunch() {
    for result in [HttpResult::Failed, HttpResult::NoConnection] {
        let syncs = syncs_with_relaunches(|| result.clone());
        assert_eq!(syncs.len(), 10, "{syncs:?}");
        assert!(syncs[9] - syncs[8] >= 59, "{syncs:?}");
    }
}

/// A new network ends the wait after a failure, and not the wait that a server asked for.
#[test]
fn a_new_network_ends_the_wait_after_a_failure() {
    for (status, expected) in [(500, 2), (503, 1)] {
        let mut p = Phone::new(|_| {});
        assert!(p.session(&[entry(0)]));
        p.message(0, 1, &message(0, 100));
        p.advance(100);
        p.answer(|r| consent(&r.host));
        p.end();
        p.advance(100);
        assert_eq!(p.requests - p.checks, 1);
        p.answer(|_| cbor(status, vec![]));
        p.relaunch(11_000);
        p.advance(1_000);
        assert_eq!(p.requests - p.checks, 1);
        p.network(NetworkState::Offline);
        p.network(NetworkState::Unmetered);
        p.advance(1_000);
        assert_eq!(p.requests - p.checks, expected, "{status}");
    }
}

/// Random frames after a valid `info`, with relaunches and answers of a server.
#[test]
fn random_frames_in_a_session() {
    let mut x = 5u64;
    let mut next = move |n: u64| {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (x >> 33) % n
    };
    let mut p = Phone::new(|_| {});
    let mut sessions = 0;
    for i in 0..1_000 {
        // Known hints have no limit of 10 per hour.
        let mut e = entry(i % 5);
        e.1 = entry(i).1;
        if p.session(&[e, entry(100 + i % 7)]) {
            sessions += 1;
            for _ in 0..next(40) {
                match next(4) {
                    0 => {
                        let len = 4 + next(1149) as usize;
                        let msg = message(next(1 << 30) as usize, len.max(8));
                        p.message(next(3) as u8, next(16) as u8, &msg);
                    }
                    1 => {
                        let mut b: Vec<u8> = (0..next(300)).map(|_| next(256) as u8).collect();
                        if let Some(b) = b.first_mut() {
                            *b = (next(9) as u8) << 4 | next(16) as u8;
                        }
                        p.frame(b);
                    }
                    2 => p.advance(next(400)),
                    _ => p.answer(|r| match r.method {
                        HttpMethod::Get => consent(&r.host),
                        HttpMethod::Post => cbor(200, vec![0xa0]),
                    }),
                }
            }
            if next(2) == 0 {
                p.end();
            }
        }
        match next(10) {
            0 => p.relaunch(11_000),
            _ => p.advance(20_000),
        }
        let s = p.status();
        assert_ne!(s.state, RunState::Fault);
        assert!(s.stored_bytes <= 1024 * 1024 && s.open_sessions <= 4);
    }
    assert!(sessions > 200, "{sessions}");
    assert!(p.status().totals.uplinks_forwarded > 50);
}
