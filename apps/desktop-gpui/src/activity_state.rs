//! Session-owned activity projections. Optional desktop reads never change admission state.
use crate::wire::{Message, Method};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn null_values<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<Value>, D::Error> {
    Ok(Option::<Vec<Value>>::deserialize(de)?.unwrap_or_default())
}

fn null_string<'de, D: serde::Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(de)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Subagent {
    #[serde(deserialize_with = "null_string")]
    pub subagent_id: String,
    #[serde(deserialize_with = "null_string")]
    pub goal: String,
    /// The child's own stored session, once it exists.
    #[serde(deserialize_with = "null_string")]
    pub child_session_id: String,
    /// The child session's stored title, when the roster carries one.
    #[serde(deserialize_with = "null_string")]
    pub title: String,
    /// The worker that spawned this one (nested delegation); empty for a
    /// child of the session itself.
    #[serde(deserialize_with = "null_string")]
    pub parent_id: String,
    #[serde(deserialize_with = "null_string")]
    pub model: String,
    #[serde(deserialize_with = "null_string")]
    pub status: String,
    #[serde(deserialize_with = "null_string")]
    #[serde(alias = "last_tool")]
    pub tool_name: String,
    #[serde(deserialize_with = "null_string")]
    pub text: String,
    #[serde(deserialize_with = "null_string")]
    pub summary: String,
    /// The current tool call's safe arguments (`subagent.tool`'s optional
    /// `tool_args`), so its card can say "Reading ui.rs" rather than
    /// "Reading a file". Absent from older backends.
    pub tool_args: Option<Value>,
    pub accepting_steer: Option<bool>,
    pub duration_seconds: Option<f64>,
    pub started_at: Option<f64>,
    #[serde(deserialize_with = "null_values")]
    pub output_tail: Vec<Value>,
    #[serde(skip)]
    pub observed_at: Option<std::time::Instant>,
    #[serde(skip)]
    pub lines: Vec<String>,
    #[serde(skip)]
    pub stopping: bool,
    #[serde(skip)]
    pub feedback: Option<String>,
}

impl Subagent {
    pub fn active(&self) -> bool {
        self.status == "running"
    }

    pub fn terminal(&self) -> bool {
        matches!(
            self.status.as_str(),
            "completed" | "failed" | "error" | "timeout" | "interrupted" | "cancelled" | "canceled"
        )
    }

    pub fn elapsed(&self) -> Option<u64> {
        self.duration_seconds
            .or_else(|| {
                self.started_at.map(|at| {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0., |now| (now.as_secs_f64() - at).max(0.))
                })
            })
            .or_else(|| self.observed_at.map(|at| at.elapsed().as_secs_f64()))
            .filter(|seconds| seconds.is_finite())
            .map(|seconds| seconds.max(0.) as u64)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Todo {
    #[serde(alias = "text", alias = "title")]
    pub content: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Process {
    pub session_id: String,
    pub command: String,
    pub status: String,
    pub output_tail: Option<String>,
    pub output_preview: String,
    pub uptime_seconds: Option<u64>,
    pub exit_code: Option<i64>,
    #[serde(skip)]
    pub stopping: bool,
    #[serde(skip)]
    pub feedback: Option<String>,
}

impl Process {
    pub fn running(&self) -> bool {
        self.status == "running"
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct GitStatus {
    pub branch: Option<String>,
    pub detached: bool,
    pub changed: u64,
    pub added: u64,
    pub removed: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ChangedFile {
    pub path: String,
    pub added: u64,
    pub removed: u64,
    pub status: String,
}

#[derive(Default)]
pub struct Activity {
    pub subagents: BTreeMap<String, Subagent>,
    pub processes: Vec<Process>,
    pub todos: Vec<Todo>,
    pub todo_revision: u64,
    pub revision: u64,
    pub deferred_tools: Vec<(String, Value)>,
    pub git: Option<GitStatus>,
    pub files: Option<Vec<ChangedFile>>,
    pub review_error: bool,
    pub expanded: BTreeSet<String>,
    pub unsupported: BTreeSet<ReadKind>,
    /// The session's `/goal` (session control), not a worker's task.
    pub goal: crate::goal_status::GoalTrack,
    /// Home's unfinished dispatched tasks from the gateway's dispatch ledger,
    /// once a `subagent.list` reply carried them. `None` until then, and from
    /// gateways that predate the field.
    pub home_subagents: Option<Vec<HomeSubagent>>,
    /// The gateway answered a `subagent.list` for this chat, with that field or without it. Until then
    /// nothing says whether an old notice still stands for a running task.
    pub home_roster_read: bool,
}

/// One task Home dispatched that has not finished
/// (`gateway.session_home_dispatch.roster`): `started`, `stalled` or `blocked`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HomeSubagent {
    pub session: String,
    pub title: String,
    pub phase: String,
}

impl Activity {
    /// Patches preserve metadata within a run. A newer start or roster row can reopen a settled ID.
    pub fn subagent_event(&mut self, kind: &str, payload: &Value) {
        let Ok(mut incoming) = serde_json::from_value::<Subagent>(payload.clone()) else {
            return;
        };
        if incoming.subagent_id.is_empty() {
            return;
        }
        let previous = self
            .subagents
            .entry(incoming.subagent_id.clone())
            .or_default();
        let run_times = incoming.started_at.zip(previous.started_at);
        if run_times.is_some_and(|(new, old)| new < old) {
            return;
        }
        let starts_run = kind == "subagent.start" || kind == "snapshot" && incoming.active();
        let newer_run = starts_run
            && incoming.started_at.is_some()
            && run_times.is_none_or(|(new, old)| new > old);
        // Continue reuses the ID. Never let a delayed patch reopen an old run.
        if previous.terminal() && kind != "subagent.complete" && !newer_run {
            return;
        }
        if newer_run && (previous.terminal() || run_times.is_some()) {
            *previous = Subagent::default();
        }
        if kind == "subagent.start" && incoming.status.is_empty() {
            incoming.status = "running".into();
        }
        if kind == "subagent.complete" && !incoming.terminal() {
            incoming.status = "failed".into();
        }
        if !incoming.goal.is_empty() {
            previous.goal = incoming.goal;
        }
        if !incoming.model.is_empty() {
            previous.model = incoming.model;
        }
        if !incoming.parent_id.is_empty() {
            previous.parent_id = incoming.parent_id;
        }
        if !incoming.child_session_id.is_empty()
            && incoming.child_session_id != previous.child_session_id
        {
            previous.child_session_id = incoming.child_session_id;
            previous.title.clear();
        }
        if !incoming.title.is_empty() || (kind == "snapshot" && payload.get("title").is_some()) {
            previous.title = incoming.title;
        }
        if !incoming.status.is_empty() {
            previous.status = incoming.status;
        } else if previous.status == "queued"
            && matches!(kind, "subagent.tool" | "subagent.thinking")
        {
            // A queued child that reports work has started.
            previous.status = "running".into();
        }
        if previous.status.is_empty() {
            previous.status = if kind == "subagent.spawn_requested" {
                "queued"
            } else {
                "running"
            }
            .into();
        }
        if kind == "snapshot" {
            previous.accepting_steer = incoming.accepting_steer;
        }
        previous.subagent_id = incoming.subagent_id;
        previous
            .observed_at
            .get_or_insert_with(std::time::Instant::now);
        previous.started_at = incoming.started_at.or(previous.started_at);
        previous.duration_seconds = incoming.duration_seconds.or(previous.duration_seconds);
        if !incoming.tool_name.is_empty() {
            previous.tool_name = incoming.tool_name.clone();
            previous.tool_args = incoming.tool_args.take();
        } else if kind == "subagent.thinking" {
            // Between tool calls the child is thinking again.
            previous.tool_name.clear();
            previous.tool_args = None;
        }
        for text in [incoming.tool_name, incoming.text, incoming.summary.clone()] {
            if !text.is_empty() && previous.lines.last() != Some(&text) {
                previous.lines.push(text);
            }
        }
        for item in incoming.output_tail {
            let line = format!(
                "{} · {}",
                item["tool"].as_str().unwrap_or(""),
                item["preview"].as_str().unwrap_or("")
            );
            if previous.lines.last() != Some(&line) {
                previous.lines.push(line);
            }
        }
        if !incoming.summary.is_empty() {
            previous.summary = incoming.summary;
        }
        if previous.lines.len() > 24 {
            previous.lines.drain(..previous.lines.len() - 24);
        }
        if previous.terminal() {
            previous.tool_name.clear();
            previous.tool_args = None;
            previous.stopping = false;
        }
        if kind != "snapshot" {
            self.revision += 1;
        }
    }

    pub fn active_subagents(&self) -> impl Iterator<Item = &Subagent> {
        self.subagents.values().filter(|child| child.active())
    }

    /// Active workers in roster order with their nesting level: oldest
    /// first, each followed by the workers it spawned. A worker whose
    /// parent is no longer active is shown at the top level.
    pub fn subagent_tree(&self) -> Vec<(&Subagent, usize)> {
        let mut active: Vec<_> = self.active_subagents().collect();
        active.sort_by(|a, b| {
            a.started_at
                .unwrap_or(f64::MAX)
                .total_cmp(&b.started_at.unwrap_or(f64::MAX))
                .then_with(|| a.subagent_id.cmp(&b.subagent_id))
        });
        let ids: BTreeSet<&str> = active
            .iter()
            .map(|child| child.subagent_id.as_str())
            .collect();
        let mut out = Vec::with_capacity(active.len());
        let mut placed = BTreeSet::new();
        fn place<'a>(
            child: &'a Subagent,
            level: usize,
            active: &[&'a Subagent],
            placed: &mut BTreeSet<&'a str>,
            out: &mut Vec<(&'a Subagent, usize)>,
        ) {
            if !placed.insert(child.subagent_id.as_str()) {
                return;
            }
            out.push((child, level));
            for sub in active
                .iter()
                .filter(|sub| sub.parent_id == child.subagent_id)
            {
                place(sub, level + 1, active, placed, out);
            }
        }
        for child in active.iter().filter(|child| {
            child.parent_id.is_empty()
                || child.parent_id == child.subagent_id
                || !ids.contains(child.parent_id.as_str())
        }) {
            place(child, 0, &active, &mut placed, &mut out);
        }
        // A parent cycle has no root; keep every worker visible regardless.
        for child in &active {
            place(child, 0, &active, &mut placed, &mut out);
        }
        out
    }

    pub fn reconcile_subagents(&mut self, snapshot: &SubagentSnapshot) {
        let ids: BTreeSet<_> = snapshot
            .subagents
            .iter()
            .filter_map(|item| item["subagent_id"].as_str())
            .collect();
        // A queued spawn can be absent from the running registry before it starts.
        // Retire running entries and keep tombstones against delayed events.
        for (id, child) in &mut self.subagents {
            if child.active() && !ids.contains(id.as_str()) {
                child.status = "completed".into();
                child.stopping = false;
            }
        }
        for item in &snapshot.subagents {
            self.subagent_event("snapshot", item);
        }
        self.read_home_roster(snapshot);
    }

    /// No activity event changes Home's tasks, so this holds for a reply an event overtook too.
    pub fn read_home_roster(&mut self, snapshot: &SubagentSnapshot) {
        self.home_roster_read = true;
        if snapshot.thralls.is_some() {
            self.home_subagents = snapshot.thralls.clone();
        }
    }

    /// Everything starts over but Home's tasks: the last ones read stand until the next reply.
    pub fn restart_home(&mut self) {
        *self = Self {
            home_subagents: self.home_subagents.take(),
            home_roster_read: self.home_roster_read,
            ..Self::default()
        };
    }

    /// Home's active tasks. A gateway that sends no list of its own leaves them to the chat's `notices`.
    pub fn home_tasks<'a>(
        &'a self,
        notices: &'a [crate::wire::Message],
    ) -> Vec<crate::transcript::HomeTask<'a>> {
        if !self.home_roster_read {
            return Vec::new();
        }
        crate::transcript::home_roster(self.home_subagents.as_deref(), notices)
    }

    pub fn todos_event(&mut self, payload: &Value) {
        let revision = payload["revision"].as_u64().unwrap_or(0);
        if revision < self.todo_revision {
            return;
        }
        if let Ok(todos) = serde_json::from_value(payload["todos"].clone()) {
            self.todos = todos;
            self.todo_revision = revision;
        }
    }

    pub fn toggle(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.into());
        }
    }
}

/// The subagent bar's words, the same as on iPhone.
pub fn subagent_count_label(count: usize) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} Active Subagent{plural}")
}

/// Longest fallback label on a session card, in characters.
pub const CARD_FALLBACK_CHARS: usize = 36;

/// A session card's one-line label: the session's own title when it has one,
/// else a short cut of the task's first line, never the whole prompt.
pub fn card_title(title: Option<&str>, goal: &str) -> String {
    fn first_line(text: &str) -> Option<&str> {
        text.lines().map(str::trim).find(|line| !line.is_empty())
    }
    if let Some(title) = title.and_then(first_line) {
        return title.into();
    }
    let Some(line) = first_line(goal) else {
        return "Subagent".into();
    };
    let Some((end, next)) = line.char_indices().nth(CARD_FALLBACK_CHARS) else {
        return line.into();
    };
    let prefix = &line[..end];
    let cut = if next.is_whitespace() {
        prefix
    } else {
        prefix
            .rfind(char::is_whitespace)
            .filter(|&space| prefix[..space].chars().count() > CARD_FALLBACK_CHARS / 2)
            .map_or(prefix, |space| &prefix[..space])
    };
    format!(
        "{}…",
        cut.trim_end_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation())
    )
}

/// A subagent card's second line: what the child is doing now, in the same
/// words as the transcript's tool lines ("Reading ui.rs…", "Thinking…"),
/// "Starting…" while queued, and a short settled word while it fades out.
pub fn card_action(child: &Subagent) -> String {
    match child.status.as_str() {
        "completed" => return "Done".into(),
        "failed" | "error" => return "Failed".into(),
        "timeout" => return "Timed out".into(),
        "interrupted" | "cancelled" | "canceled" => return "Stopped".into(),
        "queued" | "" => return "Starting…".into(),
        _ => {}
    }
    if child.tool_name.is_empty() {
        return "Thinking…".into();
    }
    let args = child.tool_args.as_ref().unwrap_or(&Value::Null);
    format!(
        "{}…",
        crate::activity_summary::tool(&child.tool_name, args).live()
    )
}

/// The quiet label on a subagent session's header, as its lead-in and the
/// parent's name (the click target): "Subagent of" + "Release notes", or
/// "another session" when the parent's title is unknown.
pub fn parent_label(parent_title: Option<&str>) -> (&'static str, String) {
    let title =
        parent_title.and_then(|title| title.lines().map(str::trim).find(|line| !line.is_empty()));
    ("Subagent of", title.unwrap_or("another session").to_owned())
}

/// A session's parent, when the session is a subagent's: `source` is
/// "subagent", or the backend named its parent (it only does for subagents).
pub fn subagent_parent<'a>(
    source: Option<&str>,
    parent_session_id: Option<&'a str>,
) -> Option<&'a str> {
    let parent = parent_session_id.filter(|id| !id.trim().is_empty());
    (source == Some("subagent") || parent.is_some()).then_some(parent.unwrap_or(""))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReadKind {
    Subagents,
    Processes,
    Git,
    Review,
    Control,
}

macro_rules! read {
    ($name:ident, $method:literal, $reply:ty, {$($fields:tt)*}) => {
        #[derive(Serialize)]
        pub struct $name { $($fields)* }
        impl Method for $name { const NAME: &'static str = $method; type Reply = $reply; }
    };
}
read!(ReadSubagents, "subagent.list", SubagentSnapshot, { pub session_id: String });
read!(ReadProcesses, "process.list", ProcessSnapshot, { pub session_id: String });
read!(StopSubagent, "subagent.interrupt", StopReceipt, { pub session_id: String, pub subagent_id: String });
read!(StopProcess, "process.kill", StopReceipt, { pub session_id: String, pub process_id: String });
read!(ReadControl, "session.control.read", ControlSnapshot, { pub session_id: String });

read!(ReadChildTranscript, "session.transcript", ChildTranscriptPage, {
    pub session_id: String,
    pub subagent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
});
read!(SteerChild, "subagent.steer", ChildSteerReceipt, {
    pub session_id: String,
    pub subagent_id: String,
    pub text: String,
});

#[derive(Deserialize)]
pub struct ChildTranscriptPage {
    pub session_id: String,
    pub subagent_id: String,
    pub available: bool,
    pub running: bool,
    pub child_session_id: Option<String>,
    pub rows: Vec<Message>,
    pub next_cursor: Option<String>,
    pub reset: bool,
}

impl ChildTranscriptPage {
    pub fn matches(&self, session: &str, child: &str) -> bool {
        self.session_id == session && self.subagent_id == child
    }
}

#[derive(Deserialize)]
pub struct ChildSteerReceipt {
    pub subagent_id: String,
    pub status: String,
}

/// `session.control.read` / `session.control.update`: only the goal is shown here.
#[derive(Deserialize)]
pub struct ControlSnapshot {
    pub control: Value,
}

#[derive(Deserialize)]
pub struct SubagentSnapshot {
    pub subagents: Vec<Value>,
    #[serde(default)]
    pub thralls: Option<Vec<HomeSubagent>>,
}
#[derive(Deserialize)]
pub struct ProcessSnapshot {
    pub processes: Vec<Process>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct StopReceipt {
    pub found: bool,
    pub status: String,
}
#[derive(Deserialize)]
pub struct Review {
    pub files: Vec<ChangedFile>,
}

#[derive(Serialize)]
pub struct ReadGit {
    pub path: String,
}
impl Method for ReadGit {
    const NAME: &'static str = "/api/git/status";
    const HTTP_GET: bool = true;
    type Reply = Option<GitStatus>;
}
#[derive(Serialize)]
pub struct ReadReview {
    pub path: String,
    pub scope: &'static str,
}
impl Method for ReadReview {
    const NAME: &'static str = "/api/git/review/list";
    const HTTP_GET: bool = true;
    type Reply = Review;
}

use crate::transcript::is_machine_notice;

pub fn metadata(message: &Message) -> Value {
    match &message.display_metadata {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        value => value.clone(),
    }
}

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: String,
    pub result: String,
    pub status: String,
    pub duration_s: Option<f64>,
}

/// The dock needs a label, not the (possibly multi-megabyte) formatted output.
pub(crate) fn tool_input<'a>(
    messages: &'a [Message],
    index: usize,
    id: &str,
) -> (&'a str, Option<&'a Value>) {
    let message = &messages[index];
    let source = if message.tool_args.is_some() && message.name.is_some() {
        None
    } else {
        messages[..index]
            .iter()
            .rev()
            .flat_map(|row| row.tool_calls.iter())
            .find(|call| call["id"].as_str() == Some(id))
    };
    let name = message
        .name
        .as_deref()
        .or_else(|| source?.get("function")?.get("name")?.as_str())
        .unwrap_or("Tool");
    let args = message
        .tool_args
        .as_ref()
        .or_else(|| source.map(|call| &call["function"]["arguments"]));
    (name, args)
}

pub fn tool_call(messages: &[Message], index: usize) -> ToolCall {
    let message = &messages[index];
    let id = message
        .tool_call_id
        .clone()
        .unwrap_or_else(|| format!("row-{index}"));
    let (name, args) = tool_input(messages, index, &id);
    ToolCall {
        id,
        name: name.to_owned(),
        args: args.map(pretty).unwrap_or_default(),
        result: {
            let text = message.text();
            if text.is_empty() {
                message
                    .content
                    .as_ref()
                    .filter(|v| v.is_object() || v.is_array())
                    .map(pretty)
                    .unwrap_or(text)
            } else {
                text
            }
        },
        status: message.tool_status.clone().unwrap_or_else(|| {
            if result_failed(message.content.as_ref(), &message.text()) {
                "failed"
            } else {
                "done"
            }
            .into()
        }),
        duration_s: message
            .tool_duration_s
            .or_else(|| message.tool_started_at.map(|at| at.elapsed().as_secs_f64())),
    }
}

pub fn pretty(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|parsed| serde_json::to_string_pretty(&parsed).ok())
            .unwrap_or_else(|| text.into())
    } else {
        serde_json::to_string_pretty(value).unwrap_or_default()
    }
}

pub fn result_failed(value: Option<&Value>, text: &str) -> bool {
    let parsed = serde_json::from_str::<Value>(text).ok();
    let value = value.filter(|value| value.is_object()).or(parsed.as_ref());
    value.is_some_and(|value| {
        value["is_error"].as_bool() == Some(true)
            || value["error"].as_str().is_some_and(|s| !s.is_empty())
            || value["error"].as_bool() == Some(true)
            || value["exit_code"].as_i64().is_some_and(|code| code != 0)
            || value["success"].as_bool() == Some(false)
    })
}

/// Tool-only assistant scaffolding carries arguments, never its own blank transcript row.
pub fn scaffolding(message: &Message) -> bool {
    // The active session card already represents the launch. Keep its durable
    // marker for replay without adding another message for every assignment.
    if message.display_metadata["home_task"]["phase"] == "started" {
        return true;
    }
    message.reasoning_text().trim().is_empty()
        && (message.display_kind.as_deref() == Some("hidden")
            || message.role == "assistant"
                && message.text().trim().is_empty()
                && !message.tool_calls.is_empty())
}

pub fn tool_group_indices(messages: &[Message], start: usize) -> Vec<usize> {
    (start..messages.len())
        .take_while(|&index| messages[index].role == "tool" || scaffolding(&messages[index]))
        .filter(|&index| messages[index].role == "tool" && !scaffolding(&messages[index]))
        .collect()
}

/// A new turn must not reopen older turns' completed tool groups.
pub fn group_tools(messages: &[Message], index: usize, running: bool) -> bool {
    !running
        || messages
            .iter()
            .rposition(|message| message.role == "user" || is_machine_notice(message))
            .is_some_and(|start| index < start)
}

/// Preserve order and hide only siblings represented by a finished tool group.
pub fn visible_indices(messages: &[Message], running: bool) -> Vec<usize> {
    let mut in_tools = false;
    messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            if scaffolding(message) {
                return None;
            }
            if message.role == "tool" && message.audience == crate::conclave::View::Conclave {
                in_tools = false;
                return Some(index);
            }
            let sibling = in_tools && message.role == "tool";
            in_tools = message.role == "tool";
            (!sibling || !group_tools(messages, index, running)).then_some(index)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_subagent_bar_counts_only_running_subagents() {
        assert_eq!(subagent_count_label(1), "1 Active Subagent");
        assert_eq!(subagent_count_label(3), "3 Active Subagents");
        let mut activity = Activity::default();
        activity.reconcile_subagents(&SubagentSnapshot {
            subagents: vec![
                json!({"subagent_id": "a", "status": "running"}),
                json!({"subagent_id": "b", "status": "some-later-status"}),
            ],
            thralls: None,
        });
        assert_eq!(activity.active_subagents().count(), 1);
        assert_eq!(activity.subagent_tree().len(), 1);
    }

    #[test]
    fn structured_tool_results_are_not_lost_during_hydration() {
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"tool", "name":"inspect", "content":{"ok":true,"count":3}}
        ]))
        .unwrap();
        let result = tool_call(&rows, 0).result;
        assert_eq!(
            serde_json::from_str::<Value>(&result).unwrap(),
            json!({"ok":true,"count":3})
        );
    }

    #[test]
    fn hidden_reasoning_carriers_stay_visible_between_tools() {
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"tool", "content":"read complete"},
            {"role":"assistant", "display_kind":"hidden", "reasoning_content":"Inspect the result", "tool_calls":[{"id":"next"}]},
            {"role":"tool", "content":"write complete"}
        ])).unwrap();
        assert_eq!(visible_indices(&rows, false), [0, 1, 2]);
        assert_eq!(tool_group_indices(&rows, 0), [0]);
    }

    #[test]
    fn tracker_counts_running_children_through_roster_and_event_transitions() {
        let mut activity = Activity::default();
        activity.subagent_event(
            "subagent.spawn_requested",
            &json!({"subagent_id": "waiting"}),
        );
        activity.subagent_event(
            "snapshot",
            &json!({"subagent_id": "live", "status": "running", "accepting_steer": false}),
        );
        assert_eq!(
            activity
                .active_subagents()
                .map(|child| child.subagent_id.as_str())
                .collect::<Vec<_>>(),
            ["live"],
        );
        activity.reconcile_subagents(&SubagentSnapshot {
            subagents: Vec::new(),
            thralls: None,
        });
        assert_eq!(activity.active_subagents().count(), 0);
        assert_eq!(activity.home_subagents, None);
        let question: crate::wire::Message = serde_json::from_value(json!({
            "role": "user",
            "content": "Which pier?",
            "display_kind": "internal_notification",
            "display_metadata": {"home_task": {"session": "old", "title": "Ask", "phase": "blocked"}},
        }))
        .unwrap();
        let notices = [question];
        assert_eq!(
            Activity::default().home_tasks(&notices).len(),
            0,
            "no reply yet"
        );
        assert_eq!(
            activity.home_tasks(&notices).len(),
            1,
            "a gateway without the field"
        );
        let home: SubagentSnapshot = serde_json::from_value(json!({
            "subagents": [],
            "thralls": [{"session": "stuck", "title": "Wait", "phase": "stalled"}],
        }))
        .unwrap();
        activity.reconcile_subagents(&home);
        assert_eq!(activity.home_subagents.as_ref().map(Vec::len), Some(1));
        // A reply without the field (another session, an older gateway) keeps the ledger.
        activity.reconcile_subagents(&SubagentSnapshot {
            subagents: Vec::new(),
            thralls: None,
        });
        assert_eq!(activity.home_subagents.as_ref().map(Vec::len), Some(1));
        let mut again = Activity::default();
        again.reconcile_subagents(&home);
        again.restart_home();
        assert_eq!(
            again.home_tasks(&notices)[0].session,
            "stuck",
            "the chat is being read again"
        );
        activity.subagent_event("subagent.start", &json!({"subagent_id": "waiting"}));
        activity.subagent_event(
            "subagent.progress",
            &json!({"subagent_id": "live", "status": "running"}),
        );
        assert_eq!(
            activity
                .active_subagents()
                .map(|child| child.subagent_id.as_str())
                .collect::<Vec<_>>(),
            ["waiting"],
        );
        assert_eq!(activity.subagents["live"].accepting_steer, Some(false));
    }

    #[test]
    fn child_read_and_steer_carry_the_parent_and_delegation_id() {
        let read = ReadChildTranscript {
            session_id: "parent".into(),
            subagent_id: "worker".into(),
            cursor: None,
        };
        let steer = SteerChild {
            session_id: "parent".into(),
            subagent_id: "worker".into(),
            text: "Check the sample".into(),
        };
        assert_eq!(ReadChildTranscript::NAME, "session.transcript");
        assert_eq!(SteerChild::NAME, "subagent.steer");
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            json!({"session_id": "parent", "subagent_id": "worker"}),
        );
        assert_eq!(
            serde_json::to_value(steer).unwrap(),
            json!({"session_id": "parent", "subagent_id": "worker", "text": "Check the sample"}),
        );
        let page: ChildTranscriptPage = serde_json::from_value(json!({
            "session_id": "parent", "subagent_id": "worker", "child_session_id": "durable",
            "available": true, "running": false, "reset": true, "next_cursor": "opaque",
            "rows": [{"row_kind": "message", "role": "assistant", "text": "Completed"}],
        }))
        .unwrap();
        assert!(page.matches("parent", "worker"));
        assert!(!page.matches("parent", "other"));
        assert!(!page.matches("other", "worker"));
        assert_eq!(page.rows[0].text(), "Completed");
    }

    #[test]
    fn only_newer_roster_runs_revive_completed_children_from_snapshots() {
        let mut state = Activity::default();
        state.subagent_event("subagent.complete", &json!({"subagent_id":"a","status":"completed","started_at":10,"accepting_steer":false}));
        for start in [9, 10, 11] {
            state.subagent_event(
                "snapshot",
                &json!({"subagent_id":"a","status":"running","started_at":start}),
            );
            assert_eq!(state.subagents["a"].active(), start > 10);
        }
        assert_eq!(state.subagents["a"].accepting_steer, None);
    }

    #[test]
    fn continued_child_reopens_on_start_and_ignores_the_prior_runs_completion() {
        let mut state = Activity::default();
        state.subagent_event(
            "snapshot",
            &json!({
                "subagent_id": "a", "child_session_id": "child", "status": "running",
                "started_at": 10, "accepting_steer": true, "last_tool": "old_tool",
            }),
        );
        let finished = json!({"subagent_id": "a", "status": "completed", "started_at": 10});
        state.subagent_event("subagent.complete", &finished);
        for started_at in [10, 11] {
            state.subagent_event(
                "subagent.start",
                &json!({
                    "subagent_id": "a", "child_session_id": "child", "started_at": started_at,
                }),
            );
            assert_eq!(state.subagents["a"].active(), started_at == 11);
        }
        state.subagent_event("subagent.complete", &finished);
        let child = &state.subagents["a"];
        assert!(child.active());
        assert_eq!(child.child_session_id, "child");
        assert_eq!(child.accepting_steer, None);
        assert!(child.tool_name.is_empty());
    }

    #[test]
    fn only_the_current_roster_grants_steering() {
        let mut state = Activity::default();
        let row = |accepting_steer| {
            json!({
                "subagent_id": "a", "status": "running", "started_at": 10,
                "accepting_steer": accepting_steer,
            })
        };
        state.subagent_event("subagent.start", &row(Some(true)));
        assert_eq!(state.subagents["a"].accepting_steer, None);
        state.subagent_event("snapshot", &row(Some(true)));
        assert_eq!(state.subagents["a"].accepting_steer, Some(true));
        state.subagent_event("snapshot", &row(Some(false)));
        state.subagent_event("subagent.progress", &row(Some(true)));
        assert_eq!(state.subagents["a"].accepting_steer, Some(false));
        state.subagent_event("snapshot", &row(None));
        assert_eq!(state.subagents["a"].accepting_steer, None);
    }

    #[test]
    fn delayed_start_cannot_revive_child_and_patches_keep_identity() {
        let mut state = Activity::default();
        state.subagent_event(
            "subagent.start",
            &json!({"subagent_id":"a", "goal":"Read source", "model":"local"}),
        );
        state.subagent_event(
            "subagent.tool",
            &json!({"subagent_id":"a", "tool_name":"read_file"}),
        );
        assert_eq!(state.subagents["a"].goal, "Read source");
        state.subagent_event(
            "subagent.complete",
            &json!({"subagent_id":"a", "status":"completed"}),
        );
        state.subagent_event(
            "subagent.start",
            &json!({"subagent_id":"a", "status":"running"}),
        );
        assert!(state.subagents["a"].terminal());
        assert!(state.subagents["a"].tool_name.is_empty());
    }

    #[test]
    fn nullable_legacy_snapshot_and_hidden_tool_carriers_are_safe() {
        let mut state = Activity::default();
        state.subagent_event("snapshot", &json!({"subagent_id":"a", "goal":"Review", "model":null, "last_tool":"read_file", "output_tail":null, "status":"running"}));
        assert_eq!(state.subagents["a"].tool_name, "read_file");
        assert_eq!(
            state.revision, 0,
            "snapshot reads cannot invalidate sibling reads"
        );
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"tool", "content":"{\"error\":\"failed\"}", "tool_calls":null},
            {"role":"assistant", "display_kind":"hidden", "tool_calls":[]},
            {"role":"tool", "content":"done"}
        ]))
        .unwrap();
        assert_eq!(visible_indices(&rows, false), [0]);
        assert_eq!(tool_group_indices(&rows, 0), [0, 2]);
        assert_eq!(tool_call(&rows, 0).status, "failed");
    }

    #[test]
    fn a_new_turn_keeps_earlier_tool_groups_collapsed() {
        let messages: Vec<Message> = serde_json::from_value(json!([
            {"role":"user", "content":"First turn"},
            {"role":"tool", "content":"one"},
            {"role":"tool", "content":"two"},
            {"role":"user", "content":"Follow-up"},
            {"role":"tool", "content":"three"},
            {"role":"tool", "content":"four"}
        ]))
        .unwrap();
        assert_eq!(visible_indices(&messages, true), [0, 1, 3, 4, 5]);
        assert!(group_tools(&messages, 1, true));
        assert!(!group_tools(&messages, 4, true));
    }

    #[test]
    fn roster_preserves_child_session_and_title_across_patches() {
        let mut state = Activity::default();
        state.subagent_event(
            "subagent.start",
            &json!({"subagent_id":"b", "goal":"Second", "child_session_id":"s-b", "title":"Lint pass"}),
        );
        state.subagent_event(
            "subagent.tool",
            &json!({"subagent_id":"b", "tool_name":"read_file", "child_session_id":null}),
        );
        state.subagent_event(
            "subagent.start",
            &json!({"subagent_id":"a", "goal":"First"}),
        );
        state.subagent_event(
            "subagent.complete",
            &json!({"subagent_id":"c", "goal":"Done", "status":"completed"}),
        );
        let visible: Vec<_> = state
            .active_subagents()
            .map(|card| card.subagent_id.as_str())
            .collect();
        assert_eq!(visible, ["a", "b"], "completed workers leave the roster");
        assert_eq!(state.subagents["b"].child_session_id, "s-b");
        assert_eq!(state.subagents["b"].title, "Lint pass");
    }

    #[test]
    fn card_title_prefers_the_session_title_and_never_shows_the_whole_prompt() {
        let prompt =
            "Review the activity lifecycle across every surface and report\n\nContext: moved.";
        assert_eq!(
            card_title(Some("Lifecycle review\nmore"), prompt),
            "Lifecycle review"
        );
        assert_eq!(card_title(Some("  "), "Verify recovery"), "Verify recovery");
        assert_eq!(
            card_title(None, prompt),
            "Review the activity lifecycle across…"
        );
        assert_eq!(
            card_title(None, "Check the session boundary, then summarize it all"),
            "Check the session boundary, then…"
        );
        assert_eq!(card_title(None, "\n  \n"), "Subagent");
        let unbroken = "é".repeat(80);
        assert_eq!(
            card_title(None, &unbroken).chars().count(),
            CARD_FALLBACK_CHARS + 1
        );
    }

    #[test]
    fn cards_say_what_each_child_is_doing_in_transcript_words() {
        let mut state = Activity::default();
        state.subagent_event(
            "subagent.spawn_requested",
            &json!({"subagent_id":"a", "goal":"Audit"}),
        );
        assert_eq!(card_action(&state.subagents["a"]), "Starting…");
        state.subagent_event("subagent.start", &json!({"subagent_id":"a"}));
        assert_eq!(card_action(&state.subagents["a"]), "Thinking…");
        state.subagent_event(
            "subagent.tool",
            &json!({"subagent_id":"a", "tool_name":"read_file", "text":"ui.rs",
                    "tool_args": {"path": "apps/desktop-gpui/src/ui.rs"}}),
        );
        assert_eq!(card_action(&state.subagents["a"]), "Reading ui.rs…");
        state.subagent_event(
            "subagent.tool",
            &json!({"subagent_id":"a", "tool_name":"terminal",
                    "tool_args": {"command": "ssh archie journalctl -u x"}}),
        );
        assert_eq!(
            card_action(&state.subagents["a"]),
            "Reading logs on archie…"
        );
        // An older backend sends no arguments: still the tool's own wording,
        // never the preview text.
        state.subagent_event(
            "subagent.tool",
            &json!({"subagent_id":"a", "tool_name":"read_file", "text":"/home/me/secret.txt"}),
        );
        assert_eq!(card_action(&state.subagents["a"]), "Reading a file…");
        state.subagent_event(
            "subagent.thinking",
            &json!({"subagent_id":"a", "text":"hmm"}),
        );
        assert_eq!(card_action(&state.subagents["a"]), "Thinking…");
        for (status, word) in [
            ("completed", "Done"),
            ("failed", "Failed"),
            ("timeout", "Timed out"),
            ("interrupted", "Stopped"),
        ] {
            let mut child = state.subagents["a"].clone();
            child.status = status.into();
            assert_eq!(card_action(&child), word);
        }
        state.subagent_event(
            "subagent.complete",
            &json!({"subagent_id":"a", "status":"completed"}),
        );
        assert!(state.subagents["a"].tool_args.is_none());
        assert_eq!(card_action(&state.subagents["a"]), "Done");
    }

    #[test]
    fn subagent_sessions_name_their_parent() {
        assert_eq!(
            parent_label(Some("Release notes\nmore")),
            ("Subagent of", "Release notes".to_owned())
        );
        assert_eq!(
            parent_label(Some("  ")),
            ("Subagent of", "another session".to_owned())
        );
        assert_eq!(
            parent_label(None),
            ("Subagent of", "another session".to_owned())
        );
        assert_eq!(subagent_parent(Some("subagent"), Some("p1")), Some("p1"));
        assert_eq!(subagent_parent(Some("subagent"), None), Some(""));
        assert_eq!(subagent_parent(None, Some("p1")), Some("p1"));
        assert_eq!(subagent_parent(Some("gui"), None), None);
        assert_eq!(subagent_parent(Some("gui"), Some(" ")), None);
    }

    #[test]
    fn subagents_nest_under_their_parent_oldest_first() {
        let mut state = Activity::default();
        for (id, parent, at) in [
            ("late", "", 30.),
            ("leaf", "mid", 25.),
            ("root", "", 10.),
            ("mid", "root", 20.),
            ("orphan", "gone", 15.),
        ] {
            state.subagent_event(
                "subagent.start",
                &json!({"subagent_id": id, "parent_id": parent, "started_at": at, "goal": id}),
            );
        }
        state.subagent_event(
            "subagent.start",
            &json!({"subagent_id": "done", "started_at": 1.}),
        );
        state.subagent_event(
            "subagent.complete",
            &json!({"subagent_id": "done", "status": "completed"}),
        );
        let tree: Vec<_> = state
            .subagent_tree()
            .into_iter()
            .map(|(child, level)| (child.subagent_id.as_str(), level))
            .collect();
        assert_eq!(
            tree,
            [
                ("root", 0),
                ("mid", 1),
                ("leaf", 2),
                ("orphan", 0),
                ("late", 0)
            ]
        );
        // Later patches without a parent keep the nesting.
        state.subagent_event(
            "subagent.progress",
            &json!({"subagent_id": "mid", "text": "x"}),
        );
        assert_eq!(state.subagents["mid"].parent_id, "root");
        // A cycle never hides a worker.
        let mut cyclic = Activity::default();
        cyclic.subagent_event(
            "subagent.start",
            &json!({"subagent_id": "a", "parent_id": "b"}),
        );
        cyclic.subagent_event(
            "subagent.start",
            &json!({"subagent_id": "b", "parent_id": "a"}),
        );
        assert_eq!(cyclic.subagent_tree().len(), 2);
    }

    #[test]
    fn todo_snapshot_is_revision_ordered() {
        let mut state = Activity::default();
        state.todos_event(
            &json!({"revision":2,"todos":[{"content":"Verify","status":"in_progress"}]}),
        );
        state.todos_event(&json!({"revision":1,"todos":[]}));
        assert_eq!(state.todos[0].content, "Verify");
    }

    #[test]
    fn persisted_machine_notices_and_tool_arguments_survive_hydration() {
        let messages: Vec<Message> = serde_json::from_value(json!([
            {"role":"user", "content":"Report", "display_kind":"async_delegation_complete", "display_metadata":"{\"duration_seconds\":12}"},
            {"role":"assistant", "display_kind":"hidden", "tool_calls":[{"id":"c1","function":{"name":"terminal","arguments":"{\"command\":\"cargo check\"}"}}]},
            {"role":"tool", "tool_call_id":"c1", "content":"ok"},
            {"role":"tool", "name":"read_file", "content":"done"},
            {"role":"assistant", "content":"Finished"}
        ])).unwrap();
        assert!(is_machine_notice(&messages[0]));
        assert_eq!(metadata(&messages[0])["duration_seconds"], 12);
        let call = tool_call(&messages, 2);
        assert_eq!(call.name, "terminal");
        assert!(call.args.contains("cargo check"));
        assert_eq!(visible_indices(&messages, false), [0, 2, 4]);
        assert_eq!(visible_indices(&messages, true), [0, 2, 3, 4]);
    }
}
