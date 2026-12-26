//! Limits that must survive the end of the process.
//!
//! `courier_gateway::Snapshot` has the caches only. The system can start the app again every few
//! seconds, and each start would give new hourly limits, forget failed consent checks (spec 6.1)
//! and the wait before the next sync (spec 6.4), and connect to a device again within the
//! hold-down (spec 4.6). This module keeps these values.

use courier_core::consts::{
    CONSENT_FAILURE_FIRST, CONSENT_FAILURE_MAX, CONSENT_NEW_FAILED_PER_HOUR,
    CONSENT_NEW_TOTAL_PER_HOUR, HOLD_DOWN, SYNC_RETRY_FIRST, SYNC_RETRY_MAX,
};
use courier_gateway::{Duration, Eid, Instant, ServerName};
use std::collections::{BTreeMap, VecDeque};

const HOUR: Duration = Duration::from_hours(1);
const HOLDS_MAX: usize = 1024;
const FAILED_NAMES_MAX: usize = 512;
const WAITS_MAX: usize = 512;
/// Longest wait that a server can ask for. The state machine uses the same value.
pub(crate) const RETRY_AFTER_MAX: Duration = Duration::from_hours(24);

/// Events of the last hour. Each value is the time at which the event leaves the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Window(pub VecDeque<Instant>);

impl Window {
    fn record(&mut self, now: Instant) {
        self.0.push_back(now.plus(HOUR));
    }
    fn count(&self, now: Instant) -> usize {
        self.0.iter().filter(|t| !now.reached(**t)).count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Hold {
    pub until: Instant,
    /// The hold-down comes from an earlier state machine. The present one does not know it.
    pub restored: bool,
}

/// Failed consent check of a name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FailedName {
    pub failures: u32,
    pub until: Instant,
    /// The count of the failures ends at this time: 24 h after `until`.
    pub forget: Instant,
}

/// The next sync with a server waits after a failure or an overload.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Wait {
    pub until: Instant,
    /// The server asked for the wait. A new network does not end it.
    pub overloaded: bool,
    pub failures: u32,
}

/// `first`, doubled for each failure after the first one, at most `max`.
fn doubling(first: Duration, failures: u32, max: Duration) -> Duration {
    let factor = 1u64 << failures.saturating_sub(1).min(20);
    Duration(first.0.saturating_mul(factor)).min(max)
}

/// Decision about a consent check that the state machine wants to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Check {
    Run,
    /// A cached failure exists.
    Failed,
    /// A limit per hour is reached.
    Later,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Guard {
    /// Sessions that ended, by the EID as advertised.
    pub holds: BTreeMap<Eid, Hold>,
    pub sessions: Window,
    pub checks: Window,
    pub failed_checks: Window,
    pub failed_names: BTreeMap<ServerName, FailedName>,
    pub waits: BTreeMap<ServerName, Wait>,
}

impl Guard {
    /// Removes what has no effect any more.
    pub fn prune(&mut self, now: Instant) {
        self.holds.retain(|_, h| !now.reached(h.until));
        for w in [
            &mut self.sessions,
            &mut self.checks,
            &mut self.failed_checks,
        ] {
            w.0.retain(|t| !now.reached(*t));
        }
        self.failed_names.retain(|_, f| !now.reached(f.forget));
        // A further failure within this time doubles the wait.
        self.waits
            .retain(|_, w| !now.reached(w.until.plus(SYNC_RETRY_MAX)));
    }

    /// The wait before the next sync with `name`.
    pub fn sync_wait(&self, name: &ServerName, now: Instant) -> Option<Wait> {
        self.waits
            .get(name)
            .copied()
            .filter(|w| !now.reached(w.until))
    }

    /// The table of spec 6.4, as in the state machine. `asked`: the server is overloaded, and the
    /// inner value is `Retry-After` in seconds.
    pub fn sync_failed(&mut self, name: &ServerName, asked: Option<Option<u32>>, now: Instant) {
        if self.waits.len() >= WAITS_MAX && !self.waits.contains_key(name) {
            let old = self.waits.iter().min_by_key(|(_, w)| w.until);
            if let Some(n) = old.map(|(n, _)| n.clone()) {
                self.waits.remove(&n);
            }
        }
        let w = self.waits.entry(name.clone()).or_insert(Wait {
            until: now,
            overloaded: false,
            failures: 0,
        });
        let time = match asked {
            Some(s) => {
                w.overloaded = true;
                s.map_or(SYNC_RETRY_FIRST, |s| Duration::from_secs(s.max(1).into()))
                    .min(RETRY_AFTER_MAX)
            }
            None => {
                w.overloaded &= !now.reached(w.until);
                w.failures = w.failures.saturating_add(1);
                doubling(SYNC_RETRY_FIRST, w.failures, SYNC_RETRY_MAX)
            }
        };
        w.until = w.until.max(now.plus(time));
    }

    pub fn sync_passed(&mut self, name: &ServerName) {
        self.waits.remove(name);
    }

    /// The phone has a network again. A failure says nothing about the new one.
    pub fn new_network(&mut self) {
        self.waits.retain(|_, w| w.overloaded);
    }

    /// The state machine was replaced. It does not know the hold-downs of the old one.
    pub fn new_machine(&mut self) {
        self.holds.values_mut().for_each(|h| h.restored = true);
    }

    pub fn session_ended(&mut self, eid: Eid, now: Instant) {
        if self.holds.len() >= HOLDS_MAX {
            let old = self.holds.iter().min_by_key(|(_, h)| h.until);
            if let Some(eid) = old.map(|(e, _)| *e) {
                self.holds.remove(&eid);
            }
        }
        let until = now.plus(HOLD_DOWN);
        let restored = false;
        self.holds.insert(eid, Hold { until, restored });
    }

    pub fn is_held(&self, eid: &Eid, now: Instant) -> bool {
        self.holds
            .get(eid)
            .is_some_and(|h| h.restored && !now.reached(h.until))
    }

    pub fn session_started(&mut self, now: Instant) {
        self.sessions.record(now);
    }

    pub fn session_limit_reached(&self, per_hour: u16, now: Instant) -> bool {
        self.sessions.count(now) >= usize::from(per_hour)
    }

    /// Counts every check, also the ones for names that passed before. This is stricter than spec
    /// 6.1, which limits the checks for new names. `running` is the number of checks without a
    /// result: each of them can fail.
    pub fn check(&mut self, name: &ServerName, running: usize, now: Instant) -> Check {
        if self
            .failed_names
            .get(name)
            .is_some_and(|f| !now.reached(f.until))
        {
            return Check::Failed;
        }
        if self.checks.count(now) >= CONSENT_NEW_TOTAL_PER_HOUR as usize
            || self.failed_checks.count(now) + running >= CONSENT_NEW_FAILED_PER_HOUR as usize
        {
            return Check::Later;
        }
        self.checks.record(now);
        Check::Run
    }

    pub fn check_passed(&mut self, name: &ServerName) {
        self.failed_names.remove(name);
    }

    pub fn check_failed(&mut self, name: &ServerName, now: Instant) {
        self.failed_checks.record(now);
        if self.failed_names.len() >= FAILED_NAMES_MAX && !self.failed_names.contains_key(name) {
            let old = self.failed_names.iter().min_by_key(|(_, f)| f.until);
            if let Some(n) = old.map(|(n, _)| n.clone()) {
                self.failed_names.remove(&n);
            }
        }
        let f = self.failed_names.entry(name.clone()).or_insert(FailedName {
            failures: 0,
            until: now,
            forget: now,
        });
        f.failures = f.failures.saturating_add(1);
        let time = doubling(CONSENT_FAILURE_FIRST, f.failures, CONSENT_FAILURE_MAX);
        f.until = now.plus(time);
        // As in the state machine: a further failure within this time doubles the time.
        f.forget = f.until.plus(CONSENT_FAILURE_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: u64) -> Instant {
        Instant::from_millis(s * 1000)
    }
    fn name(i: usize) -> ServerName {
        ServerName::new(&format!("n{i}.example")).unwrap()
    }

    #[test]
    fn failed_name_blocks_and_the_time_doubles() {
        let mut g = Guard::default();
        assert_eq!(g.check(&name(0), 0, t(0)), Check::Run);
        g.check_failed(&name(0), t(0));
        assert_eq!(g.check(&name(0), 0, t(299)), Check::Failed);
        assert_eq!(g.check(&name(0), 0, t(300)), Check::Run);
        g.check_failed(&name(0), t(300));
        assert_eq!(g.check(&name(0), 0, t(899)), Check::Failed);
        for _ in 0..100 {
            g.check_failed(&name(0), t(300));
        }
        assert_eq!(g.failed_names[&name(0)].until, t(300 + 86_400));
        g.check_passed(&name(0));
        g.failed_checks.0.clear();
        assert_eq!(g.check(&name(0), 0, t(900)), Check::Run);
    }

    #[test]
    fn waits_before_a_sync() {
        let mut g = Guard::default();
        let until = |g: &Guard, now| g.sync_wait(&name(0), t(now)).map(|w| w.until);
        assert_eq!(until(&g, 0), None);
        for (now, end) in [(0, 60), (60, 180), (180, 420)] {
            g.sync_failed(&name(0), None, t(now));
            assert_eq!(until(&g, end - 1), Some(t(end)));
            assert_eq!(until(&g, end), None);
        }
        for _ in 0..40 {
            g.sync_failed(&name(0), None, t(420));
        }
        assert_eq!(until(&g, 420), Some(t(420 + 3600)));
        // The longest wait counts. The one that the server asked for stays with a new network.
        g.sync_failed(&name(0), Some(None), t(420));
        assert_eq!(until(&g, 420), Some(t(420 + 3600)));
        g.new_network();
        assert!(until(&g, 420).is_some());
        g.sync_passed(&name(0));
        assert_eq!(until(&g, 420), None);
        for (asked, wait) in [(None, 60), (Some(0), 1), (Some(u32::MAX), 86_400)] {
            g = Guard::default();
            g.sync_failed(&name(0), Some(asked), t(0));
            assert_eq!(until(&g, 0), Some(t(wait)));
        }
        g = Guard::default();
        g.sync_failed(&name(0), None, t(0));
        g.new_network();
        assert_eq!(until(&g, 0), None);
    }

    #[test]
    fn checks_per_hour() {
        let mut g = Guard::default();
        for i in 0..30 {
            assert_eq!(g.check(&name(i), 0, t(i as u64)), Check::Run);
        }
        assert_eq!(g.check(&name(30), 0, t(3599)), Check::Later);
        assert_eq!(g.check(&name(30), 0, t(3600)), Check::Run);
        assert_eq!(g.check(&name(31), 0, t(3600)), Check::Later);
        let mut g = Guard::default();
        for i in 0..10 {
            g.check_failed(&name(i), t(0));
        }
        assert_eq!(g.check(&name(10), 0, t(3599)), Check::Later);
        assert_eq!(g.check(&name(10), 10, t(3600)), Check::Later);
        assert_eq!(g.check(&name(10), 0, t(3600)), Check::Run);
    }

    #[test]
    fn holds_and_tables_are_bounded() {
        let mut g = Guard::default();
        for i in 0..5000u32 {
            let mut e = [0; 6];
            e[..4].copy_from_slice(&i.to_be_bytes());
            g.session_ended(Eid::short(e), t(1));
            g.check_failed(&name(i as usize), t(1));
            g.sync_failed(&name(i as usize), Some(Some(10 + i)), t(1));
        }
        assert_eq!((g.holds.len(), g.failed_names.len()), (1024, 512));
        assert_eq!(g.waits.len(), 512);
        assert!(
            g.sync_wait(&name(4999), t(5000)).is_some(),
            "the longest waits stay"
        );
        let last = *g.holds.keys().last().unwrap();
        assert!(!g.is_held(&last, t(2)), "the machine knows its own holds");
        g.new_machine();
        assert!(g.is_held(&last, t(60)) && !g.is_held(&last, t(61)));
        g.prune(t(100_000_000));
        assert_eq!(g, Guard::default());
    }
}
