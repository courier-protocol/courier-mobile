//! The complete way of a message: device, mobile core, server and back.

use courier_mobile_core::*;
use courier_mobile_testkit::*;

const MINUTE: u64 = 60_000;

#[test]
fn uplink_and_response_in_one_session() {
    let mut w = World::running();
    w.uplink(0, b"first");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"first")));
    // The first contact needs a handshake. A later uplink needs one session.
    w.run(2 * MINUTE);
    let before = w.status().totals;
    w.uplink(0, b"second");
    assert!(w.run_until(MINUTE, |w| w.answered(0, b"second")));
    assert_eq!(
        w.server().received(),
        [b"first".to_vec(), b"second".to_vec()]
    );
    assert_eq!(w.devices[0].responses(b"second".to_vec()), [b"re:second"]);
    w.run(20_000);
    let s = w.status();
    assert_eq!(s.totals.sessions, before.sessions + 1);
    assert_eq!(s.totals.failed_requests, 0);
    assert!(s.totals.uplinks_forwarded >= 2 && s.totals.last_sync_unix_s.is_some());
    assert_eq!(
        (s.state, s.open_sessions, s.servers),
        (RunState::Running, 0, 1)
    );
    // The server has all uplinks.
    assert_eq!(s.stored_uplinks, 0);
}

#[test]
fn several_devices_and_servers() {
    let mut w = World::running();
    w.add_server("other.example.org");
    for _ in 0..3 {
        w.add_device(NAME);
        w.add_device("other.example.org");
    }
    for i in 0..7 {
        w.uplink(i, &[i as u8; 200]);
    }
    let all = |w: &World| (0..7).all(|i| w.answered(i, &[i as u8; 200]));
    assert!(w.run_until(15 * MINUTE, all));
    assert_eq!(w.server().received().len(), 4);
    assert_eq!(w.servers["other.example.org"].received().len(), 3);
}

#[test]
fn downlink_of_the_server() {
    let mut w = World::running();
    w.uplink(0, b"hello");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"hello")));
    w.run(2 * MINUTE);
    let d = w.devices[0].clone();
    assert!(w.server().downlink(w.now, d, b"do it".to_vec()));
    // The sighting of the device brings the downlink. The interval of the server is 60 s.
    assert!(w.run_until(20 * MINUTE, |w| !w.devices[0].executed().is_empty()));
    assert_eq!(w.devices[0].executed(), [b"do it"]);
    assert!(w.status().totals.downlinks_received >= 1);
}

#[test]
fn offline_phone_carries_uplinks() {
    let mut w = World::running();
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"carried");
    assert!(w.run_until(MINUTE, |w| w.status().stored_uplinks > 0));
    w.run(20_000);
    assert_eq!(w.requests(), 0);
    let s = w.status();
    assert!(!s.forwarding && s.scanning && s.state == RunState::Running);
    // The user closes the app. Hours later the phone is online, and the device is not in range.
    w.in_range = false;
    w.kill();
    w.run(3 * 3_600_000);
    w.phone.network = NetworkState::Unmetered;
    w.start();
    w.run(5_000);
    assert_eq!(w.status().totals.uplinks_forwarded, 1);
    assert_eq!(w.status().stored_uplinks, 0);
    assert_eq!(w.server().sync_requests().len(), 1);
    // The device comes back and completes the exchange.
    w.in_range = true;
    assert!(w.run_until(30 * MINUTE, |w| w.answered(0, b"carried")));
    assert_eq!(w.server().received(), [b"carried"]);
}

/// Android in the background with a budget of the system.
fn background(w: &mut World) {
    w.options.platform = Platform::Android;
    w.restart();
    w.limits(|l| l.background = true);
    w.phone(|p| {
        p.app = AppState::Background;
        p.run_time_left_ms = Some(3_600_000);
    });
}

/// A locked iPhone: the system reports a device only by its list of service UUIDs, once per address,
/// and gives a short run time. A process that the system started again works in the same way.
#[test]
fn locked_iphone_carries_uplinks() {
    let mut w = World::running();
    w.limits(|l| l.background = true);
    w.uplink(0, b"first");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"first")));
    w.run(2 * MINUTE);
    for (payload, relaunch) in [(b"locked", false), (b"killed", true)] {
        w.phone(|p| {
            p.app = AppState::Background;
            p.run_time_left_ms = Some(25_000);
        });
        if relaunch {
            w.kill();
            w.start();
        }
        assert!(w.status().scanning);
        // Without an uplink the device does not wake the phone.
        let sessions = w.status().totals.sessions;
        w.run(5_000);
        assert_eq!(w.status().totals.sessions, sessions);
        w.uplink(0, payload);
        assert!(w.run_until(20_000, |w| w.answered(0, payload)));
        assert_eq!(w.status().totals.sessions, sessions + 1);
        w.phone(|p| {
            p.app = AppState::Foreground;
            p.run_time_left_ms = None;
        });
        w.run(2 * MINUTE);
    }
    assert_eq!(w.server().received().len(), 3);
    assert_eq!(w.status().stored_uplinks, 0);
}

/// The system ends the process at one point, for every point of two exchanges: before each call
/// of the core and before each action.
#[test]
fn stop_at_every_point() {
    for in_background in [false, true] {
        let run = |kill_at: Option<usize>| {
            let mut w = World::running();
            if in_background {
                background(&mut w);
            }
            w.points = 0;
            w.kill_at = kill_at;
            for message in [b"one", b"two"] {
                w.uplink(0, message);
                let done = w.run_until(60 * MINUTE, |w| w.answered(0, message));
                assert!(done, "no response after a stop at point {kill_at:?}");
                w.run(90_000);
            }
            assert!(w.run_until(5_000, |w| w.core.is_some()));
            // The server got each message once, also if the gateway sent it twice.
            assert_eq!(w.server().received(), [b"one", b"two"], "{kill_at:?}");
            assert_eq!(w.status().stored_uplinks, 0, "{kill_at:?}");
            w
        };
        let points = run(None).points;
        assert!(points > 80, "{points}");
        for p in 1..=points {
            let w = run(Some(p));
            // The process ended at this point, and the choice of the user survived.
            assert!(w.points >= p && w.core.as_ref().unwrap().limits().enabled);
        }
    }
}

/// The core saves before the ACK goes out. The uplink then reaches the server without the device.
#[test]
fn stop_after_the_ack_loses_no_message() {
    for in_background in [false, true] {
        let mut w = World::running();
        if in_background {
            background(&mut w);
        }
        w.phone(|p| p.network = NetworkState::Offline);
        w.uplink(0, b"kept");
        assert!(w.run_until(MINUTE, |w| w.status().stored_uplinks == 1));
        // The save is the first action of the step with the ACK.
        let step = &w.step.as_ref().unwrap().actions;
        let save = |a: &Action| matches!(a, Action::Save { .. });
        let saves = w.log.iter().rposition(|(_, a)| save(a)).unwrap();
        assert!(
            matches!(w.log[saves + 1].1, Action::Write { .. }),
            "{step:?}"
        );
        w.in_range = false;
        w.kill();
        w.phone.network = NetworkState::Unmetered;
        w.start();
        w.run(5_000);
        let requests = w.server().sync_requests();
        assert_eq!((requests.len(), requests[0].uplinks.len()), (1, 1));
    }
}

#[test]
fn hold_down_survives_a_relaunch() {
    let mut w = World::running();
    w.uplink(0, b"a");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"a")));
    w.run(5 * MINUTE);
    w.uplink(0, b"b");
    assert!(w.run_until(MINUTE, |w| w.answered(0, b"b")));
    w.run_until(MINUTE, |w| w.status().open_sessions == 0);
    // The save comes with the end of the session.
    let ended = w.now;
    let connects = w.connects();
    w.restart();
    w.uplink(0, b"c");
    w.run(45_000);
    assert_eq!(w.connects(), connects, "connection within the hold-down");
    assert!(w.run_until(MINUTE, |w| w.answered(0, b"c")));
    assert!(w.now - ended >= 60_000 - 1000);
}

#[test]
fn messages_expire_after_a_day_also_in_the_file() {
    for (away_s, change_s, kept) in [
        (23 * 3600, 0, 1),
        (25 * 3600, 0, 0),
        // The wall clock moved back: the age is not known.
        (60, -7200, 0),
        (60, 30 * 3600, 0),
    ] {
        let mut w = World::running();
        w.phone(|p| p.network = NetworkState::Offline);
        w.uplink(0, b"old");
        assert!(w.run_until(MINUTE, |w| w.status().stored_uplinks > 0));
        w.run(30_000);
        w.in_range = false;
        w.kill();
        w.run(away_s * 1000);
        w.clock_change_s = change_s;
        let before = w.file.clone().unwrap().len();
        w.start();
        assert_eq!(w.status().stored_uplinks, kept);
        assert!(w.core.as_ref().unwrap().limits().enabled);
        w.run(15_000);
        let after = w.file.clone().unwrap().len();
        assert_eq!(after < before, kept == 0, "{before} {after}");
    }
    // The process runs all the time.
    let mut w = World::running();
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"old");
    assert!(w.run_until(MINUTE, |w| w.status().stored_uplinks > 0));
    w.run(30_000);
    w.in_range = false;
    let before = w.file.clone().unwrap().len();
    w.run(24 * 3_600_000 + 15_000);
    assert_eq!(w.status().stored_uplinks, 0);
    assert!(w.file.clone().unwrap().len() < before);
}
