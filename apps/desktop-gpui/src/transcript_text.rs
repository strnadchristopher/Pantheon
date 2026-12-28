use crate::{
    agent_avatar_ui,
    highlighting::Highlighting,
    probe::{self, Probe},
    workspace::agent_roster::{self, Agent, AgentCard},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::agent_mentions::{MARK, owner};
use hermes_desktop_gpui::markdown::Style as MdStyle;
use hermes_desktop_gpui::session_ref::AGENT;
use hermes_desktop_gpui::transcript::{CodePaint, HighlightRequest};
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

/// Uses the same shaped fragments for painting and observation.
pub struct TranscriptText {
    pub value: String,
    pub selection: Option<crate::transcript_selection::Binding>,
    pub links: Vec<(Range<usize>, String)>,
    pub code: bool,
    pub highlighting: Option<(Entity<Highlighting>, HighlightRequest)>,
    pub paint: Option<Arc<CodePaint>>,
    pub observe: Option<(Probe, String)>,
    pub spans: Vec<(Range<usize>, MdStyle)>,
    pub size: Option<f32>,
    pub accent: Option<Hsla>,
    pub fade_tail: usize,
    pub fade_alphas: Vec<f32>,
}

struct Lines {
    fragments: Vec<WrappedLine>,
    width: Pixels,
    height: Pixels,
}

fn build_styled_runs(
    len: usize,
    spans: &[(Range<usize>, MdStyle)],
    base_font: &Font,
    base_color: Hsla,
    accent_color: Hsla,
) -> Vec<TextRun> {
    let make_run = |run_len: usize, md: MdStyle| {
        let mut font = base_font.clone();
        if md.bold {
            font.weight = FontWeight::BOLD;
        }
        if md.italic {
            font.style = FontStyle::Italic;
        }
        let mut background_color = None;
        if md.code {
            font.family = "JetBrains Mono".into();
            background_color = Some(base_color.opacity(0.06));
        }
        let color = if md.link { accent_color } else { base_color };
        let underline = md.link.then(|| UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        });
        let strikethrough = md.strike.then(|| StrikethroughStyle {
            thickness: px(1.),
            color: None,
        });
        TextRun {
            len: run_len,
            font,
            color,
            background_color,
            underline,
            strikethrough,
        }
    };

    let mut runs = Vec::with_capacity(spans.len() * 2 + 1);
    let mut cursor = 0;
    for (range, md) in spans {
        let start = range.start.clamp(cursor, len);
        let end = range.end.clamp(start, len);
        if start > cursor {
            runs.push(make_run(start - cursor, MdStyle::default()));
        }
        if end > start {
            runs.push(make_run(end - start, *md));
        }
        cursor = end;
    }
    if cursor < len || runs.is_empty() {
        runs.push(make_run(len - cursor, MdStyle::default()));
    }
    debug_assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), len);
    runs
}

fn apply_fade_tail(
    text: &str,
    runs: Vec<TextRun>,
    fade_tail: usize,
    fade_alphas: &[f32],
) -> Vec<TextRun> {
    if fade_tail == 0 || fade_alphas.is_empty() || text.is_empty() {
        return runs;
    }
    let mut tail_start = text.len().saturating_sub(fade_tail);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if tail_start >= text.len() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + fade_alphas.len());
    let mut pos = 0;
    let mut alpha_ix = 0;
    for run in runs {
        let run_end = pos + run.len;
        if run_end <= tail_start {
            out.push(run);
        } else {
            if pos < tail_start {
                out.push(TextRun {
                    len: tail_start - pos,
                    ..run.clone()
                });
            }
            let slice_start = pos.max(tail_start);
            for ch in text[slice_start..run_end].chars() {
                let alpha = fade_alphas.get(alpha_ix).copied().unwrap_or(1.);
                alpha_ix += 1;
                let mut faded = run.clone();
                faded.len = ch.len_utf8();
                faded.color.a *= alpha;
                if let Some(bg) = &mut faded.background_color {
                    bg.a *= alpha;
                }
                out.push(faded);
            }
        }
        pos = run_end;
    }
    debug_assert_eq!(out.iter().map(|r| r.len).sum::<usize>(), text.len());
    out
}

/// Applies `style` to the part of `runs` inside `range`.
fn restyle(
    runs: Vec<TextRun>,
    range: Range<usize>,
    mut style: impl FnMut(&mut TextRun),
) -> Vec<TextRun> {
    if range.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut offset = 0;
    for run in runs {
        let end = offset + run.len;
        let mut at = offset;
        for boundary in [
            range.start.clamp(offset, end),
            range.end.clamp(offset, end),
            end,
        ] {
            if boundary > at {
                let mut part = run.clone();
                part.len = boundary - at;
                if range.contains(&at) {
                    style(&mut part);
                }
                out.push(part);
                at = boundary;
            }
        }
        offset = end;
    }
    out
}

/// Where the first line of `range` sits, given the laid out `lines`.
fn range_box(
    lines: &[WrappedLine],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    range: Range<usize>,
) -> Option<Bounds<Pixels>> {
    let (mut top, mut offset) = (bounds.top(), 0);
    for line in lines {
        if range.start <= offset + line.len() {
            let at = |i: usize| line.position_for_index(i, line_height);
            let start = at(range.start - offset)?;
            let end = at(range.end.min(offset + line.len()) - offset)
                .filter(|end| end.y == start.y)
                .map_or(start.x + px(8.), |end| end.x);
            return Some(Bounds::from_corners(
                point(bounds.left() + start.x, top + start.y),
                point(bounds.left() + end, top + start.y + line_height),
            ));
        }
        top += line.size(line_height).height;
        offset += line.len() + 1;
    }
    None
}

impl TranscriptText {
    fn shape(&self, width: Pixels, window: &Window, selected: Range<usize>, dark: bool) -> Lines {
        let style = window.text_style();
        // Taffy measures after the parent style scope has unwound. Use the
        // same mono face here and during paint so wrapped rows get their full height.
        let mut base_font = style.font();
        if self.code {
            base_font.family = "JetBrains Mono".into();
        }
        let run = |len, color| TextRun {
            len,
            font: base_font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match self.paint.as_deref() {
            Some(CodePaint::Tokens(spans)) => spans
                .iter()
                .map(|&(len, color)| run(len, color.map_or(style.color, |color| rgb(color).into())))
                .collect(),
            _ => {
                let accent = self
                    .accent
                    .unwrap_or_else(|| Hsla::from(rgb(0x4b8bff)).opacity(style.color.a));
                build_styled_runs(
                    self.value.len(),
                    &self.spans,
                    &base_font,
                    style.color,
                    accent,
                )
            }
        };
        let mut runs = runs;
        if !self.links.is_empty() {
            let hovered = self
                .selection
                .as_ref()
                .and_then(|b| b.hovered_link.as_ref());
            let mut offset = 0;
            for run in &mut runs {
                if !hovered.is_some_and(|range| range.contains(&offset)) {
                    run.underline = None;
                }
                offset += run.len;
            }
        }
        let runs = apply_fade_tail(&self.value, runs, self.fade_tail, &self.fade_alphas);
        let runs = self.agent_runs(runs, style.color, dark);
        let wash = self
            .selection
            .as_ref()
            .map(|b| b.accent)
            .or(self.accent)
            .unwrap_or_else(|| rgb(0x8585ff).into())
            .opacity(0.24);
        let runs = restyle(runs, selected, |run| run.background_color = Some(wash));
        let fragments: Vec<_> = window
            .text_system()
            .shape_text(
                self.value.clone().into(),
                self.font_size(),
                &runs,
                Some(width.max(px(1.))),
                None,
            )
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default();
        let line_height = self.line_height();
        let (max_width, height) = fragments.iter().fold((px(0.), px(0.)), |(w, h), line| {
            let sz = line.size(line_height);
            (w.max(sz.width), h + sz.height)
        });
        Lines {
            fragments,
            width: max_width,
            height,
        }
    }

    /// The names in this text that link to their agent's thread: the avatar's mark (empty
    /// when avatars are hidden), the name,
    /// and the thread's id.
    fn agents(&self) -> impl Iterator<Item = (Range<usize>, Range<usize>, &str)> {
        self.links.iter().filter_map(|(range, url)| {
            let id = url.strip_prefix(AGENT)?;
            let marked = self.value.get(range.clone())?.starts_with(MARK);
            let name = range.start + if marked { MARK.len() } else { 0 };
            Some((range.start..name, name..range.end, id))
        })
    }

    /// Each agent's name in its own colour, underlined under the pointer; its mark stays clear.
    fn agent_runs(&self, mut runs: Vec<TextRun>, ink: Hsla, dark: bool) -> Vec<TextRun> {
        let hovered = self
            .selection
            .as_ref()
            .and_then(|b| b.hovered_link.as_ref());
        for (mark, name, _) in self.agents() {
            let color = Hsla::from(rgb(
                agent_avatar_ui::look(owner(&self.value[name.clone()])).ink(dark)
            ));
            let underline = hovered
                .is_some_and(|range| range.contains(&name.start))
                .then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                });
            runs = restyle(runs, mark, |run| run.color = transparent_black());
            runs = restyle(runs, name, |run| {
                run.color = color.opacity(ink.a);
                run.underline = underline;
            });
        }
        runs
    }

    /// Each name's avatar box. Measured back from the name: the wrapper may start a line at the
    /// mark, and a line's first index also reads as the end of the line above.
    fn avatars(
        &self,
        lines: &[WrappedLine],
        bounds: Bounds<Pixels>,
    ) -> Vec<(agent_avatar_ui::Face, Bounds<Pixels>)> {
        let line_height = self.line_height();
        // The mark is 1.17em wide in the chat font.
        let slot = self.font_size() * 1.17;
        let side = (slot - px(2.)).round();
        self.agents()
            .filter_map(|(mark, name, _)| {
                if mark.is_empty() {
                    return None;
                }
                let face = agent_avatar_ui::face(owner(&self.value[name.clone()]));
                let at = range_box(lines, bounds, line_height, name)?;
                let origin = point(at.left() - slot, at.top() + (line_height - side) / 2.);
                Some((face, Bounds::new(origin, size(side, side))))
            })
            .collect()
    }

    /// The agent whose name the pointer has rested on, and where that name is.
    fn rested_agent(
        &self,
        lines: &[WrappedLine],
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &App,
    ) -> Option<(Agent, Bounds<Pixels>)> {
        let binding = self.selection.as_ref()?;
        let range = binding.hovered_link.as_ref()?;
        let state = binding.state.read(cx);
        if state.dragging || state.hovered_at?.elapsed() < agent_roster::REST {
            return None;
        }
        let (_, name, id) = self.agents().find(|(mark, ..)| mark.start == range.start)?;
        let at = range_box(lines, bounds, self.line_height(), name)?;
        // The text can scroll away under a still pointer.
        let mouse = window.mouse_position();
        (mouse.y >= at.top() && mouse.y < at.bottom())
            .then(|| agent_roster::agent(id, cx))
            .flatten()
            .map(|agent| (agent, at))
    }

    fn font_size(&self) -> Pixels {
        if let Some(size) = self.size {
            return crate::theme::scaled(size);
        }
        crate::theme::scaled(if self.code {
            11.2
        } else {
            hermes_desktop_gpui::landing::CHAT_TEXT
        })
    }

    fn line_height(&self) -> Pixels {
        if let Some(size) = self.size {
            return crate::theme::scaled(
                (size * 1.35).max(hermes_desktop_gpui::landing::CHAT_LINE),
            );
        }
        crate::theme::scaled(if self.code {
            11.2 * 1.625
        } else {
            hermes_desktop_gpui::landing::CHAT_LINE
        })
    }
}

impl IntoElement for TranscriptText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for TranscriptText {
    type RequestLayoutState = ();
    type PrepaintState = (Vec<WrappedLine>, Hitbox);
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        if let Some((value, spans, links)) =
            crate::workspace::session_links::present(&self.value, &self.spans, &self.links, cx)
        {
            // The tail fade counts bytes from the end; a swapped title inside it would misalign.
            let tail = self.value.len().saturating_sub(self.fade_tail);
            if self.fade_tail > 0
                && self.links.iter().any(|(range, url)| {
                    range.end > tail && url.starts_with(hermes_desktop_gpui::session_ref::PREFIX)
                })
            {
                self.fade_tail = 0;
                self.fade_alphas.clear();
            }
            (self.value, self.spans, self.links) = (value, spans, links);
        }
        if !self.code {
            // A name still fading in becomes a link once it has settled.
            let settled = self.value.len().saturating_sub(self.fade_tail);
            let own = self
                .selection
                .as_ref()
                .and_then(|b| b.state.read(cx).media_scope.clone());
            if let Some((value, spans, links)) = agent_roster::present(
                &self.value,
                &self.spans,
                &self.links,
                settled,
                own.as_deref(),
                cx,
            ) {
                (self.value, self.spans, self.links) = (value, spans, links);
            }
        }
        let text = Self {
            value: self.value.clone(),
            selection: None,
            links: Vec::new(),
            code: self.code,
            highlighting: None,
            paint: self.paint.clone(),
            observe: None,
            spans: self.spans.clone(),
            size: self.size,
            accent: self.accent,
            fade_tail: self.fade_tail,
            fade_alphas: self.fade_alphas.clone(),
        };
        let mut style = Style::default();
        style.flex_shrink = 0.;
        style.size.width = relative(1.).into();
        (
            window.request_measured_layout(style, move |known, available, window, _| {
                // Max-content is the unwrapped width. Capping it at a fixed
                // width let a shrink-to-fit bubble come out narrower than the
                // width its column measured heights at, so wrapped paragraphs
                // grew taller than their slot and painted over the next one.
                let wrap_width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    AvailableSpace::MaxContent => px(f32::MAX),
                    AvailableSpace::MinContent => px(320.),
                });
                let shaped = text.shape(wrap_width, window, 0..0, false);
                let width = known
                    .width
                    .unwrap_or_else(|| (shaped.width.ceil() + px(1.)).min(wrap_width));
                let height = if text.code {
                    shaped.height.ceil()
                } else {
                    shaped.height
                };
                size(width, height)
            }),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Some((highlighting, key)) = &self.highlighting
            && bounds.intersects(&window.content_mask().bounds)
        {
            highlighting.update(cx, |model, _| model.request(key));
        }
        let selected = if let Some(binding) = &self.selection {
            binding.state.update(cx, |s, _| {
                // Only visible fragments are registered; no history-wide shaping.
                s.prune(binding.key.0);
                if s.texts.get(&binding.key) != Some(&self.value) {
                    s.texts.insert(binding.key, self.value.clone());
                }
                s.range(binding.key, self.value.len())
            })
        } else {
            0..0
        };
        let palette = agent_roster::palette(cx);
        let dark = palette.is_some_and(|palette| palette.dark);
        let lines = self
            .shape(bounds.size.width, window, selected, dark)
            .fragments;
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        if let Some(palette) = palette
            && let Some((agent, at)) = self.rested_agent(&lines, bounds, window, cx)
        {
            // Under the name, or over it when the window ends first.
            let below = at.bottom() + px(150.) < window.viewport_size().height;
            let y = if below { at.bottom() } else { at.top() };
            window.set_tooltip(AnyTooltip {
                view: cx.new(|_| AgentCard { agent, palette }).into(),
                mouse_position: point(at.left(), y),
                check_visible_and_update: std::rc::Rc::new(|_, _, _| true),
            });
        }
        (lines, hitbox)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (lines, hitbox) = state;
        window.set_cursor_style(
            if self
                .selection
                .as_ref()
                .is_some_and(|b| b.hovered_link.is_some())
            {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            },
            hitbox,
        );
        let line_height = self.line_height();
        crate::ui::transcript_edge::paint_ink(bounds, window, cx, |window, cx| {
            let mut y = bounds.top();
            for line in lines.iter() {
                let height = line.size(line_height).height;
                if !Bounds::new(point(bounds.left(), y), size(bounds.size.width, height))
                    .intersects(&window.content_mask().bounds)
                {
                    y += height;
                    continue;
                }
                let _ = line.paint_background(
                    point(bounds.left(), y),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                let _ = line.paint(
                    point(bounds.left(), y),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                y += line.size(line_height).height;
            }
            for (face, at) in self.avatars(lines, bounds) {
                if at.intersects(&window.content_mask().bounds) {
                    agent_avatar_ui::paint(&face, at, window);
                }
            }
        });
        if let Some(binding) = &self.selection {
            let binding = binding.clone();
            let source_lines = lines.clone();
            let links = self.links.clone();
            let len = self.value.len();
            let index = move |pos: Point<Pixels>| {
                let mut top = bounds.top();
                let mut offset = 0;
                for line in &source_lines {
                    let height = line.size(line_height).height;
                    if pos.y < top + height {
                        return (offset
                            + line
                                .closest_index_for_position(
                                    pos - point(bounds.left(), top),
                                    line_height,
                                )
                                .unwrap_or_else(|i| i))
                        .min(len);
                    }
                    top += height;
                    offset += line.len() + 1;
                }
                len
            };
            let index = std::rc::Rc::new(index);
            let down_index = index.clone();
            let down = binding.clone();
            let hit = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble()
                    || !hit.is_hovered(window)
                    || !matches!(event.button, MouseButton::Left | MouseButton::Right)
                {
                    return;
                }
                let index = down_index(event.position);
                down.state.update(cx, |s, cx| {
                    s.focus.focus(window);
                    if event.button == MouseButton::Right {
                        s.menu = Some(down.key);
                    } else {
                        s.start(down.key, index, event.click_count, event.modifiers.shift);
                    }
                    cx.notify();
                });
                window.prevent_default();
                cx.stop_propagation();
            });
            let moved = binding.clone();
            let move_index = index.clone();
            let move_hit = hitbox.clone();
            let clip = window.content_mask().bounds;
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                let inside = move_hit.is_hovered(window);
                let beside = !bounds.contains(&event.position)
                    && clip.contains(&event.position)
                    && event.position.y >= bounds.top()
                    && event.position.y < bounds.bottom();
                let exact_drag = moved.state.update(cx, |s, cx| {
                    let hovered = if inside {
                        let i = move_index(event.position);
                        links
                            .iter()
                            .find(|(range, _)| range.contains(&i))
                            .map(|(range, _)| (moved.key, range.clone()))
                    } else {
                        None
                    };
                    if (inside
                        || s.hovered_link
                            .as_ref()
                            .is_some_and(|(key, _)| *key == moved.key))
                        && s.hovered_link != hovered
                    {
                        s.hovered_at = hovered.is_some().then(std::time::Instant::now);
                        if hovered.is_some() {
                            // An agent's card shows once the pointer has rested on its name.
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(agent_roster::REST).await;
                                let _ = this.update(cx, |_, cx| cx.notify());
                            })
                            .detach();
                        }
                        s.hovered_link = hovered;
                        cx.notify();
                    }
                    if !s.dragging || !(inside || beside) {
                        return false;
                    }
                    let position = point(
                        event.position.x.min(bounds.right()).max(bounds.left()),
                        event.position.y,
                    );
                    let end = (moved.key, move_index(position));
                    if s.end != Some(end) {
                        s.end = Some(end);
                        cx.notify();
                    }
                    inside
                });
                // A text hit wins over a neighboring block's horizontal gutter.
                if exact_drag {
                    cx.stop_propagation();
                }
            });
            let links = self.links.clone();
            let up_hit = hitbox.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.button != MouseButton::Left
                    || !up_hit.is_hovered(window)
                {
                    return;
                }
                let session = binding.state.update(cx, |s, cx| {
                    let i = index(event.position);
                    if s.dragging
                        && s.anchor == Some((binding.key, i))
                        && s.end == s.anchor
                        && let Some((_, url)) = links.iter().find(|(r, _)| r.contains(&i))
                    {
                        if let Some(id) = hermes_desktop_gpui::session_ref::opened(url) {
                            return Some(id.to_owned());
                        } else if hermes_desktop_gpui::chat_files::is_artifact_link(url) {
                            cx.emit(crate::transcript_selection::OpenArtifact(url.clone()));
                        } else if url.starts_with("https://")
                            || url.starts_with("http://")
                            || url.starts_with("mailto:")
                        {
                            cx.open_url(url);
                        }
                    }
                    None
                });
                if let Some(id) = session {
                    window.defer(cx, move |window, cx| {
                        crate::workspace::session_links::open(id, window, cx)
                    });
                }
            });
        }
        if let Some((probe, key)) = &self.observe {
            let mut y = bounds.top();
            let positioned = lines.iter().map(|line| {
                let pos = point(bounds.left(), y);
                y += line.size(line_height).height;
                (pos, line.clone())
            });
            let mut text =
                probe::shaped_text(&self.value, positioned, line_height, self.font_size(), cx);
            if *key == "code"
                && let Some(text) = &mut text
            {
                let colors: BTreeSet<_> = match self.paint.as_deref() {
                    Some(CodePaint::Tokens(spans)) => {
                        spans.iter().filter_map(|&(_, color)| color).collect()
                    }
                    _ => BTreeSet::new(),
                };
                text["syntaxColors"] = serde_json::json!(colors);
            }
            if let Some(binding) = &self.selection {
                probe.record(
                    format!("transcript-text/{}-{}", binding.key.0, binding.key.1),
                    bounds,
                    None,
                    text.clone(),
                );
            }
            probe.record(key.clone(), bounds, None, text);
            // Where each openable session reference starts, for acceptance clicks.
            for (range, url) in &self.links {
                let Some(id) = hermes_desktop_gpui::session_ref::opened(url) else {
                    continue;
                };
                let agent = self
                    .agents()
                    .find(|(mark, ..)| mark.start == range.start)
                    .map(|(_, name, _)| name);
                if let Some(at) = range_box(
                    lines,
                    bounds,
                    line_height,
                    agent.unwrap_or_else(|| range.clone()),
                ) {
                    probe.record(format!("session-link/{id}"), at, None, None);
                }
            }
            if let Some((agent, at)) = self.rested_agent(lines, bounds, window, cx) {
                let text = serde_json::json!({
                    "name": agent.name, "title": agent.title,
                    "status": agent.status_label(), "activity": agent.activity,
                });
                probe.record(
                    format!("agent-card/{}", agent.session),
                    at,
                    None,
                    Some(text),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_fade_tail, build_styled_runs};
    use gpui::{FontStyle, FontWeight, Hsla, font, rgb};
    use hermes_desktop_gpui::markdown::Style as MdStyle;
    use hermes_desktop_gpui::reveal::Reveal;

    #[test]
    fn fade_tail_splits_multibyte_tail_runs_and_scales_alpha() {
        let text = "hello café🎉";
        let (fade_tail, alphas) = Reveal::tail_fade(text, &[0.1, 0.2, 0.3]);
        let base_font = font("Geist");
        let base_color: Hsla = rgb(0xffffff).into();
        let runs = build_styled_runs(text.len(), &[], &base_font, base_color, base_color);
        let faded = apply_fade_tail(text, runs, fade_tail, &alphas);
        assert_eq!(faded.iter().map(|r| r.len).sum::<usize>(), text.len());
        // One run for the settled text, then one per fading character.
        assert_eq!(faded.len(), 4);
        assert!(faded.last().unwrap().color.a < faded.first().unwrap().color.a);
    }

    #[test]
    fn styled_runs_fill_gaps_and_apply_attributes() {
        let text = "some bold and code and link";
        let spans = vec![
            (
                5..9,
                MdStyle {
                    bold: true,
                    ..Default::default()
                },
            ),
            (
                14..18,
                MdStyle {
                    code: true,
                    ..Default::default()
                },
            ),
            (
                23..27,
                MdStyle {
                    link: true,
                    italic: true,
                    strike: true,
                    ..Default::default()
                },
            ),
        ];
        let base_font = font("Geist");
        let base_color: Hsla = rgb(0xffffff).into();
        let accent: Hsla = rgb(0x4b8bff).into();
        let runs = build_styled_runs(text.len(), &spans, &base_font, base_color, accent);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
        assert_eq!(runs.len(), 6);
        assert_eq!(runs[0].len, 5);
        assert_eq!(runs[1].font.weight, FontWeight::BOLD);
        assert_eq!(runs[3].font.family.as_ref(), "JetBrains Mono");
        assert!(runs[3].background_color.is_some());
        assert_eq!(runs[5].color, accent);
        assert_eq!(runs[5].font.style, FontStyle::Italic);
        assert!(runs[5].underline.is_some());
        assert!(runs[5].strikethrough.is_some());
    }
}
