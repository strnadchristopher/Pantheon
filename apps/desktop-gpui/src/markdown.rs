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
        let body = std::mem::replace(
            inline,
            Inline {
                text: String::new(),
                spans: Vec::new(),
                links: Vec::new(),
            },
        );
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

    for event in Parser::new_ext(
        src,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES,
    ) {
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
                table_cells.push(std::mem::replace(
                    &mut inline,
                    Inline {
                        text: String::new(),
                        spans: Vec::new(),
                        links: Vec::new(),
                    },
                ));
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
    fn inline_code_span() {
        let MdBlock::Paragraph(p) = &parse("run `cargo`")[0] else {
            panic!()
        };
        assert!(p.spans[0].1.code);
    }
}
