//! GPUI text input, using the gpui 0.2.2 input example's ElementInputHandler
//! contract with wrapped layout and per-tile editor entities.
use gpui::{prelude::*, *};
use std::{cell::Cell, ops::Range, time::Instant};
use unicode_segmentation::UnicodeSegmentation;

actions!(
    editor,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Copy,
        Cut,
        Paste,
        Newline
    ]
);

pub fn bind(cx: &mut App, primary: &str) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("Editor")),
        KeyBinding::new("delete", Delete, Some("Editor")),
        KeyBinding::new("left", Left, Some("Editor")),
        KeyBinding::new("right", Right, Some("Editor")),
        KeyBinding::new("up", Up, Some("Editor")),
        KeyBinding::new("down", Down, Some("Editor")),
        KeyBinding::new("shift-left", SelectLeft, Some("Editor")),
        KeyBinding::new("shift-right", SelectRight, Some("Editor")),
        KeyBinding::new("home", Home, Some("Editor")),
        KeyBinding::new("end", End, Some("Editor")),
        KeyBinding::new("shift-enter", Newline, Some("Editor")),
        KeyBinding::new(&format!("{primary}-a"), SelectAll, Some("Editor")),
        KeyBinding::new(&format!("{primary}-c"), Copy, Some("Editor")),
        KeyBinding::new(&format!("{primary}-x"), Cut, Some("Editor")),
        KeyBinding::new(&format!("{primary}-v"), Paste, Some("Editor")),
    ]);
}

pub struct Editor {
    pub focus: FocusHandle,
    pub text: String,
    pub last_sent: String,
    pub(crate) has_content: bool,
    height: Cell<HeightTween>,
    typed_only: bool,
    pub placeholder: SharedString,
    pub expanded: bool,
    pub single_line: bool,
    pub compact_landing: bool,
    pub min_height: Pixels,
    pub muted: Hsla,
    pub accent: Hsla,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    layout: Option<Layout>,
    dragging: bool,
    focus_pointer: Option<Point<Pixels>>,
    focus_listener: Option<Subscription>,
    pub observation: Option<(crate::probe::Probe, String, &'static str)>,
    scroll: Pixels,
    /// Clipboard images (extension, bytes) waiting for the workspace to adopt them.
    pub pasted: Vec<(&'static str, Vec<u8>)>,
}

const LINE: Pixels = px(22.);
const TEXT: Pixels = px(15.4);
const COMPACT_LINE: Pixels = px(15.4 * 1.6);
const MAX_BYTES: usize = 64 * 1024;

/// Retarget from the currently painted height, so typing during an animation stays continuous.
#[derive(Clone, Copy)]
struct HeightTween {
    from: Pixels,
    to: Pixels,
    started: Instant,
}
impl HeightTween {
    fn new(height: Pixels) -> Self {
        Self {
            from: height,
            to: height,
            started: Instant::now(),
        }
    }
    fn value(&self, now: Instant) -> Pixels {
        let t = (now.saturating_duration_since(self.started).as_secs_f32() / 0.160).min(1.);
        self.from + (self.to - self.from) * (1. - (1. - t).powi(3))
    }
    fn retarget(&mut self, target: Pixels, now: Instant) -> Pixels {
        let current = self.value(now);
        if target != self.to {
            self.from = current;
            self.to = target;
            self.started = now;
        }
        self.value(now)
    }
}

impl Editor {
    fn font_size(&self) -> Pixels {
        if self.single_line || self.compact_landing {
            TEXT
        } else {
            px(hermes_desktop_gpui::landing::CHAT_TEXT)
        }
    }

    fn line_height(&self) -> Pixels {
        if self.compact_landing {
            COMPACT_LINE
        } else if self.single_line {
            LINE
        } else {
            px(hermes_desktop_gpui::landing::CHAT_LINE)
        }
    }
    pub fn new(
        cx: &mut Context<Self>,
        placeholder: impl Into<SharedString>,
        single_line: bool,
    ) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            text: String::new(),
            last_sent: String::new(),
            has_content: false,
            height: Cell::new(HeightTween::new(COMPACT_LINE)),
            typed_only: true,
            placeholder: placeholder.into(),
            expanded: false,
            single_line,
            compact_landing: false,
            min_height: px(0.),
            muted: gpui::white(),
            accent: gpui::blue(),
            anchor: 0,
            caret: 0,
            marked: None,
            layout: None,
            dragging: false,
            focus_pointer: None,
            focus_listener: None,
            observation: None,
            scroll: px(0.),
            pasted: Vec::new(),
        }
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.typed_only = text.is_empty();
        self.has_content = !text.trim().is_empty();
        self.text = text;
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.marked = None;
        self.scroll = px(0.);
        cx.notify();
    }

    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.replace(self.selection(), text, cx).is_ok() {
            self.typed_only = false;
        }
    }

    pub fn finish_focus(&mut self, cx: &mut Context<Self>) {
        if !self.single_line {
            self.move_to(self.text.len(), false, cx);
        }
    }

    pub fn has_typed_provenance(&self) -> bool {
        self.typed_only
    }

    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    pub(crate) fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn move_to(&mut self, offset: usize, extend: bool, cx: &mut Context<Self>) {
        self.caret = offset;
        if !extend {
            self.anchor = offset;
        }
        cx.notify();
    }

    fn before(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .rev()
            .find(|(i, _)| *i < self.caret)
            .map_or(0, |(i, _)| i)
    }

    fn after(&self) -> usize {
        self.text
            .grapheme_indices(true)
            .find(|(i, _)| *i > self.caret)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn vertical(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(layout) = &self.layout {
            let local = layout.position(self.caret);
            let next = local
                + point(
                    px(0.),
                    if down {
                        layout.line_height
                    } else {
                        -layout.line_height
                    },
                );
            self.move_to(layout.index(next), false, cx);
        }
    }

    fn hit(&self, position: Point<Pixels>) -> usize {
        self.layout.as_ref().map_or(0, |layout| {
            let index = layout.index(position - layout.origin).min(self.text.len());
            self.text
                .grapheme_indices(true)
                .map(|(i, _)| i)
                .chain([self.text.len()])
                .min_by_key(|i| i.abs_diff(index))
                .unwrap_or(0)
        })
    }

    fn replace(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        cx: &mut Context<Self>,
    ) -> Result<Range<usize>, ()> {
        let mut text = new_text.replace("\r\n", "\n").replace('\r', "\n");
        if self.single_line {
            text = text.replace('\n', " ");
        }
        if self.text.len() - range.len() + text.len() > MAX_BYTES {
            return Err(());
        }
        let start = range.start;
        self.text.replace_range(range, &text);
        self.has_content = !self.text.trim().is_empty();
        if self.text.is_empty() {
            self.typed_only = true;
        }
        self.marked = None;
        self.move_to(start + text.len(), false, cx);
        Ok(start..self.caret)
    }

    fn from_utf16(&self, range: Range<usize>) -> Range<usize> {
        byte_offset(&self.text, range.start)..byte_offset(&self.text, range.end)
    }

    fn to_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.text[..range.start].encode_utf16().count()
            ..self.text[..range.end].encode_utf16().count()
    }

    fn replacement_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .map(|r| self.from_utf16(r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection())
    }
}

fn byte_offset(text: &str, utf16: usize) -> usize {
    let mut count = 0;
    for (i, ch) in text.char_indices() {
        count += ch.len_utf16();
        if count > utf16 {
            return i;
        }
    }
    text.len()
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.from_utf16(range);
        *actual = Some(self.to_utf16(range.clone()));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.to_utf16(self.selection()),
            reversed: self.caret < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| self.to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.replace(self.replacement_range(range), text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(inserted) = self.replace(self.replacement_range(range), text, cx) {
            if let Some(selection) = selected {
                let composition = &self.text[inserted.clone()];
                self.anchor = inserted.start + byte_offset(composition, selection.start);
                self.caret = inserted.start + byte_offset(composition, selection.end);
            }
            self.marked = (!inserted.is_empty()).then_some(inserted);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let start = layout.origin + layout.position(self.from_utf16(range).start);
        Some(Bounds::new(start, size(px(1.), layout.line_height)))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.text[..self.hit(position)].encode_utf16().count())
    }
}

struct Layout {
    origin: Point<Pixels>,
    lines: Vec<(usize, WrappedLine, Pixels)>,
    height: Pixels,
    line_height: Pixels,
    empty: bool,
}

impl Layout {
    fn shape(editor: &Editor, width: Pixels, window: &Window) -> Self {
        let style = window.text_style();
        let line_height = editor.line_height();
        let selection = editor.selection();
        let empty = editor.text.is_empty();
        let content = if empty {
            editor.placeholder.as_ref()
        } else {
            &editor.text
        };
        let mut offset = 0;
        let mut top = px(0.);
        let mut lines = Vec::new();
        for part in content.split('\n') {
            let mut boundaries = vec![0, part.len()];
            if !empty {
                for range in [Some(&selection), editor.marked.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    boundaries.push(range.start.saturating_sub(offset).min(part.len()));
                    boundaries.push(range.end.saturating_sub(offset).min(part.len()));
                }
                boundaries.sort_unstable();
                boundaries.dedup();
            }
            let runs = boundaries
                .windows(2)
                .map(|indices| {
                    let start = offset + indices[0];
                    let mark = editor
                        .marked
                        .as_ref()
                        .is_some_and(|marked| marked.contains(&start));
                    TextRun {
                        len: indices[1] - indices[0],
                        font: style.font(),
                        color: if empty { editor.muted } else { style.color },
                        background_color: (!empty && selection.contains(&start))
                            .then(|| editor.accent.opacity(0.35)),
                        underline: mark.then_some(UnderlineStyle {
                            color: Some(editor.accent),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        strikethrough: None,
                    }
                })
                .collect::<Vec<_>>();
            let shaped = window.text_system().shape_text(
                part.to_owned().into(),
                editor.font_size(),
                &runs,
                Some(width.max(px(1.))),
                None,
            );
            let line = shaped
                .ok()
                .and_then(|lines| lines.into_iter().next())
                .unwrap_or_default();
            let height = line.size(line_height).height;
            lines.push((offset, line, top));
            top += height;
            offset += part.len() + 1;
        }
        Self {
            origin: point(px(0.), px(0.)),
            lines,
            height: top,
            line_height,
            empty,
        }
    }

    fn position(&self, index: usize) -> Point<Pixels> {
        if self.empty {
            return point(px(0.), px(0.));
        }
        self.lines
            .iter()
            .rev()
            .find(|(start, _, _)| *start <= index)
            .and_then(|(start, line, top)| {
                line.position_for_index(index - start, self.line_height)
                    .map(|pos| pos + point(px(0.), *top))
            })
            .unwrap_or(point(px(0.), px(0.)))
    }

    fn index(&self, position: Point<Pixels>) -> usize {
        if self.empty || position.y < px(0.) {
            return 0;
        }
        self.lines
            .iter()
            .rev()
            .find(|(_, _, top)| *top <= position.y)
            .map_or(0, |(offset, line, top)| {
                let local = position - point(px(0.), *top);
                *offset
                    + line
                        .closest_index_for_position(local, self.line_height)
                        .unwrap_or_else(|i| i)
            })
    }
}

struct EditorElement(Entity<Editor>);

impl IntoElement for EditorElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Layout;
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
        let editor = self.0.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        (
            window.request_measured_layout(style, move |known, available, window, cx| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    _ => px(320.),
                });
                let editor = editor.read(cx);
                let viewport = window.viewport_size();
                let limit = if viewport.width < px(640.) || viewport.height <= px(480.) {
                    px(150.).min(viewport.height * 0.25)
                } else {
                    px(288.).min(viewport.height * 0.40)
                };
                let target = if editor.single_line || editor.text.is_empty() {
                    editor.line_height()
                } else {
                    Layout::shape(editor, width, window)
                        .height
                        .min(limit.max(editor.line_height()))
                };
                let now = Instant::now();
                let mut tween = editor.height.get();
                let height = if editor.single_line {
                    target
                } else {
                    let height = tween.retarget(target, now);
                    if editor
                        .observation
                        .as_ref()
                        .is_some_and(|(probe, _, _)| probe.hold_composer_height())
                    {
                        tween.value(tween.started + std::time::Duration::from_millis(80))
                    } else {
                        height
                    }
                };
                editor.height.set(tween);
                size(width, height.max(editor.min_height))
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
    ) -> Layout {
        let editor = self.0.read(cx);
        let height = editor.height.get();
        if (height.value(Instant::now()) - height.to).abs() > px(0.1) {
            window.request_animation_frame();
        }
        let mut layout = Layout::shape(editor, bounds.size.width, window);
        let target = layout.position(editor.caret).y;
        let scroll = editor
            .scroll
            .min((layout.height - bounds.size.height).max(px(0.)));
        let scroll = scroll
            .max(target + layout.line_height - bounds.size.height)
            .min(target);
        layout.origin = bounds.origin - point(px(0.), scroll);
        layout
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        layout: &mut Layout,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = self.0.read(cx);
        let focus = editor.focus.clone();
        let caret = editor.caret;
        let accent = editor.accent;
        let observing = editor.observation.is_some();
        if let Some((probe, key, name)) = &editor.observation {
            let text = if editor.text.is_empty() {
                None
            } else {
                crate::probe::shaped_text(
                    &editor.text,
                    layout
                        .lines
                        .iter()
                        .map(|(_, line, top)| (layout.origin + point(px(0.), *top), line.clone())),
                    layout.line_height,
                    editor.font_size(),
                    cx,
                )
            };
            let ax = crate::probe::Control {
                role: "textbox",
                name: (*name).into(),
                focus: focus.clone(),
                disabled: false,
            };
            probe.record(key.clone(), bounds, Some(ax.report(window)), text);
        }
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        for (_, line, top) in &layout.lines {
            let origin = layout.origin + point(px(0.), *top);
            if origin.y + line.size(layout.line_height).height >= bounds.top()
                && origin.y < bounds.bottom()
            {
                let _ = line.paint_background(
                    origin,
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                let _ = line.paint(
                    origin,
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
        if !observing && focus.is_focused(window) && window.is_window_active() {
            let position = layout.origin + layout.position(caret);
            window.paint_quad(fill(
                Bounds::new(position, size(px(1.5), layout.line_height)),
                accent,
            ));
        }
        self.0.update(cx, |editor, _| {
            editor.scroll = bounds.origin.y - layout.origin.y;
            editor.layout = Some(std::mem::replace(
                layout,
                Layout {
                    origin: bounds.origin,
                    lines: Vec::new(),
                    height: px(0.),
                    line_height: LINE,
                    empty: true,
                },
            ));
        });
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_listener.is_none() && !self.single_line {
            let entity = cx.entity().downgrade();
            self.focus_listener = Some(window.on_focus_in(&self.focus, cx, move |_, cx| {
                let _ = entity.update(cx, |editor, cx| editor.finish_focus(cx));
            }));
        }
        div()
            .id("editor")
            .w_full()
            .overflow_hidden()
            .key_context("Editor")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let first = !this.focus.is_focused(window) && !this.single_line;
                    this.focus.focus(window);
                    this.dragging = true;
                    this.focus_pointer = first.then_some(event.position);
                    let target = if first && !event.modifiers.shift {
                        this.text.len()
                    } else {
                        this.hit(event.position)
                    };
                    this.move_to(target, event.modifiers.shift, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.dragging {
                    if let Some(start) = this.focus_pointer.take() {
                        if start == event.position {
                            this.focus_pointer = Some(start);
                            return;
                        }
                        this.move_to(this.hit(start), false, cx);
                    }
                    this.move_to(this.hit(event.position), true, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dragging = false;
                    this.focus_pointer = None;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dragging = false;
                    this.focus_pointer = None;
                }),
            )
            .on_action(cx.listener(|this, _: &Left, _, cx| {
                let selected = this.selection();
                this.move_to(
                    if selected.is_empty() {
                        this.before()
                    } else {
                        selected.start
                    },
                    false,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &Right, _, cx| {
                let selected = this.selection();
                this.move_to(
                    if selected.is_empty() {
                        this.after()
                    } else {
                        selected.end
                    },
                    false,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &Up, _, cx| {
                if this.text.is_empty() && !this.single_line && !this.last_sent.is_empty() {
                    this.set_text(this.last_sent.clone(), cx);
                } else {
                    this.vertical(false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.vertical(true, cx)))
            .on_action(
                cx.listener(|this, _: &SelectLeft, _, cx| this.move_to(this.before(), true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectRight, _, cx| this.move_to(this.after(), true, cx)),
            )
            .on_action(cx.listener(|this, _: &Home, _, cx| {
                let start = this.text[..this.caret].rfind('\n').map_or(0, |i| i + 1);
                this.move_to(start, false, cx);
            }))
            .on_action(cx.listener(|this, _: &End, _, cx| {
                let end = this.text[this.caret..]
                    .find('\n')
                    .map_or(this.text.len(), |i| this.caret + i);
                this.move_to(end, false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.anchor = 0;
                this.move_to(this.text.len(), true, cx);
            }))
            .on_action(cx.listener(|this, _: &Backspace, _, cx| {
                let selected = this.selection();
                let range = if selected.is_empty() {
                    this.before()..this.caret
                } else {
                    selected
                };
                let _ = this.replace(range, "", cx);
            }))
            .on_action(cx.listener(|this, _: &Delete, _, cx| {
                let selected = this.selection();
                let range = if selected.is_empty() {
                    this.caret..this.after()
                } else {
                    selected
                };
                let _ = this.replace(range, "", cx);
            }))
            .on_action(cx.listener(|this, _: &Newline, _, cx| {
                if !this.single_line && !this.is_composing() {
                    let _ = this.replace(this.selection(), "\n", cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                let selected = this.selection();
                if !selected.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        this.text[selected].to_owned(),
                    ));
                }
            }))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                let selected = this.selection();
                if !selected.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        this.text[selected.clone()].to_owned(),
                    ));
                    let _ = this.replace(selected, "", cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                let Some(item) = cx.read_from_clipboard() else {
                    return;
                };
                if let Some(text) = item.text().filter(|text| !text.is_empty()) {
                    if this.replace(this.selection(), &text, cx).is_ok() {
                        this.typed_only = false;
                    }
                } else if !this.single_line {
                    this.pasted.extend(clipboard_images(&item));
                    if !this.pasted.is_empty() {
                        cx.notify();
                    }
                }
            }))
            .child(EditorElement(cx.entity()))
    }
}

/// Raster images on the clipboard in formats the gateway accepts.
pub(crate) fn clipboard_images(item: &ClipboardItem) -> Vec<(&'static str, Vec<u8>)> {
    item.entries()
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::Image(image) if !image.bytes.is_empty() => {
                let ext = match image.format {
                    ImageFormat::Png => "png",
                    ImageFormat::Jpeg => "jpg",
                    ImageFormat::Gif => "gif",
                    ImageFormat::Webp => "webp",
                    _ => return None,
                };
                Some((ext, image.bytes.clone()))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Editor;
    use gpui::{AppContext, Application, SharedString};

    #[test]
    fn placeholder_accepts_owned_shared_string() {
        Application::headless().run(|cx| {
            let prompt: SharedString = format!("Ask {}", "Noah").into();
            let editor = cx.new(|cx| Editor::new(cx, prompt, false));
            assert_eq!(editor.read(cx).placeholder, "Ask Noah");
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}

#[cfg(test)]
mod height_tests {
    use super::HeightTween;
    use gpui::px;
    use std::time::Instant;
    #[test]
    fn growth_shrink_and_rapid_retarget_are_continuous() {
        let mut height = HeightTween::new(px(24.));
        let start = Instant::now();
        assert_eq!(height.retarget(px(96.), start), px(24.));
        let middle = start + std::time::Duration::from_millis(80);
        let painted = height.value(middle);
        assert!(painted > px(24.) && painted < px(96.));
        assert_eq!(height.retarget(px(48.), middle), painted);
        assert_eq!(
            height.value(middle + std::time::Duration::from_millis(160)),
            px(48.)
        );
    }
}
