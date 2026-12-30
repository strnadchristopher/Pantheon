//! Oracle opens on its newest messages and reads older ones as the reader nears the top.
//!
//! The resume leaves the transcript out (`ResumeHome::omit_messages`); its newest page follows as
//! `session.transcript` with `order: latest`, and each older page is prepended in place. An owner
//! without that method, or one that refuses it, still sends the whole transcript.
use super::{Operation, Tile, Workspace};
use gpui::{Context, ListOffset, px};
use hermes_desktop_gpui::{
    chat_files,
    conclave::View,
    gateway::{HydratedSnapshot, Reply},
    transcript,
    wire::{Message, ReadTranscript, TRANSCRIPT_PAGES_CAPABILITY},
};
use std::cell::OnceCell;

const NEWEST_PAGE: usize = 100;
const OLDER_PAGE: usize = 200;
/// The most one read may ask for; the Home key wants the whole way up.
const LARGEST_PAGE: usize = 500;
/// Rows left above the reader when the next page is read, so it lands before they reach the top.
const LEAD_ROWS: usize = 12;
/// A page can hold mostly tool rows, which Oracle does not draw: read on until a screen is full.
const FULL_SCREEN_ROWS: usize = 20;

/// The part of a transcript above the rows a tile holds.
#[derive(Default)]
pub(crate) struct Older {
    /// Where the next older page starts; none when the transcript is held from its first row.
    pub(crate) cursor: Option<String>,
    loading: bool,
    /// The last read was refused: wait for the reader to ask again.
    failed: bool,
    /// The Home key was pressed: keep reading until the first message is on screen.
    to_start: bool,
    /// The stored rows were rewritten: the next resume replaces every held row.
    pub(super) rewritten: bool,
    /// Rows prepended so far, which are not new messages.
    pub(crate) prepended: usize,
}

impl Older {
    fn matches(&self, current: Option<View>, requested: Option<View>, cursor: &str) -> bool {
        current == requested && self.cursor.as_deref() == Some(cursor)
    }

    pub(super) fn from(cursor: Option<String>) -> Self {
        Self {
            cursor,
            ..Self::default()
        }
    }
}

/// An attached Home whose newest page is still being read.
pub(super) struct Opening {
    key: u64,
    created: bool,
    view: Option<View>,
    hydrated: HydratedSnapshot,
}

impl Tile {
    pub(crate) fn wants_older(&mut self) -> bool {
        let scrolled = self.is_scrolled_up();
        if !scrolled {
            self.older.failed = false;
        }
        self.older.cursor.is_some()
            && !self.older.loading
            && !self.older.failed
            && !self.refreshing
            && self.session.is_some()
            && (self.visible_messages.len() < FULL_SCREEN_ROWS
                || (scrolled && self.list.logical_scroll_top().item_ix < LEAD_ROWS))
    }

    /// Puts `rows` above the held ones without moving what is on screen. Returns how many joined.
    fn prepend(&mut self, mut rows: Vec<Message>) -> usize {
        let mut page = None;
        if self.transcript_view().is_some() {
            page = self.project_home_messages(&mut rows);
        }
        let mut artifacts = chat_files::collect_artifacts(&rows);
        chat_files::merge_artifacts(&mut artifacts, std::mem::take(&mut self.artifacts));
        self.artifacts = artifacts;
        if self.transcript_view().is_none() {
            page = self.project_home_messages(&mut rows);
        }
        let count = rows.len();
        // Held rows whose turn the older page shows to be one this chat does not hold.
        let gone = page.map_or_else(Vec::new, |page| self.main_chat.joins(page, &self.messages));
        for &index in gone.iter().rev() {
            self.messages.remove(index);
            self.parsed_messages.remove(index);
        }
        self.animated_from = self.animated_from.saturating_sub(gone.len());
        if self.shows_submission()
            && let Some(send) = &mut self.optimistic
        {
            send.message_floor = send.message_floor.saturating_sub(gone.len());
        }
        if count == 0 {
            if !gone.is_empty() {
                self.reset_list();
            }
            return 0;
        }
        self.messages.splice(0..0, rows);
        self.parsed_messages
            .splice(0..0, (0..count).map(|_| OnceCell::new()));
        self.animated_from += count;
        self.older.prepended += count;
        if self.shows_submission()
            && let Some(send) = &mut self.optimistic
        {
            send.message_floor += count;
        }
        let top = self.list.logical_scroll_top();
        let detached = self.is_scrolled_up();
        let held = self.visible_messages.len();
        self.visible_messages =
            hermes_desktop_gpui::activity_state::visible_indices(&self.messages, self.running);
        let added = self
            .visible_messages
            .partition_point(|index| *index < count);
        if self.visible_messages.len() == held + added {
            // GPUI moves the reader's row down with the splice and keeps every measured height.
            self.list_tail.visible_len = self.visible_messages.len();
            self.list.splice(0..0, added);
        } else {
            self.reset_list();
            if detached {
                self.list.scroll_to(ListOffset {
                    item_ix: top.item_ix + added,
                    offset_in_item: top.offset_in_item,
                });
            }
        }
        if self.older.to_start {
            // Scrolling away from the top while pages arrive ends the trip.
            self.older.to_start = detached && top.item_ix == 0;
            if self.older.to_start {
                self.list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
            }
        }
        count
    }
}

impl Workspace {
    pub(super) fn transcript_pages_supported(&self) -> bool {
        self.has_capability(TRANSCRIPT_PAGES_CAPABILITY)
    }

    /// A resume or create reply. Home's comes without its transcript: read the newest page first.
    pub(super) fn opened(
        &mut self,
        key: u64,
        result: Result<HydratedSnapshot, String>,
        created: bool,
        cx: &mut Context<Self>,
    ) {
        let paged = self.home.paged.take_if(|paged| *paged == key).is_some();
        let hydrated = match result {
            Ok(hydrated) if paged && hydrated.messages.is_empty() => hydrated,
            result => return self.snapshot(key, result, created, cx),
        };
        self.read_home_page(key, created, hydrated, cx);
    }

    fn read_home_page(
        &mut self,
        key: u64,
        created: bool,
        hydrated: HydratedSnapshot,
        cx: &mut Context<Self>,
    ) {
        let view = self.tile_ref(key).and_then(Tile::transcript_view);
        let read = ReadTranscript {
            view,
            session_id: hydrated.snapshot.session_id.clone(),
            order: "latest",
            limit: NEWEST_PAGE,
            cursor: None,
        };
        if self.call(Operation::NewestMessages(key), read, cx) {
            self.home.opening = Some(Opening {
                key,
                created,
                view,
                hydrated,
            });
        } else {
            self.snapshot(key, Err("Gateway disconnected".into()), created, cx);
        }
    }

    pub(super) fn newest_messages(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        let Some(opening) = self.home.opening.take_if(|opening| opening.key == key) else {
            return;
        };
        if opening.view != self.tile_ref(key).and_then(Tile::transcript_view) {
            self.read_home_page(key, opening.created, opening.hydrated, cx);
            return;
        }
        match reply.decode::<ReadTranscript>() {
            Ok(page) => {
                // The page was read after the attach. A message stored in between is in the page
                // and also in the held events: read once more rather than show it twice.
                let sid = &opening.hydrated.snapshot.session_id;
                if self.held.iter().any(|event| {
                    event.session_id.as_ref() == Some(sid)
                        && transcript::stores_message(&event.kind)
                }) {
                    self.refresh_after_snapshot.insert(key);
                }
                self.snapshot(
                    key,
                    Ok(opening.hydrated.with_page(page)),
                    opening.created,
                    cx,
                );
            }
            Err(_) => {
                if let Some(tile) = self.tile_mut(key) {
                    tile.refreshing = false;
                }
                self.request_home(key, opening.created, false, cx);
            }
        }
    }

    pub(crate) fn read_older(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key).filter(|tile| !tile.older.loading) else {
            return;
        };
        let (Some(cursor), Some(session)) = (tile.older.cursor.clone(), &tile.session) else {
            return;
        };
        let view = tile.transcript_view();
        let read = ReadTranscript {
            view,
            session_id: session.session_id.clone(),
            order: "latest",
            limit: if tile.older.to_start {
                LARGEST_PAGE
            } else {
                OLDER_PAGE
            },
            cursor: Some(cursor.clone()),
        };
        let accepted = self.call(Operation::OlderMessages(key, cursor, view), read, cx);
        if let Some(tile) = self.tile_mut(key) {
            tile.older.loading = accepted;
            tile.older.failed = !accepted;
        }
    }

    /// The Home key goes to the first message, not to the first one read so far.
    pub(crate) fn read_to_start(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(tile) = self
            .tile_mut(key)
            .filter(|tile| tile.older.cursor.is_some())
        {
            tile.older.to_start = true;
            tile.older.failed = false;
            self.read_older(key, cx);
        }
    }

    pub(super) fn older_messages(
        &mut self,
        key: u64,
        cursor: &str,
        view: Option<View>,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let spoken = self
            .tile_ref(key)
            .and_then(|tile| tile.stored.as_deref())
            .map(|stored| self.voice.spoken_lines(stored).to_vec())
            .unwrap_or_default();
        if self.tile_ref(key).and_then(Tile::transcript_view) != view {
            if let Some(view) = view
                && let Some(tile) = self.tile_mut(key)
            {
                tile.in_transcript(view, |tile| tile.older.loading = false);
            }
            return;
        }
        // A resume that replaced the held rows since has its own cursor.
        let Some(tile) = self
            .tile_mut(key)
            .filter(|tile| tile.older.matches(tile.transcript_view(), view, cursor))
        else {
            return;
        };
        tile.older.loading = false;
        let page = match reply.decode::<ReadTranscript>() {
            Ok(page) => page,
            Err(_) => {
                tile.older.failed = true;
                tile.older.to_start = false;
                tile.notice =
                    Some("Couldn’t load earlier messages. Press Home to try again.".into());
                cx.notify();
                return;
            }
        };
        if page.reset {
            tile.older = Older {
                rewritten: true,
                ..Older::default()
            };
            self.resume(key, cx);
            return;
        }
        tile.older.cursor = page.next_cursor.clone();
        let count = tile.prepend(page.messages());
        if tile.older.cursor.is_none() {
            tile.older.to_start = false;
        }
        tile.place_spoken(&spoken);
        tile.selection
            .update(cx, |selection, _| selection.shift(count));
        let open = &mut self.pantheon.enhanced_open;
        *open = std::mem::take(open)
            .into_iter()
            .map(|(tile, row)| (tile, if tile == key { row + count } else { row }))
            .collect();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conclave_cursors_are_scoped_even_when_opaque_tokens_match() {
        let main = Older::from(Some("opaque".into()));
        let mut conclave = Older::from(Some("opaque".into()));
        assert!(!main.matches(Some(View::Main), Some(View::Conclave), "opaque"));
        assert!(!conclave.matches(Some(View::Conclave), Some(View::Main), "opaque"));
        assert!(!main.matches(Some(View::Main), None, "opaque"));
        conclave.cursor = Some("next".into());
        assert!(main.matches(Some(View::Main), Some(View::Main), "opaque"));
        assert!(!conclave.matches(Some(View::Conclave), Some(View::Conclave), "opaque"));
        assert!(conclave.matches(Some(View::Conclave), Some(View::Conclave), "next"));
    }
}
