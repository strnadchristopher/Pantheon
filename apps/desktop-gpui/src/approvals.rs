//! Approvals, the pure pieces: what a waiting session waits on (`waiting_on`), an approval
//! prompt put in plain words (`Subject`), how one ended, and the clock on it. The prompt card is
//! drawn in `approval_ui.rs`; every Needs You list labels its rows with `WaitKind`.
use crate::project_manager::clip;
use crate::wire::{PendingPrompt, PromptKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// An answered prompt's receipt stays in the prompt's place this long.
pub const RECEIPT_FOR: Duration = Duration::from_secs(5);
/// How long an accepted answer outlives snapshots that still ask its question.
pub const ANSWER_HELD: Duration = Duration::from_secs(15);
/// The countdown stands out for the last seconds.
pub const HURRY: u64 = 15;

/// Why a write to one of these files asks (`tools/file_tools_write_guards.py`).
const PROTECTED: &str =
    "Protected agent-instruction file. It always asks, even with approvals off.";

/// What a session waits on the person for.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WaitKind {
    Approval,
    Clarify,
    ApprovalTimeout,
    Stopped,
    #[serde(other)]
    Unknown,
}

impl WaitKind {
    /// The kind in a word or two; `None` for one this build does not know (the list then reads
    /// as it did before kinds existed).
    pub fn label(self) -> Option<&'static str> {
        Some(match self {
            Self::Approval => "Approval",
            Self::Clarify => "Question",
            Self::ApprovalTimeout => "Approval timed out",
            Self::Stopped => "Stopped",
            Self::Unknown => return None,
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Approval => "shield",
            Self::Clarify => "message",
            Self::ApprovalTimeout => "timer",
            Self::Stopped => "stop",
            Self::Unknown => "bell",
        }
    }
}

/// An approval as the person reads it: the question, what it touches, and why it asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    /// The action without its question mark: "Write to AGENTS.md".
    pub action: String,
    /// Full paths, or the command.
    pub detail: Vec<String>,
    pub why: Option<String>,
}

impl Subject {
    pub fn new(
        command: Option<&str>,
        description: Option<&str>,
        targets: &[String],
        why: Option<&str>,
    ) -> Self {
        let command = command.unwrap_or_default().trim();
        let description = description.unwrap_or_default().trim();
        // A gateway older than `targets` names the files in the command: `<write to a, b>`.
        let named: Vec<String> = if targets.is_empty() {
            command
                .strip_prefix("<write to ")
                .and_then(|rest| rest.strip_suffix('>'))
                .map(|files| files.split(", ").map(str::to_owned).collect())
                .unwrap_or_default()
        } else {
            targets.to_vec()
        };
        let protected = description.contains("protected agent-instruction");
        let why = protected
            .then_some(PROTECTED)
            .or(why)
            .map(str::trim)
            .filter(|why| !why.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                (named.is_empty() && !command.is_empty() && !description.is_empty())
                    .then(|| sentence(description))
            });
        match named.as_slice() {
            [] if command.is_empty() => Self {
                action: "Go ahead".into(),
                detail: vec![description.to_owned()],
                why: None,
            },
            [] => Self {
                action: "Run this command".into(),
                detail: vec![command.to_owned()],
                why,
            },
            [one] => Self {
                action: format!("Write to {}", name(one)),
                detail: named,
                why,
            },
            many => Self {
                action: format!("Write to {} files", many.len()),
                detail: named,
                why,
            },
        }
    }

    pub fn of(prompt: &PendingPrompt) -> Self {
        Self::new(
            prompt.command.as_deref(),
            prompt.description.as_deref(),
            prompt.targets.as_deref().unwrap_or_default(),
            prompt.why.as_deref(),
        )
    }

    /// One line that names it once it is over: the action, or the command itself.
    pub fn line(&self) -> String {
        match self.detail.as_slice() {
            [only] if !self.action.starts_with("Write to") => clip(only, 80),
            _ => self.action.clone(),
        }
    }
}

fn name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// An approval's choice in the words every surface uses (`home.attention` sends the same).
pub fn choice_label(kind: PromptKind, choice: &str) -> &str {
    match (kind, choice) {
        (PromptKind::Approval, "once") => "Approve",
        (PromptKind::Approval, "session") => "Allow for this chat",
        (PromptKind::Approval, "always") => "Always allow",
        (PromptKind::Approval, "deny") => "Deny",
        _ => choice,
    }
}

/// How an approval ended (`approval.settled`, or this window's own answer).
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Approved,
    Denied,
    Timeout,
    /// A question, answered or passed over in this window.
    Answered,
    Skipped,
}

impl Outcome {
    pub fn of_choice(choice: &str) -> Self {
        if choice == "deny" {
            Self::Denied
        } else {
            Self::Approved
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Approved => "Approved",
            Self::Denied => "Denied",
            Self::Timeout => "Approval timed out",
            Self::Answered => "Answered",
            Self::Skipped => "Skipped",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    Out,
    Accepted,
    Failed,
}

/// The answers given in this window, by prompt. An answered prompt is off the screen from the click
/// on; one whose answer failed comes back with that answer still here.
#[derive(Debug, Default)]
pub struct Answers(BTreeMap<String, (String, Sent, Instant)>);

impl Answers {
    /// False when this prompt already has its answer.
    pub fn begin(&mut self, prompt: &str, value: &str, now: Instant) -> bool {
        if self.hides(prompt, now) {
            return false;
        }
        self.0
            .insert(prompt.to_owned(), (value.to_owned(), Sent::Out, now));
        true
    }

    /// A snapshot read before the answer landed still lists the prompt, for a moment.
    pub fn hides(&self, prompt: &str, now: Instant) -> bool {
        self.0.get(prompt).is_some_and(|(_, sent, at)| match sent {
            Sent::Out => true,
            Sent::Accepted => now.duration_since(*at) < ANSWER_HELD,
            Sent::Failed => false,
        })
    }

    /// The answer on its way, if there is one.
    pub fn out(&self, prompt: &str) -> Option<&str> {
        self.0
            .get(prompt)
            .filter(|(_, sent, _)| *sent == Sent::Out)
            .map(|(value, ..)| value.as_str())
    }

    pub fn waiting(&self) -> bool {
        self.0.values().any(|(_, sent, _)| *sent == Sent::Out)
    }

    pub fn accepted(&mut self, prompt: &str, now: Instant) {
        if let Some((_, sent, at)) = self.0.get_mut(prompt) {
            (*sent, *at) = (Sent::Accepted, now);
        }
    }

    /// The answer did not go through; it is returned, and kept. One already settled stays so.
    pub fn refused(&mut self, prompt: &str) -> Option<String> {
        let (value, sent, _) = self.0.get_mut(prompt)?;
        (*sent == Sent::Out).then(|| {
            *sent = Sent::Failed;
            value.clone()
        })
    }

    /// The connection is gone: whether an answer arrived is for the next snapshot to say.
    pub fn disconnected(&mut self) {
        for (_, sent, _) in self
            .0
            .values_mut()
            .filter(|(_, sent, _)| *sent == Sent::Out)
        {
            *sent = Sent::Failed;
        }
    }

    pub fn failed(&self, prompt: &str) -> Option<&str> {
        self.0
            .get(prompt)
            .filter(|(_, sent, _)| *sent == Sent::Failed)
            .map(|(value, ..)| value.as_str())
    }

    /// A snapshot came: forget answers to prompts it no longer lists.
    pub fn follow(&mut self, prompts: &[PendingPrompt], now: Instant) {
        self.0.retain(|id, (_, sent, at)| match sent {
            Sent::Out => true,
            Sent::Accepted => now.duration_since(*at) < ANSWER_HELD,
            Sent::Failed => prompts.iter().any(|prompt| &prompt.prompt_id == id),
        });
    }
}

/// The last approval answered in a chat, shown for a moment in the prompt's place.
#[derive(Clone, Debug)]
pub struct Receipt {
    pub prompt_id: String,
    pub outcome: Outcome,
    pub line: String,
    pub at: Instant,
}

/// An approval nobody answered in time (`missed_approval` on a snapshot, or a prompt this
/// window watched run out). It stays until `approval.missed` settles it or the chat moves on.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Missed {
    pub prompt_id: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub targets: Option<Vec<String>>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub timeout_s: Option<f64>,
}

impl Missed {
    pub fn subject(&self) -> Subject {
        Subject::new(
            self.command.as_deref(),
            self.description.as_deref(),
            self.targets.as_deref().unwrap_or_default(),
            self.why.as_deref(),
        )
    }

    pub fn sentence(&self) -> String {
        let within = match self.timeout_s.filter(|seconds| *seconds >= 1.) {
            Some(seconds) => format!("within {}", window(seconds as u64)),
            None => "in time".into(),
        };
        let action = self.subject().action;
        let result = if action.starts_with("Write to") {
            "nothing was written"
        } else if action.starts_with("Run") {
            "it didn’t run"
        } else {
            "it didn’t happen"
        };
        format!("No answer {within}, so {result}.")
    }
}

impl From<PendingPrompt> for Missed {
    fn from(prompt: PendingPrompt) -> Self {
        Self {
            prompt_id: prompt.prompt_id,
            command: prompt.command,
            description: prompt.description,
            targets: prompt.targets,
            why: prompt.why,
            timeout_s: prompt.timeout_s,
        }
    }
}

/// A length of time in words: "45 seconds", "1 minute", "5 minutes".
pub fn window(seconds: u64) -> String {
    let (n, unit) = if seconds >= 60 && seconds.is_multiple_of(60) {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// The time left as the prompt shows it: "42s", then "4:05" from a minute up.
pub fn countdown(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// Seconds left to answer; `None` when the gateway set no limit.
pub fn remaining(prompt: &PendingPrompt, now: Instant) -> Option<u64> {
    let total = prompt.remaining_s.or(prompt.timeout_s)?.max(0.) as u64;
    Some(total.saturating_sub(now.saturating_duration_since(prompt.received).as_secs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prompt(value: serde_json::Value) -> PendingPrompt {
        let mut base = json!({"kind": "approval", "prompt_id": "p", "execution_generation": 1,
                              "choices": ["once", "deny"]});
        base.as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn an_answered_prompt_stays_gone_and_a_failed_answer_is_kept() {
        let now = Instant::now();
        let mut answers = Answers::default();
        assert!(answers.begin("p", "once", now));
        assert!(!answers.begin("p", "deny", now), "a second click went out");
        assert_eq!(answers.out("p"), Some("once"));
        answers.accepted("p", now);
        answers.follow(&[], now);
        assert!(answers.hides("p", now), "a late snapshot brought it back");
        assert_eq!(answers.refused("p"), None, "a settled answer cannot fail");
        assert!(!answers.hides("p", now + ANSWER_HELD));

        assert!(answers.begin("q", "Crocus", now));
        assert_eq!(answers.refused("q").as_deref(), Some("Crocus"));
        assert!(!answers.hides("q", now));
        assert_eq!(answers.failed("q"), Some("Crocus"));
        assert!(answers.begin("q", "Crocus", now), "it can be sent again");
        answers.disconnected();
        assert_eq!(answers.failed("q"), Some("Crocus"));
        answers.follow(&[], now);
        assert_eq!(answers.failed("q"), None, "the question left");
    }

    #[test]
    fn a_protected_write_names_its_file_and_why_it_asks() {
        let new = Subject::of(&prompt(json!({
            "command": "<write to AGENTS.md>", "targets": ["/work/elsewhen/AGENTS.md"],
            "description": "Write to protected agent-instruction file(s): AGENTS.md.",
            "why": "Protected agent-instruction file"})));
        assert_eq!(new.action, "Write to AGENTS.md");
        assert_eq!(new.detail, ["/work/elsewhen/AGENTS.md"]);
        assert_eq!(new.why.as_deref(), Some(PROTECTED));
        assert_eq!(new.line(), "Write to AGENTS.md");
        // A gateway that sends neither field still reads well.
        let old = Subject::of(&prompt(json!({
            "command": "<write to AGENTS.md, CLAUDE.md>",
            "description": "Write to protected agent-instruction file(s): AGENTS.md, CLAUDE.md"})));
        assert_eq!(old.action, "Write to 2 files");
        assert_eq!(old.detail, ["AGENTS.md", "CLAUDE.md"]);
        assert_eq!(old.why, new.why);
    }

    #[test]
    fn a_command_shows_itself_and_its_reason() {
        let subject = Subject::of(&prompt(json!({
            "command": "rm -rf build/cache", "description": "recursive delete"})));
        assert_eq!(subject.action, "Run this command");
        assert_eq!(subject.detail, ["rm -rf build/cache"]);
        assert_eq!(subject.why.as_deref(), Some("Recursive delete"));
        assert_eq!(subject.line(), "rm -rf build/cache");
        let bare = Subject::of(&prompt(
            json!({"description": "Install the synthetic plugin"}),
        ));
        assert_eq!(bare.detail, ["Install the synthetic plugin"]);
        assert_eq!(bare.why, None);
    }

    #[test]
    fn a_missed_approval_says_what_did_not_happen() {
        let missed = |command: &str, timeout: Option<f64>| Missed {
            prompt_id: "p".into(),
            command: Some(command.into()),
            description: None,
            targets: None,
            why: None,
            timeout_s: timeout,
        };
        assert_eq!(
            missed("<write to AGENTS.md>", Some(60.)).sentence(),
            "No answer within 1 minute, so nothing was written."
        );
        assert_eq!(
            missed("make deploy", None).sentence(),
            "No answer in time, so it didn’t run."
        );
    }

    #[test]
    fn the_clock_starts_from_what_is_left_and_stops_at_zero() {
        let asked = prompt(json!({"timeout_s": 60}));
        assert_eq!(remaining(&asked, asked.received), Some(60));
        let late = prompt(json!({"timeout_s": 60, "remaining_s": 20}));
        assert_eq!(
            remaining(&late, late.received + Duration::from_secs(5)),
            Some(15)
        );
        assert_eq!(
            remaining(&late, late.received + Duration::from_secs(90)),
            Some(0)
        );
        assert_eq!(remaining(&prompt(json!({})), Instant::now()), None);
        assert_eq!(countdown(42), "42s");
        assert_eq!(countdown(245), "4:05");
        assert_eq!(window(60), "1 minute");
        assert_eq!(window(90), "90 seconds");
    }

    #[test]
    fn every_known_wait_has_its_own_word_and_icon() {
        let kinds: Vec<WaitKind> = serde_json::from_value(json!([
            "approval",
            "clarify",
            "approval_timeout",
            "stopped"
        ]))
        .unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for kind in kinds {
            assert!(seen.insert(kind.label().unwrap()) && seen.insert(kind.icon()));
        }
        let later: WaitKind = serde_json::from_value(json!("something_new")).unwrap();
        assert_eq!(later.label(), None);
    }
}
