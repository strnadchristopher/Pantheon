//! Needs You and Done (`docs/notifications-contract.md`), the pure pieces: the wire shapes and the
//! book of what this device has shown. The gateway decides that a person is notified and with what
//! words; the book only decides that one id alerts here once. State lives in `notices_ui.rs`, the
//! system's own notifications in `os_notice.rs`.
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

/// Announced in `gateway.ready` `features`. Without it, nothing notifies.
pub const FEATURE: &str = "notifications";
pub const CHANGED: &str = "notification.changed";
/// On connecting, one this device never showed is shown only when it is this fresh.
const FRESH_SECS: f64 = 600.;
/// Ids kept so a replay or a restart never alerts twice. Far more than a week of them.
const REMEMBERED: usize = 1000;
const FILE: &str = "notifications.json";

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    NeedsYou,
    Done,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    /// Anything but `open` is not to be shown.
    #[default]
    #[serde(other)]
    Cleared,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Notification {
    pub id: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub audience: crate::conclave::View,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub routine_id: Option<String>,
    #[serde(default)]
    pub session_name: String,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub agent_name: Option<String>,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub answers: Vec<Choice>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub state: State,
}

impl Notification {
    /// The title with its thread named in full: `Needs You: Project / Agent / Thread`. A chat
    /// without an agent keeps the gateway's words.
    pub fn shown_title(&self) -> String {
        let Some(agent) = self.agent_name.as_deref() else {
            return self.title.clone();
        };
        let Some(before) = self
            .title
            .strip_suffix(self.session_name.as_str())
            .filter(|_| !self.session_name.is_empty())
        else {
            return self.title.clone();
        };
        let thread = crate::wire::thread_label(Some(agent), &self.session_name);
        match self.project_name.as_deref() {
            Some(project) => format!("{before}{project} / {thread}"),
            None => format!("{before}{thread}"),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Changed {
    pub notification: Notification,
}

#[derive(Debug, Serialize)]
pub struct List {}

#[derive(Debug, Deserialize)]
pub struct Listed {
    pub notifications: Vec<Notification>,
}

impl Method for List {
    const NAME: &'static str = "notifications.list";
    type Reply = Listed;
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClearReason {
    Opened,
    Dismissed,
}

#[derive(Debug, Serialize)]
pub struct Clear {
    pub ids: Vec<String>,
    pub reason: ClearReason,
}

#[derive(Debug, Deserialize)]
pub struct ClearedCount {}

impl Method for Clear {
    const NAME: &'static str = "notifications.clear";
    type Reply = ClearedCount;
}

/// One tap on Yes or No. Every retry of the tap sends exactly this again.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Answer {
    pub id: String,
    pub answer: String,
    pub request_id: String,
}

#[derive(Debug, Deserialize)]
pub struct Answered {
    pub outcome: String,
    #[serde(default)]
    pub message: String,
}

impl Method for Answer {
    const NAME: &'static str = "notifications.answer";
    type Reply = Answered;
}

impl Answered {
    /// What to tell the person: nothing when the answer reached its question.
    pub fn told(self) -> Option<String> {
        (self.outcome != "accepted").then(|| {
            if self.message.trim().is_empty() {
                "That question is no longer waiting. Nothing was done.".into()
            } else {
                self.message
            }
        })
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Reconciled {
    pub show: Vec<Notification>,
    pub remove: Vec<String>,
    /// Cleared here while the gateway could not hear it: tell it again.
    pub again: Vec<String>,
}

/// Which notifications are open here, and every id this device has already dealt with.
#[derive(Debug, Default)]
pub struct Book {
    open: BTreeMap<String, Notification>,
    seen: VecDeque<String>,
    cleared: VecDeque<String>,
    /// Opened by an event while `notifications.list` was out: its reply may not know them yet.
    since_read: BTreeSet<String>,
}

fn remember(ids: &mut VecDeque<String>, id: &str) -> bool {
    if ids.iter().any(|held| held == id) {
        return false;
    }
    ids.push_back(id.to_owned());
    while ids.len() > REMEMBERED {
        ids.pop_front();
    }
    true
}

impl Book {
    pub fn load(directory: Option<&Path>) -> Self {
        let seen = directory
            .and_then(|directory| std::fs::read(directory.join(FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            seen,
            ..Self::default()
        }
    }

    /// Ids only: no session name or ask is written to disk.
    pub fn store(&self, directory: Option<&Path>) {
        let Some(directory) = directory else { return };
        let path = directory.join(FILE);
        let next = path.with_extension("json.next");
        let written = serde_json::to_vec(&self.seen)
            .map_err(std::io::Error::from)
            .and_then(|bytes| std::fs::write(&next, bytes))
            .and_then(|()| std::fs::rename(&next, &path));
        if let Err(error) = written {
            eprintln!("Could not remember shown notifications: {error}");
        }
    }

    pub fn get(&self, id: &str) -> Option<&Notification> {
        self.open.get(id)
    }

    /// An open one arrived. The notification to show, or `None` when it already alerted here.
    pub fn opened(&mut self, notification: Notification) -> Option<Notification> {
        if notification.kind == Kind::Unknown
            || self.cleared.iter().any(|id| *id == notification.id)
        {
            return None;
        }
        self.since_read.insert(notification.id.clone());
        self.open
            .insert(notification.id.clone(), notification.clone());
        remember(&mut self.seen, &notification.id).then_some(notification)
    }

    /// Cleared here or anywhere: it never opens again.
    pub fn cleared(&mut self, id: &str) -> Option<Notification> {
        remember(&mut self.cleared, id);
        remember(&mut self.seen, id);
        self.open.remove(id)
    }

    /// `notifications.list` is going out.
    pub fn reading(&mut self) {
        self.since_read.clear();
    }

    pub fn listed(&mut self, listed: Vec<Notification>, now: f64) -> Reconciled {
        let current: BTreeSet<&str> = listed.iter().map(|item| item.id.as_str()).collect();
        let remove: Vec<String> = self
            .open
            .keys()
            .filter(|id| !current.contains(id.as_str()) && !self.since_read.contains(*id))
            .cloned()
            .collect();
        for id in &remove {
            self.cleared(id);
        }
        let again = listed
            .iter()
            .filter(|item| self.cleared.contains(&item.id))
            .map(|item| item.id.clone())
            .collect();
        // Newest first on the wire; shown oldest first, so the newest ends on top.
        let show = listed
            .into_iter()
            .rev()
            .filter(|item| item.state == State::Open)
            .filter_map(|item| self.opened(item))
            .filter(|item| now - item.created_at <= FRESH_SECS)
            .collect();
        Reconciled {
            show,
            remove,
            again,
        }
    }

    /// The open ones about any of these chats.
    pub fn about(&self, sessions: &[String]) -> Vec<String> {
        self.open
            .values()
            .filter(|item| {
                item.session_id
                    .as_ref()
                    .is_some_and(|session| sessions.contains(session))
            })
            .map(|item| item.id.clone())
            .collect()
    }

    /// Another machine or profile: what this one showed is not that one's. Seen ids stay.
    pub fn forget_open(&mut self) -> Vec<String> {
        self.since_read.clear();
        std::mem::take(&mut self.open).into_keys().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn note(id: &str, session: &str, created_at: f64) -> Notification {
        serde_json::from_value(json!({
            "id": id, "kind": "needs_you", "session_id": session, "routine_id": null,
            "session_name": "Usage hold", "title": "Needs You: Usage hold",
            "body": "Merge PR #131 into beta?",
            "answers": [{"id": "yes", "label": "Yes"}, {"id": "no", "label": "No"}],
            "created_at": created_at, "state": "open", "cleared_reason": null, "later_field": 1
        }))
        .unwrap()
    }

    #[test]
    fn a_thread_is_named_by_its_project_and_agent() {
        let mut note = note("a", "s", 1.0);
        assert_eq!(note.shown_title(), "Needs You: Usage hold");
        note.agent_name = Some("Greg".into());
        assert_eq!(note.shown_title(), "Needs You: Greg / Usage hold");
        note.project_name = Some("Pantheon".into());
        assert_eq!(
            note.shown_title(),
            "Needs You: Pantheon / Greg / Usage hold"
        );
    }

    #[test]
    fn one_id_alerts_once_across_replay_reconnect_and_restart() {
        let dir = std::env::temp_dir().join(format!("notifications-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut book = Book::load(Some(&dir));
        assert!(book.opened(note("a", "s", 100.)).is_some());
        assert!(book.opened(note("a", "s", 100.)).is_none());
        book.reading();
        assert!(
            book.listed(vec![note("a", "s", 100.)], 101.)
                .show
                .is_empty()
        );
        book.store(Some(&dir));

        let mut restarted = Book::load(Some(&dir));
        let after = restarted.listed(vec![note("a", "s", 100.)], 102.);
        assert_eq!(after, Reconciled::default());
        // Still open, so opening its chat still clears it.
        assert_eq!(restarted.about(&["s".into()]), ["a"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cleared_one_never_opens_again_even_when_the_clear_came_first() {
        let mut book = Book::default();
        assert!(book.cleared("a").is_none());
        assert!(book.opened(note("a", "s", 100.)).is_none());
        assert!(book.get("a").is_none());
    }

    #[test]
    fn connecting_late_shows_only_fresh_ones_and_drops_what_was_cleared_meanwhile() {
        let mut book = Book::default();
        book.opened(note("gone", "s1", 1000.));
        book.reading();
        let result = book.listed(
            vec![note("new", "s3", 1990.), note("old", "s2", 1000.)],
            2000.,
        );
        assert_eq!(result.remove, ["gone"]);
        let shown: Vec<_> = result.show.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(shown, ["new"]);
        assert!(book.get("old").is_some());
    }

    #[test]
    fn one_that_opens_while_the_list_is_out_survives_its_reply() {
        let mut book = Book::default();
        book.reading();
        book.opened(note("a", "s", 100.));
        assert_eq!(book.listed(Vec::new(), 101.), Reconciled::default());
        assert!(book.get("a").is_some());
    }

    #[test]
    fn one_dismissed_while_offline_is_cleared_again_and_not_shown() {
        let mut book = Book::default();
        book.opened(note("a", "s", 100.));
        book.cleared("a");
        let result = book.listed(vec![note("a", "s", 100.)], 101.);
        assert!(result.show.is_empty());
        assert_eq!(result.again, ["a"]);
    }

    #[test]
    fn an_unknown_kind_or_state_is_never_shown() {
        let mut book = Book::default();
        let mut odd = note("a", "s", 100.);
        odd.kind = serde_json::from_value(json!("finished")).unwrap();
        assert!(book.opened(odd).is_none());
        assert_eq!(
            serde_json::from_value::<State>(json!("paused")).unwrap(),
            State::Cleared
        );
    }

    #[test]
    fn only_an_answer_that_reached_its_question_is_silent() {
        let reply = |outcome: &str, message: &str| {
            Answered {
                outcome: outcome.into(),
                message: message.into(),
            }
            .told()
        };
        assert_eq!(reply("accepted", "Sent."), None);
        assert_eq!(
            reply("already_answered", "Answered on your phone."),
            Some("Answered on your phone.".into())
        );
        assert!(reply("expired", "").is_some());
    }
}
