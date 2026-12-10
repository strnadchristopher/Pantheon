//! Pointer selection belongs to one transcript tile, independent of virtualized rows.
use gpui::{prelude::*, *};
use std::{collections::BTreeMap, ops::Range, time::Instant};

pub type TextKey = (usize, usize);
#[derive(Clone)]
pub struct Binding {
    pub state: Entity<Selection>,
    pub key: TextKey,
    pub accent: Hsla,
    pub copied: bool,
    pub menu: bool,
    pub hovered_link: Option<Range<usize>>,
}

pub struct Selection {
    pub focus: FocusHandle,
    pub texts: BTreeMap<TextKey, String>,
    pub anchor: Option<(TextKey, usize)>,
    pub end: Option<(TextKey, usize)>,
    pub dragging: bool,
    pub hovered_link: Option<(TextKey, Range<usize>)>,
    pub menu: Option<TextKey>,
    pub copied: Option<(TextKey, Instant)>,
}
impl Selection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            texts: BTreeMap::new(),
            anchor: None,
            end: None,
            dragging: false,
            hovered_link: None,
            menu: None,
            copied: None,
        }
    }
    pub fn range(&self, key: TextKey, len: usize) -> Range<usize> {
        selected_range(self.anchor, self.end, key, len)
    }
    pub fn copy(&self, cx: &mut App) {
        let text = self
            .texts
            .iter()
            .filter_map(|(&key, text)| {
                let r = self.range(key, text.len());
                (!r.is_empty()).then(|| text[r].to_owned())
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
    pub fn start(&mut self, key: TextKey, index: usize, clicks: usize, extend: bool) {
        self.menu = None;
        self.dragging = clicks == 1;
        if extend && self.anchor.is_some() {
            self.end = Some((key, index));
            return;
        }
        let text = &self.texts[&key];
        let range = click_range(text, index, clicks);
        self.anchor = Some((key, range.start));
        self.end = Some((key, range.end));
        // Retain only this message's source. Virtualization may subsequently add
        // neighboring blocks, but selection never depends on their mounted views.
        self.texts.retain(|k, _| k.0 == key.0);
    }
}

fn selected_range(
    anchor: Option<(TextKey, usize)>,
    end: Option<(TextKey, usize)>,
    key: TextKey,
    len: usize,
) -> Range<usize> {
    let (Some(a), Some(b)) = (anchor, end) else {
        return 0..0;
    };
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    if key < a.0 || key > b.0 {
        return 0..0;
    }
    (if key == a.0 { a.1.min(len) } else { 0 })..(if key == b.0 { b.1.min(len) } else { len })
}

pub fn click_range(text: &str, index: usize, clicks: usize) -> Range<usize> {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    if clicks < 2 {
        return index..index;
    }
    if clicks >= 3 {
        let start = text[..index].rfind("\n\n").map_or(0, |i| i + 2);
        let end = text[index..].find("\n\n").map_or(text.len(), |i| index + i);
        return start..end;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let class = text[index..]
        .chars()
        .next()
        .or_else(|| text[..index].chars().next_back())
        .map(word);
    let start = text[..index]
        .char_indices()
        .rev()
        .find(|(_, c)| Some(word(*c)) != class)
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = text[index..]
        .char_indices()
        .find(|(_, c)| Some(word(*c)) != class)
        .map_or(text.len(), |(i, _)| index + i);
    start..end
}

/// Small shared tooltip for transcript icon controls.
struct Tooltip(SharedString);
impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .bg(rgb(0x202024))
            .text_color(rgb(0xf2f2f2))
            .text_size(px(12.))
            .child(self.0.clone())
    }
}
pub fn tooltip(label: &'static str, cx: &mut App) -> AnyView {
    cx.new(|_| Tooltip(label.into())).into()
}

#[cfg(test)]
mod tests {
    use super::{click_range, selected_range};
    #[test]
    fn click_boundaries_preserve_unicode_and_paragraphs() {
        assert_eq!(click_range("hi café world", 5, 2), 3..8);
        assert_eq!(click_range("first\nwrapped\n\nsecond", 8, 3), 0..13);
        assert_eq!(click_range("first\n\nsecond", 10, 3), 7..13);
    }
    #[test]
    fn selection_spans_blocks_in_both_directions_and_survives_append() {
        for (a, b) in [(((2, 1), 4), ((2, 0), 3)), (((2, 0), 3), ((2, 1), 4))] {
            assert_eq!(selected_range(Some(a), Some(b), (2, 0), 12), 3..12);
            assert_eq!(selected_range(Some(a), Some(b), (2, 1), 9), 0..4);
            assert_eq!(selected_range(Some(a), Some(b), (2, 1), 100), 0..4);
            assert_eq!(selected_range(Some(a), Some(b), (3, 0), 9), 0..0);
        }
    }
}
