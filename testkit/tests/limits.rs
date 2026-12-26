//! Limits of the user, state of the phone, and a short run time.

use courier_core::frame::Frame;
use courier_mobile_core::*;
use courier_mobile_testkit::*;

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;

fn scanning(w: &World) -> bool {
    w.status().scanning
}
fn is_save(a: &Action) -> bool {
    matches!(a, Action::Save { .. })
}

#[test]
fn off_by_default() {
    let mut w = World::new();
    w.add_device(NAME);
    w.uplink(0, b"x");
    w.run(HOUR);
    w.event(Event::Connected {
        peer: "p".into(),
        att_mtu: 185,
    });
    w.event(Event::Frame {
        peer: "p".into(),
        data: vec![1, 2, 3],
    });
    // The only reaction: a connection that nobody asked for ends.
    let peer = "p".to_string();
    let actions: Vec<_> = w.log.iter().map(|(_, a)| a.clone()).collect();
    assert_eq!(actions, [Action::Disconnect { peer }]);
    let s = w.status();
    assert_eq!((s.state, s.pause), (RunState::Off, None));
    assert!(!s.scanning && !s.forwarding);
    let l = default_limits();
    assert_eq!(w.core.as_ref().unwrap().limits(), l);
    assert!(!l.enabled && !l.background && !l.metered && l.location == LocationUse::Off);
}

#[test]
fn a_damaged_or_missing_file_switches_the_gateway_off() {
    let mut w = World::running();
    w.run(20_000);
    let good = w.file.clone().unwrap();
    w.restart();
    assert!(scanning(&w));
    for file in [None, Some(vec![]), Some(good[..good.len() - 1].to_vec()), {
        let mut b = good.clone();
        b[20] ^= 4;
        Some(b)
    }] {
        w.file = file;
        w.restart();
        assert_eq!(w.status().state, RunState::Off);
        assert_eq!(w.core.as_ref().unwrap().limits(), default_limits());
    }
}

#[test]
fn switching_off_ends_all_work() {
    let mut w = World::running();
    w.uplink(0, b"x");
    assert!(w.run_until(MINUTE, |w| w.status().open_sessions == 1));
    w.limits(|l| l.enabled = false);
    let step = w.step.clone().unwrap();
    assert!(is_save(&step.actions[0]), "the choice is on the disk first");
    assert!(step.actions.contains(&Action::Scan { plan: None }));
    let is_end = |a: &Action| matches!(a, Action::Disconnect { .. });
    assert!(step.actions.iter().any(is_end));
    let before = w.log.len();
    w.run(HOUR);
    let later: Vec<_> = w.log[before..]
        .iter()
        .filter(|(_, a)| !is_save(a))
        .collect();
    assert!(later.is_empty(), "{later:?}");
    w.restart();
    assert_eq!(w.status().state, RunState::Off);
}

#[test]
fn every_reason_to_pause() {
    type P = fn(&mut PhoneState);
    type L = fn(&mut Limits);
    let none: L = |_| {};
    let cases: [(PauseReason, P, L, P, bool); 8] = [
        (
            PauseReason::BluetoothOff,
            |p| p.bluetooth = BluetoothState::Off,
            none,
            |p| p.bluetooth = BluetoothState::Ready,
            true,
        ),
        (
            PauseReason::BluetoothDenied,
            |p| p.bluetooth = BluetoothState::Denied,
            none,
            |p| p.bluetooth = BluetoothState::Ready,
            true,
        ),
        (
            PauseReason::BluetoothUnsupported,
            |p| p.bluetooth = BluetoothState::Unsupported,
            none,
            |p| p.bluetooth = BluetoothState::Ready,
            true,
        ),
        (
            PauseReason::Battery,
            |p| p.battery_percent = Some(19),
            none,
            |p| p.charging = true,
            false,
        ),
        (
            PauseReason::NotCharging,
            |_| {},
            |l| l.only_while_charging = true,
            |p| p.charging = true,
            false,
        ),
        (
            PauseReason::PowerSaver,
            |p| p.power_saver = true,
            none,
            |p| p.power_saver = false,
            false,
        ),
        (
            PauseReason::Background,
            |p| p.app = AppState::Background,
            none,
            |p| p.app = AppState::Foreground,
            true,
        ),
        // The user permits the background, but the discovery format has no plan for iOS.
        (
            PauseReason::Background,
            |p| p.app = AppState::Background,
            |l| l.background = true,
            |p| p.app = AppState::Foreground,
            true,
        ),
    ];
    for (reason, cause, limit, cure, forwards) in cases {
        let mut w = World::running();
        w.uplink(0, b"x");
        assert!(w.run_until(MINUTE, |w| w.status().open_sessions == 1));
        w.limits(limit);
        w.phone(cause);
        let s = w.status();
        assert_eq!((s.state, s.pause), (RunState::Paused, Some(reason)));
        assert_eq!((s.scanning, s.open_sessions), (false, 0), "{reason:?}");
        // Without power the gateway sends nothing. Without a scan it still sends stored uplinks.
        assert_eq!(s.forwarding, forwards, "{reason:?}");
        let connects = w.connects();
        w.run(10 * MINUTE);
        assert_eq!(w.connects(), connects);
        w.phone(cure);
        assert_eq!(
            (w.status().state, w.status().pause),
            (RunState::Running, None)
        );
        assert!(
            w.run_until(30 * MINUTE, |w| w.answered(0, b"x")),
            "{reason:?}"
        );
    }
    // The value of the battery limit itself does not pause, and an unknown value does not.
    let mut w = World::running();
    w.phone(|p| p.battery_percent = Some(20));
    assert!(scanning(&w));
    w.phone(|p| p.battery_percent = None);
    assert!(scanning(&w));
}

#[test]
fn background_on_android_needs_the_choice_of_the_user() {
    let mut w = World::new();
    w.options.platform = Platform::Android;
    w.restart();
    w.limits(|l| l.enabled = true);
    w.phone(|p| p.app = AppState::Background);
    assert_eq!(w.status().pause, Some(PauseReason::Background));
    w.limits(|l| l.background = true);
    assert!(scanning(&w));
}

#[test]
fn metered_network() {
    let mut w = World::running();
    w.phone(|p| p.network = NetworkState::Metered);
    w.uplink(0, b"x");
    w.run(10 * MINUTE);
    assert_eq!(w.requests(), 0);
    assert!(w.status().stored_uplinks > 0 && !w.status().forwarding);
    // On Wi-Fi the message goes out. It does not count.
    w.phone(|p| p.network = NetworkState::Unmetered);
    assert!(w.run_until(30 * MINUTE, |w| w.answered(0, b"x")));
    assert_eq!(w.status().metered_bytes_today, 0);
    // The user permits 200 KiB.
    w.limits(|l| {
        l.metered = true;
        l.metered_kib_per_day = 200;
    });
    w.phone(|p| p.network = NetworkState::Metered);
    let mut sent = 0;
    while w.status().forwarding {
        w.uplink(0, format!("m{sent}").as_bytes());
        w.run(3 * MINUTE);
        sent += 1;
        assert!(sent < 60);
    }
    let used = w.status().metered_bytes_today;
    // The largest answer of one more exchange does not fit.
    assert!((130 * 1024..=200 * 1024).contains(&used), "{used}");
    let requests = w.requests();
    // A relaunch does not give a new allowance.
    w.run(15_000);
    w.restart();
    w.uplink(0, b"late");
    w.run(HOUR);
    assert_eq!(w.requests(), requests);
    assert_eq!(w.status().metered_bytes_today, used);
    // The next day in UTC. The world starts at 08:00.
    let day = 86_400 - w.time().unix_s % 86_400;
    w.run(day * 1000 - 5_000);
    assert_eq!(w.requests(), requests);
    w.run(10_000);
    assert!(
        w.requests() > requests,
        "the timer wakes the core at midnight"
    );
}

#[test]
fn sessions_per_hour() {
    let mut w = World::running();
    w.limits(|l| l.sessions_per_hour = 3);
    let mut n = 0;
    while !w.status().session_limit_reached {
        w.uplink(0, format!("{n}").as_bytes());
        n += 1;
        w.run(2 * MINUTE);
        assert!(n < 20);
    }
    assert_eq!(w.connects(), 3);
    let s = w.status();
    assert!(s.state == RunState::Running && s.scanning);
    w.restart();
    w.uplink(0, b"later");
    w.run(20 * MINUTE);
    assert_eq!(w.connects(), 3, "a relaunch gives no new allowance");
    assert!(w.run_until(HOUR, |w| w.connects() == 4));
    w.limits(|l| l.sessions_per_hour = 0);
    w.run(2 * HOUR);
    assert_eq!(w.connects(), 4);
}

#[test]
fn values_outside_the_range_are_corrected() {
    let mut w = World::new();
    w.limits(|l| {
        l.cache_kib = 0;
        l.min_battery_percent = 200;
        l.sessions_per_hour = u16::MAX;
    });
    let l = w.core.as_ref().unwrap().limits();
    assert_eq!(
        (l.cache_kib, l.min_battery_percent, l.sessions_per_hour),
        (64, 100, 1000)
    );
    w.limits(|l| l.cache_kib = u32::MAX);
    assert_eq!(w.core.as_ref().unwrap().limits().cache_kib, 4096);
}

#[test]
fn location() {
    let position = Some(Position {
        latitude: 51.234_567,
        longitude: -7.654_321,
        accuracy_m: Some(12),
    });
    for (choice, expected) in [
        (LocationUse::Off, None),
        (LocationUse::Coarse, Some((512_300, -76_500, None))),
        (LocationUse::Exact, Some((512_346, -76_543, Some(12)))),
    ] {
        let mut w = World::running();
        w.limits(|l| l.location = choice);
        w.event(Event::Position { position });
        // A server gets the position only for an EID that the gateway read in a session. The first
        // contact uses an EID of its own.
        for message in [b"x", b"y"] {
            w.uplink(0, message);
            assert!(w.run_until(5 * MINUTE, |w| w.answered(0, message)));
            w.run(5 * MINUTE);
        }
        let requests = w.server().sync_requests();
        let mut found: Vec<_> = requests
            .iter()
            .flat_map(|r| &r.sightings)
            .filter_map(|s| s.location)
            .map(|l| (l.lat, l.lon, l.accuracy))
            .collect();
        found.dedup();
        assert_eq!(found, Vec::from_iter(expected), "{choice:?}");
        // The user takes the permission back.
        w.limits(|l| l.location = LocationUse::Off);
        w.event(Event::Position { position });
        let before = requests.len();
        w.uplink(0, b"z");
        w.run(HOUR);
        assert!(w.answered(0, b"z"));
        let requests = w.server().sync_requests();
        assert!(requests.len() > before);
        let mut later = requests[before..].iter().flat_map(|r| &r.sightings);
        assert!(later.all(|s| s.location.is_none()));
    }
}

#[test]
fn erase_deletes_messages_and_names() {
    let mut w = World::running();
    w.uplink(0, b"x");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"x")));
    w.run(2 * MINUTE);
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"secret");
    assert!(w.run_until(MINUTE, |w| w.status().stored_uplinks > 0));
    w.run(15_000);
    let has_name = |w: &World| {
        let f = w.file.clone().unwrap();
        f.windows(NAME.len()).any(|x| x == NAME.as_bytes())
    };
    assert!(has_name(&w));
    w.erase();
    assert!(!has_name(&w));
    let s = w.status();
    assert_eq!((s.stored_uplinks, s.stored_bytes, s.servers), (0, 0, 0));
    assert_eq!((s.totals.sessions, s.totals.requests), (0, 0));
    assert!(w.core.as_ref().unwrap().limits().enabled && s.scanning);
}

/// A late result of a request from before `erase` must not reach a new request.
#[test]
fn late_result_after_erase_has_no_effect() {
    let mut w = World::running();
    w.server_hangs = true;
    let ids = |w: &World| -> Vec<u64> {
        let id = |a: &Action| match a {
            Action::Http { id, .. } => Some(*id),
            _ => None,
        };
        w.log.iter().filter_map(|(_, a)| id(a)).collect()
    };
    w.uplink(0, b"x");
    assert!(w.run_until(MINUTE, |w| w.requests() == 1));
    w.erase();
    w.uplink(0, b"y");
    assert!(w.run_until(30 * MINUTE, |w| w.requests() == 2));
    let ids = ids(&w);
    assert_ne!(ids[0], ids[1]);
    let before = w.status();
    w.event(Event::Http {
        id: ids[0],
        result: HttpResult::Failed,
        received_bytes: 0,
    });
    assert_eq!(w.status(), before);
}

/// The bytes of a request count, also if the process ends before the result.
#[test]
fn metered_bytes_survive_a_stop_during_a_request() {
    let mut w = World::running();
    w.limits(|l| l.metered = true);
    // The gateway knows the server. The request later is a sync and no consent check.
    w.uplink(0, b"first");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"first")));
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"x");
    assert!(w.run_until(5 * MINUTE, |w| w.status().stored_uplinks == 1));
    w.in_range = false;
    // The uplink is in the file. Only the request changes the state after this.
    w.run(MINUTE);
    w.server_hangs = true;
    let before = w.requests();
    w.phone(|p| p.network = NetworkState::Metered);
    assert!(w.run_until(MINUTE, |w| w.requests() == before + 1));
    let used = w.status().metered_bytes_today;
    assert!(used > 0);
    w.run(11_000);
    w.phone.network = NetworkState::Offline;
    w.restart();
    assert_eq!(w.status().metered_bytes_today, used);
}

/// Without the file the gateway must not tell a device that it has the message.
#[test]
fn no_ack_while_the_file_is_not_writable() {
    let count = |w: &World, f: fn(&Frame<'_>) -> bool| {
        w.count(|a| match a {
            Action::Write { frame, .. } => f(&Frame::parse(frame).unwrap()),
            _ => false,
        })
    };
    let acks = |w: &World| count(w, |f| matches!(f, Frame::Ack { .. }));
    let writes = |w: &World| count(w, |_| true);
    for (in_background, in_session) in [(false, false), (false, true), (true, false), (true, true)]
    {
        let mut w = match in_background {
            true => budget(3_600_000),
            false => World::running(),
        };
        w.run(20_000);
        w.uplink(0, b"x");
        let before = (w.connects(), acks(&w));
        if in_session {
            // The step of the first ACK has the save that fails.
            assert!(w.run_until(MINUTE, |w| w.status().open_sessions == 1));
        }
        w.save_fails = true;
        assert!(w.run_until(MINUTE, |w| w.status().pause == Some(PauseReason::Storage)));
        let connects = before.0 + usize::from(in_session);
        assert_eq!((w.connects(), acks(&w)), (connects, before.1));
        assert!(!scanning(&w) && w.status().open_sessions == 0);
        let (before, saves) = (writes(&w), w.count(is_save));
        w.run(10 * MINUTE);
        assert_eq!((writes(&w), w.status().state), (before, RunState::Paused));
        // One attempt every 10 s.
        assert_eq!(w.count(is_save) - saves, 60);
        assert!(w.server().received().is_empty());
        w.save_fails = false;
        w.run(10_002);
        assert_eq!(w.status().state, RunState::Running);
        assert!(w.run_until(30 * MINUTE, |w| w.answered(0, b"x")));
        assert_eq!(w.server().received(), [b"x"]);
        w.restart();
        assert!(w.core.as_ref().unwrap().limits().enabled);
    }
}

/// Stored messages for a known server still go out, and the end of the work does not wait for the
/// file. A new server waits, because the file cannot keep the limit for the checks.
#[test]
fn a_file_that_is_not_writable_does_not_stop_the_requests() {
    for is_known in [true, false] {
        let mut w = budget(3_600_000);
        if is_known {
            w.uplink(0, b"first");
            assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"first")));
        }
        w.phone(|p| p.network = NetworkState::Offline);
        w.uplink(0, b"x");
        assert!(w.run_until(5 * MINUTE, |w| w.status().stored_uplinks == 1));
        w.in_range = false;
        w.run(MINUTE);
        w.save_fails = true;
        let before = w.requests();
        w.phone(|p| p.network = NetworkState::Unmetered);
        w.run(5 * MINUTE);
        assert_eq!(w.status().stored_uplinks, u32::from(!is_known));
        assert_eq!(w.requests() - before, usize::from(is_known));
        assert!(w.step.as_ref().unwrap().idle);
        assert_eq!(w.status().pause, Some(PauseReason::Storage));
        w.save_fails = false;
        assert!(w.run_until(5 * MINUTE, |w| w.status().stored_uplinks == 0));
    }
}

#[test]
fn the_status_counts_the_devices_in_range() {
    let mut w = World::running();
    w.run(5_000);
    assert_eq!(w.status().devices_in_range, 1);
    w.add_device(NAME);
    w.run(5_000);
    assert_eq!(w.status().devices_in_range, 2);
    // A long time with new addresses and identifiers.
    for _ in 0..12 {
        w.run(5 * MINUTE);
        assert!((2..=4).contains(&w.status().devices_in_range));
    }
    // The adapter hears of the end: a step at the right time changes the status.
    w.in_range = false;
    w.run(29_000);
    assert!(w.status().devices_in_range >= 2);
    w.run(2_000);
    assert_eq!(w.status().devices_in_range, 0);
    assert!(w.step.as_ref().unwrap().status_changed);
    // Other devices do not count.
    let peer = "other".to_string();
    w.event(Event::Discovered {
        peer,
        service_uuids: vec![],
        service_data: vec![],
        rssi: None,
        connectable: Some(true),
    });
    assert_eq!(w.status().devices_in_range, 0);
    w.in_range = true;
    w.run(5_000);
    assert_eq!(w.status().devices_in_range, 2);
    w.limits(|l| l.enabled = false);
    assert_eq!(w.status().devices_in_range, 0);
}

// --- Short run time -----------------------------------------------------------------------------

/// A world on Android in the background with `ms` of run time.
fn budget(ms: u32) -> World {
    let mut w = World::running();
    w.options.platform = Platform::Android;
    w.restart();
    w.limits(|l| l.background = true);
    w.phone(|p| {
        p.app = AppState::Background;
        p.run_time_left_ms = Some(ms);
    });
    w
}

#[test]
fn no_connection_and_no_request_at_the_end_of_the_run_time() {
    let mut w = budget(5_900);
    w.uplink(0, b"x");
    w.run(MINUTE);
    assert_eq!((w.connects(), w.requests()), (0, 0));
    assert!(scanning(&w), "the scan of the system continues");
    // More run time.
    w.phone(|p| p.run_time_left_ms = Some(60_000));
    w.run(5_000);
    assert_eq!(w.connects(), 1);
}

#[test]
fn everything_ends_two_seconds_before_the_end() {
    let mut w = budget(10_000);
    let start = w.now;
    // The device waits for the server, so its session stays open.
    w.server_hangs = true;
    w.uplink(0, b"x");
    assert!(w.run_until(3_000, |w| w.status().open_sessions == 1));
    // 3 s before the end the gateway stops to wait for the server. The session ends in order.
    w.run_until(MINUTE, |w| w.status().open_sessions == 0);
    assert!(
        (7_000..=8_000).contains(&(w.now - start)),
        "{}",
        w.now - start
    );
    w.run_until(MINUTE, |w| w.step.as_ref().unwrap().idle);
    for (at, a) in &w.log {
        if let Action::Http { request, .. } = a {
            assert_eq!(u64::from(request.timeout_ms), start + 9_000 - at);
        }
    }
    assert!(w.requests() > 0);
    let s = w.status();
    assert_eq!((s.open_sessions, s.forwarding), (0, false));
    // The content is on the disk. The process can end now.
    let stored = s.stored_uplinks;
    w.kill();
    w.phone.run_time_left_ms = None;
    w.start();
    assert_eq!(w.status().stored_uplinks, stored);
}

/// A session that does not end in order is cut.
#[test]
fn an_open_session_ends_two_seconds_before_the_end() {
    let mut w = budget(6_500);
    w.connect_hangs = true;
    w.uplink(0, b"x");
    assert!(w.run_until(400, |w| w.connects() == 1));
    let peer = w.log.iter().find_map(|(_, a)| match a {
        Action::Connect { peer, .. } => Some(peer.clone()),
        _ => None,
    });
    let peer = peer.unwrap();
    w.event(Event::Connected {
        peer: peer.clone(),
        att_mtu: 185,
    });
    assert_eq!(w.status().open_sessions, 1);
    let left = 4_500 - 400;
    w.run(left - 1);
    assert_eq!(w.status().open_sessions, 1);
    w.run(401);
    assert_eq!(w.status().open_sessions, 0);
    let step = w.step.clone().unwrap();
    assert!(is_save(&step.actions[0]) && step.idle);
    assert_eq!(step.actions[1..], [Action::Disconnect { peer }]);
}

/// The process was suspended and continues hours later with a tick. The core starts no work with
/// the old budget.
#[test]
fn tick_after_a_suspension_starts_nothing() {
    let mut w = budget(20_000);
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"x");
    assert!(w.run_until(15_000, |w| w.status().stored_uplinks == 1));
    w.phone(|p| {
        p.network = NetworkState::Unmetered;
        p.run_time_left_ms = Some(3_100);
    });
    w.in_range = false;
    let before = w.requests();
    // No event of the world runs meanwhile.
    w.now += 2 * HOUR;
    w.event(Event::Tick);
    assert_eq!(w.requests(), before);
    w.phone(|p| p.run_time_left_ms = Some(20_000));
    w.run(2_000);
    assert!(w.requests() > before);
}

#[test]
fn idle_after_the_stored_uplinks_are_sent() {
    let mut w = budget(3_600_000);
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"x");
    assert!(w.run_until(MINUTE, |w| w.status().stored_uplinks == 1));
    w.in_range = false;
    w.run(MINUTE);
    assert!(w.step.as_ref().unwrap().idle);
    w.phone(|p| {
        p.network = NetworkState::Unmetered;
        p.run_time_left_ms = Some(20_000);
    });
    assert!(!w.step.as_ref().unwrap().idle);
    let start = w.now;
    assert!(w.run_until(10_000, |w| w.step.as_ref().unwrap().idle));
    assert_eq!(w.status().stored_uplinks, 0);
    assert!(w.now - start < 3_000, "{}", w.now - start);
    // `idle` means that the file has everything.
    let file = w.file.clone();
    w.run(5_000);
    assert_eq!(w.file, file);
}

#[test]
fn an_attempt_without_a_result_ends_after_10_s() {
    let mut w = World::running();
    w.connect_hangs = true;
    w.uplink(0, b"x");
    assert!(w.run_until(MINUTE, |w| w.connects() == 1));
    let start = w.now;
    let ends = |w: &World| w.count(|a| matches!(a, Action::Disconnect { .. }));
    assert!(w.run_until(MINUTE, |w| ends(w) == 1));
    assert_eq!(w.now - start, 10_000);
}
