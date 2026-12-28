//! A message another project agent sent this thread (`desktop_project message`). The gateway commits
//! who wrote it (`display_kind: agent_message`, `display_metadata.agent_message`); a client cannot,
//! so the words alone never make a row an agent's.
use crate::wire::Message;
use serde_json::Value;

pub const KIND: &str = "agent_message";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    pub name: String,
    /// The sender's thread.
    pub session: String,
}

impl Sender {
    /// `{agent_name, session_id}`, as the stored row and the live echo carry it.
    pub fn of(value: &Value) -> Option<Self> {
        let field = |key: &str| {
            let text = value.get(key)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        Some(Self {
            name: field("agent_name")?,
            session: field("session_id")?,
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
        assert_eq!(words, "Which port?");
        // The same words typed by the person, and rows without a sender, stay ordinary messages.
        assert_eq!(agent_message(&row(Value::Null, metadata)), None);
        assert_eq!(agent_message(&row(json!(KIND), Value::Null)), None);
    }
}
