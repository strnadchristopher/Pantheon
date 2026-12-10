//! Visible provider reasoning, including durable reasoning-details envelopes.
use crate::wire::Message;
use serde_json::Value;
use std::time::Instant;

pub fn details_text(details: Option<&Value>) -> String {
    let Some(value) = details else {
        return String::new();
    };
    let parsed;
    let value = if let Value::String(text) = value {
        if !text.trim_start().starts_with(['[', '{']) {
            return text.trim().into();
        }
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return String::new();
        };
        parsed = value;
        &parsed
    } else {
        value
    };
    let mut parts = Vec::new();
    fn push(parts: &mut Vec<String>, value: Option<&Value>) {
        if let Some(text) = value
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !parts.iter().any(|p| p == text)
        {
            parts.push(text.into());
        }
    }
    fn walk(value: &Value, root: bool, parts: &mut Vec<String>) {
        match value {
            Value::Array(items) => items.iter().for_each(|v| walk(v, root, parts)),
            Value::Object(fields) => {
                if root {
                    push(
                        parts,
                        ["summary", "thinking", "content", "text"]
                            .iter()
                            .find_map(|k| fields.get(*k).filter(|v| v.is_string())),
                    );
                } else if fields.get("type").and_then(Value::as_str) == Some("reasoning.summary") {
                    push(parts, fields.get("summary"));
                } else if fields.get("type").and_then(Value::as_str) == Some("reasoning.text") {
                    push(parts, fields.get("text"));
                } else {
                    push(parts, fields.get("thinking"));
                }
                for (key, value) in fields {
                    if !matches!(key.as_str(), "signature" | "projection" | "data" | "type")
                        && (value.is_object() || value.is_array())
                    {
                        walk(value, false, parts);
                    }
                }
            }
            Value::String(_) if root => push(parts, Some(value)),
            _ => {}
        }
    }
    walk(value, true, &mut parts);
    parts.join("\n\n")
}

pub fn content_text(content: Option<&Value>) -> String {
    content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| match part["type"].as_str() {
            Some("reasoning" | "thinking") => {
                part["thinking"].as_str().or_else(|| part["text"].as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Upsert only the currently streaming block, preserving tool/reasoning order.
pub fn append(messages: &mut Vec<Message>, text: &str, replace: bool, now: Instant) -> usize {
    let existing = messages
        .iter()
        .rposition(|m| m.thinking_started_at.is_some());
    let index = existing.unwrap_or_else(|| {
        let mut message = Message::plain("assistant", String::new());
        message.display_kind = Some("thinking".into());
        message.reasoning = Some(String::new());
        message.thinking_started_at = Some(now);
        messages.push(message);
        messages.len() - 1
    });
    let content = messages[index].reasoning.get_or_insert_with(String::new);
    if replace {
        *content = text.into();
    } else {
        content.push_str(text);
    }
    index
}

pub fn finish(messages: &mut [Message], now: Instant) {
    for message in messages {
        if let Some(start) = message.thinking_started_at.take() {
            message.thinking_duration_s = Some(
                now.saturating_duration_since(start)
                    .as_secs_f64()
                    .round()
                    .max(1.) as u64,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn multipart_thinking_is_separate_from_the_public_answer() {
        let message: Message = serde_json::from_value(json!({"role":"assistant", "content":[
            {"type":"thinking", "thinking":"Inspect"},
            {"type":"reasoning", "text":"Verify"},
            {"type":"text", "text":"Ready"}
        ]}))
        .unwrap();
        assert_eq!(message.reasoning_text(), "Inspect\n\nVerify");
        assert_eq!(message.text(), "Ready");
    }

    #[test]
    fn live_blocks_finish_in_order_between_tool_calls() {
        let now = Instant::now();
        let mut messages = Vec::new();
        assert_eq!(append(&mut messages, "Inspect ", false, now), 0);
        append(&mut messages, "the file", false, now);
        assert_eq!(messages[0].reasoning_text(), "Inspect the file");
        finish(&mut messages, now + std::time::Duration::from_secs(12));
        assert_eq!(messages[0].thinking_duration_s, Some(12));
        messages.push(Message::plain("tool", "read complete".into()));
        assert_eq!(append(&mut messages, "Review result", false, now), 2);
        assert_eq!(messages[1].role, "tool");
        append(&mut messages, "Full replacement", true, now);
        assert_eq!(messages[2].reasoning_text(), "Full replacement");
    }
    #[test]
    fn hydrated_reasoning_never_displays_signatures_or_public_answer_as_thought() {
        let message: Message = serde_json::from_value(json!({"role":"assistant", "content":"Answer", "reasoning_details":[{"type":"native_assistant", "messages":[{"content":[{"type":"thinking","thinking":"Check carefully","signature":"opaque"},{"type":"text","text":"Answer"}]}]}]})).unwrap();
        assert_eq!(message.reasoning_text(), "Check carefully");
        assert_eq!(message.text(), "Answer");
        let message: Message = serde_json::from_value(
            json!({"role":"assistant", "reasoning_content":"Saved reasoning"}),
        )
        .unwrap();
        assert_eq!(message.reasoning_text(), "Saved reasoning");
        assert_eq!(details_text(Some(&json!("[{broken"))), "");
    }
}
