//! The position in sightings: which server gets it and how exact, when the core asks for it, and
//! what stays on the phone.

use courier_core::sync::{Location, SyncRequest};
use courier_mobile_core::*;
use courier_mobile_testkit::*;

const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;
const OTHER: &str = "other.example.org";

fn here() -> Position {
    Position {
        latitude: 48.137_154,
        longitude: 11.576_124,
        accuracy_m: Some(12),
        age_ms: 0,
    }
}
const EXACT: Location = Location {
    lat: 481_372,
    lon: 115_761,
    accuracy: Some(12),
};
const COARSE: Location = Location {
    lat: 481_400,
    lon: 115_800,
    accuracy: None,
};

/// A phone with this use of the location, near a device of [`NAME`] and one of [`OTHER`].
fn world(location: LocationUse, exact: &[&str]) -> World {
    let mut w = World::running();
    w.add_server(OTHER);
    w.add_device(OTHER);
    w.position = Some(Some(here()));
    w.limits(|l| {
        l.location = location;
        l.exact_servers = exact.iter().map(|n| n.to_string()).collect();
    });
    w
}

/// An exchange with each device.
fn carry(w: &mut World) {
    w.uplink(0, b"to the first");
    w.uplink(1, b"to the other");
    let done = |w: &World| w.answered(0, b"to the first") && w.answered(1, b"to the other");
    assert!(w.run_until(15 * MINUTE, done));
    w.run(5_000);
}

/// The bodies as they went over the wire.
fn bodies(w: &World, server: &str) -> Vec<SyncRequest> {
    let sync = |a: &Action| match a {
        Action::Http { request, .. } if request.host == server && !request.body.is_empty() => {
            Some(SyncRequest::decode(&request.body).unwrap())
        }
        _ => None,
    };
    w.log.iter().filter_map(|(_, a)| sync(a)).collect()
}

fn locations(w: &World, server: &str) -> Vec<Location> {
    let sightings = bodies(w, server).into_iter().flat_map(|b| b.sightings);
    sightings.filter_map(|s| s.location).collect()
}

fn carried(w: &World) -> Vec<String> {
    w.core.as_ref().unwrap().carried_servers(w.time())
}

#[test]
fn exact_goes_only_to_chosen_servers() {
    let mut w = world(LocationUse::Exact, &[OTHER]);
    carry(&mut w);
    let (first, other) = (locations(&w, NAME), locations(&w, OTHER));
    assert!(!first.is_empty() && !other.is_empty());
    assert!(first.iter().all(|l| *l == COARSE), "{first:?}");
    assert!(other.iter().all(|l| *l == EXACT), "{other:?}");
}

#[test]
fn exact_without_a_chosen_server_is_coarse() {
    for (location, chosen) in [
        (LocationUse::Exact, &[][..]),
        // A list without effect: the user picked the lower level.
        (LocationUse::Coarse, &[NAME, OTHER][..]),
    ] {
        let mut w = world(location, chosen);
        carry(&mut w);
        for server in [NAME, OTHER] {
            let sent = locations(&w, server);
            assert!(!sent.is_empty() && sent.iter().all(|l| *l == COARSE));
        }
    }
}

#[test]
fn off_sends_no_location_and_requests_no_position() {
    let mut w = world(LocationUse::Off, &[NAME, OTHER]);
    let position = Some(here());
    w.event(Event::Position { position });
    carry(&mut w);
    w.event(Event::Position { position });
    w.run(5 * MINUTE);
    assert_eq!(w.position_requests(), 0);
    assert!(locations(&w, NAME).is_empty() && locations(&w, OTHER).is_empty());
    // The person picks the lower level later: the core has no earlier position.
    w.limits(|l| l.location = LocationUse::Coarse);
    w.position = None;
    w.run(5 * MINUTE);
    assert!(locations(&w, NAME).is_empty());
}

#[test]
fn a_pickup_requests_one_position() {
    let mut w = World::running();
    w.limits(|l| l.location = LocationUse::Coarse);
    w.position = Some(Some(here()));
    w.run(MINUTE);
    let idle_requests = w.position_requests();
    w.uplink(0, b"one");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"one")));
    w.run(5_000);
    let times = |w: &World| -> Vec<u64> {
        let asked = |a: &Action| *a == Action::RequestPosition;
        w.log
            .iter()
            .filter(|(_, a)| asked(a))
            .map(|(t, _)| *t)
            .collect()
    };
    let asked = times(&w);
    assert!(asked.len() > idle_requests);
    assert!(asked.windows(2).all(|t| t[1] - t[0] >= MINUTE), "{asked:?}");
    // While the device stays, one sighting with location per identifier and interval of the server,
    // which is 60 s here.
    w.run(30 * MINUTE);
    let mut located: Vec<_> = Vec::new();
    for (t, a) in &w.log {
        if let Action::Http { request, .. } = a {
            if request.host == NAME && !request.body.is_empty() {
                let body = SyncRequest::decode(&request.body).unwrap();
                let with = body.sightings.into_iter().filter(|s| s.location.is_some());
                located.extend(with.map(|s| (s.eid, t - 1000 * u64::from(s.age.unwrap()))));
            }
        }
    }
    let all = located.len();
    located.sort();
    let same = |w: &[(_, u64)]| w[0].0 != w[1].0 || w[1].1 - w[0].1 >= MINUTE - 1000;
    assert!(located.windows(2).all(same), "{located:?}");
    assert!(times(&w).windows(2).all(|t| t[1] - t[0] >= MINUTE));
    assert!(times(&w).len() <= all + 1, "{:?} {all}", times(&w));
}

/// The message cannot go out, and the product stays near for an hour.
#[test]
fn a_waiting_message_causes_one_request_per_session() {
    type Case = (&'static str, fn(&mut World));
    let cases: [Case; 5] = [
        ("offline", |w| {
            w.phone(|p| p.network = NetworkState::Offline)
        }),
        ("mobile data not permitted", |w| {
            w.limits(|l| l.metered = false);
            w.phone(|p| p.network = NetworkState::Metered);
        }),
        ("the server fails", |w| {
            w.on_request = Some(Box::new(|r| {
                (r.method == HttpMethod::Post).then_some(HttpResult::Failed)
            }))
        }),
        ("the server hangs", |w| w.server_hangs = true),
        ("in the background", |w| {
            w.phone(|p| {
                p.network = NetworkState::Offline;
                p.app = AppState::Background;
            })
        }),
    ];
    // The app gives a position, says that it has none, or gives no answer.
    for answer in [Some(Some(here())), Some(None), None] {
        for (name, prepare) in cases {
            let mut w = World::running();
            w.limits(|l| {
                l.location = LocationUse::Coarse;
                l.background = true;
            });
            w.position = answer;
            prepare(&mut w);
            w.uplink(0, b"one");
            w.run(60 * MINUTE);
            let (asked, sessions) = (w.position_requests(), w.connects());
            assert!(asked > 0 && asked <= sessions, "{name}: {asked} {sessions}");
            assert!(sessions < 10, "{name}: {sessions}");
        }
    }
}

#[test]
fn an_offline_pickup_brings_its_location_later() {
    let mut w = World::running();
    w.limits(|l| l.location = LocationUse::Coarse);
    w.position = Some(Some(here()));
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"one");
    assert!(w.run_until(5 * MINUTE, |w| w.position_requests() > 0));
    w.run(5 * MINUTE);
    // The phone has no other position after this.
    w.position = None;
    let last = |a: &Action| *a == Action::RequestPosition;
    let asked = w.log.iter().rev().find(|(_, a)| last(a)).unwrap().0;
    w.phone(|p| p.network = NetworkState::Unmetered);
    w.run(10_000);
    let located: Vec<_> = bodies(&w, NAME)
        .into_iter()
        .flat_map(|b| b.sightings)
        .filter(|s| s.location.is_some())
        .collect();
    assert_eq!(located.len(), 1);
    assert_eq!(located[0].location, Some(COARSE));
    // The time of the pickup, not the time of the request. The product was heard since.
    let pickup = (w.now - asked) / 1000;
    let age = u64::from(located[0].age.unwrap());
    // The product is heard for at most 30 s more with the same position.
    assert!(
        pickup > 60 && (pickup - 45..=pickup).contains(&age),
        "{pickup} {age}"
    );
}

#[test]
fn not_idle_while_a_position_is_awaited() {
    // The app gives no answer.
    let mut w = World::running();
    w.limits(|l| l.location = LocationUse::Coarse);
    w.uplink(0, b"one");
    assert!(w.run_until(5 * MINUTE, |w| w.position_requests() > 0));
    let asked = w.now;
    let idle = |w: &World| w.step.as_ref().unwrap().idle;
    assert!(w.run_until(MINUTE, |w| w.answered(0, b"one") || w.now > asked + 14_000));
    w.in_range = false;
    while w.now < asked + 14_900 {
        assert!(!idle(&w), "idle after {} ms", w.now - asked);
        w.run(100);
    }
    assert!(w.run_until(20_000, idle));
    assert!(w.now >= asked + 15_000);

    // The answer comes. The sighting goes out before the core is idle.
    let mut w = World::running();
    w.limits(|l| l.location = LocationUse::Coarse);
    w.position = Some(Some(here()));
    w.uplink(0, b"one");
    assert!(w.run_until(5 * MINUTE, |w| w.position_requests() > 0));
    let asked = w.now;
    assert!(w.run_until(MINUTE, idle));
    assert!(w.now < asked + 15_000);
    assert_eq!(locations(&w, NAME), [COARSE]);

    // A budget of the system that ends does not wait for the answer.
    let mut w = World::running();
    w.limits(|l| {
        l.location = LocationUse::Coarse;
        l.background = true;
    });
    w.phone(|p| {
        p.app = AppState::Background;
        p.run_time_left_ms = Some(10_000);
    });
    w.uplink(0, b"one");
    assert!(w.run_until(10_000, |w| w.position_requests() > 0));
    assert!(w.run_until(10_000, idle));
}

#[test]
fn an_old_position_is_dropped() {
    for (age_ms, sent) in [(30_001, false), (0, true)] {
        let mut w = world(LocationUse::Exact, &[NAME, OTHER]);
        w.position = Some(Some(Position { age_ms, ..here() }));
        carry(&mut w);
        assert!(w.position_requests() > 0);
        assert_eq!(!locations(&w, NAME).is_empty(), sent, "{age_ms}");
    }
    // A position that is none.
    for (latitude, longitude) in [(f64::NAN, 7.0), (91.0, 7.0), (50.0, -180.1)] {
        let mut w = world(LocationUse::Exact, &[NAME, OTHER]);
        w.position = Some(Some(Position {
            latitude,
            longitude,
            ..here()
        }));
        carry(&mut w);
        assert!(locations(&w, NAME).is_empty());
    }
}

#[test]
fn no_position_in_the_saved_state() {
    let mut w = world(LocationUse::Exact, &[NAME, OTHER]);
    // Offline: the sightings with the position wait in the memory only.
    w.phone(|p| p.network = NetworkState::Offline);
    w.uplink(0, b"to the first");
    assert!(w.run_until(MINUTE, |w| w.status().stored_uplinks > 0));
    w.run(20_000);
    w.phone(|p| p.network = NetworkState::Unmetered);
    w.uplink(1, b"to the other");
    let done = |w: &World| w.answered(0, b"to the first") && w.answered(1, b"to the other");
    assert!(w.run_until(15 * MINUTE, done));
    w.phone(|p| p.app = AppState::Background);
    assert!(!locations(&w, NAME).is_empty());
    let saves: Vec<_> = w
        .log
        .iter()
        .filter_map(|(_, a)| match a {
            Action::Save { state } => Some(state),
            _ => None,
        })
        .collect();
    assert!(saves.len() > 5);
    for v in [EXACT.lat, EXACT.lon, COARSE.lat, COARSE.lon] {
        // The CBOR form of an integer between 65536 and 2^32: 0x1a and four bytes.
        let coded = [&[0x1a][..], &v.to_be_bytes()].concat();
        let has = |s: &&Vec<u8>| s.windows(5).any(|w| w == coded);
        assert!(!saves.iter().any(has), "{v}");
    }
}

#[test]
fn carried_servers_lists_only_servers_that_answered_an_uplink() {
    let mut w = world(LocationUse::Exact, &[]);
    assert!(carried(&w).is_empty());
    // The consent check of the other server fails.
    w.on_request = Some(Box::new(|r| {
        (r.host == OTHER).then_some(HttpResult::NoConnection)
    }));
    w.uplink(0, b"one");
    w.uplink(1, b"two");
    assert!(w.run_until(15 * MINUTE, |w| w.answered(0, b"one")));
    w.run(5 * MINUTE);
    assert_eq!(carried(&w), [NAME]);

    // The check passes and the sync fails.
    let mut w = world(LocationUse::Exact, &[]);
    w.on_request = Some(Box::new(|r| {
        (r.host == OTHER && r.method == HttpMethod::Post).then_some(HttpResult::Failed)
    }));
    w.uplink(0, b"one");
    w.uplink(1, b"two");
    assert!(w.run_until(15 * MINUTE, |w| w.answered(0, b"one")));
    w.run(5 * MINUTE);
    assert_eq!(carried(&w), [NAME]);

    // A server that got sightings only.
    let mut w = World::running();
    w.limits(|l| l.location = LocationUse::Exact);
    w.uplink(0, b"one");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"one")));
    w.erase();
    assert!(carried(&w).is_empty());
    let before = bodies(&w, NAME).len();
    w.run(30 * MINUTE);
    let sent = bodies(&w, NAME).split_off(before);
    assert!(!sent.is_empty());
    assert!(sent.iter().all(|b| b.uplinks.is_empty()));
    assert!(carried(&w).is_empty());
}

#[test]
fn carried_servers_forget_after_7_days() {
    let mut w = world(LocationUse::Off, &[]);
    w.uplink(0, b"one");
    assert!(w.run_until(5 * MINUTE, |w| w.answered(0, b"one")));
    w.uplink(1, b"two");
    assert!(w.run_until(15 * MINUTE, |w| w.answered(1, b"two")));
    assert_eq!(carried(&w), [OTHER, NAME], "the newest first");
    w.in_range = false;
    w.restart();
    assert_eq!(carried(&w), [OTHER, NAME]);
    w.run(6 * DAY);
    w.restart();
    assert_eq!(carried(&w).len(), 2);
    // The names also leave the file, although no new event comes.
    let has = |w: &World, name: &str| {
        let file = w.file.as_ref().unwrap();
        file.windows(name.len()).any(|b| b == name.as_bytes())
    };
    assert!(has(&w, NAME) && has(&w, OTHER));
    w.run(DAY);
    assert!(carried(&w).is_empty());
    assert!(!has(&w, NAME) && !has(&w, OTHER));
}

#[test]
fn erase_clears_carried_servers_and_keeps_limits() {
    let mut w = world(LocationUse::Exact, &[NAME]);
    carry(&mut w);
    assert_eq!(carried(&w).len(), 2);
    let limits = w.core.as_ref().unwrap().limits();
    w.erase();
    assert!(carried(&w).is_empty());
    assert_eq!(w.core.as_ref().unwrap().limits(), limits);
    w.in_range = false;
    w.restart();
    assert!(carried(&w).is_empty());
    assert_eq!(w.core.as_ref().unwrap().limits(), limits);
    assert_eq!(limits.exact_servers, [NAME]);
}

#[test]
fn more_than_8_exact_servers_are_cut() {
    let mut w = World::new();
    let names: Vec<String> = (0..12).map(|i| format!("n{i}.example.com")).collect();
    w.limits(|l| l.exact_servers = names.clone());
    let applied = w.core.as_ref().unwrap().limits().exact_servers;
    assert_eq!(applied, names[..8]);
}

#[test]
fn an_invalid_server_name_is_removed() {
    let mut w = World::new();
    let names = [
        "",
        "UPPER.example.com",
        "a b.example.com",
        "10.0.0.1",
        NAME,
        NAME,
    ];
    w.limits(|l| l.exact_servers = names.map(String::from).to_vec());
    assert_eq!(w.core.as_ref().unwrap().limits().exact_servers, [NAME]);
}
