//! Limits that must survive the end of the process.
//!
//! `courier_gateway::Snapshot` has the caches only. The system can start the app again every few
//! seconds, and each start would give new hourly limits, forget failed consent checks (spec 6.1)
//! and connect to a device again within the hold-down (spec 4.6). This module keeps these values.

use courier_core::consts::{
    CONSENT_FAILURE_FIRST, CONSENT_FAILURE_MAX, CONSENT_NEW_FAILED_PER_HOUR,
    CONSENT_NEW_TOTAL_PER_HOUR, HOLD_DOWN,
};
use courier_gateway::{Duration, Eid, Instant, ServerName};
use std::collections::{BTreeMap, VecDeque};

const HOUR: Duration = Duration::from_hours(1);
const HOLDS_MAX: usize = 1024;
const FAILED_NAMES_MAX: usize = 512;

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
        let factor = 1u64 << (f.failures - 1).min(20);
        let time = Duration(CONSENT_FAILURE_FIRST.0.saturating_mul(factor));
        f.until = now.plus(time.min(CONSENT_FAILURE_MAX));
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
        }
        assert_eq!((g.holds.len(), g.failed_names.len()), (1024, 512));
        let last = *g.holds.keys().last().unwrap();
        assert!(!g.is_held(&last, t(2)), "the machine knows its own holds");
        g.new_machine();
        assert!(g.is_held(&last, t(60)) && !g.is_held(&last, t(61)));
        g.prune(t(100_000_000));
        assert_eq!(g, Guard::default());
    }
}
