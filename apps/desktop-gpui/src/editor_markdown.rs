//! Line decorations for Live Preview. Source ranges are always raw UTF-8;
//! hiding syntax is a display projection, never an edit to the draft.
use super::smart;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    pub highlight: bool,
    pub marker: bool,
    /// An `@session:` reference, painted as a chip.
    pub reference: bool,
    pub color: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub owner: Range<usize>,
    pub style: Style,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Block {
    #[default]
    Prose,
    Heading(usize),
    Quote,
    List,
    Ordered,
    Task {
        checked: bool,
        byte: usize,
    },
    Rule,
    Fence,
    Code(String),
    Table,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub block: Block,
    pub spans: Vec<Span>,
}

fn span(range: Range<usize>, owner: Range<usize>, style: Style) -> Span {
    Span {
        range,
        owner,
        style,
    }
}
fn marker(range: Range<usize>, owner: Range<usize>) -> Span {
    span(
        range,
        owner,
        Style {
            marker: true,
            ..Style::default()
        },
    )
}

fn inline(text: &str, base: usize, spans: &mut Vec<Span>, depth: usize) {
    if depth > 12 {
        return;
    }
    let link_available = text
        .find("](")
        .is_some_and(|end| text[end + 2..].contains(')'));
    let mut cursor = 0;
    while cursor < text.len() {
        let tail = &text[cursor..];
        let ch = tail.chars().next().unwrap();
        if ch == '\\' {
            cursor += 1;
            cursor += text[cursor..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if ch == '@'
            && text[..cursor]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
            && let Some(len) = hermes_desktop_gpui::session_ref::span_len(tail)
                .or_else(|| hermes_desktop_gpui::card_ref::span_len(tail))
        {
            let owner = base + cursor..base + cursor + len;
            spans.push(span(
                owner.clone(),
                owner,
                Style {
                    reference: true,
                    ..Style::default()
                },
            ));
            cursor += len;
            continue;
        }
        if ch == '['
            && link_available
            && let Some(label_end) = tail.find("](")
            && let Some(end) = tail[label_end + 2..].find(')')
        {
            let end = label_end + 2 + end + 1;
            let owner = base + cursor..base + cursor + end;
            spans.push(marker(base + cursor..base + cursor + 1, owner.clone()));
            spans.push(span(
                base + cursor + 1..base + cursor + label_end,
                owner.clone(),
                Style {
                    link: true,
                    ..Style::default()
                },
            ));
            spans.push(marker(base + cursor + label_end..owner.end, owner));
            inline(&tail[1..label_end], base + cursor + 1, spans, depth + 1);
            cursor += end;
            continue;
        }
        let delimiter = ["**", "__", "~~", "==", "`", "*", "_"]
            .into_iter()
            .find(|d| tail.starts_with(d));
        if let Some(d) = delimiter {
            let n = d.len();
            // Underscores inside identifiers remain literal markdown.
            let intraword = d.contains('_')
                && text[..cursor]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric);
            if !intraword
                && let Some(end) = tail[n..].find(d)
                && end > 0
            {
                let mut end = n + end;
                if n == 2
                    && tail[end..].starts_with(&d[..1].repeat(3))
                    && tail[n..end].matches(&d[..1]).count() % 2 == 1
                {
                    end += 1;
                }
                let owner = base + cursor..base + cursor + end + n;
                let style = Style {
                    bold: matches!(d, "**" | "__"),
                    italic: matches!(d, "*" | "_"),
                    strike: d == "~~",
                    code: d == "`",
                    highlight: d == "==",
                    ..Style::default()
                };
                spans.push(marker(base + cursor..base + cursor + n, owner.clone()));
                spans.push(span(
                    base + cursor + n..base + cursor + end,
                    owner.clone(),
                    style,
                ));
                spans.push(marker(base + cursor + end..owner.end, owner));
                if d != "`" {
                    inline(&tail[n..end], base + cursor + n, spans, depth + 1);
                }
                cursor += end + n;
                continue;
            }
        }
        cursor += ch.len_utf8();
    }
}

#[cfg(test)]
pub fn parse_line(text: &str, fence: &mut Option<(String, String)>) -> Line {
    parse_line_for_theme(text, fence, true)
}

pub fn parse_line_for_theme(text: &str, fence: &mut Option<(String, String)>, dark: bool) -> Line {
    let trimmed = text.trim_start();
    let indent = text.len() - trimmed.len();
    let ticks = trimmed.bytes().take_while(|b| *b == b'`').count();
    if ticks >= 3 && (fence.is_none() || trimmed[ticks..].trim().is_empty()) {
        if fence.as_ref().is_some_and(|(f, _)| ticks >= f.len()) {
            *fence = None;
        } else if fence.is_none() {
            *fence = Some(("`".repeat(ticks), trimmed[ticks..].trim().into()));
        }
        return Line {
            block: Block::Fence,
            spans: vec![marker(0..text.len(), 0..text.len())],
        };
    }
    if let Some((_, language)) = fence {
        let mut line = Line {
            block: Block::Code(language.clone()),
            spans: Vec::new(),
        };
        use hermes_desktop_gpui::transcript::{CodePaint, HighlightRequest, fallback_paint};
        if let Some(request) = HighlightRequest::bounded(text, language, dark)
            && let CodePaint::Tokens(tokens) = fallback_paint(&request)
        {
            let mut start = 0;
            for (len, color) in tokens {
                line.spans.push(span(
                    start..start + len,
                    0..text.len(),
                    Style {
                        code: true,
                        color,
                        ..Style::default()
                    },
                ));
                start += len;
            }
        }
        return line;
    }
    let mut result = Line::default();
    let heading = trimmed.bytes().take_while(|b| *b == b'#').count();
    let p = smart::prefix(text);
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    let rule = compact.len() >= 3
        && (compact.bytes().all(|b| b == b'-')
            || compact.bytes().all(|b| b == b'*')
            || compact.bytes().all(|b| b == b'_'));
    let content_start;
    if rule {
        result.block = Block::Rule;
        result.spans.push(marker(0..text.len(), 0..text.len()));
        return result;
    } else if heading > 0 && heading <= 6 && trimmed.as_bytes().get(heading) == Some(&b' ') {
        result.block = Block::Heading(heading);
        result
            .spans
            .push(marker(indent..indent + heading + 1, 0..text.len()));
        content_start = indent + heading + 1;
    } else {
        if p.task {
            result.block = Block::Task {
                checked: text[p.len - 3..p.len - 2].eq_ignore_ascii_case("x"),
                byte: p.len - 3,
            };
        } else if p.number.is_some() {
            result.block = Block::Ordered;
        } else if !p.marker.is_empty() {
            result.block = Block::List;
        } else if !p.quote.is_empty() {
            result.block = Block::Quote;
        } else if trimmed.starts_with('|') {
            result.block = Block::Table;
            if trimmed.chars().all(|c| "|-: ".contains(c)) {
                result.spans.push(marker(0..text.len(), 0..text.len()));
            }
        }
        if p.len > p.indent && p.number.is_none() {
            result.spans.push(marker(p.indent..p.len, 0..text.len()));
        }
        content_start = p.len;
    }
    inline(&text[content_start..], content_start, &mut result.spans, 0);
    result
}

/// Project a source line to displayed text, retaining a map in both directions
/// so selection, copy, IME and hit testing continue to address the raw draft.
#[derive(Clone, Debug)]
pub struct Projection {
    pub text: String,
    pub raw: Vec<usize>,
    pub styles: Vec<Style>,
}
impl Projection {
    pub fn new(text: &str, line: &Line, caret: Option<usize>, selection: Range<usize>) -> Self {
        let mut result = Self {
            text: String::new(),
            raw: Vec::new(),
            styles: Vec::new(),
        };
        // Apply ranges once instead of scanning every span for every character.
        // A long single-line draft must remain linear in its byte count.
        let mut styles = vec![Style::default(); text.len()];
        let mut hidden = vec![false; text.len()];
        for span in &line.spans {
            let active = caret.is_some_and(|c| span.owner.start <= c && c <= span.owner.end)
                || (!selection.is_empty()
                    && selection.start < span.owner.end
                    && selection.end > span.owner.start);
            for i in span.range.clone() {
                let style = &mut styles[i];
                style.marker |= span.style.marker;
                hidden[i] |= span.style.marker && !active;
                style.bold |= span.style.bold;
                style.italic |= span.style.italic;
                style.strike |= span.style.strike;
                style.code |= span.style.code;
                style.link |= span.style.link;
                style.highlight |= span.style.highlight;
                style.reference |= span.style.reference;
                style.color = span.style.color.or(style.color);
            }
        }
        for (i, ch) in text.char_indices() {
            let style = styles[i];
            if hidden[i] {
                continue;
            }
            result.text.push(ch);
            for b in 0..ch.len_utf8() {
                result.raw.push(i + b);
                result.styles.push(style);
            }
        }
        result.raw.push(text.len());
        result
    }
    /// Every character as a dot, each still standing for its own place in the source.
    pub fn mask(&mut self) {
        const DOT: char = '•';
        let old = self.clone();
        self.text.clear();
        self.raw.clear();
        self.styles.clear();
        for (i, _) in old.text.char_indices() {
            self.text.push(DOT);
            for _ in 0..DOT.len_utf8() {
                self.raw.push(old.raw[i]);
                self.styles.push(old.styles[i]);
            }
        }
        self.raw.push(*old.raw.last().unwrap_or(&0));
    }
    pub fn align_table(&mut self, widths: &[usize]) {
        let old = self.clone();
        let mut text = String::new();
        let mut raw = Vec::new();
        let mut styles = Vec::new();
        let mut cell = 0usize;
        let mut width = 0usize;
        let mut opened = false;
        for (i, ch) in old.text.char_indices() {
            if ch == '|' {
                if opened {
                    let padding = widths
                        .get(cell)
                        .copied()
                        .unwrap_or(width)
                        .saturating_sub(width);
                    for _ in 0..padding {
                        text.push(' ');
                        raw.push(old.raw_index(i));
                        styles.push(Style::default());
                    }
                    cell += 1;
                }
                opened = true;
                width = 0;
            } else if opened {
                width += if ch.len_utf8() > 2 { 2 } else { 1 };
            }
            text.push(ch);
            for b in 0..ch.len_utf8() {
                raw.push(old.raw_index(i + b));
                styles.push(old.styles[i]);
            }
        }
        raw.push(*old.raw.last().unwrap_or(&0));
        self.text = text;
        self.raw = raw;
        self.styles = styles;
    }
    pub fn display_index(&self, raw: usize) -> usize {
        let first = self.raw.partition_point(|i| *i < raw).min(self.text.len());
        if self.raw.get(first) == Some(&raw) {
            // Virtual table padding maps to the following source character.
            // Put its caret at the actual character, after the virtual spaces.
            self.raw
                .partition_point(|i| *i <= raw)
                .saturating_sub(1)
                .min(self.text.len())
        } else {
            first
        }
    }
    pub fn raw_index(&self, display: usize) -> usize {
        self.raw[display.min(self.text.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Line, Projection, parse_line};
    #[test]
    fn a_masked_line_draws_only_dots_and_keeps_every_caret_place() {
        let text = "fäke pass";
        let mut masked = Projection::new(text, &Line::default(), None, 0..0);
        masked.mask();
        assert_eq!(masked.text, "•".repeat(9));
        for (place, (raw, _)) in text.char_indices().enumerate() {
            assert_eq!(masked.raw_index(place * 3), raw);
        }
        assert_eq!(masked.raw_index(masked.text.len()), text.len());
        assert_eq!(masked.display_index(text.len()), masked.text.len());
    }
    #[test]
    fn inline_styles_and_marker_projection_preserve_source() {
        let text = "**bold** *italic* ~~gone~~ `code` [link](https://example.com) ==light==";
        let line = parse_line(text, &mut None);
        let preview = Projection::new(text, &line, None, 0..0);
        assert_eq!(preview.text, "bold italic gone code link light");
        assert!(preview.styles.iter().any(|s| s.bold));
        assert!(preview.styles.iter().any(|s| s.italic));
        assert!(preview.styles.iter().any(|s| s.strike));
        assert!(preview.styles.iter().any(|s| s.code));
        assert!(preview.styles.iter().any(|s| s.link));
        assert!(preview.styles.iter().any(|s| s.highlight));
        assert!(
            Projection::new(text, &line, Some(3), 3..3)
                .text
                .starts_with("**bold**")
        );
        for (display, raw) in preview.raw.iter().enumerate() {
            assert_eq!(preview.display_index(*raw), display);
        }
    }
    #[test]
    fn session_references_are_one_span_and_hide_nothing() {
        let text = "See @session:default/2026_a_b_c, then x@session:no";
        let line = parse_line(text, &mut None);
        let refs: Vec<_> = line.spans.iter().filter(|s| s.style.reference).collect();
        assert_eq!(refs.len(), 1);
        assert_eq!(&text[refs[0].range.clone()], "@session:default/2026_a_b_c");
        // Underscores in the id never open emphasis, and no syntax is hidden.
        assert!(!line.spans.iter().any(|s| s.style.italic || s.style.marker));
        let preview = Projection::new(text, &line, None, 0..0);
        assert_eq!(preview.text, text);
        assert!(preview.styles[4].reference && !preview.styles[3].reference);
    }
    #[test]
    fn blocks_fences_and_unicode_have_byte_safe_offsets() {
        for (text, block) in [
            ("# Heading", Block::Heading(1)),
            ("> Quote", Block::Quote),
            ("- item", Block::List),
            ("1. item", Block::Ordered),
            (
                "- [x] done",
                Block::Task {
                    checked: true,
                    byte: 3,
                },
            ),
            ("---", Block::Rule),
            ("| a | b |", Block::Table),
        ] {
            assert_eq!(parse_line(text, &mut None).block, block);
        }
        let mut fence = None;
        assert_eq!(parse_line("```rust", &mut fence).block, Block::Fence);
        assert_eq!(
            parse_line("let a = 3;", &mut fence).block,
            Block::Code("rust".into())
        );
        parse_line("```", &mut fence);
        assert!(fence.is_none());
        let text = "**é👩‍💻界**";
        let p = Projection::new(text, &parse_line(text, &mut None), None, 0..0);
        assert_eq!(p.text, "é👩‍💻界");
        assert_eq!(p.raw_index(2), 4);
    }
    #[test]
    fn fenced_syntax_uses_the_appearance_palette() {
        let mut dark = Some(("```".into(), "rust".into()));
        let mut light = dark.clone();
        let dark = super::parse_line_for_theme("let value = 1;", &mut dark, true);
        let light = super::parse_line_for_theme("let value = 1;", &mut light, false);
        assert_ne!(dark.spans, light.spans);
    }
    #[test]
    fn table_padding_preserves_raw_hit_mapping() {
        let text = "| a | longer |";
        let mut p = Projection::new(text, &parse_line(text, &mut None), None, 0..0);
        p.align_table(&[6, 8]);
        assert_eq!(p.text, "| a    | longer |");
        assert_eq!(p.display_index(4), 7);
        assert_eq!(
            p.raw_index(p.text.find("longer").unwrap()),
            text.find("longer").unwrap()
        );
    }
    #[test]
    fn nested_escaped_and_incomplete_markdown_remains_editable() {
        for (text, preview) in [
            ("**bold *and italic***", "bold and italic"),
            ("\\*plain*", "\\*plain*"),
            ("**unfinished", "**unfinished"),
            ("some_identifier", "some_identifier"),
        ] {
            assert_eq!(
                Projection::new(text, &parse_line(text, &mut None), None, 0..0).text,
                preview
            );
        }
    }
}
