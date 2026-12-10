//! Bounded undo history. Typing bursts coalesce; every smart transaction is atomic.
use std::time::{Duration, Instant};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub text: String,
    pub anchor: usize,
    pub caret: usize,
    pub typed_only: bool,
}
#[derive(Default)]
pub struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    burst: Option<(Instant, usize)>,
}
impl History {
    pub fn record(&mut self, before: Snapshot, typing: bool, after: usize, now: Instant) {
        let grouped = typing
            && self.burst.is_some_and(|(at, caret)| {
                now.saturating_duration_since(at) < Duration::from_millis(650)
                    && before.caret == caret
                    && before.anchor == before.caret
            });
        if !grouped {
            self.undo.push(before);
            if self.undo.len() > 128 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.burst = typing.then_some((now, after));
    }
    pub fn break_burst(&mut self) {
        self.burst = None;
    }
    pub fn undo(&mut self, current: Snapshot) -> Option<Snapshot> {
        self.break_burst();
        let previous = self.undo.pop()?;
        self.redo.push(current);
        Some(previous)
    }
    pub fn redo(&mut self, current: Snapshot) -> Option<Snapshot> {
        self.break_burst();
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }
}
#[cfg(test)]
mod tests {
    use super::{History, Snapshot};
    use std::time::{Duration, Instant};
    fn state(text: &str) -> Snapshot {
        Snapshot {
            text: text.into(),
            anchor: text.len(),
            caret: text.len(),
            typed_only: true,
        }
    }
    #[test]
    fn typing_bursts_smart_edits_and_redo_are_atomic() {
        let mut h = History::default();
        let at = Instant::now();
        h.record(state(""), true, 1, at);
        h.record(state("a"), true, 2, at + Duration::from_millis(20));
        h.record(state("ab"), false, 6, at + Duration::from_millis(40));
        assert_eq!(h.undo(state("**ab**")), Some(state("ab")));
        assert_eq!(h.undo(state("ab")), Some(state("")));
        assert_eq!(h.redo(state("")), Some(state("ab")));
        h.record(state("ab"), true, 3, at + Duration::from_secs(2));
        assert_eq!(h.redo(state("abc")), None);
    }
}
