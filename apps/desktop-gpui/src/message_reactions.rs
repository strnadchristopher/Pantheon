//! Emoji reactions on transcript messages. A stored row carries them in
//! `display_metadata.reactions` (`[{emoji, author, at}]`, one per author); the gateway's live
//! `message.reaction` event (`{row_id, reactions, role}`) replaces that list as it changes.
use crate::wire::Message;
use serde_json::Value;
use std::time::Instant;

/// The metadata key the store keeps reactions under (`REACTIONS_METADATA_KEY`).
pub const KEY: &str = "reactions";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub author: String,
}

/// A message's reactions, well-formed ones only, one per author (a later one replaces).
pub fn reactions(message: &Message) -> Vec<Reaction> {
    parse(&message.display_metadata[KEY])
}

fn parse(value: &Value) -> Vec<Reaction> {
    let mut out: Vec<Reaction> = Vec::new();
    for item in value.as_array().into_iter().flatten() {
        let emoji = item["emoji"].as_str().map(str::trim).unwrap_or("");
        // One grapheme-ish token: a reaction is never a sentence.
        if emoji.is_empty() || emoji.chars().count() > 16 || emoji.contains(char::is_whitespace) {
            continue;
        }
        let author = item["author"].as_str().unwrap_or("agent").to_owned();
        out.retain(|known| known.author != author);
        out.push(Reaction {
            emoji: emoji.to_owned(),
            author,
        });
    }
    out
}

/// The chips a message shows: each emoji once, in the order it first arrived, with how many
/// authors chose it.
pub fn chips(reactions: &[Reaction]) -> Vec<(String, usize)> {
    let mut chips: Vec<(String, usize)> = Vec::new();
    for reaction in reactions {
        match chips.iter_mut().find(|(emoji, _)| *emoji == reaction.emoji) {
            Some((_, count)) => *count += 1,
            None => chips.push((reaction.emoji.clone(), 1)),
        }
    }
    chips
}

/// Apply a live `message.reaction` to the transcript. The row is found by its durable id; a
/// message shown before its row id arrived (the person's own send, live) is the latest of
/// `role` without one. Returns the index it changed.
pub fn apply(
    messages: &mut [Message],
    row_id: u64,
    role: &str,
    reactions: &Value,
    now: Instant,
) -> Option<usize> {
    let index = messages
        .iter()
        .rposition(|message| message.row_id == Some(row_id))
        .or_else(|| {
            messages
                .iter()
                .rposition(|message| message.row_id.is_none() && message.role == role)
        })?;
    let message = &mut messages[index];
    let before = parse(&message.display_metadata[KEY]);
    let list = reactions.as_array().cloned().unwrap_or_default();
    if !message.display_metadata.is_object() {
        message.display_metadata = Value::Object(Default::default());
    }
    if list.is_empty() {
        message.display_metadata.as_object_mut()?.remove(KEY);
    } else {
        message.display_metadata[KEY] = Value::Array(list);
    }
    let after = parse(&message.display_metadata[KEY]);
    // Only a reaction that is new on this message pops in; a retraction just goes.
    if after.iter().any(|reaction| !before.contains(reaction)) {
        message.reacted_at = Some(now);
    }
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(value: Value) -> Message {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn stored_reactions_are_read_from_display_metadata() {
        let row = message(json!({"role": "user", "text": "Ship it", "row_id": 7,
        "display_metadata": {"reactions": [
            {"emoji": "👍", "author": "agent", "at": 1.0, "seen": true},
            {"emoji": "", "author": "user", "at": 2.0},
            {"emoji": "not an emoji", "author": "user", "at": 2.0},
            "junk"
        ]}}));
        assert_eq!(
            reactions(&row),
            vec![Reaction {
                emoji: "👍".into(),
                author: "agent".into()
            }]
        );
        assert!(reactions(&message(json!({"role": "user", "text": "x"}))).is_empty());
    }

    #[test]
    fn one_reaction_per_author_and_grouped_chips() {
        let list = parse(&json!([
            {"emoji": "👍", "author": "agent"},
            {"emoji": "❤️", "author": "agent"},
            {"emoji": "❤️", "author": "user"}
        ]));
        assert_eq!(
            list.len(),
            2,
            "the agent's later reaction replaces its earlier one"
        );
        assert_eq!(chips(&list), vec![("❤️".to_owned(), 2)]);
    }

    #[test]
    fn a_live_reaction_finds_its_row_or_the_live_message() {
        let now = Instant::now();
        let mut rows = vec![
            message(json!({"role": "user", "text": "first", "row_id": 3})),
            message(json!({"role": "assistant", "text": "reply", "row_id": 4})),
            message(json!({"role": "user", "text": "Thanks"})),
        ];
        let list = json!([{"emoji": "👍", "author": "agent", "at": 1.0}]);
        // By durable id.
        assert_eq!(apply(&mut rows, 3, "user", &list, now), Some(0));
        assert_eq!(reactions(&rows[0])[0].emoji, "👍");
        assert_eq!(rows[0].reacted_at, Some(now));
        // The person's own send, still without its row id: the latest user message.
        assert_eq!(apply(&mut rows, 99, "user", &list, now), Some(2));
        assert_eq!(reactions(&rows[2]).len(), 1);
        // The same reaction again is not news; a retraction removes it quietly.
        rows[2].reacted_at = None;
        assert_eq!(apply(&mut rows, 99, "user", &list, now), Some(2));
        assert_eq!(rows[2].reacted_at, None);
        assert_eq!(apply(&mut rows, 99, "user", &json!([]), now), Some(2));
        assert!(reactions(&rows[2]).is_empty());
        // No row to carry it.
        assert_eq!(apply(&mut rows[..2], 99, "user", &list, now), None);
    }
}
