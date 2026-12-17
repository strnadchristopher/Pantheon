//! The composer's history auto-suggest, as the CLI does it (prompt_toolkit's
//! `AutoSuggestFromHistory`): the draft's last line, when not blank, is matched
//! against every line of every past prompt, newest first, and the first line
//! that extends it supplies the rest.
//!
//! Past prompts are this chat's own plus the profile's shared prompt history
//! (`<profile home>/.hermes_history`, the file the CLI and TUI keep), read and
//! appended through the owner's `prompt.history.*`. The cache is bound to one
//! machine and profile: a different scope starts empty, so a suggestion never
//! crosses profiles.
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};

/// Re-read at most this often while the user types, so prompts typed in a
/// terminal meanwhile show up.
pub const REFRESH: Duration = Duration::from_secs(60);
pub const MAX_ENTRIES: usize = 1000;

#[derive(Debug, Serialize)]
pub struct ListPromptHistory {}
impl Method for ListPromptHistory {
    const NAME: &'static str = "prompt.history.list";
    type Reply = PromptHistoryEntries;
}

#[derive(Debug, Deserialize)]
pub struct PromptHistoryEntries {
    #[serde(default)]
    pub entries: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct AddPromptHistory {
    pub text: String,
}
impl Method for AddPromptHistory {
    const NAME: &'static str = "prompt.history.add";
    type Reply = Value;
}

/// The rest of the first past line that adds non-whitespace text to the draft's last line.
pub fn suggest<'a>(draft: &str, entries: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let line = &draft[draft.rfind('\n').map_or(0, |index| index + 1)..];
    if line.trim().is_empty() {
        return None;
    }
    entries.into_iter().find_map(|entry| {
        entry
            .rsplit('\n')
            .filter_map(|candidate| candidate.strip_prefix(line))
            .find(|rest| !rest.trim().is_empty())
            .map(str::to_owned)
    })
}

#[derive(Debug, Default)]
pub struct PromptHistory {
    scope: Option<String>,
    entries: Vec<String>,
    loaded_at: Option<Instant>,
    pending: bool,
    /// Sent since the in-flight read began: the file it returns may not hold them yet.
    sent_during_read: Vec<String>,
}

impl PromptHistory {
    /// Bind to the connection's machine and profile. A different scope drops
    /// everything the previous one held.
    pub fn bind(&mut self, scope: &str) {
        if self.scope.as_deref() != Some(scope) {
            *self = Self {
                scope: Some(scope.to_owned()),
                ..Self::default()
            };
        }
    }

    pub fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }

    /// Whether a read is due: bound, none in flight, and the last one is stale.
    pub fn due(&self, now: Instant) -> bool {
        self.scope.is_some()
            && !self.pending
            && self
                .loaded_at
                .is_none_or(|at| now.saturating_duration_since(at) >= REFRESH)
    }

    pub fn begin_read(&mut self) {
        self.pending = true;
        self.sent_during_read.clear();
    }

    /// A read for `scope` finished. `None` is a failed read (an older backend
    /// without the method): the cache keeps what it has and retries later.
    pub fn finish_read(&mut self, scope: &str, fetched: Option<Vec<String>>, now: Instant) {
        if self.scope.as_deref() != Some(scope) {
            return;
        }
        if let Some(fetched) = fetched {
            self.entries = dedupe(self.sent_during_read.drain(..).chain(fetched));
        }
        self.pending = false;
        self.loaded_at = Some(now);
    }

    /// Record a sent prompt so it completes at once. Returns the text to append
    /// to the shared file, or `None` for a blank prompt.
    pub fn remember(&mut self, text: &str) -> Option<String> {
        let text = text.trim();
        if text.is_empty() || self.scope.is_none() {
            return None;
        }
        let entries = std::mem::take(&mut self.entries);
        self.entries = dedupe(std::iter::once(text.to_owned()).chain(entries));
        if self.pending {
            self.sent_during_read.insert(0, text.to_owned());
        }
        Some(text.to_owned())
    }

    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(String::as_str)
    }
}

fn dedupe(entries: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    entries
        .into_iter()
        .filter(|entry| seen.insert(entry.clone()))
        .take(MAX_ENTRIES)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_extends_from_the_newest_matching_line() {
        let entries = [
            "deploy staging",
            "fix the tests\nfix the flaky test",
            "fix the build",
        ];
        assert_eq!(suggest("fix", entries).as_deref(), Some(" the flaky test"));
        assert_eq!(
            suggest("notes\nde", entries).as_deref(),
            Some("ploy staging")
        );
        // A blank last line, an exact match or no match suggests nothing.
        assert_eq!(suggest("fix\n", entries), None);
        assert_eq!(suggest("   ", entries), None);
        assert_eq!(suggest("deploy staging", entries), None);
        assert_eq!(suggest("ship", entries), None);
        assert_eq!(suggest("deploy staging", ["deploy staging \t"]), None);
        assert_eq!(
            suggest(
                "notes\ndeploy staging",
                ["deploy staging \u{2003}", "deploy staging today"],
            )
            .as_deref(),
            Some(" today")
        );
    }

    #[test]
    fn a_new_scope_never_sees_the_previous_profiles_prompts() {
        let now = Instant::now();
        let mut history = PromptHistory::default();
        assert!(!history.due(now));
        history.bind("machine\nwork");
        assert!(history.due(now));
        history.begin_read();
        assert!(!history.due(now));
        history.finish_read("machine\nwork", Some(vec!["private plan".into()]), now);
        assert_eq!(
            suggest("priv", history.entries()).as_deref(),
            Some("ate plan")
        );
        history.bind("machine\npersonal");
        assert_eq!(history.entries().count(), 0);
        // A late reply for the old scope is dropped.
        history.finish_read("machine\nwork", Some(vec!["private plan".into()]), now);
        assert_eq!(suggest("priv", history.entries()), None);
    }

    #[test]
    fn prompts_sent_during_a_read_survive_it_and_repeats_collapse() {
        let now = Instant::now();
        let mut history = PromptHistory::default();
        history.bind("scope");
        history.begin_read();
        assert_eq!(history.remember("  ship it \n").as_deref(), Some("ship it"));
        assert_eq!(history.remember("   "), None);
        history.finish_read("scope", Some(vec!["older".into(), "ship it".into()]), now);
        assert_eq!(history.entries().collect::<Vec<_>>(), ["ship it", "older"]);
        assert!(!history.due(now + Duration::from_secs(5)));
        assert!(history.due(now + REFRESH));
        // A failed read keeps the cache.
        history.begin_read();
        history.finish_read("scope", None, now);
        assert_eq!(history.entries().count(), 2);
    }
}
