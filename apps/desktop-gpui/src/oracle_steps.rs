//! What Oracle did in its current turn. Its chat shows only messages, so the calls live here,
//! behind the one working row.
use crate::{
    activity_state::{pretty, result_failed},
    agent_messages::SENT,
    praxis,
    wire::Message,
};
use serde_json::Value;

/// A `tool.start` / `tool.complete` frame folded into the call's row.
pub fn tool_row(row: Option<Message>, id: &str, kind: &str, payload: &Value) -> Message {
    let mut message = row.unwrap_or_else(|| Message::plain("tool", String::new()));
    message.tool_call_id = Some(id.into());
    message.name = payload["name"].as_str().map(str::to_owned).or(message.name);
    message.timestamp.get_or_insert_with(crate::clock::now);
    if let Some(args) = payload.get("args") {
        message.tool_args = Some(args.clone());
    }
    if kind == "tool.start" {
        message
            .tool_started_at
            .get_or_insert_with(std::time::Instant::now);
    }
    message.tool_duration_s = payload["duration_s"].as_f64().or_else(|| {
        (kind == "tool.complete")
            .then(|| {
                message
                    .tool_started_at
                    .take()
                    .map(|at| at.elapsed().as_secs_f64())
            })
            .flatten()
    });
    message.tool_status = Some(
        if kind == "tool.start" {
            "running"
        } else if result_failed(
            payload.get("result"),
            payload["result_text"].as_str().unwrap_or(""),
        ) {
            "failed"
        } else {
            "done"
        }
        .into(),
    );
    if let Some(sent) = payload.get(SENT) {
        message.display_metadata = serde_json::json!({ SENT: sent });
    }
    if kind == "tool.complete" {
        message.text = Some(
            payload["result_text"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| payload.get("result").map(pretty).unwrap_or_default()),
        );
    }
    message
}

/// The calls of Oracle's newest turn, in order.
#[derive(Debug, Default)]
pub struct Steps {
    generation: u64,
    calls: Vec<Message>,
}

impl Steps {
    /// What the list shows: this turn's calls, or the last turn's until the next one starts.
    pub fn listed(&self, generation: u64, running: bool) -> &[Message] {
        if running {
            self.of(generation)
        } else {
            &self.calls
        }
    }

    /// The calls of that turn; none once a newer one began.
    pub fn of(&self, generation: u64) -> &[Message] {
        if self.generation == generation {
            &self.calls
        } else {
            &[]
        }
    }

    /// Another turn's calls are not this one's.
    fn turn(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.calls.clear();
        }
    }

    /// A live tool frame. False when it names no call.
    pub fn record(&mut self, generation: u64, kind: &str, payload: &Value) -> bool {
        let Some(id) = payload["tool_id"].as_str() else {
            return false;
        };
        self.turn(generation);
        let at = self
            .calls
            .iter()
            .position(|row| row.tool_call_id.as_deref() == Some(id));
        let row = tool_row(at.map(|at| self.calls[at].clone()), id, kind, payload);
        match at {
            Some(at) => self.calls[at] = row,
            None => self.calls.push(row),
        }
        true
    }

    pub fn remove(&mut self, generation: u64, id: &str) -> Option<Message> {
        if self.generation != generation {
            return None;
        }
        let index = self
            .calls
            .iter()
            .position(|row| row.tool_call_id.as_deref() == Some(id))?;
        Some(self.calls.remove(index))
    }

    /// The chat was read mid-turn: take the calls it already made, unless more were seen live.
    pub fn read(&mut self, messages: &[Message], running: bool, generation: u64) {
        if !running {
            return;
        }
        self.turn(generation);
        let turn = messages
            .iter()
            .rposition(|message| message.role == "user")
            .map_or(0, |at| at + 1);
        let made: Vec<_> = messages[turn..]
            .iter()
            .filter(|message| message.role == "tool")
            .cloned()
            .collect();
        if made.len() > self.calls.len() {
            self.calls = made;
        }
    }

    /// The turn ended: nothing still runs.
    pub fn settle(&mut self) {
        for row in &mut self.calls {
            if row.tool_status.as_deref() == Some("running") {
                row.tool_status = Some("interrupted".into());
                row.tool_duration_s = row
                    .tool_started_at
                    .take()
                    .map(|at| at.elapsed().as_secs_f64());
            }
        }
    }

    /// The working row's words: the newest step, kept until the next one so it never flickers.
    pub fn label(&self, generation: u64) -> String {
        let calls = self.of(generation);
        (0..calls.len())
            .rev()
            .find_map(|index| praxis::step_at(calls, index, true))
            .map_or_else(
                || "Working…".into(),
                |step| format!("{}…", step.summary.live()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_turns_calls_feed_one_label() {
        let mut steps = Steps::default();
        assert_eq!(steps.label(1), "Working…");
        assert!(!steps.record(1, "tool.start", &json!({"name": "read_file"})));
        let read = json!({"tool_id": "a", "name": "read_file", "args": {"path": "README.md"}});
        assert!(steps.record(1, "tool.start", &read));
        let label = steps.label(1);
        assert!(label.contains("README.md"), "{label}");
        steps.record(
            1,
            "tool.complete",
            &json!({"tool_id": "a", "result_text": "ok"}),
        );
        // Done, and still the newest step: the row keeps its words.
        assert_eq!(steps.label(1), label);
        assert_eq!(steps.calls.len(), 1);
        assert_eq!(steps.calls[0].tool_status.as_deref(), Some("done"));
        steps.record(
            1,
            "tool.start",
            &json!({"tool_id": "b", "name": "terminal"}),
        );
        assert_eq!(steps.listed(1, true).len(), 2);
        steps.settle();
        assert_eq!(steps.calls[1].tool_status.as_deref(), Some("interrupted"));
        // The next turn starts empty.
        assert_eq!(steps.label(2), "Working…");
        assert!(steps.listed(2, true).is_empty());
        assert_eq!(steps.listed(2, false).len(), 2);
        steps.record(
            2,
            "tool.start",
            &json!({"tool_id": "c", "name": "terminal"}),
        );
        assert_eq!(steps.calls.len(), 1);
    }

    #[test]
    fn a_chat_read_mid_turn_brings_only_that_turns_calls() {
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role": "user", "text": "Earlier"},
            {"role": "tool", "name": "terminal", "tool_call_id": "old"},
            {"role": "user", "text": "Now"},
            {"role": "tool", "name": "terminal", "tool_call_id": "a"},
            {"role": "tool", "name": "read_file", "tool_call_id": "b"}
        ]))
        .unwrap();
        let mut steps = Steps::default();
        steps.read(&rows, false, 3);
        assert!(steps.calls.is_empty());
        steps.read(&rows, true, 3);
        assert_eq!(steps.calls.len(), 2);
        // Live frames already know more than an older read.
        steps.record(
            3,
            "tool.start",
            &json!({"tool_id": "c", "name": "terminal"}),
        );
        steps.read(&rows, true, 3);
        assert_eq!(steps.calls.len(), 3);
    }
}
