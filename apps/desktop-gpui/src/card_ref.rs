//! `@card:<id>` references: a board card with no thread yet, dropped on a composer. The
//! Project Manager reads the id against its live board data (`skills/productivity/project-board`).
//! A card with a thread is referenced by its session instead (`session_ref`).

pub const PREFIX: &str = "@card:";

fn plain(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// The reference for a card id, when it can be written as one word.
pub fn token(card_id: &str) -> Option<String> {
    let id = card_id.trim();
    plain(id).then(|| format!("{PREFIX}{id}"))
}

/// Byte length of the reference `text` opens with.
pub fn span_len(text: &str) -> Option<usize> {
    let rest = text.strip_prefix(PREFIX)?;
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
        .unwrap_or(rest.len());
    (end > 0).then_some(PREFIX.len() + end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_id_becomes_one_word() {
        assert_eq!(token(" 3f2a9c ").as_deref(), Some("@card:3f2a9c"));
        assert_eq!(token("a b"), None);
        assert_eq!(token("a/b"), None);
        assert_eq!(token(""), None);
    }

    #[test]
    fn the_span_stops_at_prose() {
        assert_eq!(span_len("@card:abc-1, then"), Some(11));
        assert_eq!(span_len("@card:"), None);
        assert_eq!(span_len("@session:x"), None);
    }
}
