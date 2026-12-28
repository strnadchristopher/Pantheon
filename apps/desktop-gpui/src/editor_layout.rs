//! Shaping cache and stable geometry for the markdown editor.
use super::*;
#[path = "editor_wrap.rs"]
mod wrap;

#[derive(Clone)]
pub(super) struct VisualLine {
    pub(super) start: usize,
    pub(super) shaped: WrappedLine,
    pub(super) top: Pixels,
    pub(super) line_height: Pixels,
    pub(super) font_size: Pixels,
    pub(super) projection: markdown::Projection,
    pub(super) block: markdown::Block,
    pub(super) inset: Pixels,
    runs: Vec<TextRun>,
}

impl VisualLine {
    pub(super) fn indentation(&self) -> Pixels {
        let indent =
            self.projection.text.len() - self.projection.text.trim_start_matches([' ', '\t']).len();
        self.shaped
            .position_for_index(indent, self.line_height)
            .unwrap_or_default()
            .x
    }
}

#[derive(Clone, PartialEq)]
struct ShapeKey {
    width: Pixels,
    font: Font,
    size: Pixels,
    color: Hsla,
    muted: Hsla,
    accent: Hsla,
    caret: Option<usize>,
    selection: Range<usize>,
    marked: Range<usize>,
    plain: bool,
    table_widths: Vec<usize>,
}
pub(super) struct CachedLine {
    source: String,
    fence_before: Option<(String, String)>,
    fence_after: Option<(String, String)>,
    key: ShapeKey,
    visuals: Vec<VisualLine>,
}

pub(super) struct Layout {
    pub(super) scroll: Pixels,
    pub(super) origin: Point<Pixels>,
    pub(super) lines: Vec<VisualLine>,
    pub(super) height: Pixels,
    pub(super) line_height: Pixels,
    pub(super) empty: bool,
    pub(super) viewport: Bounds<Pixels>,
    pub(super) shaped_count: usize,
    pub(super) shape_micros: u128,
}

impl Layout {
    pub(super) fn shape(editor: &Editor, width: Pixels, window: &Window) -> Self {
        let started = Instant::now();
        let style = window.text_style();
        let line_height = editor.line_height();
        let selection = editor.selection();
        let empty = editor.text.is_empty();
        let content = if empty {
            // Live words take the placeholder's place rather than sitting over it.
            if editor.showable_ghost().is_some() {
                ""
            } else {
                editor.placeholder.as_ref()
            }
        } else {
            &editor.text
        };
        let mut offset = 0;
        let mut top = px(0.);
        let mut lines = Vec::new();
        let mut fence = None;
        let mut cache = editor.shape_cache.borrow_mut();
        let mut shaped_count = 0;
        let parts: Vec<_> = content.split('\n').collect();
        let mut table_widths = vec![Vec::new(); parts.len()];
        let mut row = 0;
        while row < parts.len() {
            if !parts[row].trim_start().starts_with('|') {
                row += 1;
                continue;
            }
            let start = row;
            let mut widths = Vec::<usize>::new();
            while row < parts.len() && parts[row].trim_start().starts_with('|') {
                if !parts[row].chars().all(|c| "|-: ".contains(c)) {
                    for (col, cell) in parts[row].trim().trim_matches('|').split('|').enumerate() {
                        if col == widths.len() {
                            widths.push(0);
                        }
                        widths[col] = widths[col].max(
                            cell.chars()
                                .map(|c| if c.len_utf8() > 2 { 2 } else { 1 })
                                .sum(),
                        );
                    }
                }
                row += 1;
            }
            for entry in &mut table_widths[start..row] {
                *entry = widths.clone();
            }
        }
        let part_count = parts.len();
        for (index, part) in parts.into_iter().enumerate() {
            let local = |range: Range<usize>| {
                let start = range.start.saturating_sub(offset).min(part.len());
                let end = range.end.saturating_sub(offset).min(part.len());
                if start == end { 0..0 } else { start..end }
            };
            let key = ShapeKey {
                width,
                font: style.font(),
                size: editor.font_size(),
                color: style.color,
                muted: editor.muted,
                accent: editor.accent,
                caret: (!empty
                    && editor.focus.is_focused(window)
                    && offset <= editor.caret
                    && editor.caret <= offset + part.len())
                .then(|| editor.caret - offset),
                selection: local(selection.clone()),
                marked: local(editor.marked.clone().unwrap_or(0..0)),
                plain: editor.single_line || empty,
                table_widths: table_widths[index].clone(),
            };
            let mut visuals = if let Some(hit) = cache
                .get(index)
                .filter(|c| c.source == part && c.fence_before == fence && c.key == key)
            {
                fence = hit.fence_after.clone();
                hit.visuals.clone()
            } else {
                let before = fence.clone();
                let parsed = if key.plain {
                    markdown::Line::default()
                } else {
                    markdown::parse_line_for_theme(part, &mut fence, key.color.l > 0.5)
                };
                let mut projection =
                    markdown::Projection::new(part, &parsed, key.caret, key.selection.clone());
                if editor.masked && !empty {
                    projection.mask();
                }
                if matches!(parsed.block, markdown::Block::Table) {
                    projection.align_table(&key.table_widths);
                }
                let block = parsed.block;
                let factor = match block {
                    markdown::Block::Heading(level) => match level {
                        1 => 1.45,
                        2 => 1.3,
                        3 => 1.15,
                        _ => 1.05,
                    },
                    _ => 1.,
                };
                let font_size = key.size * factor;
                let mut line_height = line_height * factor;
                if projection.text.is_empty() {
                    if matches!(block, markdown::Block::Fence | markdown::Block::Table) {
                        line_height = px(6.);
                    } else if matches!(block, markdown::Block::Rule) {
                        line_height = px(14.);
                    }
                }
                let markers_visible = parsed.spans.iter().filter(|s| s.style.marker).any(|span| {
                    key.caret
                        .is_some_and(|c| span.owner.start <= c && c <= span.owner.end)
                        || (!key.selection.is_empty()
                            && key.selection.start < span.owner.end
                            && key.selection.end > span.owner.start)
                });
                let inset = match block {
                    markdown::Block::Code(_) | markdown::Block::Fence => px(10.),
                    markdown::Block::Quote => px(12.),
                    markdown::Block::List | markdown::Block::Task { .. } if !markers_visible => {
                        px(22.)
                    }
                    _ => px(0.),
                };
                let mut runs: Vec<TextRun> = Vec::new();
                for (i, ch) in projection.text.char_indices() {
                    let raw = projection.raw_index(i);
                    let decoration = projection.styles[i];
                    let code = decoration.code
                        || matches!(
                            block,
                            markdown::Block::Code(_)
                                | markdown::Block::Fence
                                | markdown::Block::Table
                        );
                    let mut font = if code {
                        gpui::font("JetBrains Mono")
                    } else {
                        key.font.clone()
                    };
                    if decoration.bold || matches!(block, markdown::Block::Heading(_)) {
                        font.weight = FontWeight::BOLD;
                    }
                    if decoration.italic {
                        font.style = FontStyle::Italic;
                    }
                    let color = if empty {
                        key.muted
                    } else if decoration.marker {
                        key.muted.opacity(0.65)
                    } else if let Some(color) = decoration.color {
                        rgb(color).into()
                    } else if decoration.link || decoration.reference {
                        key.accent
                    } else {
                        key.color
                    };
                    let background_color = if key.selection.contains(&raw) {
                        Some(key.accent.opacity(0.35))
                    } else if decoration.highlight {
                        Some(key.accent.opacity(0.22))
                    } else if decoration.reference {
                        Some(key.accent.opacity(0.13))
                    } else if decoration.code {
                        Some(key.muted.opacity(0.09))
                    } else {
                        None
                    };
                    let run = TextRun {
                        len: ch.len_utf8(),
                        font,
                        color,
                        background_color,
                        underline: (key.marked.contains(&raw) || decoration.link).then_some(
                            UnderlineStyle {
                                color: Some(if decoration.link {
                                    key.accent.opacity(0.45)
                                } else {
                                    key.accent
                                }),
                                thickness: px(1.),
                                wavy: false,
                            },
                        ),
                        strikethrough: decoration.strike.then_some(StrikethroughStyle {
                            color: Some(color),
                            thickness: px(1.),
                        }),
                    };
                    if let Some(previous) = runs.last_mut().filter(|r| {
                        let mut same = (*r).clone();
                        same.len = run.len;
                        same == run
                    }) {
                        previous.len += run.len;
                    } else {
                        runs.push(run);
                    }
                }
                let template = VisualLine {
                    start: offset,
                    shaped: WrappedLine::default(),
                    top,
                    line_height,
                    font_size,
                    projection,
                    block,
                    inset,
                    runs: Vec::new(),
                };
                let previous = cache
                    .get(index)
                    .filter(|c| {
                        c.key.width == key.width
                            && c.key.font == key.font
                            && c.key.size == key.size
                            && c.key.color == key.color
                            && c.key.muted == key.muted
                            && c.key.accent == key.accent
                            && c.key.plain == key.plain
                            && c.key.table_widths == key.table_widths
                            && c.fence_before == before
                    })
                    .map_or(&[][..], |c| c.visuals.as_slice());
                let visuals = wrap::shape_rows(
                    template,
                    &runs,
                    previous,
                    if editor.list_navigation {
                        px(1_000_000.)
                    } else {
                        width
                    },
                    window,
                    &mut shaped_count,
                );
                let cached = CachedLine {
                    source: part.into(),
                    fence_before: before,
                    fence_after: fence.clone(),
                    key,
                    visuals: visuals.clone(),
                };
                if index < cache.len() {
                    cache[index] = cached;
                } else {
                    cache.push(cached);
                }
                visuals
            };
            let previous_start = visuals.first().map_or(offset, |line| line.start);
            for mut visual in visuals.drain(..) {
                visual.start = offset + visual.start.saturating_sub(previous_start);
                let scale = window.scale_factor();
                visual.top = px((f32::from(top) * scale).round() / scale);
                top += visual
                    .shaped
                    .size(visual.line_height)
                    .height
                    .max(visual.line_height);
                lines.push(visual);
            }
            offset += part.len() + 1;
        }
        cache.truncate(part_count);
        Self {
            origin: point(px(0.), px(0.)),
            scroll: px(0.),
            lines,
            height: top,
            line_height,
            empty,
            viewport: Bounds::default(),
            shaped_count,
            shape_micros: started.elapsed().as_micros(),
        }
    }

    pub(super) fn caret_rect(&self, index: usize, scale: f32) -> Bounds<Pixels> {
        let mut position = self.origin + self.position(index);
        position.x = px((f32::from(position.x) * scale).round() / scale);
        let height = self
            .lines
            .iter()
            .rev()
            .find(|l| l.start <= index)
            .map_or(self.line_height, |l| l.line_height);
        Bounds::new(position, size(px((1.5 * scale).round() / scale), height))
    }

    pub(super) fn position(&self, index: usize) -> Point<Pixels> {
        if self.empty {
            return point(px(0.), px(0.));
        }
        self.lines
            .iter()
            .rev()
            .find(|line| line.start <= index)
            .and_then(|line| {
                line.shaped
                    .position_for_index(
                        line.projection.display_index(index - line.start),
                        line.line_height,
                    )
                    .map(|pos| pos + point(line.inset, line.top))
            })
            .unwrap_or(point(px(0.), px(0.)))
    }
    pub(super) fn index(&self, position: Point<Pixels>) -> usize {
        if self.empty || position.y < px(0.) {
            return 0;
        }
        let Some(row) = self.lines.iter().rposition(|line| line.top <= position.y) else {
            return 0;
        };
        let index = self.index_in(row, position);
        // A soft-wrapped row's end *is* the next row's start, and a caret there
        // paints (and moves) on the next row. Aiming past the end of a wrapped
        // row must stay on it: land before its last character instead, or Up
        // from a long row could never climb above a shorter wrapped one.
        let line = &self.lines[row];
        let wraps_on = self
            .lines
            .get(row + 1)
            .is_some_and(|next| next.start == index);
        if wraps_on && index > line.start {
            let last = line
                .projection
                .text
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i);
            return line.start + line.projection.raw_index(last);
        }
        index
    }

    fn index_in(&self, row: usize, position: Point<Pixels>) -> usize {
        let line = &self.lines[row];
        let mut local = position - point(line.inset, line.top);
        // GPUI reports index zero below the last shaped row.
        let height = line
            .shaped
            .size(line.line_height)
            .height
            .max(line.line_height);
        local.y = local.y.clamp(px(0.), height - px(1.));
        let display = line
            .shaped
            .closest_index_for_position(local, line.line_height)
            .unwrap_or_else(|i| i);
        line.start + line.projection.raw_index(display)
    }
}

/// Manual scroll survives idle paints. Only an explicit edit/navigation reveals
/// the caret; clamp *after* reveal so a sub-line viewport cannot go negative.
pub(super) fn viewport_scroll(
    scroll: Pixels,
    content: Pixels,
    viewport: Pixels,
    caret: Option<Pixels>,
    line: Pixels,
) -> Pixels {
    let maximum = (content - viewport).max(px(0.));
    let scroll = if let Some(caret) = caret {
        scroll.max(caret + line - viewport).min(caret)
    } else {
        scroll
    };
    scroll.clamp(px(0.), maximum)
}
