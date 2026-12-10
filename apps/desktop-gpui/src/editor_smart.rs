//! Pure, byte-indexed markdown transactions. The editor owns undo and IME;
//! these helpers never normalize or serialize the user's underlying markdown.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub selection: Range<usize>,
}
impl Edit {
    fn insert(range: Range<usize>, text: String) -> Self {
        let caret = range.start + text.len();
        Self {
            range,
            text,
            selection: caret..caret,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefix {
    pub indent: usize,
    pub quote: String,
    pub marker: String,
    pub number: Option<usize>,
    pub task: bool,
    pub len: usize,
}
pub fn prefix(line: &str) -> Prefix {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let mut rest = &line[indent..];
    let mut quote = String::new();
    while let Some(tail) = rest.strip_prefix('>') {
        let n = usize::from(tail.starts_with(' '));
        quote.push_str(&rest[..1 + n]);
        rest = &tail[n..];
    }
    let mut result = Prefix {
        indent,
        quote,
        ..Prefix::default()
    };
    if rest.starts_with(['-', '*', '+']) && rest.as_bytes().get(1) == Some(&b' ') {
        result.marker = rest[..2].into();
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && matches!(rest.as_bytes().get(digits), Some(b'.' | b')'))
            && rest.as_bytes().get(digits + 1) == Some(&b' ')
        {
            result.number = rest[..digits].parse().ok();
            result.marker = rest[..digits + 2].into();
        }
    }
    rest = &rest[result.marker.len()..];
    result.task = !result.marker.is_empty()
        && (rest.starts_with("[ ] ") || rest.starts_with("[x] ") || rest.starts_with("[X] "));
    result.len =
        result.indent + result.quote.len() + result.marker.len() + usize::from(result.task) * 4;
    result
}

pub fn line_range(text: &str, caret: usize) -> Range<usize> {
    text[..caret].rfind('\n').map_or(0, |n| n + 1)
        ..text[caret..].find('\n').map_or(text.len(), |n| caret + n)
}

/// Returns the open fence delimiter, accounting for language tags and fence length.
pub fn fence_at(text: &str, caret: usize) -> Option<String> {
    let mut open: Option<String> = None;
    for line in text[..caret].split('\n') {
        let line = line.trim_start();
        let n = line.chars().take_while(|c| *c == '`').count();
        if n >= 3 {
            if open
                .as_ref()
                .is_some_and(|f| n >= f.len() && line[n..].trim().is_empty())
            {
                open = None;
            } else if open.is_none() {
                open = Some("`".repeat(n));
            }
        }
    }
    open
}

pub fn newline(text: &str, selection: Range<usize>) -> Edit {
    let line = line_range(text, selection.start);
    let before = &text[line.start..selection.start];
    if let Some(fence) = fence_at(text, selection.start) {
        let has_closing = text[selection.end..]
            .split('\n')
            .skip(1)
            .any(|line| line.trim() == fence);
        if before.trim_start().starts_with(&fence) && !has_closing {
            let indent = &before[..before.len() - before.trim_start().len()];
            let inserted = format!("\n{indent}\n{indent}{fence}");
            return Edit {
                selection: selection.start + 1 + indent.len()..selection.start + 1 + indent.len(),
                range: selection,
                text: inserted,
            };
        }
        return Edit::insert(selection, "\n".into());
    }
    let p = prefix(before);
    if (!p.marker.is_empty() || !p.quote.is_empty()) && before[p.len..].trim().is_empty() {
        // Exit just the empty list/quote item, retaining its outer indentation.
        let outer = if p.marker.is_empty() {
            String::new()
        } else {
            p.quote.clone()
        };
        return Edit::insert(line.start + p.indent..selection.end, outer);
    }
    let marker = if let Some(number) = p.number {
        format!(
            "{}{} ",
            number.saturating_add(1),
            if p.marker.contains(')') { ')' } else { '.' }
        )
    } else {
        p.marker.clone()
    };
    let inserted = format!(
        "\n{}{}{}{}",
        &before[..p.indent],
        p.quote,
        marker,
        if p.task { "[ ] " } else { "" }
    );
    let mut edit = Edit::insert(selection.clone(), inserted);
    if let Some(mut number) = p.number.map(|n| n.saturating_add(2)) {
        // Renumber following peers as part of this same undoable transaction.
        let tail_start = text[selection.end..].find('\n').map(|n| selection.end + n);
        if let Some(tail_start) = tail_start {
            let mut tail = text[selection.end..tail_start].to_owned();
            let mut end = tail_start;
            for peer in text[tail_start + 1..].split('\n') {
                let q = prefix(peer);
                if q.number.is_none() || q.indent != p.indent || q.quote != p.quote {
                    break;
                }
                tail.push('\n');
                tail.push_str(&peer[..q.indent + q.quote.len()]);
                tail.push_str(&format!(
                    "{number}{} ",
                    if q.marker.contains(')') { ')' } else { '.' }
                ));
                tail.push_str(&peer[q.indent + q.quote.len() + q.marker.len()..]);
                number = number.saturating_add(1);
                end += 1 + peer.len();
            }
            if end > tail_start {
                edit.range.end = end;
                edit.text.push_str(&tail);
            }
        }
    }
    edit
}

pub fn indent(text: &str, selection: Range<usize>, outdent: bool) -> Option<Edit> {
    let start = line_range(text, selection.start).start;
    let last = if !selection.is_empty() && text[..selection.end].ends_with('\n') {
        selection.end - 1
    } else {
        selection.end
    };
    let end = line_range(text, last).end;
    let lines = &text[start..end];
    if prefix(&text[start..line_range(text, selection.start).end])
        .marker
        .is_empty()
        && fence_at(text, selection.start).is_none()
    {
        return None;
    }
    let mut result = String::new();
    let mut anchor_delta = 0isize;
    let mut delta = 0isize;
    for (n, line) in lines.split('\n').enumerate() {
        if n > 0 {
            result.push('\n');
        }
        let removed = if outdent {
            if line.starts_with('\t') {
                1
            } else {
                line.bytes().take(2).take_while(|b| *b == b' ').count()
            }
        } else {
            0
        };
        let change = if outdent { -(removed as isize) } else { 2 };
        if n == 0 {
            anchor_delta = change;
        }
        delta += change;
        if !outdent {
            result.push_str("  ");
        }
        result.push_str(&line[removed..]);
    }
    Some(Edit {
        range: start..end,
        text: result,
        selection: selection
            .start
            .saturating_add_signed(anchor_delta)
            .max(start)..selection.end.saturating_add_signed(delta).max(start),
    })
}

pub fn word(text: &str, caret: usize) -> Range<usize> {
    text.unicode_word_indices()
        .find(|(i, w)| *i <= caret && caret <= *i + w.len())
        .map_or(caret..caret, |(i, w)| i..i + w.len())
}

pub fn format(text: &str, selection: Range<usize>, marker: &str) -> Edit {
    let selection = if selection.is_empty() {
        word(text, selection.start)
    } else {
        selection
    };
    let value = &text[selection.clone()];
    let n = marker.len();
    if selection.start >= n
        && text[..selection.start].ends_with(marker)
        && text[selection.end..].starts_with(marker)
    {
        return Edit {
            range: selection.start - n..selection.end + n,
            text: value.into(),
            selection: selection.start - n..selection.end - n,
        };
    }
    if value.len() >= n * 2 && value.starts_with(marker) && value.ends_with(marker) {
        return Edit {
            range: selection.clone(),
            text: value[n..value.len() - n].into(),
            selection: selection.start..selection.end - n * 2,
        };
    }
    Edit {
        range: selection.clone(),
        text: format!("{marker}{value}{marker}"),
        selection: selection.start + n..selection.end + n,
    }
}

pub fn link(text: &str, selection: Range<usize>, url: Option<&str>) -> Edit {
    let selection = if selection.is_empty() {
        word(text, selection.start)
    } else {
        selection
    };
    let value = &text[selection.clone()];
    if url.is_none() {
        if selection.start > 0
            && text[..selection.start].ends_with('[')
            && text[selection.end..].starts_with("](")
            && let Some(end) = text[selection.end + 2..].find(')')
        {
            return Edit {
                range: selection.start - 1..selection.end + 3 + end,
                text: value.into(),
                selection: selection.start - 1..selection.end - 1,
            };
        }
        if let Some(label) = value
            .strip_prefix('[')
            .and_then(|v| v.split_once("](").map(|(label, _)| label))
            && value.ends_with(')')
        {
            return Edit {
                range: selection.clone(),
                text: label.into(),
                selection: selection.start..selection.start + label.len(),
            };
        }
    }
    let pasted = url.is_some();
    let url = url.unwrap_or("https://");
    let start = selection.start + value.len() + 3;
    let inserted = format!("[{value}]({url})");
    let caret = selection.start + inserted.len();
    Edit {
        range: selection,
        text: inserted,
        selection: if pasted {
            caret..caret
        } else {
            start..start + url.len()
        },
    }
}

pub fn input(text: &str, selection: Range<usize>, typed: &str) -> Option<Edit> {
    let close = match typed {
        "(" => ")",
        "[" => "]",
        "{" => "}",
        "\"" => "\"",
        "'" => "'",
        "`" => "`",
        "*" => "*",
        "_" => "_",
        _ => "",
    };
    if !selection.is_empty() && !close.is_empty() {
        return Some(Edit {
            text: format!("{typed}{}{close}", &text[selection.clone()]),
            selection: selection.start + typed.len()..selection.end + typed.len(),
            range: selection,
        });
    }
    if selection.is_empty()
        && matches!(typed, ")" | "]" | "}" | "`" | "\"" | "'")
        && text[selection.start..].starts_with(typed)
    {
        return Some(Edit {
            range: selection.clone(),
            text: String::new(),
            selection: selection.start + typed.len()..selection.start + typed.len(),
        });
    }
    let before = &text[..selection.start];
    if typed == "`" && before.ends_with("``") {
        return None;
    }
    if !close.is_empty()
        && !matches!(typed, "*" | "_")
        && selection.is_empty()
        && !before.ends_with('\\')
        && text[selection.end..]
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || ")]}.:,;".contains(c))
        && !(matches!(typed, "'" | "\"")
            && before
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric))
    {
        return Some(Edit {
            range: selection.clone(),
            text: format!("{typed}{close}"),
            selection: selection.start + typed.len()..selection.start + typed.len(),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apply(text: &str, edit: Edit) -> (String, Range<usize>) {
        let mut result = text.to_owned();
        result.replace_range(edit.range, &edit.text);
        (result, edit.selection)
    }
    #[test]
    fn continues_and_exits_lists_quotes_tasks() {
        for (text, expected) in [
            ("- item", "- item\n- "),
            ("3. item", "3. item\n4. "),
            ("> quote", "> quote\n> "),
            ("- [x] done", "- [x] done\n- [ ] "),
            ("  - ", "  "),
            ("> ", ""),
            ("> - ", "> "),
            ("  ", "  \n  "),
        ] {
            assert_eq!(
                apply(text, newline(text, text.len()..text.len())).0,
                expected
            );
        }
    }
    #[test]
    fn renumbers_peers_in_one_transaction() {
        let text = "1. one\n2. two\n3. three";
        let (result, selection) = apply(text, newline(text, 6..6));
        assert_eq!(result, "1. one\n2. \n3. two\n4. three");
        assert_eq!(selection, 10..10);
    }
    #[test]
    fn fences_open_and_keep_enter_as_newline() {
        assert_eq!(
            apply("```rust", newline("```rust", 7..7)),
            ("```rust\n\n```".into(), 8..8)
        );
        assert_eq!(apply("```\na", newline("```\na", 5..5)).0, "```\na\n");
        assert!(fence_at("```\na\n```", 9).is_none());
        assert_eq!(
            apply("```\na\n```", newline("```\na\n```", 3..3)).0,
            "```\n\na\n```"
        );
    }
    #[test]
    fn indent_outdent_selection_and_code() {
        let text = "- one\n- two";
        let (indented, sel) = apply(text, indent(text, 0..text.len(), false).unwrap());
        assert_eq!(indented, "  - one\n  - two");
        assert_eq!(
            apply(&indented, indent(&indented, sel, true).unwrap()).0,
            text
        );
        assert!(indent("plain", 0..0, false).is_none());
        assert_eq!(
            apply("```\nx", indent("```\nx", 5..5, false).unwrap()).0,
            "```\n  x"
        );
    }
    #[test]
    fn toggles_format_on_selection_or_unicode_word() {
        for marker in ["**", "*", "`"] {
            let (wrapped, sel) = apply("hello", format("hello", 0..5, marker));
            assert_eq!(apply(&wrapped, format(&wrapped, sel, marker)).0, "hello");
        }
        assert_eq!(
            apply("héllo world", format("héllo world", 3..3, "**")).0,
            "**héllo** world"
        );
    }
    #[test]
    fn wraps_selection_pairs_and_types_over() {
        for (open, close) in [
            ("(", ")"),
            ("[", "]"),
            ("{", "}"),
            ("`", "`"),
            ("*", "*"),
            ("_", "_"),
            ("\"", "\""),
            ("'", "'"),
        ] {
            assert_eq!(
                apply("word", input("word", 0..4, open).unwrap()).0,
                format!("{open}word{close}")
            );
        }
        assert_eq!(
            apply("", input("", 0..0, "(").unwrap()),
            ("()".into(), 1..1)
        );
        assert_eq!(
            apply("()", input("()", 1..1, ")").unwrap()),
            ("()".into(), 2..2)
        );
        assert!(input("can", 3..3, "'").is_none());
        assert!(input("``", 2..2, "`").is_none());
    }
    #[test]
    fn url_paste_and_link_shortcut_select_destination() {
        assert_eq!(
            apply("label", link("label", 0..5, Some("https://example.com"))).0,
            "[label](https://example.com)"
        );
        let (text, sel) = apply("word", link("word", 1..1, None));
        assert_eq!(&text[sel], "https://");
        assert_eq!(
            apply(
                "[word](https://example.com)",
                link("[word](https://example.com)", 1..5, None)
            )
            .0,
            "word"
        );
    }
}
