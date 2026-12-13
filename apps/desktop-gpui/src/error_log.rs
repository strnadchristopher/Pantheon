//! The error tray: every error the workspace reports, newest last, kept out of
//! the chat stage. Settings lists them; the gear carries a dot while any are
//! unread. Identical consecutive reports fold into one row with a count.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many rows the tray keeps; older ones fall off the front.
pub const CAPACITY: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorEntry {
    pub message: String,
    pub first_seen: Instant,
    pub last_seen: Instant,
    pub count: u32,
}

#[derive(Default, Debug)]
pub struct ErrorLog {
    entries: VecDeque<ErrorEntry>,
    unread: bool,
    /// The last status-line value seen by `observe`, so a message that is
    /// merely still set is not logged again on every frame.
    observed: Option<String>,
}

impl ErrorLog {
    /// Records `message`. A repeat of the newest row bumps its count and time
    /// instead of adding a row. Blank messages are ignored.
    pub fn push(&mut self, message: impl Into<String>, now: Instant) {
        let message = message.into();
        let message = message.trim();
        if message.is_empty() {
            return;
        }
        self.observed = Some(message.to_owned());
        self.unread = true;
        if let Some(last) = self.entries.back_mut()
            && last.message == message
        {
            last.count = last.count.saturating_add(1);
            last.last_seen = now;
            return;
        }
        self.entries.push_back(ErrorEntry {
            message: message.to_owned(),
            first_seen: now,
            last_seen: now,
            count: 1,
        });
        while self.entries.len() > CAPACITY {
            self.entries.pop_front();
        }
    }

    /// Logs a status line that was set directly (not through `push`) the
    /// first time it is seen; an unchanged value is not logged again.
    pub fn observe(&mut self, status: Option<&str>, now: Instant) {
        let status = status.map(str::trim).filter(|status| !status.is_empty());
        if status == self.observed.as_deref() {
            return;
        }
        match status {
            Some(message) => self.push(message, now),
            None => self.observed = None,
        }
    }

    pub fn mark_read(&mut self) {
        self.unread = false;
    }

    pub fn has_unread(&self) -> bool {
        self.unread
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.unread = false;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = &ErrorEntry> {
        self.entries.iter().rev()
    }
}

/// A compact age: "now", "4m", "2h", "3d".
pub fn ago(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..45 => "now".into(),
        45..3_600 => format!("{}m", (seconds / 60).max(1)),
        3_600..86_400 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_fold_into_the_newest_row() {
        let start = Instant::now();
        let later = start + Duration::from_secs(30);
        let mut log = ErrorLog::default();
        log.push("Gateway disconnected", start);
        log.push("Gateway disconnected", later);
        assert_eq!(log.len(), 1);
        let entry = log.newest_first().next().unwrap();
        assert_eq!(entry.count, 2);
        assert_eq!(entry.first_seen, start);
        assert_eq!(entry.last_seen, later);
    }

    #[test]
    fn only_consecutive_repeats_fold() {
        let now = Instant::now();
        let mut log = ErrorLog::default();
        for message in ["a", "b", "a"] {
            log.push(message, now);
        }
        let messages: Vec<_> = log.newest_first().map(|e| e.message.as_str()).collect();
        assert_eq!(messages, ["a", "b", "a"]);
    }

    #[test]
    fn blank_messages_are_ignored_and_text_is_trimmed() {
        let now = Instant::now();
        let mut log = ErrorLog::default();
        log.push("   ", now);
        assert!(log.is_empty() && !log.has_unread());
        log.push("  oops \n", now);
        log.push("oops", now);
        assert_eq!(log.len(), 1);
        assert_eq!(log.newest_first().next().unwrap().message, "oops");
        assert_eq!(log.newest_first().next().unwrap().count, 2);
    }

    #[test]
    fn keeps_the_newest_fifty() {
        let now = Instant::now();
        let mut log = ErrorLog::default();
        for index in 0..CAPACITY + 7 {
            log.push(format!("error {index}"), now);
        }
        assert_eq!(log.len(), CAPACITY);
        let newest = log.newest_first().next().unwrap();
        assert_eq!(newest.message, format!("error {}", CAPACITY + 6));
        let oldest = log.newest_first().last().unwrap();
        assert_eq!(oldest.message, "error 7");
    }

    #[test]
    fn reading_clears_the_dot_until_the_next_error() {
        let now = Instant::now();
        let mut log = ErrorLog::default();
        assert!(!log.has_unread());
        log.push("first", now);
        assert!(log.has_unread());
        log.mark_read();
        assert!(!log.has_unread());
        assert_eq!(log.len(), 1, "reading keeps the rows");
        log.push("first", now);
        assert!(log.has_unread(), "a repeat is news too");
        log.clear();
        assert!(log.is_empty() && !log.has_unread());
    }

    #[test]
    fn observe_logs_a_status_once_per_change() {
        let now = Instant::now();
        let mut log = ErrorLog::default();
        log.observe(None, now);
        assert!(log.is_empty());
        log.observe(Some("Gateway disconnected"), now);
        log.observe(Some("Gateway disconnected"), now);
        assert_eq!(log.newest_first().next().unwrap().count, 1);
        log.observe(None, now);
        log.observe(Some("Gateway disconnected"), now);
        assert_eq!(log.newest_first().next().unwrap().count, 2);
        // A pushed message is already observed: its status is not logged twice.
        log.push("Could not save", now);
        log.observe(Some("Could not save"), now);
        assert_eq!(log.len(), 2);
        assert_eq!(log.newest_first().next().unwrap().count, 1);
    }

    #[test]
    fn ages_are_compact() {
        assert_eq!(ago(Duration::from_secs(3)), "now");
        assert_eq!(ago(Duration::from_secs(50)), "1m");
        assert_eq!(ago(Duration::from_secs(600)), "10m");
        assert_eq!(ago(Duration::from_secs(7_300)), "2h");
        assert_eq!(ago(Duration::from_secs(200_000)), "2d");
    }
}
