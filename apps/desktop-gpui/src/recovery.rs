//! Opt-in recovery checkpoints: a quiet offer to pick work back up after it stopped short.
//!
//! Three real signals raise one, and nothing else does:
//! - **Interrupted**: the gateway ended the turn `interrupted` without pausing it for a caller
//!   that continues it, and the person did not press Stop in this window (unless they stopped a
//!   stalled turn from its checkpoint, which asks to recover it).
//! - **Stalled**: `session.activity` reports the running turn as stalled.
//! - **Unanswered**: the stored transcript ends with the person's message or a tool result, and
//!   nothing is running: the reply never arrived (a crash, a restart, a lost owner).
//!
//! The offer never acts by itself. Resume sends one visible message; Leave remembers the choice
//! for that exact checkpoint so it does not return after a restart. Newer intent wins: a running
//! turn, a send in flight, a recovery prompt or a non-empty draft hides it.
use crate::wire::Message;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

/// What Resume sends. Visible in the transcript like anything the person types.
pub const RESUME_TEXT: &str = "Continue where you left off.";
/// Leave choices kept per profile; older ones fall off.
const REMEMBERED: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Interrupted,
    /// Seconds since the turn's last activity, when the gateway said.
    Stalled(Option<u64>),
    Unanswered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub kind: Kind,
    /// Names this exact checkpoint, so Leave applies to it and not to a later one.
    pub marker: String,
}

impl Checkpoint {
    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Interrupted => "Stopped before it finished",
            Kind::Stalled(_) => "No progress",
            Kind::Unanswered => "Your last message has no reply",
        }
    }

    /// The muted line beside the title.
    pub fn detail(&self) -> String {
        match self.kind {
            Kind::Interrupted => "Resume picks up from here".into(),
            Kind::Stalled(Some(seconds)) if seconds >= 60 => {
                format!("Quiet for {} min · Stop to recover", seconds / 60)
            }
            Kind::Stalled(_) => "The turn looks stuck · Stop to recover".into(),
            Kind::Unanswered => "The reply never arrived".into(),
        }
    }

    pub fn interrupted(session: &str, messages: &[Message]) -> Self {
        Self {
            kind: Kind::Interrupted,
            marker: format!("interrupted:{session}:{}", tail_mark(messages)),
        }
    }

    pub fn stalled(session: &str, last_activity_at: Option<f64>, quiet_for: Option<f64>) -> Self {
        Self {
            kind: Kind::Stalled(quiet_for.map(|s| s.max(0.) as u64)),
            marker: format!(
                "stalled:{session}:{}",
                last_activity_at.map_or(0, |at| at as i64)
            ),
        }
    }

    /// The stored transcript ends without a reply.
    pub fn unanswered(session: &str, messages: &[Message]) -> Option<Self> {
        let last = messages
            .iter()
            .rev()
            .find(|message| message.role != "system" && !message.archived)?;
        // A machine notice (a failed turn, a model switch) already told the person what happened.
        if crate::transcript::is_machine_notice(last) || reacted(messages) {
            return None;
        }
        let open = match last.role.as_str() {
            "user" => !last.text().trim().is_empty(),
            // A result the model still had to read. A command's printed output or a delivered
            // file answers no tool call, so the reply before it stands.
            "tool" => last
                .tool_call_id
                .as_deref()
                .is_some_and(|id| !id.is_empty()),
            // A tool call whose result never landed.
            "assistant" => last.text().trim().is_empty() && !last.tool_calls.is_empty(),
            _ => false,
        };
        // Named by the unanswered row's content, not its row id: a message pushed by this
        // window gets its durable id only when the transcript reloads, and Leave must still hold.
        open.then(|| Self {
            kind: Kind::Unanswered,
            marker: format!(
                "unanswered:{session}:{:x}",
                Sha256::digest(format!("{}\0{}", last.role, last.text()).as_bytes())
            ),
        })
    }
}

/// The agent answered the person's last message with a reaction: the emoji is the reply.
fn reacted(messages: &[Message]) -> bool {
    const REACTION_TOOL: &str = "react_to_message";
    let Some(user) = messages.iter().rposition(|message| message.role == "user") else {
        return false;
    };
    crate::message_reactions::reactions(&messages[user])
        .iter()
        .any(|reaction| reaction.author == "agent")
        || messages[user + 1..].iter().any(|message| {
            message.name.as_deref() == Some(REACTION_TOOL)
                || message
                    .tool_calls
                    .iter()
                    .any(|call| call["function"]["name"] == REACTION_TOOL)
        })
}

/// The last durable row id, else the row count: stable across restarts for the same tail.
fn tail_mark(messages: &[Message]) -> String {
    messages
        .iter()
        .rev()
        .find_map(|message| message.row_id)
        .map_or_else(|| format!("n{}", messages.len()), |id| id.to_string())
}

/// What else is going on in the chat, newest intent first.
#[derive(Clone, Copy, Debug, Default)]
pub struct Quiet {
    pub running: bool,
    pub sending: bool,
    pub recovering: bool,
    pub draft_empty: bool,
    pub connected: bool,
}

/// Whether to show the checkpoint now. A stalled one shows only while its turn runs; the
/// others only when the chat is otherwise quiet.
pub fn visible(checkpoint: &Checkpoint, quiet: Quiet, left: &Left) -> bool {
    if left.contains(&checkpoint.marker)
        || !quiet.connected
        || quiet.recovering
        || !quiet.draft_empty
    {
        return false;
    }
    match checkpoint.kind {
        Kind::Stalled(_) => quiet.running,
        _ => !quiet.running && !quiet.sending,
    }
}

/// Checkpoints the person chose to leave, newest last. Private application state per profile.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Left {
    markers: VecDeque<String>,
}

impl Left {
    pub fn contains(&self, marker: &str) -> bool {
        self.markers.iter().any(|known| known == marker)
    }

    pub fn leave(&mut self, marker: String) {
        if !self.contains(&marker) {
            self.markers.push_back(marker);
            while self.markers.len() > REMEMBERED {
                self.markers.pop_front();
            }
        }
    }

    pub fn path(directory: &Path, scope: &str) -> PathBuf {
        directory.join(format!(
            "recovery-left-{:x}.json",
            Sha256::digest(scope.as_bytes())
        ))
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_vec(self)?)?;
        std::fs::rename(temp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(value: serde_json::Value) -> Vec<Message> {
        serde_json::from_value(value).unwrap()
    }

    const QUIET: Quiet = Quiet {
        running: false,
        sending: false,
        recovering: false,
        draft_empty: true,
        connected: true,
    };

    #[test]
    fn only_a_transcript_ending_without_a_reply_is_unanswered() {
        let answered = rows(json!([{"role": "user", "content": "hi", "row_id": 1},
                                   {"role": "assistant", "content": "hello", "row_id": 2}]));
        assert_eq!(Checkpoint::unanswered("s", &answered), None);
        let open = rows(json!([{"role": "user", "content": "hi", "row_id": 1},
                               {"role": "assistant", "content": "", "tool_calls": [{"id": "t"}], "row_id": 2},
                               {"role": "tool", "tool_call_id": "t", "content": "{}", "row_id": 3}]));
        let checkpoint = Checkpoint::unanswered("s", &open).unwrap();
        assert!(checkpoint.marker.starts_with("unanswered:s:"));
        assert_eq!(checkpoint.title(), "Your last message has no reply");
        // The same tail before and after it gets a durable row id is the same checkpoint.
        let local = rows(json!([{"role": "user", "content": "still there?"}]));
        let stored = rows(json!([{"role": "user", "content": "still there?", "row_id": 41}]));
        let other = rows(json!([{"role": "user", "content": "and now?"}]));
        let marker = |m: &[Message]| Checkpoint::unanswered("s", m).unwrap().marker;
        assert_eq!(marker(&local), marker(&stored));
        assert_ne!(marker(&local), marker(&other));
        let failed = rows(json!([{"role": "user", "content": "go"},
                                 {"role": "assistant", "content": "Provider error", "display_kind": "failed_turn"}]));
        assert_eq!(
            Checkpoint::unanswered("s", &failed),
            None,
            "the failure notice is the answer"
        );
        let cut = rows(json!([{"role": "user", "content": "go"},
                              {"role": "assistant", "content": "", "tool_calls": [{"id": "t"}]}]));
        assert!(
            Checkpoint::unanswered("s", &cut).is_some(),
            "a tool call without its result"
        );
        // A delivered file or a command's printed output after the reply answers no tool call.
        let delivered = rows(json!([{"role": "user", "content": "go", "row_id": 1},
                                    {"role": "assistant", "content": "Done.", "row_id": 2},
                                    {"role": "tool", "content": "MEDIA:/tmp/notes.md", "row_id": 3}]));
        assert_eq!(
            Checkpoint::unanswered("s", &delivered),
            None,
            "a trailing file is not a missing reply"
        );
        let printed = rows(json!([{"role": "assistant", "content": "Done."},
                                  {"role": "tool", "content": "Status: 3 turns"}]));
        assert_eq!(
            Checkpoint::unanswered("s", &printed),
            None,
            "a command's output is not a missing reply"
        );
        assert_eq!(Checkpoint::unanswered("s", &[]), None);
    }

    #[test]
    fn a_reaction_alone_answers_the_message() {
        let reacted = rows(json!([{"role": "user", "content": "Thanks", "row_id": 1,
            "display_metadata": {"reactions": [{"emoji": "👍", "author": "agent", "at": 1.0}]}}]));
        assert_eq!(Checkpoint::unanswered("s", &reacted), None);
        // The person's own tapback is not an answer.
        let own = rows(json!([{"role": "user", "content": "Thanks", "row_id": 1,
            "display_metadata": {"reactions": [{"emoji": "👍", "author": "user", "at": 1.0}]}}]));
        assert!(Checkpoint::unanswered("s", &own).is_some());
        // Stored before the reaction reached the row: the call itself is the answer.
        let called = rows(json!([{"role": "user", "content": "Thanks", "row_id": 1},
            {"role": "assistant", "content": "", "row_id": 2, "tool_calls": [
                {"id": "r", "function": {"name": "react_to_message", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "r", "content": "{}", "row_id": 3}]));
        assert_eq!(Checkpoint::unanswered("s", &called), None);
    }

    #[test]
    fn newer_intent_hides_the_offer_and_stalls_show_only_while_running() {
        let left = Left::default();
        let interrupted = Checkpoint::interrupted("s", &[]);
        assert!(visible(&interrupted, QUIET, &left));
        for quiet in [
            Quiet {
                running: true,
                ..QUIET
            },
            Quiet {
                sending: true,
                ..QUIET
            },
            Quiet {
                recovering: true,
                ..QUIET
            },
            Quiet {
                draft_empty: false,
                ..QUIET
            },
            Quiet {
                connected: false,
                ..QUIET
            },
        ] {
            assert!(!visible(&interrupted, quiet, &left), "{quiet:?}");
        }
        let stalled = Checkpoint::stalled("s", Some(1000.), Some(410.));
        assert_eq!(stalled.detail(), "Quiet for 6 min · Stop to recover");
        assert!(
            !visible(&stalled, QUIET, &left),
            "a finished turn is not stalled"
        );
        assert!(visible(
            &stalled,
            Quiet {
                running: true,
                ..QUIET
            },
            &left
        ));
        assert!(!visible(
            &stalled,
            Quiet {
                running: true,
                draft_empty: false,
                ..QUIET
            },
            &left
        ));
    }

    #[test]
    fn leave_is_per_checkpoint_bounded_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("pantheon-recovery-{}", std::process::id()));
        let path = Left::path(&dir, "connection\nprofile");
        assert_ne!(path, Left::path(&dir, "connection\nother-profile"));
        let mut left = Left::load(&path);
        let first = Checkpoint::unanswered(
            "s",
            &rows(json!([{"role": "user", "content": "a", "row_id": 7}])),
        )
        .unwrap();
        left.leave(first.marker.clone());
        left.save(&path).unwrap();
        let reloaded = Left::load(&path);
        assert!(!visible(&first, QUIET, &reloaded));
        // A later unanswered message is a new checkpoint.
        let later = Checkpoint::unanswered(
            "s",
            &rows(json!([{"role": "user", "content": "b", "row_id": 9}])),
        )
        .unwrap();
        assert!(visible(&later, QUIET, &reloaded));
        for n in 0..(REMEMBERED + 5) {
            left.leave(format!("m{n}"));
        }
        assert_eq!(left.markers.len(), REMEMBERED);
        assert!(!left.contains(&first.marker), "the oldest choices fall off");
        std::fs::write(&path, b"not json").unwrap();
        assert_eq!(Left::load(&path), Left::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
