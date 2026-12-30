//! GPUI text input, using the gpui 0.2.2 input example's ElementInputHandler
//! contract with wrapped layout and per-tile editor entities.
#[path = "editor_fonts.rs"]
mod fonts;
pub use fonts::register as register_fonts;
#[path = "editor_caret.rs"]
mod caret;
#[path = "editor_element.rs"]
mod element;
#[path = "editor_history.rs"]
mod history;
#[path = "editor_interactions.rs"]
mod interactions;
#[path = "editor_layout.rs"]
mod layout;
#[path = "editor_markdown.rs"]
mod markdown;
#[path = "editor_smart.rs"]
mod smart;
use crate::shell_widgets::reduced_motion;
use element::EditorElement;
use gpui::{prelude::*, *};
use layout::{CachedLine, Layout, viewport_scroll};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    time::Instant,
};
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
        Newline,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        DocumentStart,
        DocumentEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        PageUp,
        PageDown,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        Undo,
        Redo,
        Bold,
        Italic,
        Link,
        Code,
        Indent,
        Outdent,
        DeleteWordLeft,
        DeleteWordRight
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
        KeyBinding::new("ctrl-left", WordLeft, Some("Editor")),
        KeyBinding::new("ctrl-right", WordRight, Some("Editor")),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, Some("Editor")),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, Some("Editor")),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, Some("Editor")),
        KeyBinding::new("ctrl-delete", DeleteWordRight, Some("Editor")),
        KeyBinding::new("ctrl-home", DocumentStart, Some("Editor")),
        KeyBinding::new("ctrl-end", DocumentEnd, Some("Editor")),
        KeyBinding::new("ctrl-shift-home", SelectDocumentStart, Some("Editor")),
        KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, Some("Editor")),
        KeyBinding::new("shift-up", SelectUp, Some("Editor")),
        KeyBinding::new("shift-down", SelectDown, Some("Editor")),
        KeyBinding::new("shift-home", SelectHome, Some("Editor")),
        KeyBinding::new("shift-end", SelectEnd, Some("Editor")),
        KeyBinding::new("pageup", PageUp, Some("Editor")),
        KeyBinding::new("pagedown", PageDown, Some("Editor")),
        KeyBinding::new("tab", Indent, Some("Editor")),
        KeyBinding::new("shift-tab", Outdent, Some("Editor")),
        KeyBinding::new(&format!("{primary}-z"), Undo, Some("Editor")),
        KeyBinding::new(&format!("{primary}-shift-z"), Redo, Some("Editor")),
        KeyBinding::new(&format!("{primary}-y"), Redo, Some("Editor")),
        KeyBinding::new(&format!("{primary}-b"), Bold, Some("Editor")),
        KeyBinding::new(&format!("{primary}-i"), Italic, Some("Editor")),
        KeyBinding::new(&format!("{primary}-k"), Link, Some("Editor")),
        KeyBinding::new(&format!("{primary}-e"), Code, Some("Editor")),
        KeyBinding::new(&format!("{primary}-`"), Code, Some("Editor")),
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
    /// A secret: drawn as dots, never copied out, and kept in no undo history.
    pub masked: bool,
    /// A search field over a list: Up/Down move the list's highlight instead of the caret.
    pub list_navigation: bool,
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
    preserve_caret_on_focus: bool,
    pub observation: Option<(crate::probe::Probe, String, &'static str)>,
    scroll: Pixels,
    reveal_caret: bool,
    history: history::History,
    typing_edit: bool,
    drag_pointer: Option<Point<Pixels>>,
    preferred_x: Option<Pixels>,
    shape_cache: RefCell<Vec<CachedLine>>,
    probe_frame: Cell<u64>,
    caret_motion: Cell<caret::CaretMotion>,
    /// Clipboard images (extension, bytes) waiting for the workspace to adopt them.
    pub pasted: Vec<(&'static str, Vec<u8>)>,
    pub pasted_paths: Vec<std::path::PathBuf>,
    pub paste_file_list: bool,
    ghost: Option<Ghost>,
    /// The last paint showed the ghost on the caret's row; only then can it be taken.
    ghost_painted: Cell<bool>,
}

/// Dim text painted after the draft on the caret's row: a past-prompt
/// suggestion, or dictation's live words. It is paint only and never joins the
/// layout, so it cannot move anything; it is never part of `text`, so Enter
/// never sends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ghost {
    /// The draft it was computed for. Any other draft hides it.
    pub base: String,
    pub text: SharedString,
    /// A suggestion Right or End takes. Live words are display-only and show
    /// their newest end when the row is too short.
    pub takeable: bool,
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
    measured: Pixels,
}
impl HeightTween {
    fn new(height: Pixels) -> Self {
        Self {
            from: height,
            to: height,
            started: Instant::now(),
            measured: height,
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
    fn text_family(&self) -> &'static str {
        if self.observation.is_some() && cfg!(windows) {
            match std::env::var("PARITY_TYPE_FACE").as_deref() {
                Ok("variable") => return "Segoe UI Variable Text",
                Ok("segoe") => return "Segoe UI",
                _ => {}
            }
        }
        "Geist"
    }

    fn font_size(&self) -> Pixels {
        let scale = hermes_desktop_gpui::ui_settings::text_scale();
        if self.single_line || self.compact_landing {
            TEXT * scale
        } else {
            px(hermes_desktop_gpui::landing::CHAT_TEXT * scale)
        }
    }

    fn line_height(&self) -> Pixels {
        let scale = hermes_desktop_gpui::ui_settings::text_scale();
        let line = if self.compact_landing {
            COMPACT_LINE
        } else if self.single_line {
            LINE
        } else {
            px(hermes_desktop_gpui::landing::CHAT_LINE)
        };
        // A scaled line is snapped up to whole pixels so the composer's box
        // (whole pixels) never falls a fraction short and shows a scrollbar.
        if scale == 1.0 {
            line
        } else {
            (line * scale).ceil()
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
            masked: false,
            list_navigation: false,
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
            preserve_caret_on_focus: false,
            observation: None,
            scroll: px(0.),
            reveal_caret: true,
            history: history::History::default(),
            typing_edit: false,
            drag_pointer: None,
            preferred_x: None,
            shape_cache: RefCell::new(Vec::new()),
            probe_frame: Cell::new(0),
            caret_motion: Cell::default(),
            pasted: Vec::new(),
            pasted_paths: Vec::new(),
            paste_file_list: false,
            ghost: None,
            ghost_painted: Cell::new(false),
        }
    }

    pub fn set_ghost(&mut self, ghost: Option<Ghost>, cx: &mut Context<Self>) {
        if self.ghost != ghost {
            self.ghost = ghost;
            cx.notify();
        }
    }

    pub fn ghost(&self) -> Option<&Ghost> {
        self.ghost.as_ref()
    }

    /// The ghost as it applies right now: computed for this draft, with a
    /// collapsed caret at its very end and no IME composition.
    fn showable_ghost(&self) -> Option<&Ghost> {
        self.ghost.as_ref().filter(|ghost| {
            !ghost.text.is_empty()
                && !self.single_line
                && self.marked.is_none()
                && self.anchor == self.caret
                && self.caret == self.text.len()
                && ghost.base == self.text
        })
    }

    /// Right or End over a painted suggestion takes it, as one undoable edit.
    fn accept_ghost(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self
            .showable_ghost()
            .filter(|ghost| ghost.takeable && self.ghost_painted.get())
            .map(|ghost| ghost.text.to_string())
        else {
            return false;
        };
        let end = self.text.len();
        self.history.break_burst();
        if self.replace(end..end, &text, cx).is_ok() {
            self.typed_only = false;
        }
        self.history.break_burst();
        true
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.history = history::History::default();
        self.typed_only = text.is_empty();
        self.has_content = !text.trim().is_empty();
        self.text = text;
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.marked = None;
        self.scroll = px(0.);
        self.reveal_caret = true;
        // Replaced wholesale (send, draft switch): land, don't travel.
        self.caret_motion.set(Default::default());
        cx.notify();
    }

    /// Select the whole text (inline rename starts with the name selected).
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.anchor = 0;
        self.caret = self.text.len();
        self.preferred_x = None;
        cx.notify();
    }

    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.replace(self.selection(), text, cx).is_ok() {
            self.typed_only = false;
        }
    }

    /// Focus after a context drop, preserving the edit in progress.
    pub fn focus_after_drop(&mut self, window: &mut Window) {
        if !self.focus.is_focused(window) {
            self.focus.focus(window);
            self.preserve_caret_on_focus = self.focus.is_focused(window);
        }
    }

    pub fn finish_focus(&mut self, cx: &mut Context<Self>) {
        if !self.single_line && !std::mem::take(&mut self.preserve_caret_on_focus) {
            self.move_to(self.text.len(), false, cx);
        }
    }

    /// Byte offset of the caret (the moving end of the selection).
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Whether a range is selected rather than a bare caret.
    pub fn has_selection(&self) -> bool {
        self.anchor != self.caret
    }

    /// Replace `range` (byte offsets) as one undoable edit, caret after the new text.
    /// A completion pick: it keeps the draft's typed provenance.
    pub fn replace_range(
        &mut self,
        range: Range<usize>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let valid = range.start <= range.end
            && range.end <= self.text.len()
            && self.text.is_char_boundary(range.start)
            && self.text.is_char_boundary(range.end);
        if !valid {
            return false;
        }
        self.history.break_burst();
        let replaced = self.replace(range, text, cx).is_ok();
        self.history.break_burst();
        replaced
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
        self.history.break_burst();
        self.preferred_x = None;
        let offset = offset.min(self.text.len());
        let offset = self
            .text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain([self.text.len()])
            .min_by_key(|i| i.abs_diff(offset))
            .unwrap_or(0);
        self.caret = offset;
        self.reveal_caret = true;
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

    fn vertical(&mut self, down: bool, extend: bool, page: bool, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else {
            return;
        };
        // A plain arrow over a selection leaves from the edge it points at.
        let selection = self.selection();
        let from = if extend || selection.is_empty() {
            self.caret
        } else if down {
            selection.end
        } else {
            selection.start
        };
        let local = layout.position(from);
        let x = self.preferred_x.unwrap_or(local.x);
        let rows = visual_rows(layout);
        let page_height = layout.viewport.size.height.max(layout.line_height) - layout.line_height;
        // Past the first or last visual row, as in every text editor: Up goes
        // to the start of the text and Down to its end.
        let target = match row_step(&rows, local.y, down, page.then_some(page_height)) {
            Edge::Start => 0,
            Edge::End => self.text.len(),
            Edge::Row(row) => {
                let (top, height) = rows[row];
                layout.index(point(x, top + height * 0.5))
            }
        };
        self.move_to(target, extend, cx);
        self.preferred_x = Some(x);
    }
}

/// Every visual row as (top, height), top to bottom. A shaped line can still
/// hold more than one wrapped row, so each is split by its own line height.
fn visual_rows(layout: &Layout) -> Vec<(Pixels, Pixels)> {
    let mut rows = Vec::with_capacity(layout.lines.len());
    for line in &layout.lines {
        let height = line
            .shaped
            .size(line.line_height)
            .height
            .max(line.line_height);
        let count = (f32::from(height) / f32::from(line.line_height))
            .round()
            .max(1.) as usize;
        let each = height / count as f32;
        for index in 0..count {
            rows.push((line.top + each * index as f32, each));
        }
    }
    rows
}

/// The row a vertical move from height `y` lands on. Moves by whole rows (by
/// index, not by a pixel delta), so rounded row tops, tall headings and short
/// fence rows can never skip or repeat a row.
fn row_step(rows: &[(Pixels, Pixels)], y: Pixels, down: bool, page: Option<Pixels>) -> Edge {
    if rows.is_empty() {
        return if down { Edge::End } else { Edge::Start };
    }
    // Half a pixel of slack: row tops are snapped to device pixels.
    let current = rows
        .iter()
        .rposition(|(top, _)| *top <= y + px(0.5))
        .unwrap_or(0);
    if let Some(distance) = page {
        let aim = if down { y + distance } else { y - distance };
        let last = rows.len() - 1;
        if !down && (current == 0 || aim < rows[0].0 - px(0.5)) {
            return Edge::Start;
        }
        if down && (current == last || aim >= rows[last].0 + rows[last].1) {
            return Edge::End;
        }
        let landed = rows
            .iter()
            .rposition(|(top, _)| *top <= aim + px(0.5))
            .unwrap_or(0);
        // A page always moves at least one row.
        return Edge::Row(if down {
            landed.max(current + 1)
        } else {
            landed.min(current - 1)
        });
    }
    match (down, current) {
        (false, 0) => Edge::Start,
        (false, row) => Edge::Row(row - 1),
        (true, row) if row + 1 >= rows.len() => Edge::End,
        (true, row) => Edge::Row(row + 1),
    }
}

/// Where a caret moved vertically lands.
#[derive(Debug, PartialEq)]
enum Edge {
    Start,
    End,
    Row(usize),
}

impl Editor {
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
        let before = (self.marked.is_none() && !self.masked).then(|| self.snapshot());
        self.text.replace_range(range, &text);
        self.has_content = !self.text.trim().is_empty();
        if self.text.is_empty() {
            self.typed_only = true;
        }
        self.marked = None;
        self.caret = start + text.len();
        self.anchor = self.caret;
        self.reveal_caret = true;
        self.preferred_x = None;
        if let Some(before) = before {
            self.history
                .record(before, self.typing_edit, self.caret, Instant::now());
        }
        cx.notify();
        Ok(start..self.caret)
    }

    fn snapshot(&self) -> history::Snapshot {
        history::Snapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            caret: self.caret,
            typed_only: self.typed_only,
        }
    }

    fn restore(&mut self, state: history::Snapshot, cx: &mut Context<Self>) {
        self.text = state.text;
        self.caret = state.caret;
        self.anchor = state.anchor;
        self.typed_only = state.typed_only;
        self.has_content = !self.text.trim().is_empty();
        self.marked = None;
        self.reveal_caret = true;
        cx.notify();
    }

    fn apply(&mut self, edit: smart::Edit, cx: &mut Context<Self>) {
        self.history.break_burst();
        if edit.range.is_empty() && edit.text.is_empty() {
            self.move_to(edit.selection.end, false, cx);
            return;
        }
        if self.replace(edit.range, &edit.text, cx).is_ok() {
            self.anchor = edit.selection.start;
            self.caret = edit.selection.end;
        }
        self.history.break_burst();
    }

    fn word_boundary(&self, right: bool) -> usize {
        if self.masked {
            // Stopping at words would show where they are.
            if right { self.text.len() } else { 0 }
        } else if right {
            self.text[self.caret..]
                .split_word_bound_indices()
                .find(|(_, w)| w.chars().any(|c| !c.is_whitespace()))
                .map_or(self.text.len(), |(i, w)| self.caret + i + w.len())
        } else {
            self.text[..self.caret]
                .split_word_bound_indices()
                .rev()
                .find(|(_, w)| w.chars().any(|c| !c.is_whitespace()))
                .map_or(0, |(i, _)| i)
        }
    }

    fn smart_newline(&mut self, cx: &mut Context<Self>) {
        if !self.single_line && !self.is_composing() {
            self.apply(smart::newline(&self.text, self.selection()), cx);
        }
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
        let text = &self.text[range];
        // The platform may keep what an input method reads.
        Some(if self.masked {
            "•".repeat(text.encode_utf16().count())
        } else {
            text.to_owned()
        })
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
        let replacement = self.replacement_range(range.clone());
        if !self.single_line
            && range.is_none()
            && self.marked.is_none()
            && let Some(edit) = smart::input(&self.text, replacement.clone(), text)
        {
            self.apply(edit, cx);
            return;
        }
        self.typing_edit =
            self.marked.is_none() && text.graphemes(true).count() == 1 && text != "\n";
        let _ = self.replace(replacement, text, cx);
        self.typing_edit = false;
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
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        Some(layout.caret_rect(self.from_utf16(range).start, window.scale_factor()))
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

/// Raster images on the clipboard in formats the gateway accepts.
pub(crate) fn clipboard_paths(text: &str) -> Vec<std::path::PathBuf> {
    // File manager clipboards can expose text/uri-list. Treat a list as files
    // only when every non-comment entry is a local file URI.
    text.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty() && !line.starts_with('#') && *line != "copy" && *line != "cut"
        })
        .take(9)
        .map(|line| url::Url::parse(line).ok()?.to_file_path().ok())
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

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
    fn unicode_motion_transactions_and_undo_keep_raw_markdown() {
        Application::headless().run(|cx| {
            let editor = cx.new(|cx| Editor::new(cx, "Draft", false));
            editor.update(cx, |editor, cx| {
                editor.set_text("a👩‍💻é界 שלום".into(), cx);
                editor.move_to(1, false, cx);
                assert_eq!(editor.after(), 12);
                editor.move_to(12, false, cx);
                assert_eq!(editor.before(), 1);
                // A combining character cannot become an accidental caret stop.
                editor.move_to(14, false, cx);
                assert!([12, 15].contains(&editor.caret));
                editor.set_text("hello".into(), cx);
                editor.anchor = 0;
                editor.apply(
                    super::smart::format(&editor.text, editor.selection(), "**"),
                    cx,
                );
                assert_eq!(editor.text, "**hello**");
                let previous = editor.history.undo(editor.snapshot()).unwrap();
                editor.restore(previous, cx);
                assert_eq!(editor.text, "hello");
                assert_eq!(super::byte_offset("👩界", 2), 4);
                assert!(
                    editor
                        .replace(0..0, &"x".repeat(super::MAX_BYTES), cx)
                        .is_err()
                );
                assert_eq!(editor.text, "hello");
            });
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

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
mod vertical_tests {
    use super::{Edge, row_step};
    use gpui::{Pixels, px};

    /// `count` rows of `height`, with tops snapped to whole pixels as on a 1x display.
    fn rows(heights: &[f32]) -> Vec<(Pixels, Pixels)> {
        let mut top = 0.;
        heights
            .iter()
            .map(|h| {
                let row = (px((top as f32).round()), px(*h));
                top += h;
                row
            })
            .collect()
    }

    #[test]
    fn up_walks_every_row_of_a_long_wrapped_draft_to_the_first_and_then_the_start() {
        // 400 wrapped 22.4px rows: tops round to 0, 22, 45, 67, …
        let rows = rows(&[22.4; 400]);
        let mut row = rows.len() - 1;
        let mut visited = vec![row];
        while let Edge::Row(next) = row_step(&rows, rows[row].0, false, None) {
            assert_eq!(next + 1, row, "Up must move exactly one visual row");
            row = next;
            visited.push(row);
        }
        assert_eq!(row, 0, "Up reaches the first visual row");
        assert_eq!(visited.len(), 400);
        assert_eq!(row_step(&rows, rows[0].0, false, None), Edge::Start);
        // And Down walks back to the end.
        assert_eq!(row_step(&rows, rows[0].0, true, None), Edge::Row(1));
        assert_eq!(row_step(&rows, rows[399].0, true, None), Edge::End);
    }

    #[test]
    fn tall_headings_and_short_fence_rows_are_neither_skipped_nor_repeated() {
        // heading (32.5), prose (22.4), fence edge (6), prose (22.4)
        let rows = rows(&[32.5, 22.4, 6., 22.4]);
        assert_eq!(row_step(&rows, rows[3].0, false, None), Edge::Row(2));
        assert_eq!(row_step(&rows, rows[2].0, false, None), Edge::Row(1));
        assert_eq!(row_step(&rows, rows[1].0, false, None), Edge::Row(0));
        // A caret painted half a pixel above its snapped row still counts as on it.
        assert_eq!(
            row_step(&rows, rows[1].0 - px(0.4), false, None),
            Edge::Row(0)
        );
    }

    #[test]
    fn page_moves_at_least_a_row_and_clamps_to_the_ends() {
        let rows = rows(&[20.; 50]);
        let page = Some(px(100.));
        assert_eq!(row_step(&rows, rows[20].0, false, page), Edge::Row(15));
        assert_eq!(row_step(&rows, rows[20].0, true, page), Edge::Row(25));
        assert_eq!(row_step(&rows, rows[2].0, false, page), Edge::Start);
        assert_eq!(row_step(&rows, rows[48].0, true, page), Edge::End);
        // A viewport smaller than a row still moves.
        assert_eq!(
            row_step(&rows, rows[20].0, false, Some(px(1.))),
            Edge::Row(19)
        );
        assert_eq!(row_step(&[], px(0.), false, None), Edge::Start);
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

#[cfg(test)]
mod scroll_tests {
    use super::{LINE, viewport_scroll};
    use gpui::px;

    #[test]
    fn wheel_offset_survives_idle_frames_for_short_and_long_drafts() {
        for lines in [1, 12, 40, 400] {
            let content = LINE * lines as f32;
            let viewport = px(150.);
            let mut scroll = viewport_scroll(px(91.), content, viewport, None, LINE);
            let idle = scroll;
            for _ in 0..60 {
                scroll = viewport_scroll(scroll, content, viewport, None, LINE);
                assert_eq!(scroll, idle);
            }
        }
    }

    #[test]
    fn caret_reveal_clamps_after_reveal_even_during_height_animation() {
        assert_eq!(
            viewport_scroll(px(0.), LINE, px(10.), Some(px(0.)), LINE),
            px(0.)
        );
        assert_eq!(
            viewport_scroll(px(0.), px(880.), px(150.), Some(px(858.)), LINE),
            px(730.)
        );
        assert_eq!(
            viewport_scroll(px(730.), px(880.), px(150.), Some(px(0.)), LINE),
            px(0.)
        );
    }
}
