use crate::{
    highlighting::Highlighting,
    probe::{self, Probe},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::markdown::Style as MdStyle;
use hermes_desktop_gpui::transcript::{CodePaint, HighlightRequest};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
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

const SHAPE_CACHE_CAP: usize = 1024;

#[derive(Clone)]
struct Lines {
    fragments: Arc<Vec<WrappedLine>>,
    width: Pixels,
    height: Pixels,
}

struct CachedShaped {
    lines: Lines,
    value_len: usize,
    width_bits: u32,
    stamp: u64,
}

#[derive(Default)]
struct ShapeCache {
    entries: HashMap<u64, CachedShaped>,
    clock: u64,
}

impl ShapeCache {
    fn get(&mut self, key: u64, value_len: usize, width_bits: u32) -> Option<Lines> {
        let clock = self.clock.wrapping_add(1);
        self.clock = clock;
        let entry = self.entries.get_mut(&key)?;
        if entry.value_len == value_len && entry.width_bits == width_bits {
            entry.stamp = clock;
            Some(entry.lines.clone())
        } else {
            None
        }
    }

    fn insert(&mut self, key: u64, value_len: usize, width_bits: u32, lines: Lines) {
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        self.entries.insert(
            key,
            CachedShaped {
                lines,
                value_len,
                width_bits,
                stamp,
            },
        );
        if self.entries.len() > SHAPE_CACHE_CAP {
            let drop_count = self.entries.len() - SHAPE_CACHE_CAP * 3 / 4;
            let mut stamps: Vec<(u64, u64)> = self
                .entries
                .iter()
                .map(|(&k, v)| (v.stamp, k))
                .collect();
            stamps.sort_unstable_by_key(|&(s, _)| s);
            for (_, k) in stamps.into_iter().take(drop_count) {
                self.entries.remove(&k);
            }
        }
    }
}

thread_local! {
    static SHAPE_CACHE: RefCell<ShapeCache> = RefCell::new(ShapeCache::default());
}

fn hash_hsla(c: Hsla, h: &mut DefaultHasher) {
    c.h.to_bits().hash(h);
    c.s.to_bits().hash(h);
    c.l.to_bits().hash(h);
    c.a.to_bits().hash(h);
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

fn selection_runs(runs: Vec<TextRun>, selected: Range<usize>, color: Hsla) -> Vec<TextRun> {
    if selected.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut offset = 0;
    for run in runs {
        let end = offset + run.len;
        let mut at = offset;
        for boundary in [
            selected.start.clamp(offset, end),
            selected.end.clamp(offset, end),
            end,
        ] {
            if boundary > at {
                let mut part = run.clone();
                part.len = boundary - at;
                if selected.contains(&at) {
                    part.background_color = Some(color);
                }
                out.push(part);
                at = boundary;
            }
        }
        offset = end;
    }
    out
}

impl TranscriptText {
    fn shape(&self, width: Pixels, window: &Window, selected: Range<usize>) -> Lines {
        let style = window.text_style();
        let base_font = style.font();
        let clamped_width = width.max(px(1.));
        let width_bits = f32::from(clamped_width).to_bits();
        let font_size = self.font_size();
        let line_height = self.line_height();
        let hovered = if self.links.is_empty() {
            None
        } else {
            self.selection
                .as_ref()
                .and_then(|b| b.hovered_link.as_ref())
        };
        let accent = self
            .accent
            .unwrap_or_else(|| Hsla::from(rgb(0x4b8bff)).opacity(style.color.a));
        let sel_accent = self
            .selection
            .as_ref()
            .map(|b| b.accent)
            .or(self.accent)
            .unwrap_or_else(|| rgb(0x8585ff).into())
            .opacity(0.24);

        // Compute cache key over every input that affects shaped glyphs/wrapping/colors.
        let mut h = DefaultHasher::new();
        width_bits.hash(&mut h);
        f32::from(font_size).to_bits().hash(&mut h);
        f32::from(line_height).to_bits().hash(&mut h);
        self.code.hash(&mut h);
        base_font.family.hash(&mut h);
        base_font.weight.hash(&mut h);
        base_font.style.hash(&mut h);
        hash_hsla(style.color, &mut h);
        hash_hsla(accent, &mut h);
        self.value.hash(&mut h);
        match self.paint.as_deref() {
            None => 0u8.hash(&mut h),
            Some(CodePaint::Plain) => 1u8.hash(&mut h),
            Some(CodePaint::Prose) => 2u8.hash(&mut h),
            Some(CodePaint::Tokens(spans)) => {
                3u8.hash(&mut h);
                (spans.as_ptr() as usize).hash(&mut h);
                spans.len().hash(&mut h);
            }
        }
        self.spans.len().hash(&mut h);
        for (range, md) in &self.spans {
            range.start.hash(&mut h);
            range.end.hash(&mut h);
            let bits = (md.bold as u8)
                | ((md.italic as u8) << 1)
                | ((md.code as u8) << 2)
                | ((md.strike as u8) << 3)
                | ((md.link as u8) << 4);
            bits.hash(&mut h);
        }
        selected.start.hash(&mut h);
        selected.end.hash(&mut h);
        if !selected.is_empty() {
            hash_hsla(sel_accent, &mut h);
        }
        if let Some(hr) = hovered {
            1u8.hash(&mut h);
            hr.start.hash(&mut h);
            hr.end.hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
        self.fade_tail.hash(&mut h);
        for a in &self.fade_alphas {
            a.to_bits().hash(&mut h);
        }
        let cache_key = h.finish();

        if let Some(hit) =
            SHAPE_CACHE.with(|cache| cache.borrow_mut().get(cache_key, self.value.len(), width_bits))
        {
            return hit;
        }

        let t_shape = crate::frame_stats::enabled().then(std::time::Instant::now);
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
            _ => build_styled_runs(
                self.value.len(),
                &self.spans,
                &base_font,
                style.color,
                accent,
            ),
        };
        let mut runs = runs;
        if !self.links.is_empty() {
            let mut offset = 0;
            for run in &mut runs {
                if !hovered.is_some_and(|range| range.contains(&offset)) {
                    run.underline = None;
                }
                offset += run.len;
            }
        }
        let runs = apply_fade_tail(&self.value, runs, self.fade_tail, &self.fade_alphas);
        let runs = selection_runs(runs, selected, sel_accent);
        let fragments: Vec<_> = window
            .text_system()
            .shape_text(
                self.value.clone().into(),
                font_size,
                &runs,
                Some(clamped_width),
                None,
            )
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default();
        let (max_width, height) = fragments.iter().fold((px(0.), px(0.)), |(w, h), line| {
            let sz = line.size(line_height);
            (w.max(sz.width), h + sz.height)
        });
        let result = Lines {
            fragments: Arc::new(fragments),
            width: max_width,
            height,
        };
        if let Some(t0) = t_shape {
            crate::frame_stats::Frame::record_sample("text_shape_miss", t0.elapsed());
        }
        // Don't pollute the cache with ephemeral per-frame streaming tail-fade variants.
        if self.fade_tail == 0 {
            SHAPE_CACHE.with(|cache| {
                cache
                    .borrow_mut()
                    .insert(cache_key, self.value.len(), width_bits, result.clone());
            });
        }
        result
    }

    fn font_size(&self) -> Pixels {
        if let Some(size) = self.size {
            return px(size);
        }
        px(if self.code {
            11.2
        } else {
            hermes_desktop_gpui::landing::CHAT_TEXT
        })
    }

    fn line_height(&self) -> Pixels {
        if let Some(size) = self.size {
            return px((size * 1.35).max(hermes_desktop_gpui::landing::CHAT_LINE));
        }
        px(if self.code {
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
    type PrepaintState = (Arc<Vec<WrappedLine>>, Hitbox);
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
        _: &mut App,
    ) -> (LayoutId, ()) {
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
                let wrap_width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    _ => px(320.),
                });
                let shaped = text.shape(wrap_width, window, 0..0);
                let width = known
                    .width
                    .unwrap_or_else(|| (shaped.width.ceil() + px(1.)).min(wrap_width));
                size(width, shaped.height)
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
                if s.texts.len() > 256 {
                    let selected = s.anchor.map(|(key, _)| key.0);
                    s.texts
                        .retain(|key, _| Some(key.0) == selected || key.0 == binding.key.0);
                }
                if s.texts.get(&binding.key) != Some(&self.value) {
                    s.texts.insert(binding.key, self.value.clone());
                }
                s.range(binding.key, self.value.len())
            })
        } else {
            0..0
        };
        (
            self.shape(bounds.size.width, window, selected).fragments,
            window.insert_hitbox(bounds, HitboxBehavior::Normal),
        )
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
        });
        if let Some(binding) = &self.selection {
            let binding = binding.clone();
            let source_lines = lines.clone();
            let links = self.links.clone();
            let len = self.value.len();
            let index = move |pos: Point<Pixels>| {
                let mut top = bounds.top();
                let mut offset = 0;
                for line in source_lines.iter() {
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
                if !phase.bubble() || !hit.is_hovered(window) {
                    return;
                }
                let index = down_index(event.position);
                down.state.update(cx, |s, cx| {
                    s.focus.focus(window);
                    if event.button == MouseButton::Right {
                        s.menu = Some(down.key);
                    } else if event.button == MouseButton::Left {
                        s.start(down.key, index, event.click_count, event.modifiers.shift);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            });
            let moved = binding.clone();
            let move_index = index.clone();
            let move_links = self.links.clone();
            let had_hovered_link = Cell::new(binding.hovered_link.is_some());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if !phase.bubble() {
                    return;
                }
                let inside = bounds.contains(&event.position);
                // Fast-path: skip entity update when pointer is outside this block and
                // neither dragging nor clearing a previously hovered link here.
                if !inside && !had_hovered_link.get() && event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                if inside && move_links.is_empty() && event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                moved.state.update(cx, |s, cx| {
                    let hovered = if inside && !move_links.is_empty() {
                        let i = move_index(event.position);
                        move_links
                            .iter()
                            .find(|(range, _)| range.contains(&i))
                            .map(|(range, _)| (moved.key, range.clone()))
                    } else {
                        None
                    };
                    had_hovered_link.set(hovered.is_some());
                    if (inside
                        || s.hovered_link
                            .as_ref()
                            .is_some_and(|(key, _)| *key == moved.key))
                        && s.hovered_link != hovered
                    {
                        s.hovered_link = hovered;
                        cx.notify();
                    }
                    if inside
                        && s.dragging
                        && event.pressed_button == Some(MouseButton::Left)
                        && s.anchor.is_some_and(|(key, _)| key.0 == moved.key.0)
                    {
                        let end = (moved.key, move_index(event.position));
                        if s.end != Some(end) {
                            s.end = Some(end);
                            cx.notify();
                        }
                    }
                });
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if !phase.bubble()
                    || event.button != MouseButton::Left
                    || !bounds.contains(&event.position)
                {
                    return;
                }
                binding.state.update(cx, |s, cx| {
                    if s.dragging && bounds.contains(&event.position) {
                        let i = index(event.position);
                        if s.anchor == Some((binding.key, i)) && s.end == s.anchor {
                            if let Some((_, url)) = links.iter().find(|(r, _)| r.contains(&i)) {
                                if hermes_desktop_gpui::right_sidebar::is_artifact_link(url) {
                                    cx.emit(crate::transcript_selection::OpenArtifacts);
                                } else if url.starts_with("https://")
                                    || url.starts_with("http://")
                                    || url.starts_with("mailto:")
                                {
                                    cx.open_url(url);
                                }
                            }
                        }
                    }
                    s.dragging = false;
                });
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
        let (fade_tail, alphas) = Reveal::tail_fade(text);
        let base_font = font("Mona Sans");
        let base_color: Hsla = rgb(0xffffff).into();
        let runs = build_styled_runs(text.len(), &[], &base_font, base_color, base_color);
        let faded = apply_fade_tail(text, runs, fade_tail, &alphas);
        assert_eq!(faded.iter().map(|r| r.len).sum::<usize>(), text.len());
        assert_eq!(faded.len(), text.chars().count());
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
        let base_font = font("Mona Sans");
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
