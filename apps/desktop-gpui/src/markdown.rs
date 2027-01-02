use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<(std::ops::Range<usize>, Style)>,
    pub links: Vec<(std::ops::Range<usize>, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MdBlock {
    Heading(u8, Inline),
    Paragraph(Inline),
    Item {
        depth: u8,
        marker: String,
        body: Inline,
    },
    Quote(Inline),
    Code {
        lang: String,
        text: String,
    },
    TableRow {
        cells: Vec<Inline>,
        header: bool,
    },
    Image {
        url: String,
        alt: String,
    },
    Rule,
    NativeDirective {
        name: String,
        resource: String,
        literal: String,
    },
    /// A whole-line `MEDIA:<path>` delivery directive, in its authored position.
    /// `settled` is false only for a live reply's last line, which may still grow.
    Media {
        path: String,
        settled: bool,
    },
}

/// The path of a whole-line `MEDIA:` directive, as the gateway's delivery
/// extraction reads it: bare, or the value (or whole line) in single or double
/// quotes. Backtick-wrapped lines and indented code are literals, not media.
fn media_directive(line: &str) -> Option<String> {
    let line = line.trim_end_matches(['\n', '\r']);
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let mut rest = line[indent..].trim_end();
    let outer = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
    if let Some(quote) = outer {
        rest = rest.strip_prefix(quote)?.strip_suffix(quote)?;
    }
    let value = rest.strip_prefix("MEDIA:")?.trim();
    let value = match value.chars().next() {
        Some(quote @ ('"' | '\'')) => value
            .strip_prefix(quote)?
            .strip_suffix(quote)
            .filter(|inner| !inner.contains(quote))?,
        _ if value.contains('`') || (outer.is_none() && value.contains(char::is_whitespace)) => {
            return None;
        }
        _ => value,
    };
    (!value.is_empty() && !value.contains(['\n', '\r'])).then(|| value.to_owned())
}

pub fn parse_assistant(src: &str) -> Vec<MdBlock> {
    parse_live(src, true)
}

/// A streaming reply's last line may still be a partial path or tag. A native
/// board mounts once its directive line ends, so a pasted board shows while the
/// reply still streams; a half-typed tag line is held back rather than shown raw.
pub fn parse_live(src: &str, complete: bool) -> Vec<MdBlock> {
    if !src.contains("MEDIA:") && !src.contains("::") {
        return parse(src);
    }
    let held = (!complete && !src.ends_with('\n'))
        .then(|| src.rfind('\n').map_or(0, |end| end + 1))
        .filter(|&tail| src[tail..].trim_start_matches(' ').starts_with("::"));
    let src = held.map_or(src, |tail| &src[..tail]);
    // Protect Markdown code (including multiline spans and nested fences)
    // and containers whose contents should keep their authored structure.
    let mut protected = Parser::new_ext(src, markdown_options())
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Code(_)
            | Event::InlineHtml(_)
            | Event::Start(
                Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::List(_)
                | Tag::HtmlBlock
                | Tag::Table(_),
            ) => Some(range),
            _ => None,
        })
        .peekable();
    let mut out = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    for line in src.split_inclusive('\n') {
        let at = offset;
        offset += line.len();
        while protected.peek().is_some_and(|range| range.end <= at) {
            protected.next();
        }
        if protected.peek().is_some_and(|range| range.start < offset) {
            continue;
        }
        let block = if let Some(path) = media_directive(line) {
            MdBlock::Media {
                path,
                settled: complete || line.ends_with('\n'),
            }
        } else if (complete || line.ends_with('\n'))
            && line.len() - line.trim_start_matches(' ').len() <= 3
            && !line.trim_start_matches(' ').starts_with('\t')
            && let Some((name, resource)) = crate::native_plugins::directive(line)
        {
            MdBlock::NativeDirective {
                name: name.into(),
                resource,
                literal: line.trim().into(),
            }
        } else {
            if complete || line.ends_with('\n') {
                // A board's tag written inside a sentence: the board draws between the words.
                for tag in inline_boards(line) {
                    push_words(&mut out, &src[start..at + tag.start]);
                    let literal = &line[tag.clone()];
                    if let Some((name, resource)) = crate::native_plugins::directive(literal) {
                        out.push(MdBlock::NativeDirective {
                            name: name.into(),
                            resource,
                            literal: literal.into(),
                        });
                    }
                    start = at + tag.end;
                }
                if start > at {
                    // What is left of the line after its last tag, often only a full stop.
                    push_words(&mut out, &src[start..offset]);
                    start = offset;
                }
            }
            continue;
        };
        out.extend(parse(&src[start..at]));
        out.push(block);
        start = offset;
    }
    out.extend(parse(&src[start..]));
    out
}

/// Where `::blocks{id="7f3a09bc"}` sits in a line that has other words too.
fn inline_boards(line: &str) -> Vec<std::ops::Range<usize>> {
    const OPEN: &str = "::blocks{id=\"";
    line.match_indices(OPEN)
        .filter_map(|(at, _)| {
            let rest = &line[at + OPEN.len()..];
            let id = rest.get(..8)?;
            (id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                && rest[8..].starts_with("\"}"))
            .then(|| at..at + OPEN.len() + 10)
        })
        .collect()
}
/// The words around a tag, unless only punctuation is left of them.
fn push_words(out: &mut Vec<MdBlock>, words: &str) {
    if words.contains(char::is_alphanumeric) {
        out.extend(parse(words));
    }
}

fn markdown_options() -> Options {
    Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES
}

pub fn parse(src: &str) -> Vec<MdBlock> {
    let mut out = Vec::new();
    let mut inline = Inline {
        text: String::new(),
        spans: Vec::new(),
        links: Vec::new(),
    };
    let mut style = Style::default();
    let mut link = None;
    let mut image: Option<(String, String)> = None;
    let mut table_header = false;
    let mut table_cells = Vec::new();
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut heading: Option<u8> = None;
    let mut quote = 0u8;
    let mut code: Option<(String, String)> = None;
    let mut item_marker: Option<String> = None;

    let flush = |out: &mut Vec<MdBlock>,
                 inline: &mut Inline,
                 heading: Option<u8>,
                 quote: u8,
                 lists: &[Option<u64>],
                 item_marker: &mut Option<String>| {
        if inline.text.is_empty() {
            return;
        }
        let body = with_session_links(std::mem::replace(
            inline,
            Inline {
                text: String::new(),
                spans: Vec::new(),
                links: Vec::new(),
            },
        ));
        out.push(if let Some(level) = heading {
            MdBlock::Heading(level, body)
        } else if let Some(marker) = item_marker.take() {
            MdBlock::Item {
                depth: lists.len().saturating_sub(1) as u8,
                marker,
                body,
            }
        } else if quote > 0 {
            MdBlock::Quote(body)
        } else {
            MdBlock::Paragraph(body)
        });
    };

    for event in Parser::new_ext(src, markdown_options()) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                heading = Some(match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    _ => 4,
                });
            }
            Event::End(TagEnd::Heading(_)) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                heading = None;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                quote += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                quote = quote.saturating_sub(1);
            }
            Event::Start(Tag::List(start)) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                item_marker = Some(match lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}.");
                        *n += 1;
                        m
                    }
                    _ => "•".into(),
                });
            }
            Event::End(TagEnd::Item) | Event::End(TagEnd::Paragraph) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => {
                        l.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((lang, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((lang, text)) = code.take() {
                    out.push(MdBlock::Code {
                        lang,
                        text: text.trim_end_matches('\n').into(),
                    });
                }
            }
            Event::Start(Tag::Strong) => style.bold = true,
            Event::End(TagEnd::Strong) => style.bold = false,
            Event::Start(Tag::Emphasis) => style.italic = true,
            Event::End(TagEnd::Emphasis) => style.italic = false,
            Event::Start(Tag::Strikethrough) => style.strike = true,
            Event::End(TagEnd::Strikethrough) => style.strike = false,
            Event::Start(Tag::Image { dest_url, .. }) => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                image = Some((dest_url.to_string(), String::new()));
            }
            Event::End(TagEnd::Image) => {
                if let Some((url, alt)) = image.take() {
                    out.push(MdBlock::Image { url, alt });
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                style.link = true;
                link = Some((inline.text.len(), dest_url.to_string()));
            }
            Event::End(TagEnd::Link) => {
                style.link = false;
                if let Some((start, url)) = link.take() {
                    inline.links.push((start..inline.text.len(), url));
                }
            }
            Event::Start(Tag::TableHead) => table_header = true,
            Event::End(TagEnd::TableCell) => {
                table_cells.push(with_session_links(std::mem::replace(
                    &mut inline,
                    Inline {
                        text: String::new(),
                        spans: Vec::new(),
                        links: Vec::new(),
                    },
                )));
            }
            Event::End(TagEnd::TableHead) | Event::End(TagEnd::TableRow) => {
                out.push(MdBlock::TableRow {
                    cells: std::mem::take(&mut table_cells),
                    header: table_header,
                });
                table_header = false;
            }
            Event::Rule => {
                flush(
                    &mut out,
                    &mut inline,
                    heading,
                    quote,
                    &lists,
                    &mut item_marker,
                );
                out.push(MdBlock::Rule);
            }
            Event::TaskListMarker(done) => {
                item_marker = Some(if done { "☑".into() } else { "☐".into() });
            }
            Event::Text(t) if image.is_some() => {
                image.as_mut().unwrap().1.push_str(&t);
            }
            Event::Text(t) => match &mut code {
                Some((_, body)) => body.push_str(&t),
                None => push(&mut inline, &t, style),
            },
            Event::Code(t) => push(
                &mut inline,
                &t,
                Style {
                    code: true,
                    ..style
                },
            ),
            Event::SoftBreak => push(&mut inline, "\n", style),
            Event::HardBreak => push(&mut inline, "\n", style),
            _ => {}
        }
    }

    // Unterminated fence while streaming.
    if let Some((lang, text)) = code.take() {
        out.push(MdBlock::Code { lang, text });
    }
    flush(
        &mut out,
        &mut inline,
        heading,
        quote,
        &lists,
        &mut item_marker,
    );
    out
}

/// The one chat a message is about: the `@session:` token of the only session its prose
/// links, however often. Several chats, or none, name no subject; `own` (the chat the
/// message is in) never counts.
pub fn about<'a>(blocks: &'a [MdBlock], own: Option<&str>) -> Option<&'a str> {
    let mut subject: Option<(&str, &str)> = None;
    let inlines = blocks.iter().flat_map(|block| match block {
        MdBlock::Heading(_, body)
        | MdBlock::Paragraph(body)
        | MdBlock::Quote(body)
        | MdBlock::Item { body, .. } => std::slice::from_ref(body),
        MdBlock::TableRow { cells, .. } => cells.as_slice(),
        _ => &[],
    });
    for (_, token) in inlines.flat_map(|inline| &inline.links) {
        let Some((_, id)) = crate::session_ref::parts(token) else {
            continue;
        };
        if own == Some(id) {
            continue;
        }
        match subject {
            Some((_, seen)) if seen != id => return None,
            Some(_) => {}
            None => subject = Some((token, id)),
        }
    }
    subject.map(|(token, _)| token)
}

/// `@session:` references in prose become links to that token; code and
/// authored links keep them literal. The transcript shows each by its title.
fn with_session_links(mut inline: Inline) -> Inline {
    if !inline.text.contains(crate::session_ref::PREFIX) {
        return inline;
    }
    let overlaps =
        |a: &std::ops::Range<usize>, b: &std::ops::Range<usize>| a.start < b.end && b.start < a.end;
    for range in crate::session_ref::find(&inline.text) {
        let literal = inline
            .spans
            .iter()
            .any(|(span, style)| style.code && overlaps(span, &range))
            || inline.links.iter().any(|(link, _)| overlaps(link, &range));
        if !literal {
            let token = inline.text[range.clone()].to_owned();
            inline.links.push((range, token));
        }
    }
    inline.links.sort_by_key(|(range, _)| range.start);
    inline
}

fn push(inline: &mut Inline, text: &str, style: Style) {
    let start = inline.text.len();
    inline.text.push_str(text);
    if style != Style::default() && start < inline.text.len() {
        inline.spans.push((start..inline.text.len(), style));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(path: &str) -> MdBlock {
        MdBlock::Media {
            path: path.into(),
            settled: true,
        }
    }

    #[test]
    fn a_message_is_about_the_only_chat_it_links() {
        let about = |text: &str| super::about(&super::parse(text), Some("me")).map(str::to_owned);
        assert_eq!(
            about("Sent: @session:d/s1.\n\n- again @session:s1").as_deref(),
            Some("@session:d/s1")
        );
        assert_eq!(
            about("From @session:me, see @session:s1").as_deref(),
            Some("@session:s1")
        );
        for none in [
            "@session:s1 and @session:s2",
            "`@session:s1`",
            "@session:me",
            "plain",
        ] {
            assert_eq!(about(none), None, "{none}");
        }
    }

    #[test]
    fn media_lines_become_blocks_in_authored_order() {
        let blocks = parse_assistant(
            "Before the shot.\nMEDIA:/home/u/.cache/a/launcher-dark.png\nBetween.\n\n\"MEDIA:/tmp/b c.png\"\nMEDIA: '/srv/q.jpg'\nAfter.",
        );
        assert!(matches!(&blocks[0], MdBlock::Paragraph(p) if p.text == "Before the shot."));
        assert_eq!(blocks[1], media("/home/u/.cache/a/launcher-dark.png"));
        assert!(matches!(&blocks[2], MdBlock::Paragraph(p) if p.text == "Between."));
        assert_eq!(blocks[3], media("/tmp/b c.png"));
        assert_eq!(blocks[4], media("/srv/q.jpg"));
        assert!(matches!(&blocks[5], MdBlock::Paragraph(p) if p.text == "After."));
        assert_eq!(blocks.len(), 6);
    }

    #[test]
    fn media_code_literals_stay_text() {
        let src = "Use `MEDIA:/x.png` inline.\n\n`MEDIA:/y.png`\n\n    MEDIA:/indented.png\n\n```text\nMEDIA:/fenced.png\n```\n\n~~~~\nMEDIA:/tilde.png\n```\nMEDIA:/still-fenced.png\n~~~~\nsee MEDIA:/mid-sentence.png here";
        let blocks = parse_assistant(src);
        assert!(!blocks.iter().any(|b| matches!(b, MdBlock::Media { .. })));
        let code: Vec<_> = blocks
            .iter()
            .filter_map(|b| match b {
                MdBlock::Code { text, .. } => Some(text.as_str()),
                MdBlock::Heading(..)
                | MdBlock::Paragraph(_)
                | MdBlock::Item { .. }
                | MdBlock::Quote(_)
                | MdBlock::TableRow { .. }
                | MdBlock::Image { .. }
                | MdBlock::Rule
                | MdBlock::NativeDirective { .. }
                | MdBlock::Media { .. } => None,
            })
            .collect();
        assert!(code.iter().any(|t| t.contains("MEDIA:/fenced.png")));
        assert!(code.iter().any(|t| t.contains("MEDIA:/still-fenced.png")));
        assert_eq!(media_directive("MEDIA:/a b.png"), None);
        assert_eq!(media_directive("MEDIA:"), None);
        assert_eq!(media_directive("'MEDIA:/q.png\""), None);
    }

    #[test]
    fn assistant_boards_and_media_share_the_markdown_reading_order() {
        let source = "A **formatted** reply.\n\n::blocks{id=cab01234}\n\nMEDIA:/tmp/shot.png\n\n```text\n::blocks{id=bad01234}\nMEDIA:/tmp/example.png\n```\n\nBelow.";
        let blocks = parse_assistant(source);
        assert!(
            matches!(&blocks[0], MdBlock::Paragraph(p) if p.text == "A formatted reply." && p.spans.iter().any(|(_, s)| s.bold))
        );
        assert!(
            matches!(&blocks[1], MdBlock::NativeDirective { resource, .. } if resource == "cab01234")
        );
        assert_eq!(blocks[2], media("/tmp/shot.png"));
        assert!(matches!(&blocks[3], MdBlock::Code { text, .. } if text.contains("MEDIA:")));
        assert!(matches!(&blocks[4], MdBlock::Paragraph(p) if p.text == "Below."));
        assert!(
            !parse(source)
                .iter()
                .any(|b| matches!(b, MdBlock::Media { .. } | MdBlock::NativeDirective { .. }))
        );
    }

    #[test]
    fn a_board_tag_inside_a_sentence_draws_the_board_between_the_words() {
        let blocks = parse_assistant(
            "First.\n\nHere it is: ::blocks{id=\"cab01234\"}. Tell me\nwhat you **think**.",
        );
        assert!(matches!(&blocks[0], MdBlock::Paragraph(p) if p.text == "First."));
        assert!(matches!(&blocks[1], MdBlock::Paragraph(p) if p.text.trim() == "Here it is:"));
        assert!(
            matches!(&blocks[2], MdBlock::NativeDirective { resource, .. } if resource == "cab01234")
        );
        assert!(matches!(&blocks[3], MdBlock::Paragraph(p) if p.text.contains("Tell me")));
        assert!(matches!(&blocks[4], MdBlock::Paragraph(p) if p.text == "what you think."));
        // A full stop left alone goes, code and half-typed tags stay as written.
        assert_eq!(parse_assistant("See ::blocks{id=\"cab01234\"}.").len(), 2);
        for kept in [
            "Paste `::blocks{id=\"cab01234\"}` on its own line.",
            "See ::blocks{id=\"nope\"} here",
        ] {
            let blocks = parse_assistant(kept);
            assert!(matches!(&blocks[..], [MdBlock::Paragraph(_)]), "{kept}");
        }
    }

    #[test]
    fn live_tail_media_is_unsettled_until_its_line_ends() {
        assert_eq!(
            parse_live("Here:\nMEDIA:/tmp/par", false)[1],
            MdBlock::Media {
                path: "/tmp/par".into(),
                settled: false
            }
        );
        assert_eq!(
            parse_live("MEDIA:/tmp/a.png\n", false)[0],
            media("/tmp/a.png")
        );
        assert_eq!(parse_assistant("MEDIA:/tmp/a.png")[0], media("/tmp/a.png"));
    }

    #[test]
    fn a_streaming_board_mounts_once_its_tag_line_ends_and_a_partial_tag_stays_hidden() {
        let board = |blocks: &[MdBlock]| {
            blocks.iter().any(
                |b| matches!(b, MdBlock::NativeDirective { resource, .. } if resource == "3830a5e7"),
            )
        };
        let text = |blocks: &[MdBlock]| {
            blocks
                .iter()
                .any(|b| matches!(b, MdBlock::Paragraph(p) if p.text.contains("::")))
        };
        let done = parse_live("Updated.\n\n::blocks{id=\"3830a5e7\"}\n", false);
        assert!(board(&done) && !text(&done));
        let typing = parse_live("Updated.\n\n::blocks{id=\"3830a", false);
        assert!(!board(&typing) && !text(&typing));
        assert!(matches!(&typing[0], MdBlock::Paragraph(p) if p.text == "Updated."));
        // Prose that merely contains `::` still streams as written.
        let prose = parse_live("Call std::mem::take", false);
        assert!(matches!(&prose[0], MdBlock::Paragraph(p) if p.text == "Call std::mem::take"));
    }

    #[test]
    fn soft_breaks_preserve_the_authored_lines() {
        let MdBlock::Paragraph(body) = &parse("First line\nSecond line")[0] else {
            panic!()
        };
        assert_eq!(body.text, "First line\nSecond line");
    }

    #[test]
    fn images_keep_their_source_and_alt_text() {
        assert!(
            matches!(&parse("![Build graph](https://example.com/build.png)")[0], MdBlock::Image { url, alt } if url.ends_with("build.png") && alt == "Build graph")
        );
    }

    #[test]
    fn nested_tasks_keep_order_depth_and_inline_formatting() {
        let blocks = parse("- [x] **Build**\n  - [ ] Test\n\n3. Review\n4. Ship");
        assert!(
            matches!(&blocks[0], MdBlock::Item { depth: 0, marker, body } if marker == "☑" && body.spans[0].1.bold)
        );
        assert!(matches!(&blocks[1], MdBlock::Item { depth: 1, marker, .. } if marker == "☐"));
        assert!(matches!(&blocks[2], MdBlock::Item { marker, .. } if marker == "3."));
    }

    #[test]
    fn table_rows_remain_separate() {
        assert_eq!(
            parse("| Check | State |\n| --- | --- |\n| Build | Ready |\n| Tests | Passed |\n")
                .len(),
            3
        );
    }

    #[test]
    fn links_keep_destinations_and_tables_preserve_cell_styles() {
        let blocks = parse(
            "Read [the notes](https://example.com/releases).\n\n| Name | State |\n| --- | --- |\n| **Build** | `ready` |\n",
        );
        let MdBlock::Paragraph(p) = &blocks[0] else {
            panic!()
        };
        assert_eq!(
            p.links,
            vec![(5..14, "https://example.com/releases".into())]
        );
        let MdBlock::TableRow {
            cells,
            header: true,
        } = &blocks[1]
        else {
            panic!()
        };
        assert_eq!(
            cells.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            ["Name", "State"]
        );
        let MdBlock::TableRow {
            cells,
            header: false,
        } = &blocks[2]
        else {
            panic!()
        };
        assert!(cells[0].spans[0].1.bold);
        assert!(cells[1].spans[0].1.code);
    }

    #[test]
    fn heading_and_bold() {
        let b = parse("# Hi\n\nsome **bold** text");
        assert!(matches!(&b[0], MdBlock::Heading(1, i) if i.text == "Hi"));
        let MdBlock::Paragraph(p) = &b[1] else {
            panic!()
        };
        assert_eq!(p.text, "some bold text");
        assert_eq!(
            p.spans,
            vec![(
                5..9,
                Style {
                    bold: true,
                    ..Default::default()
                }
            )]
        );
    }

    #[test]
    fn ordered_list_markers() {
        let b = parse("1. a\n2. b");
        assert!(matches!(&b[0], MdBlock::Item { marker, .. } if marker == "1."));
        assert!(matches!(&b[1], MdBlock::Item { marker, .. } if marker == "2."));
    }

    #[test]
    fn unterminated_fence_is_code() {
        let b = parse("```rust\nfn main() {");
        assert!(
            matches!(&b[0], MdBlock::Code { lang, text } if lang == "rust" && text.starts_with("fn main"))
        );
    }

    #[test]
    fn session_references_link_in_prose_only() {
        let src = "See @session:default/local-a_b_c, and **@session:s2**.\nAgain @session:default/local-a_b_c.\n\n`@session:code/x` and [@session:d/y](https://e.x)\n\n```\n@session:fenced/z\n```\n\n| A |\n| - |\n| @session:t/c1 |\n";
        let blocks = parse(src);
        let MdBlock::Paragraph(p) = &blocks[0] else {
            panic!()
        };
        let refs: Vec<_> = p
            .links
            .iter()
            .map(|(r, url)| (&p.text[r.clone()], url.as_str()))
            .collect();
        assert_eq!(
            refs,
            [
                (
                    "@session:default/local-a_b_c",
                    "@session:default/local-a_b_c"
                ),
                ("@session:s2", "@session:s2"),
                (
                    "@session:default/local-a_b_c",
                    "@session:default/local-a_b_c"
                ),
            ]
        );
        assert!(!p.spans.iter().any(|(_, s)| s.italic));
        let MdBlock::Paragraph(p) = &blocks[1] else {
            panic!()
        };
        assert_eq!(p.links, vec![(20..32, "https://e.x".into())]);
        assert!(matches!(&blocks[2], MdBlock::Code { text, .. } if text == "@session:fenced/z"));
        let MdBlock::TableRow { cells, .. } = &blocks[4] else {
            panic!()
        };
        assert_eq!(cells[0].links, vec![(0..13, "@session:t/c1".into())]);
    }

    #[test]
    fn inline_code_span() {
        let MdBlock::Paragraph(p) = &parse("run `cargo`")[0] else {
            panic!()
        };
        assert!(p.spans[0].1.code);
    }
}
