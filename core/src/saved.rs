//! The saved state: 8 bytes of SHA-256 over the rest, then CBOR.
//!
//! A state that does not decode completely counts as no state. The defaults apply then, and the
//! gateway is off. The hash makes sure that a damaged file cannot switch the gateway on.
//! It is no protection against a party that can write the file.
//!
//! The CBOR has no absolute times of the monotonic clock. It has the rest of each time limit and
//! the wall clock at the time of the save.

use crate::guard::{FailedName, Guard, Hold, Wait, Window, RETRY_AFTER_MAX};
use crate::types::{Limits, LocationUse, Totals};
use courier_core::consts::{CONSENT_FAILURE_MAX, HOLD_DOWN};
use courier_core::ids::sha256;
use courier_gateway::{
    Duration, Eid, Instant, SavedDownlink, SavedName, SavedUplink, ServerName, Snapshot,
};
use minicbor::{Decoder, Encoder};

/// Version 3 has no `exact_servers` and no table of carried servers.
const VERSION: u8 = 4;
const HASH: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Saved {
    pub unix_s: u64,
    pub limits: Limits,
    pub cache: Snapshot,
    pub guard: Guard,
    pub totals: Totals,
    pub metered_day: u64,
    pub metered_bytes: u64,
    /// Servers that answered an uplink, with the day, newest first.
    pub carried: Vec<(ServerName, u64)>,
}

type Enc = Encoder<Vec<u8>>;
type EncError = minicbor::encode::Error<core::convert::Infallible>;

/// Encodes the state. `now` is the time to which the limits in `guard` relate.
pub(crate) fn encode(s: &Saved, now: Instant) -> Vec<u8> {
    let mut e = Encoder::new(Vec::new());
    // The writer is a vector, so the encoder has no error.
    let _ = write(&mut e, s, now);
    let body = e.into_writer();
    let mut out = sha256(&body)[..HASH].to_vec();
    out.extend(body);
    out
}

fn write(e: &mut Enc, s: &Saved, now: Instant) -> Result<(), EncError> {
    e.array(9)?.u8(VERSION)?.u64(s.unix_s)?;
    let l = &s.limits;
    e.array(10)?.bool(l.enabled)?.bool(l.background)?;
    e.bool(l.metered)?.u32(l.metered_kib_per_day)?;
    e.bool(l.only_while_charging)?.u8(l.min_battery_percent)?;
    e.u16(l.sessions_per_hour)?.u8(match l.location {
        LocationUse::Off => 0,
        LocationUse::Coarse => 1,
        LocationUse::Exact => 2,
    })?;
    e.u32(l.cache_kib)?;
    e.array(l.exact_servers.len() as u64)?;
    for n in &l.exact_servers {
        e.str(n)?;
    }

    e.array(3)?.array(s.cache.names.len() as u64)?;
    for n in &s.cache.names {
        e.array(3)?.str(n.name.as_str())?;
        e.bool(n.blobs)?.u64(n.valid_for.0)?;
    }
    e.array(s.cache.uplinks.len() as u64)?;
    for u in &s.cache.uplinks {
        e.array(4)?.str(u.name.as_str())?.bytes(u.eid.as_slice())?;
        e.u64(u.age.0)?.bytes(&u.msg)?;
    }
    e.array(s.cache.downlinks.len() as u64)?;
    for d in &s.cache.downlinks {
        e.array(7)?.str(d.name.as_str())?.bytes(&d.msg)?;
        e.u64(d.valid_for.0)?.bool(d.wake)?;
        ids(e, &d.tags)?;
        ids(e, &d.response_to)?;
        e.array(d.deliveries.len() as u64)?;
        for (eid, sent, acked) in &d.deliveries {
            e.array(3)?.bytes(eid.as_slice())?.u8(*sent)?.bool(*acked)?;
        }
    }

    let g = &s.guard;
    e.array(6)?.array(g.holds.len() as u64)?;
    for (eid, h) in &g.holds {
        e.array(2)?.bytes(eid.as_slice())?;
        e.u64(h.until.since(now).0)?;
    }
    for w in [&g.sessions, &g.checks, &g.failed_checks] {
        e.array(w.0.len() as u64)?;
        for t in &w.0 {
            e.u64(t.since(now).0)?;
        }
    }
    e.array(g.failed_names.len() as u64)?;
    for (n, f) in &g.failed_names {
        e.array(4)?.str(n.as_str())?.u32(f.failures)?;
        e.u64(f.until.since(now).0)?;
        e.u64(f.forget.since(now).0)?;
    }
    e.array(g.waits.len() as u64)?;
    for (n, w) in &g.waits {
        e.array(4)?.str(n.as_str())?.u64(w.until.since(now).0)?;
        e.bool(w.overloaded)?.u32(w.failures)?;
    }

    let t = &s.totals;
    e.array(10)?.u64(t.since_unix_s)?.u64(t.sessions)?;
    e.u64(t.uplinks_forwarded)?.u64(t.downlinks_received)?;
    e.u64(t.requests)?.u64(t.failed_requests)?;
    e.u64(t.bytes_sent)?.u64(t.bytes_received)?;
    e.u64(t.bytes_metered)?;
    match t.last_sync_unix_s {
        Some(v) => e.u64(v)?,
        None => e.null()?,
    };
    e.u64(s.metered_day)?.u64(s.metered_bytes)?;
    e.array(s.carried.len() as u64)?;
    for (n, day) in &s.carried {
        e.array(2)?.str(n.as_str())?.u64(*day)?;
    }
    Ok(())
}

fn ids(e: &mut Enc, v: &[[u8; 8]]) -> Result<(), EncError> {
    e.array(v.len() as u64)?;
    for id in v {
        e.bytes(id)?;
    }
    Ok(())
}

/// Decodes a state. The times in `guard` are relative to `now`; the caller did not subtract the
/// time since the save yet, see [`Saved::elapsed`].
pub(crate) fn decode(b: &[u8], now: Instant) -> Option<Saved> {
    let (hash, body) = b.split_at_checked(HASH)?;
    if sha256(body)[..HASH] != *hash {
        return None;
    }
    let mut d = Decoder::new(body);
    let s = read(&mut d, now)?;
    (d.position() == body.len()).then_some(s)
}

/// Reads the head of an array with `n` items.
fn array(d: &mut Decoder<'_>, n: u64) -> Option<()> {
    (d.array().ok()?? == n).then_some(())
}

/// Reads an array of any length. The length is not trusted: nothing is allocated for it.
fn list<T>(
    d: &mut Decoder<'_>,
    mut item: impl FnMut(&mut Decoder<'_>) -> Option<T>,
) -> Option<Vec<T>> {
    let n = d.array().ok()??;
    let mut out = Vec::new();
    for _ in 0..n {
        out.push(item(d)?);
    }
    Some(out)
}

fn name(d: &mut Decoder<'_>) -> Option<ServerName> {
    ServerName::new(d.str().ok()?).ok()
}
fn eid(d: &mut Decoder<'_>) -> Option<Eid> {
    Eid::from_slice(d.bytes().ok()?)
}
fn id(d: &mut Decoder<'_>) -> Option<[u8; 8]> {
    d.bytes().ok()?.try_into().ok()
}
/// The rest of a time limit, at most `max`, as a point in time.
fn until(d: &mut Decoder<'_>, now: Instant, max: Duration) -> Option<Instant> {
    Some(now.plus(Duration(d.u64().ok()?).min(max)))
}

fn read(d: &mut Decoder<'_>, now: Instant) -> Option<Saved> {
    let old = match (d.array().ok()??, d.u8().ok()?) {
        (9, VERSION) => false,
        (8, 3) => true,
        _ => return None,
    };
    let unix_s = d.u64().ok()?;
    array(d, if old { 9 } else { 10 })?;
    let limits = Limits {
        enabled: d.bool().ok()?,
        background: d.bool().ok()?,
        metered: d.bool().ok()?,
        metered_kib_per_day: d.u32().ok()?,
        only_while_charging: d.bool().ok()?,
        min_battery_percent: d.u8().ok()?,
        sessions_per_hour: d.u16().ok()?,
        location: match d.u8().ok()? {
            0 => LocationUse::Off,
            1 => LocationUse::Coarse,
            // The user of version 3 chose no server.
            2 if old => LocationUse::Coarse,
            2 => LocationUse::Exact,
            _ => return None,
        },
        cache_kib: d.u32().ok()?,
        exact_servers: match old {
            true => Vec::new(),
            false => list(d, |d| Some(name(d)?.as_str().into()))?,
        },
    };
    array(d, 3)?;
    let names = list(d, |d| {
        array(d, 3)?;
        Some(SavedName {
            name: name(d)?,
            blobs: d.bool().ok()?,
            valid_for: Duration(d.u64().ok()?),
        })
    })?;
    let uplinks = list(d, |d| {
        array(d, 4)?;
        Some(SavedUplink {
            name: name(d)?,
            eid: eid(d)?,
            age: Duration(d.u64().ok()?),
            msg: d.bytes().ok()?.to_vec(),
        })
    })?;
    let downlinks = list(d, |d| {
        array(d, 7)?;
        Some(SavedDownlink {
            name: name(d)?,
            msg: d.bytes().ok()?.to_vec(),
            valid_for: Duration(d.u64().ok()?),
            wake: d.bool().ok()?,
            tags: list(d, id)?,
            response_to: list(d, id)?,
            deliveries: list(d, |d| {
                array(d, 3)?;
                Some((eid(d)?, d.u8().ok()?, d.bool().ok()?))
            })?,
        })
    })?;
    array(d, 6)?;
    let holds = list(d, |d| {
        array(d, 2)?;
        let eid = eid(d)?;
        let until = until(d, now, HOLD_DOWN)?;
        let restored = true;
        Some((eid, Hold { until, restored }))
    })?;
    let mut window = || {
        let hour = Duration::from_hours(1);
        Some(Window(list(d, |d| until(d, now, hour))?.into()))
    };
    let (sessions, checks, failed_checks) = (window()?, window()?, window()?);
    let failed_names = list(d, |d| {
        array(d, 4)?;
        let name = name(d)?;
        let f = FailedName {
            failures: d.u32().ok()?,
            until: until(d, now, CONSENT_FAILURE_MAX)?,
            forget: until(d, now, Duration(2 * CONSENT_FAILURE_MAX.0))?,
        };
        Some((name, f))
    })?;
    let waits = list(d, |d| {
        array(d, 4)?;
        let name = name(d)?;
        let w = Wait {
            until: until(d, now, RETRY_AFTER_MAX)?,
            overloaded: d.bool().ok()?,
            failures: d.u32().ok()?,
        };
        Some((name, w))
    })?;
    array(d, 10)?;
    let totals = Totals {
        since_unix_s: d.u64().ok()?,
        sessions: d.u64().ok()?,
        uplinks_forwarded: d.u64().ok()?,
        downlinks_received: d.u64().ok()?,
        requests: d.u64().ok()?,
        failed_requests: d.u64().ok()?,
        bytes_sent: d.u64().ok()?,
        bytes_received: d.u64().ok()?,
        bytes_metered: d.u64().ok()?,
        last_sync_unix_s: d.decode().ok()?,
    };
    Some(Saved {
        unix_s,
        limits,
        cache: Snapshot {
            names,
            uplinks,
            downlinks,
        },
        guard: Guard {
            holds: holds.into_iter().collect(),
            sessions,
            checks,
            failed_checks,
            failed_names: failed_names.into_iter().collect(),
            waits: waits.into_iter().collect(),
        },
        totals,
        metered_day: d.u64().ok()?,
        metered_bytes: d.u64().ok()?,
        carried: match old {
            true => Vec::new(),
            false => list(d, |d| {
                array(d, 2)?;
                Some((name(d)?, d.u64().ok()?))
            })?,
        },
    })
}

impl Saved {
    /// Time since the save. `None` if the wall clock moved back.
    pub fn elapsed(&self, unix_s: u64) -> Option<Duration> {
        unix_s.checked_sub(self.unix_s).map(Duration::from_secs)
    }
}

/// Moves the time limits of `guard` forward by the time since the save.
pub(crate) fn shift(guard: &mut Guard, now: Instant, elapsed: Duration) {
    let sub = |t: &mut Instant| {
        *t = now.plus(Duration(t.since(now).0.saturating_sub(elapsed.0)));
    };
    guard.holds.values_mut().for_each(|h| sub(&mut h.until));
    for w in [
        &mut guard.sessions,
        &mut guard.checks,
        &mut guard.failed_checks,
    ] {
        w.0.iter_mut().for_each(sub);
    }
    for f in guard.failed_names.values_mut() {
        sub(&mut f.until);
        sub(&mut f.forget);
    }
    guard.waits.values_mut().for_each(|w| sub(&mut w.until));
    guard.prune(now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_limits;

    const NOW: Instant = Instant(5_000_000);

    fn sample() -> Saved {
        let name = ServerName::new("iot.example.com").unwrap();
        let mut guard = Guard::default();
        guard.session_ended(Eid::short([1; 6]), NOW);
        guard.new_machine();
        guard.session_started(NOW);
        guard.check(&name, 0, NOW);
        guard.check_failed(&name, NOW);
        guard.sync_failed(&name, Some(Some(900)), NOW);
        Saved {
            unix_s: 1_800_000_000,
            limits: Limits {
                enabled: true,
                location: LocationUse::Exact,
                exact_servers: vec!["iot.example.com".into()],
                ..default_limits()
            },
            cache: Snapshot {
                names: vec![SavedName {
                    name: name.clone(),
                    blobs: true,
                    valid_for: Duration(77),
                }],
                uplinks: vec![SavedUplink {
                    name: name.clone(),
                    eid: Eid::full([2; 8]),
                    age: Duration(9),
                    msg: vec![3; 300],
                }],
                downlinks: vec![SavedDownlink {
                    name: name.clone(),
                    tags: vec![[4; 8]; 3],
                    msg: vec![5; 20],
                    valid_for: Duration(1000),
                    wake: true,
                    response_to: vec![[6; 8]],
                    deliveries: vec![(Eid::short([7; 6]), 2, true)],
                }],
            },
            guard,
            totals: Totals {
                since_unix_s: 1,
                sessions: 2,
                bytes_metered: 5,
                last_sync_unix_s: Some(3),
                ..Totals::default()
            },
            metered_day: 20_000,
            metered_bytes: 12,
            carried: vec![(name, 20_000)],
        }
    }

    #[test]
    fn round_trip() {
        let mut s = sample();
        assert_eq!(decode(&encode(&s, NOW), NOW), Some(s.clone()));
        s.totals.last_sync_unix_s = None;
        s.cache = Snapshot::default();
        assert_eq!(decode(&encode(&s, NOW), NOW), Some(s));
    }

    /// The file has the bytes that version 3 of this code wrote.
    #[test]
    fn reads_a_version_3_state() {
        let s = decode(include_bytes!("state_v3.bin"), NOW).unwrap();
        let limits = Limits {
            enabled: true,
            background: true,
            metered: true,
            metered_kib_per_day: 2048,
            only_while_charging: true,
            min_battery_percent: 35,
            sessions_per_hour: 90,
            // It was `Exact`.
            location: LocationUse::Coarse,
            exact_servers: vec![],
            cache_kib: 512,
        };
        let want = Saved {
            limits,
            carried: vec![],
            ..sample()
        };
        assert_eq!(s, want);
        assert_eq!(decode(&encode(&s, NOW), NOW), Some(s));
    }

    fn hashed(body: &[u8]) -> Vec<u8> {
        [&sha256(body)[..HASH], body].concat()
    }

    #[test]
    fn rejects_version_5_and_damaged_version_4() {
        let good = encode(&sample(), NOW)[HASH..].to_vec();
        assert_eq!(good[..2], [0x89, VERSION]);
        assert!(decode(&hashed(&good), NOW).is_some());
        // Another version, and a version with the length of the other one.
        for head in [[0x89, 5], [0x89, 3], [0x88, 4], [0x88, 2]] {
            let body = [&head, &good[2..]].concat();
            assert_eq!(decode(&hashed(&body), NOW), None, "{head:?}");
        }
        // Without the last item, and with a name that is not valid.
        assert_eq!(decode(&hashed(&good[..good.len() - 1]), NOW), None);
        let at = good.windows(15).position(|w| w == b"iot.example.com");
        let mut body = good.clone();
        body[at.unwrap()] = b'/';
        assert_eq!(decode(&hashed(&body), NOW), None);
    }

    #[test]
    fn every_damage_gives_no_state() {
        let b = encode(&sample(), NOW);
        for n in 0..b.len() {
            assert_eq!(decode(&b[..n], NOW), None);
            let mut x = b.clone();
            x[n] ^= 0x01;
            assert_eq!(decode(&x, NOW), None);
        }
        assert_eq!(decode(&[b.as_slice(), &[0]].concat(), NOW), None);
    }

    /// The hash is no secret. A body with a correct hash must not cause a panic or a large
    /// allocation either.
    #[test]
    fn hostile_body_with_a_correct_hash() {
        let good = encode(&sample(), NOW)[HASH..].to_vec();
        let mut x = 1u64;
        for i in 0..200_000usize {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let mut body = good.clone();
            let at = i % body.len();
            body[at] = (x >> 40) as u8;
            if i % 3 == 0 {
                body.truncate((x >> 20) as usize % body.len());
            }
            let mut b = sha256(&body)[..HASH].to_vec();
            b.extend(body);
            if let Some(s) = decode(&b, NOW) {
                assert!(s
                    .guard
                    .sessions
                    .0
                    .iter()
                    .all(|t| t.since(NOW) <= Duration::from_hours(1)));
            }
        }
        // An array with 2^60 items.
        let body = [0x88, 1, 0x9b, 0x10, 0, 0, 0, 0, 0, 0, 0];
        let mut b = sha256(&body)[..HASH].to_vec();
        b.extend(body);
        assert_eq!(decode(&b, NOW), None);
    }

    #[test]
    fn shift_moves_all_limits() {
        let mut g = sample().guard;
        shift(&mut g, NOW, Duration::from_secs(50));
        assert_eq!(
            g.holds.values().next().unwrap().until,
            NOW + Duration::from_secs(10)
        );
        assert_eq!(g.sessions.0[0], NOW + Duration::from_secs(3550));
        let wait = g.waits.values().next().unwrap();
        assert_eq!(wait.until, NOW + Duration::from_secs(850));
        shift(&mut g, NOW, Duration::from_hours(48));
        assert!(g.holds.is_empty() && g.sessions.0.is_empty() && g.failed_names.is_empty());
    }
}
