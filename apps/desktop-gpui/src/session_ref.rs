//! `@session:<profile>/<id>` references, the value upstream's desktop composer
//! inserts for a dragged session and `session_search` resolves
//! (`tools/session_search_tool.py`, `_session_link`). The text is sent as is.

use crate::wire::SessionPage;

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

/// The `(profile, id)` a reference names.
pub fn parts(token: &str) -> Option<(Option<&str>, &str)> {
    let value = token.strip_prefix(PREFIX)?;
    (span_len(token)? == token.len()).then(|| match value.split_once('/') {
        Some((profile, id)) => (Some(profile), id),
        None => (None, value),
    })
}

/// Whether `prev`, the character before an `@`, lets a reference start there:
/// `x@session:` is an address, `(@session:` and `**@session:` are prose.
fn opens_after(prev: Option<char>) -> bool {
    prev.is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '@' | ':' | '.')))
}

/// Byte ranges of every whole reference in prose `text`.
pub fn find(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(PREFIX).map(|at| from + at) {
        match span_len(&text[at..]).filter(|_| opens_after(text[..at].chars().next_back())) {
            Some(len) => {
                out.push(at..at + len);
                from = at + len;
            }
            None => from = at + 1,
        }
    }
    out
}

/// `text` followed by each chip's reference, as a message is sent. A retried message already
/// ends with them, and must repeat exactly.
pub fn append(text: &str, references: &[&str]) -> String {
    let tail = references.join("\n\n");
    let sent = text
        .strip_suffix(tail.as_str())
        .is_some_and(|body| body.is_empty() || body.ends_with("\n\n"));
    if tail.is_empty() || sent {
        text.to_owned()
    } else {
        format!("{text}\n\n{tail}")
    }
}

/// Undoes `append`: the words of a sent message and the references that close it, each alone in
/// its paragraph. `known` names the references still on the composer; a session or card
/// reference needs no chip to be recognized. One inside the prose stays there.
pub fn detach(text: &str, known: impl Fn(&str) -> bool) -> (&str, Vec<&str>) {
    let mut body = text;
    let mut references = Vec::new();
    loop {
        let (rest, last) = body.rsplit_once("\n\n").unwrap_or(("", body));
        let card = crate::card_ref::span_len(last) == Some(last.len());
        if last.is_empty() || !(card || parts(last).is_some() || known(last)) {
            break;
        }
        references.push(last);
        body = rest;
    }
    references.reverse();
    (body, references)
}

/// A streaming reply's unfinished tail: a reference (or the start of its
/// prefix) the next delta may still extend is held back, so the raw id never
/// paints and then jumps to a title.
pub fn settled_prefix(text: &str) -> &str {
    let word = text.rfind(char::is_whitespace).map_or(0, |at| {
        at + text[at..].chars().next().map_or(1, char::len_utf8)
    });
    let Some(at) = text[word..].find('@').map(|at| word + at) else {
        return text;
    };
    let rest = &text[at..];
    let open = rest.starts_with(PREFIX) || PREFIX.starts_with(rest);
    if open && opens_after(text[..at].chars().next_back()) {
        &text[..at]
    } else {
        text
    }
}

/// How the app can show one reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// A stored chat this window can open: its title.
    Open(String),
    /// Not resolved yet.
    Pending,
    /// Missing, or in another profile this window cannot open.
    Unavailable(String),
}

pub const UNAVAILABLE: &str = "Session unavailable";

/// What one `session.list` reply says about the chat it was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Settled(Shown),
    /// Not on this page: the listing goes on from this cursor.
    More(String),
    /// No answer: an error, a timeout or an unreadable reply.
    Failed,
}

pub fn looked_up(id: &str, reply: Result<SessionPage, String>) -> Lookup {
    let Ok(page) = reply else {
        return Lookup::Failed;
    };
    match page
        .sessions
        .iter()
        .find(|row| row.session_id == id || row.resolved_id.as_deref() == Some(id))
    {
        Some(row) => Lookup::Settled(Shown::Open(row.display_title())),
        None => page.next_cursor.map_or_else(
            || Lookup::Settled(Shown::Unavailable(UNAVAILABLE.into())),
            Lookup::More,
        ),
    }
}

/// Link target of a resolved reference. Kept off [`PREFIX`] so a resolved
/// line is never resolved again.
pub const OPEN: &str = "hermes-session:";
/// The same, for an agent's name that links to its thread.
pub const AGENT: &str = "hermes-agent:";

/// The session a link opens, if it opens one.
pub fn opened(url: &str) -> Option<&str> {
    url.strip_prefix(OPEN).or_else(|| url.strip_prefix(AGENT))
}
pub const PENDING_LABEL: &str = "Session…";

/// Replaces each `@session:` link in a styled line by its title or a quiet
/// placeholder. Only `Open` keeps a link; spans and other links shift with the text.
/// `spans` must be sorted and non-overlapping, as the markdown parser emits them.
pub fn present<S: Copy + Default + PartialEq>(
    text: &str,
    spans: &[(std::ops::Range<usize>, S)],
    links: &[(std::ops::Range<usize>, String)],
    mut shown: impl FnMut(&str) -> Shown,
    styled: impl Fn(S, bool) -> S,
) -> (
    String,
    Vec<(std::ops::Range<usize>, S)>,
    Vec<(std::ops::Range<usize>, String)>,
) {
    let refs: Vec<_> = links
        .iter()
        .filter(|(range, url)| url.starts_with(PREFIX) && text.get(range.clone()).is_some())
        .map(|(range, url)| (range.clone(), shown(url)))
        .collect();
    // Output offset of an input offset outside every reference (or at its edge).
    let mut out = String::with_capacity(text.len());
    let mut marks = Vec::with_capacity(refs.len());
    let mut cursor = 0;
    for (range, shown) in &refs {
        if range.start < cursor {
            continue;
        }
        out.push_str(&text[cursor..range.start]);
        let label = match shown {
            Shown::Open(title) => title.split_whitespace().collect::<Vec<_>>().join(" "),
            Shown::Pending => PENDING_LABEL.to_owned(),
            Shown::Unavailable(label) => label.clone(),
        };
        let start = out.len();
        out.push_str(&label);
        marks.push((range.clone(), start..out.len(), shown));
        cursor = range.end;
    }
    out.push_str(&text[cursor..]);
    let map = |at: usize| {
        let mut shift = 0isize;
        for (from, to, _) in &marks {
            if at <= from.start {
                break;
            }
            if at < from.end {
                return to.end;
            }
            shift += to.len() as isize - from.len() as isize;
        }
        (at as isize + shift) as usize
    };
    let mut styled_spans: Vec<(std::ops::Range<usize>, S)> = Vec::new();
    let mut add = |range: std::ops::Range<usize>, style: S| {
        if range.is_empty() || style == S::default() {
            return;
        }
        match styled_spans.last_mut() {
            Some((last, prev)) if last.end == range.start && *prev == style => last.end = range.end,
            _ => styled_spans.push((range, style)),
        }
    };
    let style_at = |at: usize| {
        spans
            .iter()
            .find(|(range, _)| range.contains(&at))
            .map_or_else(S::default, |(_, style)| *style)
    };
    let mut at = 0;
    for (from, to, shown) in &marks {
        for (range, style) in spans {
            let (start, end) = (range.start.max(at), range.end.min(from.start));
            if start < end {
                add(map(start)..map(end), *style);
            }
        }
        add(
            to.clone(),
            styled(style_at(from.start), matches!(shown, Shown::Open(_))),
        );
        at = from.end;
    }
    for (range, style) in spans {
        let start = range.start.max(at);
        if start < range.end {
            add(map(start)..map(range.end), *style);
        }
    }
    let mut out_links: Vec<_> = links
        .iter()
        .filter(|(_, url)| !url.starts_with(PREFIX))
        .map(|(range, url)| (map(range.start)..map(range.end), url.clone()))
        .collect();
    for (from, to, shown) in &marks {
        if matches!(shown, Shown::Open(_))
            && let Some((_, url)) = links.iter().find(|(range, _)| range == from)
            && let Some((_, id)) = parts(url)
        {
            out_links.push((to.clone(), format!("{OPEN}{id}")));
        }
    }
    out_links.sort_by_key(|(range, _)| range.start);
    (out, styled_spans, out_links)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_listing_without_the_chat_makes_it_unavailable() {
        let page = |value| Ok(serde_json::from_value::<SessionPage>(value).unwrap());
        for reason in ["storage unavailable", "Gateway did not answer session.list"] {
            assert_eq!(looked_up("s1", Err(reason.into())), Lookup::Failed);
        }
        let other =
            serde_json::json!({"session_id": "s2", "title": "Mentions s1", "running": false});
        assert_eq!(
            looked_up(
                "s1",
                page(serde_json::json!({"sessions": [other], "next_cursor": "c"}))
            ),
            Lookup::More("c".into())
        );
        assert_eq!(
            looked_up(
                "s1",
                page(serde_json::json!({"sessions": [other], "next_cursor": null}))
            ),
            Lookup::Settled(Shown::Unavailable(UNAVAILABLE.into()))
        );
        assert_eq!(
            looked_up(
                "s1",
                page(
                    serde_json::json!({"sessions": [other, {"session_id": "s1", "title": "Found", "running": false}],
                                        "next_cursor": "c"})
                )
            ),
            Lookup::Settled(Shown::Open("Found".into()))
        );
    }

    #[test]
    fn find_covers_prose_references_only() {
        let text =
            "See @session:default/local-ab1, then (@session:s2). x@session:no and @session:a/b/c.";
        let found: Vec<_> = find(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(found, ["@session:default/local-ab1", "@session:s2"]);
        assert!(find("@session: x @session:/a @sessions:x @session:d/").is_empty());
        let two = "@session:d/a\n@session:d/b";
        assert_eq!(find(two), vec![0..12, 13..25]);
    }

    #[test]
    fn detach_undoes_append_and_leaves_prose_alone() {
        let references = ["@session:default/s1", "@card:c-2"];
        let sent = append("compare  these\n\nplease ", &references);
        assert_eq!(
            sent,
            "compare  these\n\nplease \n\n@session:default/s1\n\n@card:c-2"
        );
        assert_eq!(append(&sent, &references), sent, "a retry repeats itself");
        assert_eq!(
            detach(&sent, |_| false),
            ("compare  these\n\nplease ", references.to_vec())
        );
        assert_eq!(detach("@session:s1", |_| false), ("", vec!["@session:s1"]));
        for typed in [
            "see @session:s1",
            "a\n@session:s1",
            "a\n\n@session:s1.",
            "a\n\n@file:`x`",
            "a\n\n",
            "",
        ] {
            assert_eq!(detach(typed, |_| false), (typed, vec![]));
            assert_eq!(append(typed, &[]), typed);
        }
        let file = "@file:`/w/a b.md`";
        assert_eq!(
            detach("a\n\n@file:`/w/a b.md`", |last| last == file),
            ("a", vec![file])
        );
    }

    #[test]
    fn parts_name_profile_and_id() {
        assert_eq!(parts("@session:work/s1"), Some((Some("work"), "s1")));
        assert_eq!(parts("@session:s1"), Some((None, "s1")));
        assert_eq!(parts("@session:s1."), None);
        assert_eq!(parts("@session:a/b/c"), None);
    }

    #[test]
    fn a_growing_tail_reference_is_held_back() {
        assert_eq!(settled_prefix("See @session:default/loc"), "See ");
        assert_eq!(settled_prefix("See @sess"), "See ");
        assert_eq!(settled_prefix("See @"), "See ");
        assert_eq!(
            settled_prefix("See @session:default/s1 now"),
            "See @session:default/s1 now"
        );
        assert_eq!(settled_prefix("mail x@session:a"), "mail x@session:a");
        assert_eq!(settled_prefix("ping @alice"), "ping @alice");
        assert_eq!(settled_prefix("plain"), "plain");
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    struct S(u8);

    #[test]
    fn present_swaps_titles_and_shifts_spans_and_links() {
        let text = "A @session:d/s1, B @session:d/s2 and [x].";
        let (a, b) = (2..15, 19..32);
        assert_eq!(&text[a.clone()], "@session:d/s1");
        assert_eq!(&text[b.clone()], "@session:d/s2");
        let spans = vec![(0..1, S(1)), (37..40, S(2))];
        let links = vec![
            (a.clone(), "@session:d/s1".to_owned()),
            (b.clone(), "@session:d/s2".to_owned()),
            (38..39, "https://x".to_owned()),
        ];
        let (out, spans, links) = present(
            text,
            &spans,
            &links,
            |url| match url {
                "@session:d/s1" => Shown::Open("Fix  the\noutage".into()),
                _ => Shown::Pending,
            },
            |s, open| S(s.0 + if open { 10 } else { 20 }),
        );
        assert_eq!(out, "A Fix the outage, B Session… and [x].");
        assert_eq!(&out[links[0].0.clone()], "Fix the outage");
        assert_eq!(links[0].1, "hermes-session:s1");
        assert_eq!(&out[links[1].0.clone()], "x");
        assert_eq!(links.len(), 2);
        assert_eq!(spans[0], (0..1, S(1)));
        assert_eq!(&out[spans[1].0.clone()], "Fix the outage");
        assert_eq!(spans[1].1, S(10));
        assert_eq!(&out[spans[2].0.clone()], "Session…");
        assert_eq!(spans[2].1, S(20));
        assert_eq!(&out[spans[3].0.clone()], "[x]");
    }

    #[test]
    fn present_without_references_is_identity() {
        let spans = vec![(0..2, S(1))];
        let links = vec![(3..5, "https://x".to_owned())];
        let (out, s, l) = present("ab cd", &spans, &links, |_| Shown::Pending, |s, _| s);
        assert_eq!((out.as_str(), s, l), ("ab cd", spans, links));
    }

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
