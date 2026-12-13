//! When the native-plugin inventory (`plugins.manage {action:list}`) is fetched, and what a failed
//! fetch means. Single-flight: one `list` at most is outstanding, and the next refresh is scheduled
//! from the reply rather than from the send, so a slow gateway is never stacked with copies.
//! A failed background refresh keeps the last good inventory; a failed first load retries with
//! backoff and reports once when the retries are spent.
use std::time::{Duration, Instant};

/// Background refresh cadence once an inventory is loaded. The gateway emits no plugin-change event
/// to clients, so this is the only way an out-of-band install shows up; explicit reloads (toggle,
/// install) still go out at once.
pub const POLL: Duration = Duration::from_secs(30);
/// Delays before retrying a first load that failed.
pub const BACKOFF: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// What the caller does with a failed reply.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// An inventory is already loaded: keep it and say nothing.
    KeepLastGood,
    /// The first load failed; another attempt is scheduled.
    Retry,
    /// The first load and all its retries failed: report once.
    Surface,
}

#[derive(Debug, Default)]
pub struct InventorySync {
    in_flight: bool,
    loaded: bool,
    /// Consecutive failures since the last success.
    failures: usize,
    /// When the next request may go out; `None` means now.
    due: Option<Instant>,
    /// An explicit reload arrived while a request was outstanding.
    stale: bool,
    reported: bool,
}

impl InventorySync {
    pub fn in_flight(&self) -> bool {
        self.in_flight
    }
    pub fn loaded(&self) -> bool {
        self.loaded
    }
    /// Claim the next send if it is due and nothing is outstanding.
    pub fn begin(&mut self, now: Instant) -> bool {
        if self.in_flight || self.due.is_some_and(|due| now < due) {
            return false;
        }
        self.in_flight = true;
        self.stale = false;
        true
    }
    /// An explicit reload (after a toggle or install). Sends at once when idle; otherwise the
    /// outstanding reply is followed immediately by a fresh request.
    pub fn reload(&mut self, now: Instant) -> bool {
        if self.in_flight {
            self.stale = true;
            return false;
        }
        self.due = None;
        self.begin(now)
    }
    pub fn succeeded(&mut self, now: Instant) {
        self.in_flight = false;
        self.loaded = true;
        self.failures = 0;
        self.reported = false;
        self.due = (!self.stale).then(|| now + POLL);
    }
    pub fn failed(&mut self, now: Instant) -> Failure {
        self.in_flight = false;
        if self.loaded {
            self.due = (!self.stale).then(|| now + POLL);
            return Failure::KeepLastGood;
        }
        let delay = BACKOFF.get(self.failures).copied();
        self.failures += 1;
        match delay {
            Some(delay) => {
                self.due = Some(now + delay);
                Failure::Retry
            }
            None => {
                self.due = Some(now + POLL);
                if std::mem::replace(&mut self.reported, true) {
                    Failure::Retry
                } else {
                    Failure::Surface
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn single_flight_until_the_reply() {
        let t = Instant::now();
        let mut s = InventorySync::default();
        assert!(s.begin(t));
        for later in [1, 10, 35, 120] {
            assert!(!s.begin(t + secs(later)), "no overlap at +{later}s");
        }
        s.succeeded(t + secs(40));
        assert!(!s.begin(t + secs(41)));
        assert!(!s.begin(t + secs(69)));
        // Interval runs from the reply (40 s), not the send (0 s).
        assert!(s.begin(t + secs(70)));
    }

    #[test]
    fn background_failure_keeps_last_good() {
        let t = Instant::now();
        let mut s = InventorySync::default();
        assert!(s.begin(t));
        s.succeeded(t);
        assert!(s.begin(t + POLL));
        assert_eq!(s.failed(t + POLL + secs(35)), Failure::KeepLastGood);
        assert!(s.loaded());
        assert!(!s.begin(t + POLL + secs(36)));
        assert!(s.begin(t + POLL * 2 + secs(35)));
        // Repeated background failures stay quiet.
        assert_eq!(s.failed(t + POLL * 3), Failure::KeepLastGood);
    }

    #[test]
    fn first_load_backs_off_then_reports_once() {
        let t = Instant::now();
        let mut s = InventorySync::default();
        let mut now = t;
        assert!(s.begin(now));
        for delay in BACKOFF {
            assert_eq!(s.failed(now), Failure::Retry);
            assert!(!s.begin(now + delay - secs(1)));
            now += delay;
            assert!(s.begin(now));
        }
        assert_eq!(s.failed(now), Failure::Surface);
        // Still tries on the slow cadence, but never reports again.
        now += POLL;
        assert!(s.begin(now));
        assert_eq!(s.failed(now), Failure::Retry);
        now += POLL;
        assert!(s.begin(now));
        s.succeeded(now);
        assert!(s.loaded());
    }

    #[test]
    fn success_resets_backoff() {
        let t = Instant::now();
        let mut s = InventorySync::default();
        assert!(s.begin(t));
        assert_eq!(s.failed(t), Failure::Retry);
        assert!(s.begin(t + BACKOFF[0]));
        s.succeeded(t + BACKOFF[0]);
        assert_eq!(s.failures, 0);
    }

    #[test]
    fn reload_is_immediate_when_idle_and_deferred_when_busy() {
        let t = Instant::now();
        let mut s = InventorySync::default();
        assert!(s.begin(t));
        s.succeeded(t);
        // Idle: a toggle reloads at once despite the poll interval.
        assert!(s.reload(t + secs(1)));
        // Busy: no second request, but the reply is followed by one straight away.
        assert!(!s.reload(t + secs(2)));
        assert!(!s.begin(t + secs(2)));
        s.succeeded(t + secs(3));
        assert!(s.begin(t + secs(3)));
        s.succeeded(t + secs(4));
        assert!(!s.begin(t + secs(5)));
    }
}
