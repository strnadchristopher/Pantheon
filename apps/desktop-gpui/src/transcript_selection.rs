//! Pointer selection belongs to one transcript tile, independent of virtualized rows.
//! The tile's transcript context (artifact links, delivered media) rides on the
//! same entity, so every rendered block reaches it through its [`Binding`].
use gpui::{prelude::*, *};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
    sync::Arc,
    time::Instant,
};

pub type TextKey = (usize, usize);
pub(crate) const BLOCK_KEY_STRIDE: usize = 1024;
#[derive(Clone)]
pub struct Binding {
    pub state: Entity<Selection>,
    pub key: TextKey,
    pub accent: Hsla,
    pub copied: bool,
    pub menu: bool,
    pub hovered_link: Option<Range<usize>>,
}

/// Open the chat's file or output with this id (a file's path) in the file viewer.
pub struct OpenArtifact(pub String);
impl EventEmitter<OpenArtifact> for Selection {}

/// What a delivered file's card asks of the workspace (see `file_actions_ui`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FileVerb {
    /// The plain click: read it in the viewer, or open it with its app when the viewer cannot.
    Read,
    /// Read it in the viewer.
    Preview,
    OpenWithApp,
    SaveAs,
    Reveal,
    CopyPath,
    /// The right-click menu, at this window position.
    Menu(Point<Pixels>),
}
/// A file card's request: (the file's path as the chat wrote it, what to do).
pub struct FileRequest(pub String, pub FileVerb);
impl EventEmitter<FileRequest> for Selection {}

pub struct CopySelection;
impl EventEmitter<CopySelection> for Selection {}

/// A delivered `MEDIA:` image this tile wants through the gateway's file route.
pub struct FetchMedia(pub String);
impl EventEmitter<FetchMedia> for Selection {}

/// Show a delivered image in the full-window viewer: (file name, delivered bytes, decoded frame).
pub struct ViewImage(pub String, pub Arc<Image>, pub Arc<RenderImage>);
impl EventEmitter<ViewImage> for Selection {}

#[derive(Clone)]
pub enum Media {
    Loading,
    /// The decoded frame, and the bytes the gateway delivered for saving.
    Ready(Arc<RenderImage>, Arc<Image>),
    Failed(SharedString),
}

pub struct Selection {
    pub focus: FocusHandle,
    pub texts: BTreeMap<TextKey, String>,
    pub anchor: Option<(TextKey, usize)>,
    pub end: Option<(TextKey, usize)>,
    pub dragging: bool,
    pub hovered_link: Option<(TextKey, Range<usize>)>,
    pub hovered_at: Option<Instant>,
    pub menu: Option<TextKey>,
    pub copied: Option<(TextKey, Instant)>,
    /// Media belongs to the stored session in `media_scope`; another session starts empty.
    pub media_scope: Option<String>,
    pub media: HashMap<String, Media>,
}
/// `key` once `count` messages joined above its own.
fn shifted(key: TextKey, count: usize) -> TextKey {
    (key.0.saturating_add(count), key.1)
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
            hovered_at: None,
            menu: None,
            copied: None,
            media_scope: None,
            media: HashMap::new(),
        }
    }
    pub fn range(&self, key: TextKey, len: usize) -> Range<usize> {
        selected_range(self.anchor, self.end, key, len)
    }
    /// Endpoint rows carry the hit-tested text. Whole rows between them may never
    /// have been laid out, so the caller supplies them from the transcript model.
    pub fn selected_text(&self, mut whole_message: impl FnMut(usize) -> String) -> String {
        let (Some(anchor), Some(end)) = (self.anchor, self.end) else {
            return String::new();
        };
        let first = anchor.0.0.min(end.0.0);
        let last = anchor.0.0.max(end.0.0);
        let mut text = String::new();
        for message in first..=last {
            let row = if message == first || message == last {
                join_selected(
                    self.texts
                        .range((message, 0)..=(message, usize::MAX))
                        .map(|(&key, value)| (key, value.as_str(), self.range(key, value.len()))),
                )
            } else {
                whole_message(message)
            };
            if !row.is_empty() {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(&row);
            }
        }
        text
    }
    /// `count` older messages joined above the transcript: every key moves down with its text.
    pub fn shift(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        let down = |key| shifted(key, count);
        self.texts = std::mem::take(&mut self.texts)
            .into_iter()
            .map(|(key, text)| (down(key), text))
            .collect();
        self.anchor = self.anchor.map(|(key, at)| (down(key), at));
        self.end = self.end.map(|(key, at)| (down(key), at));
        self.hovered_link = self.hovered_link.take().map(|(key, at)| (down(key), at));
        self.menu = self.menu.map(down);
        self.copied = self.copied.map(|(key, at)| (down(key), at));
    }
    pub fn clear(&mut self) {
        self.anchor = None;
        self.end = None;
        self.dragging = false;
        self.menu = None;
        self.hovered_link = None;
    }
    pub fn start(&mut self, key: TextKey, index: usize, clicks: usize, extend: bool) {
        self.menu = None;
        self.dragging = clicks == 1;
        if extend && self.anchor.is_some() {
            self.dragging = true;
            self.end = Some((key, index));
            return;
        }
        // Registered by this block's own prepaint; a stale hit is ignored.
        let Some(text) = self.texts.get(&key) else {
            return;
        };
        self.dragging = true;
        let range = click_range(text, index, clicks);
        self.anchor = Some((key, range.start));
        self.end = Some((key, range.end));
    }
    /// Bound the registry to what the selection, or the block now painting, needs.
    pub fn prune(&mut self, painting: usize) {
        if self.texts.len() <= 256 {
            return;
        }
        let span = match (self.anchor, self.end) {
            (Some(a), Some(b)) => a.0.0.min(b.0.0)..=a.0.0.max(b.0.0),
            _ => painting..=painting,
        };
        self.texts
            .retain(|key, _| key.0 == painting || span.contains(&key.0));
    }
    /// Ask the tile for `path` once; the workspace answers through the gateway.
    pub fn want_media(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.media.contains_key(path) {
            self.media.insert(path.to_owned(), Media::Loading);
            cx.emit(FetchMedia(path.to_owned()));
        }
    }
}

pub(crate) fn join_selected<'a>(
    parts: impl Iterator<Item = (TextKey, &'a str, Range<usize>)>,
) -> String {
    let mut out = String::new();
    let mut previous: Option<TextKey> = None;
    for (key, text, range) in parts {
        if range.is_empty() || text.get(range.clone()).is_none() {
            continue;
        }
        if let Some(prev) = previous {
            out.push_str(
                if prev.0 == key.0 && prev.1 / BLOCK_KEY_STRIDE == key.1 / BLOCK_KEY_STRIDE {
                    "\t"
                } else {
                    "\n\n"
                },
            );
        }
        out.push_str(&text[range]);
        previous = Some(key);
    }
    hermes_desktop_gpui::agent_mentions::unmarked(&out)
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

#[cfg(test)]
mod tests {
    use super::{click_range, join_selected, selected_range, shifted};
    #[test]
    fn a_selection_stays_on_its_text_when_older_messages_join_above() {
        let (anchor, end) = (((4, 0), 5), ((4, 1024), 8));
        let moved = |(key, at)| Some((shifted(key, 10), at));
        assert_eq!(
            selected_range(moved(anchor), moved(end), (14, 0), 23),
            5..23
        );
        assert_eq!(selected_range(moved(anchor), moved(end), (4, 0), 23), 0..0);
    }
    #[test]
    fn copy_spans_user_and_assistant_messages_in_reading_order() {
        // From mid-user-prompt (message 4) into the reply's code (message 5, block 2).
        let texts = [
            ((4, 0), "Show the release check."),
            ((5, 0), "Formatting stays readable."),
            ((5, 1024), "Status"),
            ((5, 1025), "Ready"),
            ((5, 2048), "def release_ready(checks):"),
            ((6, 0), "Not selected"),
        ];
        let (anchor, end) = (Some(((4, 0), 9)), Some(((5, 2048), 3)));
        let text = join_selected(
            texts
                .iter()
                .map(|&(key, text)| (key, text, selected_range(anchor, end, key, text.len()))),
        );
        assert_eq!(
            text,
            "release check.\n\nFormatting stays readable.\n\nStatus\tReady\n\ndef"
        );
        // A torn UTF-8 range never panics the copy.
        let torn = join_selected([((1, 0), "café", 0..4)].into_iter());
        assert_eq!(torn, "");
    }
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
