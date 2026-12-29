//! Messages between agents (`desktop_project message`), in both threads. The gateway commits who wrote
//! one (`display_kind: agent_message`, `display_metadata.agent_message`) and, on the sender's tool row,
//! who received it (`agent_messages_sent`); a client cannot, so words alone never make a row an agent's.
use crate::wire::{Message, PendingAdmission};
use serde_json::Value;

pub const KIND: &str = "agent_message";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    pub name: String,
    /// The sender's thread.
    pub session: String,
    /// The project they work in; absent for the main agent and on an older gateway.
    pub project: Option<String>,
}

impl Sender {
    /// `{agent_name, session_id, project?}`, as the stored row and the live echo carry it.
    pub fn of(value: &Value) -> Option<Self> {
        let field = |key: &str| {
            let text = value.get(key)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        Some(Self {
            name: field("agent_name")?,
            session: field("session_id")?,
            project: field("project"),
        })
    }
}

/// Who wrote it and their words without the gateway's preface, or `None` for anything else.
pub fn agent_message(message: &Message) -> Option<(Sender, String)> {
    if message.role != "user" || message.display_kind.as_deref() != Some(KIND) {
        return None;
    }
    let sender = Sender::of(message.display_metadata.get(KIND)?)?;
    let text = message.text();
    let preface = format!("From {}, another project agent:", sender.name);
    let words = text.trim_start();
    let words = words.strip_prefix(&preface).unwrap_or(words).trim();
    Some((sender, words.to_owned()))
}

/// A message another agent sent a busy thread, waiting for its turn: the agent's name and the words. The
/// queue types the row but does not name the sender, so the name comes from the gateway's own preface.
pub fn queued(item: &PendingAdmission) -> Option<(&str, &str)> {
    if item.display_kind.as_deref() != Some(KIND) {
        return None;
    }
    let (name, words) = item
        .text
        .strip_prefix("From ")?
        .split_once(", another project agent:")?;
    Some((name, words.trim_start()))
}

/// The messages one tool call delivered: top-level in a live `tool.complete`, in `display_metadata`
/// on a stored row.
pub const SENT: &str = "agent_messages_sent";

/// A message this thread's agent delivered to another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub to: String,
    /// The recipient's thread.
    pub session: String,
    pub project: Option<String>,
    pub text: String,
}

/// The arguments of call `at` in a tool row: its own, or one of a bridged `tool_call` batch.
pub fn call_args(args: &Value, at: usize) -> Option<Value> {
    let object = |value: &Value| match value {
        Value::String(text) => serde_json::from_str(text).ok(),
        value => Some(value.clone()),
    };
    let args = object(args)?;
    match args.get("calls").and_then(Value::as_array) {
        Some(calls) => object(calls.get(at)?.get("arguments")?),
        None if at > 0 => None,
        None => match args.get("arguments") {
            Some(inner) => object(inner),
            None => Some(args),
        },
    }
}

/// What the tool row at `index` delivered to other agents, in order. Empty for every other tool, for a
/// refused message, and on a gateway that does not say: a row never claims a delivery it cannot show.
pub fn sent(messages: &[Message], index: usize) -> Vec<Sent> {
    let message = &messages[index];
    let Some(delivered) = message.display_metadata[SENT]
        .as_array()
        .filter(|_| message.role == "tool")
    else {
        return Vec::new();
    };
    let id = message.tool_call_id.as_deref().unwrap_or_default();
    let (_, args) = crate::activity_state::tool_input(messages, index, id);
    delivered
        .iter()
        .filter_map(|entry| {
            let to = Sender::of(entry)?;
            let at = usize::try_from(entry["call"].as_u64().unwrap_or(0)).ok()?;
            let text = call_args(args?, at)?["text"].as_str()?.trim().to_owned();
            Some(Sent {
                to: to.name,
                session: to.session,
                project: to.project,
                text,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(kind: Value, metadata: Value) -> Message {
        serde_json::from_value(json!({"role": "user", "display_kind": kind,
            "text": "From Ada, another project agent:\n\nWhich port?", "display_metadata": metadata}))
        .expect("message")
    }

    #[test]
    fn a_marked_row_names_its_sender_and_loses_the_preface() {
        let metadata = json!({"agent_message": {"agent_name": "Ada", "session_id": "s1"}});
        let (sender, words) = agent_message(&row(json!(KIND), metadata.clone())).expect("sender");
        assert_eq!(
            (sender.name.as_str(), sender.session.as_str()),
            ("Ada", "s1")
        );
        assert_eq!((words.as_str(), sender.project), ("Which port?", None));
        // The same words typed by the person, and rows without a sender, stay ordinary messages.
        assert_eq!(agent_message(&row(Value::Null, metadata)), None);
        assert_eq!(agent_message(&row(json!(KIND), Value::Null)), None);
    }

    #[test]
    fn a_queued_message_names_its_agent_only_when_the_gateway_typed_it() {
        let item = |kind: Value| -> PendingAdmission {
            serde_json::from_value(
                json!({"input_id": "i", "status": "queued", "display_kind": kind,
                "text": "From Ana, another project agent:\n\nWhich port?"}),
            )
            .expect("pending")
        };
        assert_eq!(queued(&item(json!(KIND))), Some(("Ana", "Which port?")));
        assert_eq!(queued(&item(Value::Null)), None);
    }

    fn to(call: u64, name: &str, session: &str) -> Value {
        json!({"call": call, "agent_name": name, "session_id": session, "status": "queued"})
    }

    #[test]
    fn a_stored_tool_row_names_who_it_was_sent_to() {
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role": "tool", "name": "desktop_project", "tool_call_id": "a",
             "args": {"action": "message", "name": "s2", "text": " Which port? "},
             "display_metadata": {SENT: [to(0, "Ben", "s2")]}},
            // A batch whose second call was refused, with its arguments on the assistant row.
            {"role": "assistant", "tool_calls": [{"id": "b", "function": {"name": "mcp__hermes__tool_call",
                "arguments": json!({"calls": [
                    {"name": "desktop_project", "arguments": {"action": "message", "name": "Cy", "text": "One"}},
                    {"name": "desktop_project", "arguments": {"action": "message", "name": "No", "text": "Two"}},
                    {"name": "desktop_project", "arguments": {"action": "message", "name": "Di", "text": "Three"}}
                ]}).to_string()}}]},
            {"role": "tool", "tool_call_id": "b",
             "display_metadata": {SENT: [to(0, "Cy", "s3"), to(2, "Di", "s4")]}},
            // The gateway did not say it was delivered.
            {"role": "tool", "name": "desktop_project", "tool_call_id": "c",
             "args": {"action": "message", "name": "Ben", "text": "Lost"}}
        ]))
        .expect("rows");
        let shown = |index| {
            sent(&rows, index)
                .into_iter()
                .map(|one| format!("{} {} {}", one.to, one.session, one.text))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(0), ["Ben s2 Which port?"]);
        assert_eq!(shown(2), ["Cy s3 One", "Di s4 Three"]);
        assert!(shown(1).is_empty() && shown(3).is_empty());
    }

    #[test]
    fn a_live_call_shows_the_same_as_its_stored_row() {
        let args = json!({"action": "message", "name": "Ben", "text": "Which port?"});
        let start = json!({"tool_id": "a", "name": "desktop_project", "args": args});
        let row = crate::oracle_steps::tool_row(None, "a", "tool.start", &start);
        assert!(sent(std::slice::from_ref(&row), 0).is_empty());
        let mut done = start.clone();
        done["result"] = json!({"success": true});
        done[SENT] = json!([to(0, "Ben", "s2")]);
        let row = crate::oracle_steps::tool_row(Some(row), "a", "tool.complete", &done);
        let shown = sent(std::slice::from_ref(&row), 0);
        assert_eq!(
            (shown[0].to.as_str(), shown[0].session.as_str()),
            ("Ben", "s2")
        );
    }
}
