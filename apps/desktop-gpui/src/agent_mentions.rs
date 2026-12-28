//! Finds agents' names in chat text and makes room for the avatar each one wears there.
use std::ops::Range;

/// Holds the avatar's place before a name, about as wide as the avatar. It is a glyph of the chat
/// font, drawn clear, and the line wrapper never parts it from the word that follows.
pub const MARK: &str = "\u{2030}";

/// Names that are also ordinary words. Opening a sentence they are more likely the word.
const WORDS: [&str; 14] = [
    "Amber", "Dawn", "Faith", "Grace", "Grant", "Hope", "Jack", "Lance", "Mark", "Mercy", "Miles",
    "Olive", "Pearl", "Ruby",
];

/// Every whole-word name in `text[..end]` outside `skip`, with the possessive it wears (`Gwen's`).
/// `named` answers a word with the full name that starts with it.
pub fn find<'a>(
    text: &str,
    end: usize,
    skip: &[Range<usize>],
    named: impl Fn(&str) -> Option<&'a str>,
) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        let start = at;
        at += word.len();
        at += text[at..].chars().next().map_or(0, char::len_utf8);
        if word.is_empty() || found.last().is_some_and(|last| start < last.end) {
            continue;
        }
        let Some(name) = named(word).filter(|name| text[start..].starts_with(name)) else {
            continue;
        };
        let range = start..start + name.len();
        if range.end <= end
            && stands_alone(text, &range)
            && !(WORDS.contains(&name)
                && opens_sentence(&text[..start])
                && !labels(&text[range.end..]))
            && !skip
                .iter()
                .any(|other| other.start < range.end && range.start < other.end)
        {
            let owns = possessive(&text[range.end..end], name);
            found.push(range.start..range.end + owns);
        }
    }
    found
}

/// How much of `after` is `name`'s possessive ending: `'s` or `\u{2019}s`, and a bare apostrophe
/// after a name in s (`Miles' card`).
fn possessive(after: &str, name: &str) -> usize {
    let Some(mark) = after.chars().next().filter(|c| "'\u{2019}".contains(*c)) else {
        return 0;
    };
    let rest = &after[mark.len_utf8()..];
    let ends = |rest: &str| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
    if rest.strip_prefix('s').is_some_and(ends) {
        mark.len_utf8() + 1
    } else if name.ends_with('s')
        && rest
            .strip_prefix(' ')
            .is_some_and(|rest| rest.starts_with(char::is_alphanumeric))
    {
        mark.len_utf8()
    } else {
        0
    }
}

/// The agent a linked name speaks of: the name without its possessive ending.
pub fn owner(linked: &str) -> &str {
    let name = linked
        .strip_suffix("'s")
        .or_else(|| linked.strip_suffix("\u{2019}s"))
        .unwrap_or(linked);
    name.trim_end_matches(['\'', '\u{2019}'])
}

/// Not part of a path, a file name, an identifier or a hyphenated word.
fn stands_alone(text: &str, range: &Range<usize>) -> bool {
    let before = text[..range.start].chars().next_back();
    let mut after = text[range.end..].chars();
    let next = after.next();
    !before.is_some_and(|c| c.is_alphanumeric() || "_-./\\#".contains(c))
        && !next.is_some_and(|c| c.is_alphanumeric() || "_-/\\".contains(c))
        && !(next == Some('.') && after.next().is_some_and(char::is_alphanumeric))
}

/// `Hope: ...`, `Hope's ...` and `Hope (...)` speak of someone, even opening a line.
fn labels(after: &str) -> bool {
    [":", "'s ", "\u{2019}s ", " \u{2014} ", " ("]
        .iter()
        .any(|mark| after.starts_with(mark))
}

fn opens_sentence(before: &str) -> bool {
    before
        .trim_end_matches([' ', '"', '\u{201c}', '(', '*'])
        .chars()
        .next_back()
        .is_none_or(|c| ".!?:\n\u{2022}".contains(c))
}

/// `at` in the text once a mark stands before each of `names`.
pub fn shifted(at: usize, names: &[Range<usize>], mark: &str) -> usize {
    at + mark.len() * names.iter().filter(|name| name.start < at).count()
}

pub fn marked(text: &str, names: &[Range<usize>], mark: &str) -> String {
    let mut out = String::with_capacity(text.len() + names.len() * mark.len());
    let mut at = 0;
    for name in names {
        out.push_str(&text[at..name.start]);
        out.push_str(mark);
        at = name.start;
    }
    out.push_str(&text[at..]);
    out
}

/// Copied text without the marks. A real per mille sign follows a number, never opens a name.
pub fn unmarked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if MARK.starts_with(c) && chars.peek().is_some_and(|next| next.is_alphabetic()) {
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<&str> {
        let known = ["Gwen", "Hope", "Ada Two", "Miles"];
        find(text, text.len(), &[], |word| {
            known
                .into_iter()
                .find(|name| name.split(' ').next() == Some(word))
        })
        .into_iter()
        .map(|range| &text[range])
        .collect()
    }

    #[test]
    fn whole_names_are_found_and_lookalikes_are_not() {
        assert_eq!(names("Gwen, (Gwen) and **Gwen**."), ["Gwen"; 3]);
        assert_eq!(
            names("caf\u{e9} \u{2014} Ada Two is on it; Ada is not"),
            ["Ada Two"]
        );
        assert!(names("Gwendolyn gwen src/Gwen Gwen.md Gwen_x feat-Gwen Gwen-1").is_empty());
    }

    #[test]
    fn a_name_that_is_a_word_needs_the_middle_of_a_sentence() {
        assert!(names("Hope this helps. Hope so!\nHope").is_empty());
        assert_eq!(names("I asked Hope."), ["Hope"]);
        assert_eq!(names("Hope: icons\nHope's card"), ["Hope", "Hope's"]);
    }

    #[test]
    fn a_straight_possessive_is_part_of_the_link() {
        assert_eq!(
            names("See Gwen's card. It is Gwen's; Ada Two's too."),
            ["Gwen's", "Gwen's", "Ada Two's"]
        );
        assert_eq!(names("I read Miles' card"), ["Miles'"]);
        assert_eq!(owner("Gwen's"), "Gwen");
        assert_eq!(owner("Miles'"), "Miles");
    }

    #[test]
    fn a_curly_possessive_is_part_of_the_link() {
        assert_eq!(
            names("See Gwen\u{2019}s card. It is Gwen\u{2019}s; Ada Two\u{2019}s too."),
            ["Gwen\u{2019}s", "Gwen\u{2019}s", "Ada Two\u{2019}s"]
        );
        assert_eq!(names("I read Miles\u{2019} card"), ["Miles\u{2019}"]);
        assert_eq!(owner("Gwen\u{2019}s"), "Gwen");
        assert_eq!(owner("Gwen"), "Gwen");
    }

    #[test]
    fn a_closing_quote_is_not_a_possessive() {
        assert_eq!(names("the 'Gwen' card"), ["Gwen"]);
        assert_eq!(names("the 'Gwen'same"), ["Gwen"]);
        // The streaming tail is not read ahead of what is shown.
        let named = |word: &str| (word == "Gwen").then_some("Gwen");
        assert_eq!(find("see Gwen's", 8, &[], named), [4..8]);
    }

    #[test]
    fn code_links_and_the_streaming_tail_are_left_alone() {
        let named = |word: &str| (word == "Gwen").then_some("Gwen");
        assert!(find("see Gwen", 8, &[4..8], named).is_empty());
        assert!(find("see Gwen", 6, &[], named).is_empty());
    }

    #[test]
    fn marks_move_the_text_and_copy_away() {
        let text = "Ask Gwen, then Gwen: 3\u{2030} left";
        let found = find(text, text.len(), &[], |word| {
            (word == "Gwen").then_some("Gwen")
        });
        let out = marked(text, &found, MARK);
        assert_eq!(
            &out[shifted(4, &found, MARK)..shifted(8, &found, MARK)],
            "\u{2030}Gwen"
        );
        assert_eq!(
            &out[shifted(8, &found, MARK)..shifted(10, &found, MARK)],
            ", "
        );
        assert_eq!(unmarked(&out), text);
        // Without avatars nothing is added and nothing moves.
        assert_eq!(marked(text, &found, ""), text);
        assert_eq!(shifted(8, &found, ""), 8);
    }
}
