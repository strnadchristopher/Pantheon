//! Praxis: a turn's thinking and tool use, gathered into one run.
//!
//! The transcript shows one compact widget per run (a status line and a pill
//! per step); the full steps live in the right sidebar's Praxis view. Pure
//! data here, so the grouping, wording and pill wrapping are testable.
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

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// The first step's message: where the widget sits in the transcript.
    pub anchor: usize,
    /// The turn is still producing steps.
    pub live: bool,
    pub steps: Vec<Step>,
}

fn boundary(message: &Message) -> bool {
    message.role == "user" || is_machine_notice(message)
}

fn hidden(message: &Message) -> bool {
    message.display_kind.as_deref() == Some("hidden")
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
    if message.role == "assistant" && !message.reasoning_text().trim().is_empty() {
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

/// The turn containing `index`: from just after its opening boundary to the
/// next one (exclusive).
fn turn(messages: &[Message], index: usize) -> (usize, usize) {
    let start = messages[..index]
        .iter()
        .rposition(boundary)
        .map_or(0, |i| i + 1);
    let end = messages[index..]
        .iter()
        .position(boundary)
        .map_or(messages.len(), |i| index + i);
    (start, end.max(index + 1).min(messages.len()))
}

fn run_in(messages: &[Message], start: usize, end: usize, running: bool) -> Option<Run> {
    // Only the newest turn of a running chat can still be working.
    let live = running && end == messages.len();
    let steps: Vec<Step> = (start..end)
        .filter_map(|index| step(messages, index, live))
        .collect();
    Some(Run {
        anchor: steps.first()?.message,
        live,
        steps,
    })
}

/// The run whose widget belongs at `index`, if `index` is its first step.
pub fn anchored_at(messages: &[Message], index: usize, running: bool) -> Option<Run> {
    if index >= messages.len() || boundary(&messages[index]) {
        return None;
    }
    step(messages, index, false)?;
    let (start, end) = turn(messages, index);
    run_in(messages, start, end, running).filter(|run| run.anchor == index)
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

/// True when `index` is a thinking or tool step (its own row is folded into
/// the run's widget).
pub fn is_step(messages: &[Message], index: usize) -> bool {
    messages.get(index).is_some_and(is_step_message)
}

fn is_step_message(message: &Message) -> bool {
    (message.role == "tool" && !hidden(message))
        || (message.role == "assistant" && !message.reasoning_text().trim().is_empty())
}

/// Existence checks never need to build a run or format a tool result.
pub fn has_current(messages: &[Message]) -> bool {
    messages
        .iter()
        .rev()
        .take_while(|m| !boundary(m))
        .any(is_step_message)
}

/// The newest turn's run, when that turn has any thinking or tool use yet.
pub fn current(messages: &[Message], running: bool) -> Option<Run> {
    let start = messages.iter().rposition(boundary).map_or(0, |i| i + 1);
    run_in(messages, start, messages.len(), running)
}

/// Every run in the chat, oldest first.
pub fn runs(messages: &[Message], running: bool) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut start = 0;
    for (index, message) in messages.iter().enumerate() {
        if boundary(message) {
            runs.extend(run_in(messages, start, index, running));
            start = index + 1;
        }
    }
    runs.extend(run_in(messages, start, messages.len(), running));
    runs
}

/// A tool name as a person would say it: `mcp__hermes__web_search` → "web search".
pub fn tool_label(name: &str) -> String {
    let name = name.rsplit("__").next().unwrap_or(name);
    let words: Vec<&str> = name
        .split(['_', '-', '.'])
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        "a tool".into()
    } else {
        words.join(" ")
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The widget's main line: what is happening now, or what happened.
pub fn status(run: &Run) -> String {
    if run.live {
        return match run
            .steps
            .iter()
            .rev()
            .find(|step| step.state == State::Active)
        {
            Some(step) => format!("{}…", step.summary.live()),
            None => "Working…".into(),
        };
    }
    let tools = run.steps.iter().filter(|s| s.kind == Kind::Tool).count();
    let thoughts = run.steps.len() - tools;
    match (thoughts, tools) {
        (_, 0) => "Thought it through".into(),
        (0, tools) => format!("Used {}", plural(tools, "tool", "tools")),
        (_, tools) => format!("Thought and used {}", plural(tools, "tool", "tools")),
    }
}

/// The quiet figures on the widget's right: steps, then time once settled.
pub fn meta(run: &Run) -> String {
    let steps = plural(run.steps.len(), "step", "steps");
    if run.live {
        return steps;
    }
    let seconds: f64 = run.steps.iter().filter_map(|step| step.seconds).sum();
    if seconds >= 1. {
        format!(
            "{steps} · {}",
            crate::transcript::elapsed_label(seconds.round() as u64)
        )
    } else {
        steps
    }
}

pub fn failures(run: &Run) -> usize {
    run.steps
        .iter()
        .filter(|step| step.state == State::Failed)
        .count()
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

/// Narrowest a pill may get before the bar wraps onto another line.
pub const PILL_MIN: f32 = 22.;
pub const PILL_GAP: f32 = 3.;

/// Pills per line for `count` steps across `width` px: one line while every
/// pill stays at least `PILL_MIN` wide, else as many even lines as needed.
pub fn pills_per_line(width: f32, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let fits = (((width + PILL_GAP) / (PILL_MIN + PILL_GAP)).floor() as usize).max(1);
    if count <= fits {
        return count;
    }
    let lines = count.div_ceil(fits);
    count.div_ceil(lines)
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
        rows.push(user("next"));
        assert!(!has_current(&rows));
        rows.push(thought("plan"));
        assert!(has_current(&rows));
    }

    #[test]
    fn one_run_per_turn_anchored_at_its_first_step() {
        let messages = vec![
            user("a"),
            thought("plan"),
            tool("1", "read_file", "done"),
            answer("Looking"),
            tool("2", "terminal", "done"),
            answer("Done"),
            user("b"),
            answer("Plain reply"),
            user("c"),
            tool("3", "web_search", "done"),
        ];
        let runs = runs(&messages, false);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].anchor, 1);
        assert_eq!(
            runs[0].steps.iter().map(|s| s.message).collect::<Vec<_>>(),
            [1, 2, 4]
        );
        assert_eq!(runs[1].anchor, 9);
        assert!(anchored_at(&messages, 1, false).is_some());
        assert!(anchored_at(&messages, 2, false).is_none());
        assert!(anchored_at(&messages, 3, false).is_none());
        assert!(anchored_at(&messages, 7, false).is_none());
        assert!(is_step(&messages, 4) && !is_step(&messages, 5));
    }

    #[test]
    fn the_live_turn_names_what_it_is_doing() {
        let mut messages = vec![user("a"), thought("plan")];
        messages[1].thinking_started_at = Some(std::time::Instant::now());
        let run = current(&messages, true).unwrap();
        assert!(run.live);
        assert_eq!(status(&run), "Thinking…");
        messages[1].thinking_started_at = None;
        messages.push(tool("1", "mcp__hermes__web_search", "running"));
        let run = current(&messages, true).unwrap();
        assert_eq!(status(&run), "Searching the web…");
        assert_eq!(run.steps[1].state, State::Active);
        assert_eq!(run.steps[1].line(), "Searching the web");
        assert_eq!(run.steps[0].line(), "Thought it through");
        // A finished chat never shows a step as active, even if stale.
        let run = current(&messages, false).unwrap();
        assert!(!run.live && run.steps.iter().all(|s| s.state != State::Active));
    }

    #[test]
    fn settled_runs_summarise_and_count_failures() {
        let messages = vec![
            user("a"),
            thought("plan"),
            tool("1", "read_file", "done"),
            tool("2", "terminal", "failed"),
        ];
        let run = current(&messages, false).unwrap();
        assert_eq!(status(&run), "Thought and used 2 tools");
        assert_eq!(failures(&run), 1);
        assert_eq!(meta(&run), "3 steps");
        let only = current(&[user("a"), tool("1", "x", "done")], false).unwrap();
        assert_eq!(status(&only), "Used 1 tool");
        assert_eq!(
            status(&current(&[user("a"), thought("t")], false).unwrap()),
            "Thought it through"
        );
        assert!(current(&[user("a"), answer("hi")], false).is_none());
    }

    #[test]
    fn pills_stay_on_one_line_until_they_would_get_too_small() {
        assert_eq!(pills_per_line(600., 0), 0);
        assert_eq!(pills_per_line(600., 7), 7);
        // 600px fits 24 pills of 22px with 3px gaps.
        assert_eq!(pills_per_line(600., 24), 24);
        // 25 wraps to two even lines of 13, not 24 + 1.
        assert_eq!(pills_per_line(600., 25), 13);
        assert_eq!(pills_per_line(600., 80), 20);
        assert_eq!(pills_per_line(5., 3), 1);
    }

    #[test]
    fn transcript_lines_describe_commands_without_echoing_them() {
        let mut terminal = tool("1", "terminal", "done");
        terminal.tool_args = Some(json!({"command": "ls ~"}));
        let mut failed = tool("2", "read_file", "failed");
        failed.tool_args = Some(json!({"path": "/srv/app/.env"}));
        let messages = vec![user("a"), terminal, failed];
        let run = current(&messages, false).unwrap();
        assert_eq!(run.steps[0].line(), "Read the Home directory");
        assert_eq!(run.steps[1].line(), "Couldn't read a private file");
        assert!(run.steps.iter().all(|s| !s.line().contains("ls ")));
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

    #[test]
    fn tool_labels_read_naturally() {
        assert_eq!(tool_label("mcp__hermes__browser_exec"), "browser exec");
        assert_eq!(tool_label("read-file"), "read file");
        assert_eq!(tool_label(""), "a tool");
    }
}
