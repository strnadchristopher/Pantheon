//! `@session:<profile>/<id>` references, the value upstream's desktop composer
//! inserts for a dragged session and `session_search` resolves
//! (`tools/session_search_tool.py`, `_session_link`). The text is sent as is.

pub const PREFIX: &str = "@session:";

fn plain(value: &str) -> bool {
    !value.is_empty() && !value.contains('/') && !value.chars().any(char::is_whitespace)
}

/// The reference for a stored session. The profile segment is left out when it
/// cannot be named (the backend does the same); a bare id still resolves.
pub fn token(profile: Option<&str>, session_id: &str) -> Option<String> {
    let id = session_id.trim();
    if !plain(id) {
        return None;
    }
    let profile = profile
        .map(str::trim)
        .filter(|name| plain(name) && *name != "custom");
    Some(match profile {
        Some(name) => format!("{PREFIX}{name}/{id}"),
        None => format!("{PREFIX}{id}"),
    })
}

/// What to insert between `before` and `after` so the reference stands as its
/// own word, with a trailing space to keep typing after it.
pub fn padded(before: &str, after: &str, token: &str) -> String {
    let lead = before
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace());
    let trail = after.chars().next().is_none_or(|c| !c.is_whitespace());
    format!(
        "{}{token}{}",
        if lead { " " } else { "" },
        if trail { " " } else { "" }
    )
}

/// Byte length of the reference `text` opens with. Trailing sentence
/// punctuation stays prose.
pub fn span_len(text: &str) -> Option<usize> {
    let rest = text.strip_prefix(PREFIX)?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let value = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'']);
    let valid = match value.split_once('/') {
        Some((profile, id)) => plain(profile) && plain(id),
        None => plain(value),
    };
    valid.then(|| PREFIX.len() + value.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_names_the_profile_like_the_backend_link() {
        assert_eq!(
            token(Some("work"), "20260815_110000_beef01").as_deref(),
            Some("@session:work/20260815_110000_beef01")
        );
        assert_eq!(
            token(Some(" default "), " s1 ").as_deref(),
            Some("@session:default/s1")
        );
    }

    #[test]
    fn token_drops_an_unnameable_profile_and_refuses_a_bad_id() {
        for profile in [None, Some(""), Some("custom"), Some("a b"), Some("/home/x")] {
            assert_eq!(token(profile, "s1").as_deref(), Some("@session:s1"));
        }
        for id in ["", "  ", "a/b", "a b"] {
            assert_eq!(token(Some("default"), id), None);
        }
    }

    #[test]
    fn padding_keeps_the_reference_a_word() {
        let t = "@session:default/s1";
        assert_eq!(padded("", "", t), "@session:default/s1 ");
        assert_eq!(padded("See", "", t), " @session:default/s1 ");
        assert_eq!(padded("See ", " now", t), "@session:default/s1");
        assert_eq!(padded("See\n", "now", t), "@session:default/s1 ");
        assert_eq!(padded("See\u{2003}", "now", t), "@session:default/s1 ");
    }

    #[test]
    fn span_covers_the_value_but_not_prose_punctuation() {
        assert_eq!(span_len("@session:default/s1 next"), Some(19));
        assert_eq!(span_len("@session:default/s1."), Some(19));
        assert_eq!(span_len("@session:s1"), Some(11));
        assert_eq!(span_len("@session: x"), None);
        assert_eq!(span_len("@session:default/"), None);
        assert_eq!(span_len("@session:/s1"), None);
        assert_eq!(span_len("@session:default/path/s1"), None);
        assert_eq!(span_len("@sessions:x"), None);
        assert_eq!(span_len("@file:x"), None);
    }
}
