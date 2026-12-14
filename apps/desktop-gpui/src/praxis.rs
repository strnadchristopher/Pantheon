//! A turn's thinking and tool use, as transcript steps: one thinking row per
//! reasoning message and one quiet explanation line per tool call. Pure data
//! here, so the grouping, wording and open-state rules are testable.
use crate::{
    activity_state::{result_failed, tool_input},
    activity_summary::{self, Summary},
    transcript::is_machine_notice,
    wire::Message,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Thinking,
    Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Done,
    Active,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// Index of the message this step renders from.
    pub message: usize,
    pub kind: Kind,
    /// "Thinking", or the tool's name as the model called it.
    pub name: String,
    pub state: State,
    pub seconds: Option<f64>,
    /// What the step does, in public words (never its raw command or reasoning).
    pub summary: Summary,
}

impl Step {
    /// The step's transcript line: "Reading the Home directory" while it
    /// runs, "Read the Home directory" once done.
    pub fn line(&self) -> String {
        match self.state {
            State::Active => self.summary.live(),
            State::Done => self.summary.settled(),
            State::Failed => self.summary.failed(),
        }
    }
}

fn boundary(message: &Message) -> bool {
    message.role == "user" || is_machine_notice(message)
}

fn hidden(message: &Message) -> bool {
    message.display_kind.as_deref() == Some("hidden")
}

/// The message carries (or is) the model's thinking: reasoning text, or a
/// thinking phase the provider timed without returning any text.
pub fn has_thinking(message: &Message) -> bool {
    message.role == "assistant"
        && (!message.reasoning_text().trim().is_empty()
            || message.thinking_started_at.is_some()
            || message.thinking_duration_s.is_some())
}

/// The step a message contributes, if any.
fn step(messages: &[Message], index: usize, live: bool) -> Option<Step> {
    let message = &messages[index];
    if message.role == "tool" && !hidden(message) {
        let fallback;
        let id = match message.tool_call_id.as_deref() {
            Some(id) => id,
            None => {
                fallback = format!("row-{index}");
                &fallback
            }
        };
        let (name, args) = tool_input(messages, index, id);
        let state = match message.tool_status.as_deref() {
            Some("running") if live => State::Active,
            Some("failed" | "error" | "interrupted") => State::Failed,
            None if result_failed(message.content.as_ref(), &message.text_str()) => State::Failed,
            _ => State::Done,
        };
        let summary = activity_summary::tool(name, args.unwrap_or(&serde_json::Value::Null));
        return Some(Step {
            message: index,
            kind: Kind::Tool,
            name: name.to_owned(),
            state,
            seconds: message
                .tool_duration_s
                .or_else(|| message.tool_started_at.map(|at| at.elapsed().as_secs_f64())),
            summary,
        });
    }
    if has_thinking(message) {
        let state = if live && message.thinking_started_at.is_some() {
            State::Active
        } else {
            State::Done
        };
        return Some(Step {
            message: index,
            kind: Kind::Thinking,
            name: "Thinking".into(),
            state,
            seconds: message.thinking_duration_s.map(|s| s as f64),
            summary: activity_summary::thinking(),
        });
    }
    None
}

/// The step at `index`, live only when it belongs to a running chat's newest turn.
pub fn step_at(messages: &[Message], index: usize, running: bool) -> Option<Step> {
    if index >= messages.len() || boundary(&messages[index]) {
        return None;
    }
    step(
        messages,
        index,
        running && !messages[index + 1..].iter().any(boundary),
    )
}

/// True when `index` is a thinking or tool step.
pub fn is_step(messages: &[Message], index: usize) -> bool {
    messages.get(index).is_some_and(is_step_message)
}

/// True when the next message the transcript shows after `index` is a step
/// too, so `index`'s line stacks tightly on it (tool-call scaffolding the
/// transcript never shows is skipped).
pub fn next_is_step(messages: &[Message], index: usize) -> bool {
    messages
        .iter()
        .skip(index + 1)
        .find(|message| !crate::activity_state::scaffolding(message))
        .is_some_and(is_step_message)
}

fn is_step_message(message: &Message) -> bool {
    (message.role == "tool" && !hidden(message)) || has_thinking(message)
}

/// Existence checks never need to build a step or format a tool result.
pub fn has_current(messages: &[Message]) -> bool {
    messages
        .iter()
        .rev()
        .take_while(|m| !boundary(m))
        .any(is_step_message)
}

/// Whether a thinking row is open: the "Expand thinking" setting, flipped
/// when the reader clicked that row.
pub fn thinking_open(expand_setting: bool, flipped: bool) -> bool {
    expand_setting != flipped
}

/// How far along the live turn is, for the composer's top-border meter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    /// Nothing to estimate from: an indeterminate sweep.
    Unknown,
    /// A fraction in `[0, LIVE_CEILING]`.
    Estimate(f32),
    /// The turn has ended.
    Complete,
}

/// A live turn never draws a full bar: the last stretch belongs to the
/// moment the turn actually ends.
pub const LIVE_CEILING: f32 = 0.92;

/// The estimate comes only from the agent's own task list (`done` of
/// `total` items settled). Without one the meter is indeterminate rather
/// than inventing a number, and while the turn is live it never completes,
/// even when every listed task is done.
pub fn progress(live: bool, done: usize, total: usize) -> Progress {
    if !live {
        return Progress::Complete;
    }
    if total == 0 {
        return Progress::Unknown;
    }
    let fraction = done.min(total) as f32 / total as f32;
    // A small floor so a started list reads as started.
    Progress::Estimate((0.04 + fraction * (LIVE_CEILING - 0.04)).min(LIVE_CEILING))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(value: serde_json::Value) -> Message {
        serde_json::from_value(value).unwrap()
    }
    fn user(text: &str) -> Message {
        msg(json!({"role": "user", "content": text}))
    }
    fn thought(text: &str) -> Message {
        msg(json!({"role": "assistant", "content": "", "reasoning": text}))
    }
    fn tool(id: &str, name: &str, status: &str) -> Message {
        msg(
            json!({"role": "tool", "content": "ok", "tool_call_id": id, "name": name,
                   "tool_status": status}),
        )
    }
    fn answer(text: &str) -> Message {
        msg(json!({"role": "assistant", "content": text}))
    }

    #[test]
    fn current_presence_tracks_boundaries_and_summaries_without_rendering_output() {
        let mut rows = vec![
            user("start"),
            msg(json!({"role":"assistant","tool_calls":[
                {"id":"t","function":{"name":"terminal","arguments":"{\"command\":\"cargo check\"}"}}
            ]})),
            msg(json!({"role":"tool","tool_call_id":"t","content":{"exit_code":1}})),
        ];
        assert!(has_current(&rows));
        let step = step_at(&rows, 2, true).unwrap();
        assert_eq!(step.state, State::Failed);
        assert_eq!(step.name, "terminal");
        assert_eq!(step.line(), "Couldn't build the project");
        rows.push(user("next"));
        assert!(!has_current(&rows));
        rows.push(thought("plan"));
        assert!(has_current(&rows));
    }

    #[test]
    fn every_thinking_and_tool_message_is_its_own_step_in_order() {
        let messages = vec![
            user("a"),
            thought("plan"),
            tool("1", "read_file", "done"),
            answer("Looking"),
            tool("2", "terminal", "done"),
            answer("Done"),
        ];
        let steps: Vec<_> = (0..messages.len())
            .filter_map(|i| step_at(&messages, i, false))
            .map(|s| (s.message, s.kind))
            .collect();
        assert_eq!(
            steps,
            [(1, Kind::Thinking), (2, Kind::Tool), (4, Kind::Tool)]
        );
        assert!(is_step(&messages, 4) && !is_step(&messages, 5));
        assert!(next_is_step(&messages, 1) && !next_is_step(&messages, 2));
    }

    #[test]
    fn next_step_skips_scaffolding_the_transcript_never_shows() {
        let messages = vec![
            user("a"),
            tool("1", "read_file", "done"),
            msg(json!({"role":"assistant","content":"","tool_calls":[{"id":"2"}]})),
            tool("2", "read_file", "done"),
            answer("Done"),
        ];
        assert!(next_is_step(&messages, 1));
        assert!(!next_is_step(&messages, 3));
    }

    #[test]
    fn the_live_step_names_what_it_is_doing() {
        let mut messages = vec![user("a"), thought("plan")];
        messages[1].thinking_started_at = Some(std::time::Instant::now());
        let step = step_at(&messages, 1, true).unwrap();
        assert_eq!((step.kind, step.state), (Kind::Thinking, State::Active));
        messages[1].thinking_started_at = None;
        messages.push(tool("1", "mcp__hermes__web_search", "running"));
        let step = step_at(&messages, 2, true).unwrap();
        assert_eq!(step.state, State::Active);
        assert_eq!(step.line(), "Searching the web");
        assert_eq!(step_at(&messages, 1, true).unwrap().line(), "Thought it through");
        // A finished chat never shows a step as active, even if stale.
        assert_eq!(step_at(&messages, 2, false).unwrap().state, State::Done);
        // An older turn of a running chat is settled too.
        messages.push(user("b"));
        assert_eq!(step_at(&messages, 2, true).unwrap().state, State::Done);
    }

    #[test]
    fn thinking_without_text_is_still_one_line() {
        let mut timed = answer("");
        timed.thinking_duration_s = Some(4);
        let messages = vec![user("a"), timed, answer("reply")];
        let step = step_at(&messages, 1, false).unwrap();
        assert_eq!(step.kind, Kind::Thinking);
        assert!(messages[1].reasoning_text().trim().is_empty());
        assert!(!has_thinking(&messages[2]));
    }

    #[test]
    fn transcript_lines_describe_commands_without_echoing_them() {
        let mut terminal = tool("1", "terminal", "done");
        terminal.tool_args = Some(json!({"command": "ls ~"}));
        let mut failed = tool("2", "read_file", "failed");
        failed.tool_args = Some(json!({"path": "/srv/app/.env"}));
        let messages = vec![user("a"), terminal, failed];
        assert_eq!(step_at(&messages, 1, false).unwrap().line(), "Read the Home directory");
        assert_eq!(
            step_at(&messages, 2, false).unwrap().line(),
            "Couldn't read a private file"
        );
    }

    #[test]
    fn thinking_rows_follow_the_setting_unless_the_reader_flipped_them() {
        assert!(!thinking_open(false, false));
        assert!(thinking_open(false, true));
        assert!(thinking_open(true, false));
        assert!(!thinking_open(true, true));
    }

    #[test]
    fn progress_is_honest_and_never_completes_early() {
        assert_eq!(progress(true, 0, 0), Progress::Unknown);
        assert_eq!(progress(false, 0, 0), Progress::Complete);
        let Progress::Estimate(start) = progress(true, 0, 4) else {
            panic!()
        };
        let Progress::Estimate(half) = progress(true, 2, 4) else {
            panic!()
        };
        let Progress::Estimate(all) = progress(true, 4, 4) else {
            panic!()
        };
        assert!(start > 0. && start < half && half < all);
        // Every task done but the turn still live: short of full.
        assert!(all <= LIVE_CEILING && all < 1.);
        assert_eq!(progress(true, 9, 4), progress(true, 4, 4));
    }
}
