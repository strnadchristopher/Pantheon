//! A chat opens on its newest messages and reads older ones as the reader nears the top.
//!
//! The resume leaves the transcript out (`Resume::omit_messages`); its newest page follows as
//! `session.transcript` with `order: latest`, and each older page is prepended in place. An owner
//! without that method, or one that refuses it, still sends the whole transcript.
//!
//! A chat with nothing to show yet reads its last few rows first (`peek`), so its text is on screen
//! while the resume runs. Thinking is read when a row is opened.
use super::{Operation, Tile, Workspace};
use gpui::{Context, ListOffset, px};
use hermes_desktop_gpui::{
    chat_files,
    conclave::View,
    gateway::{HydratedSnapshot, Reply},
    praxis, saved_pages, transcript,
    wire::{
        LAZY_REASONING_CAPABILITY, Message, ReadThinking, ReadTranscript, Resume,
        TRANSCRIPT_PAGES_CAPABILITY,
    },
};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

/// Oracle's newest page: most of its rows are tool rows it does not draw.
const HOME_PAGE: usize = 100;
/// A thread's newest page: about 50 KB without thinking, so an owner that sends it gets fewer.
const NEWEST_PAGE: usize = 60;
const HEAVY_PAGE: usize = 20;
/// The rows read ahead of a resume: a screenful.
const PEEK_PAGE: usize = 20;
/// How long the pointer rests on a chat before its last rows are read.
const HOVER_REST: Duration = Duration::from_millis(80);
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

/// An attached chat whose newest page is still being read, and what its reply was for.
struct Opening {
    operation: Operation,
    view: Option<View>,
    hydrated: HydratedSnapshot,
}

/// Transcript reads in flight on this connection.
#[derive(Default)]
pub(super) struct Openings {
    /// Tiles whose resume leaves the transcript out.
    paged: BTreeSet<u64>,
    reading: BTreeMap<u64, Opening>,
    peeks: BTreeSet<String>,
    /// Tile and row of each thinking read.
    thinking: BTreeSet<(u64, u64)>,
}

impl Openings {
    pub(super) fn expect_page(&mut self, key: u64, paged: bool) {
        self.reading.remove(&key);
        if paged {
            self.paged.insert(key);
        } else {
            self.paged.remove(&key);
        }
    }
}

/// Thinking already read stays with its row when a new page says only that the row has some.
pub(super) fn keep_thinking(held: &[Message], page: &mut [Message]) {
    for row in page.iter_mut().filter(|row| row.has_reasoning) {
        let text = row.text_str();
        let same = |old: &&Message| match old.row_id {
            Some(id) => row.row_id == Some(id),
            // A live row has no id until it is stored.
            None => old.role == row.role && !text.trim().is_empty() && old.text_str() == text,
        };
        let read = held
            .iter()
            .rev()
            .find(same)
            .map(Message::reasoning_text)
            .filter(|text| !text.trim().is_empty());
        if read.is_some() {
            row.reasoning = read;
        }
    }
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

    /// Thinking is left out of a page unless the reader keeps it open.
    fn page_reasoning(&self) -> Option<&'static str> {
        (!self.ui_settings.expand_thinking && self.has_capability(LAZY_REASONING_CAPABILITY))
            .then_some("omit")
    }

    /// Resumes a stored chat. `paged`: without its transcript, whose newest page is read next.
    pub(super) fn attach(
        &mut self,
        key: u64,
        session_id: String,
        operation: Operation,
        paged: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let compact = self.compact_wire_supported();
        let delta =
            !paged && matches!(operation, Operation::Resume(_)) && self.compact_wire_v2_supported();
        let held = self
            .tile_ref(key)
            .filter(|tile| delta && tile.transcript_etag.is_some());
        let params = Resume {
            session_id,
            display_projection: true,
            omit_messages: paged,
            display_only: compact,
            include_inventory: compact.then_some(false),
            if_none_match: held.and_then(|tile| tile.transcript_etag.clone()),
            after_message_count: held.map(|tile| tile.stored_message_count),
            after_display_count: held.map(|tile| tile.stored_display_count),
            prefix_etag: held.and_then(|tile| tile.prefix_etag.clone()),
            compact_artifacts: delta,
        };
        self.openings.expect_page(key, paged);
        let sent = self.call_hydrated(operation, params, cx);
        if !sent {
            self.openings.expect_page(key, false);
        }
        sent
    }

    /// A resume or create reply. One without its transcript reads the newest page first.
    pub(super) fn opened(
        &mut self,
        key: u64,
        operation: Operation,
        result: Result<HydratedSnapshot, String>,
        cx: &mut Context<Self>,
    ) {
        let paged = self.openings.paged.remove(&key);
        match result {
            Ok(hydrated) if paged && hydrated.messages.is_empty() => {
                self.read_newest(key, operation, hydrated, cx)
            }
            result => self.attached(key, operation, result, cx),
        }
    }

    /// The chat is here with its rows: what asked for it goes on.
    fn attached(
        &mut self,
        key: u64,
        operation: Operation,
        result: Result<HydratedSnapshot, String>,
        cx: &mut Context<Self>,
    ) {
        match operation {
            Operation::MessageRewound(_, text, typed) => {
                self.message_rewound(key, text, typed, result, cx)
            }
            Operation::ResumeAfterModelCompaction(_, receipt) => {
                self.model_compaction_resumed(key, receipt, result, cx)
            }
            operation => {
                let created = matches!(operation, Operation::Create(_));
                self.snapshot(key, result, created, cx)
            }
        }
    }

    fn read_newest(
        &mut self,
        key: u64,
        operation: Operation,
        hydrated: HydratedSnapshot,
        cx: &mut Context<Self>,
    ) {
        let view = self.tile_ref(key).and_then(Tile::transcript_view);
        let reasoning = self.page_reasoning();
        let read = ReadTranscript {
            view,
            session_id: hydrated.snapshot.session_id.clone(),
            order: "latest",
            limit: if self.home.saved.owns(key) {
                HOME_PAGE
            } else if reasoning.is_some() {
                NEWEST_PAGE
            } else {
                HEAVY_PAGE
            },
            cursor: None,
            reasoning,
        };
        if self.call(Operation::NewestMessages(key), read, cx) {
            self.openings.reading.insert(
                key,
                Opening {
                    operation,
                    view,
                    hydrated,
                },
            );
        } else {
            self.attached(key, operation, Err("Gateway disconnected".into()), cx);
        }
    }

    pub(super) fn newest_messages(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        let Some(opening) = self.openings.reading.remove(&key) else {
            return;
        };
        if opening.view != self.tile_ref(key).and_then(Tile::transcript_view) {
            self.read_newest(key, opening.operation, opening.hydrated, cx);
            return;
        }
        let bytes = match &reply {
            Reply::Result(page) if opening.view != Some(View::Conclave) => {
                serde_json::to_vec(page).ok()
            }
            _ => None,
        };
        match reply.decode::<ReadTranscript>() {
            Ok(page) => {
                if let Some(bytes) = bytes {
                    self.save_page(&opening.hydrated.snapshot.stored_session_id, bytes, cx);
                }
                // The page was read after the attach. A message stored in between is in the page
                // and also in the held events: read once more rather than show it twice.
                let sid = &opening.hydrated.snapshot.session_id;
                if self.held.iter().any(|event| {
                    event.session_id.as_ref() == Some(sid)
                        && transcript::stores_message(&event.kind)
                }) {
                    self.refresh_after_snapshot.insert(key);
                }
                let hydrated = opening.hydrated.with_page(page);
                self.attached(key, opening.operation, Ok(hydrated), cx);
            }
            Err(_) => self.attach_whole(key, opening.operation, &opening.hydrated, cx),
        }
    }

    /// The page was refused: ask for the whole transcript instead.
    fn attach_whole(
        &mut self,
        key: u64,
        operation: Operation,
        hydrated: &HydratedSnapshot,
        cx: &mut Context<Self>,
    ) {
        let opens = matches!(operation, Operation::Resume(_) | Operation::Create(_));
        if opens && self.home.saved.owns(key) {
            if let Some(tile) = self.tile_mut(key) {
                tile.refreshing = false;
            }
            let created = matches!(operation, Operation::Create(_));
            self.request_home(key, created, false, cx);
            return;
        }
        let stored = hydrated.snapshot.stored_session_id.clone();
        let sent = self.attach(key, stored, operation, false, cx);
        if !sent {
            self.snapshot(key, Err("Gateway disconnected".into()), false, cx);
        }
    }

    pub(super) fn keep_closed(&mut self, closed: super::ClosedTranscript) {
        self.closed_transcripts
            .retain(|other| other.stored != closed.stored);
        self.closed_transcripts.push_front(closed);
        self.closed_transcripts.truncate(super::CLOSED_TRANSCRIPTS);
    }

    fn pages_directory(&self) -> Option<std::path::PathBuf> {
        self.state_store
            .as_ref()
            .map(|store| store.pages_directory())
    }

    fn save_page(&self, id: &str, page: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(directory) = self.pages_directory() {
            let id = id.to_owned();
            cx.background_executor()
                .spawn(async move {
                    // Without the copy the next opening waits for the gateway, as it always did.
                    let _ = saved_pages::save(&directory, &id, &page);
                })
                .detach();
        }
    }

    /// What this computer last read of a chat.
    fn saved_page(&self, id: &str) -> Option<super::ClosedTranscript> {
        let page = saved_pages::load(&self.pages_directory()?, id)?;
        super::ClosedTranscript::of_page(id.into(), page.next_cursor.clone(), page.messages())
    }

    pub(super) fn forget_page(&self, id: &str) {
        if let Some(directory) = self.pages_directory() {
            saved_pages::forget(&directory, id);
        }
    }

    /// Oracle's chat as this computer last read it, while its resume runs.
    pub(super) fn preview_home(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(mut closed) =
            (self.home.saved.session.as_deref()).and_then(|id| self.saved_page(id))
        else {
            return;
        };
        let Some(tile) = self.tile_mut(key).filter(|tile| {
            tile.session.is_none()
                && tile.messages.is_empty()
                && tile.transcript_view() != Some(View::Conclave)
                && !tile.has_pending_submission()
        }) else {
            return;
        };
        tile.project_home_messages(&mut closed.messages);
        closed.parsed = closed.messages.iter().map(|_| OnceCell::new()).collect();
        tile.install_preview(closed);
        cx.notify();
    }

    /// Reads a chat's last rows unless this window already has some to show.
    pub(super) fn peek(&mut self, id: &str, cx: &mut Context<Self>) {
        let shown = self
            .tabs
            .iter()
            .any(|tile| tile.stored.as_deref() == Some(id) && !tile.messages.is_empty())
            || self.closed_transcripts.iter().any(|c| c.stored == id);
        if shown
            || self.home_session(id)
            || self.openings.peeks.contains(id)
            || !self.transcript_pages_supported()
        {
            return;
        }
        if let Some(closed) = self.saved_page(id) {
            let waiting = self
                .tabs
                .iter_mut()
                .find(|tile| tile.stored.as_deref() == Some(id) && !tile.has_pending_submission());
            match waiting {
                Some(tile) => tile.install_preview(closed),
                None => self.keep_closed(closed),
            }
            cx.notify();
            return;
        }
        let read = ReadTranscript {
            view: None,
            session_id: id.into(),
            order: "latest",
            limit: PEEK_PAGE,
            cursor: None,
            reasoning: self.page_reasoning(),
        };
        if self.call(Operation::Peek(id.into()), read, cx) {
            self.openings.peeks.insert(id.into());
        }
    }

    /// The pointer came to a chat in the sidebar: if it rests there, its last rows are read.
    pub(crate) fn peek_hovered(&mut self, id: String, cx: &mut Context<Self>) {
        let rest = cx.background_executor().timer(HOVER_REST);
        cx.spawn(async move |app, cx| {
            rest.await;
            let _ = app.update(cx, |app, cx| {
                if app.pantheon.hovered.as_deref() == Some(id.as_str()) {
                    app.peek(&id, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn peeked(&mut self, id: String, reply: Reply, cx: &mut Context<Self>) {
        self.openings.peeks.remove(&id);
        // The resume says what is wrong with a chat that cannot be read.
        let Ok(page) = reply.decode::<ReadTranscript>() else {
            return;
        };
        let Some(closed) =
            super::ClosedTranscript::of_page(id, page.next_cursor.clone(), page.messages())
        else {
            return;
        };
        let Some(tile) = self
            .tabs
            .iter_mut()
            .find(|tile| tile.stored.as_deref() == Some(closed.stored.as_str()))
        else {
            self.keep_closed(closed);
            return;
        };
        // Once the resume has answered, its rows are the newer ones.
        if tile.session.is_none() && tile.messages.is_empty() && !tile.has_pending_submission() {
            tile.install_preview(closed);
            cx.notify();
        }
    }

    /// Reads the thinking of every open row that came without it.
    pub(crate) fn read_open_thinking(&mut self, cx: &mut Context<Self>) {
        let expand = self.ui_settings.expand_thinking;
        let mut reads = Vec::new();
        for tile in &self.tabs {
            let Some(session) = &tile.session else {
                continue;
            };
            for (index, row) in tile.messages.iter().enumerate() {
                let Some(id) = row.row_id.filter(|_| row.has_reasoning) else {
                    continue;
                };
                let flipped = crate::activity_rows::expanded(
                    &crate::activity_rows::thinking_id(tile.key, index),
                    cx,
                );
                if praxis::thinking_open(expand, flipped)
                    && !self.openings.thinking.contains(&(tile.key, id))
                    && row.reasoning_text().trim().is_empty()
                {
                    reads.push((tile.key, id, session.session_id.clone()));
                }
            }
        }
        for (key, row_id, session_id) in reads {
            let read = ReadThinking { session_id, row_id };
            if self.call(Operation::ReadThinking(key, row_id), read, cx) {
                self.openings.thinking.insert((key, row_id));
            }
        }
    }

    pub(super) fn thinking_read(
        &mut self,
        key: u64,
        row_id: u64,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        self.openings.thinking.remove(&(key, row_id));
        let read = reply.decode::<ReadThinking>();
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(index) = tile
            .messages
            .iter()
            .position(|row| row.row_id == Some(row_id))
        else {
            return;
        };
        match read {
            Ok(read) => {
                let row = &mut tile.messages[index];
                row.has_reasoning = !read.reasoning.trim().is_empty();
                row.reasoning = Some(read.reasoning);
            }
            Err(_) => {
                tile.notice = Some("Couldn’t load the thinking. Open it to try again.".into());
                // Folded, so it is not asked for again until the reader opens it.
                crate::activity_rows::toggle(&crate::activity_rows::thinking_id(key, index), cx);
            }
        }
        // The open row changed height.
        if let Some(tile) = self.tile_mut(key) {
            tile.reset_activity_list();
        }
        cx.notify();
    }

    pub(crate) fn read_older(&mut self, key: u64, cx: &mut Context<Self>) {
        let reasoning = self.page_reasoning();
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
            reasoning,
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
        crate::activity_rows::shift_thinking(key, count, cx);
        self.read_open_thinking(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_already_read_survives_a_page_that_leaves_it_out() {
        let row = |id: Option<u64>, text: &str, reasoning: Option<&str>| {
            let mut row = Message::plain("assistant", text.into());
            row.row_id = id;
            row.reasoning = reasoning.map(str::to_owned);
            row
        };
        let held = [
            row(Some(1), "", Some("first")),
            row(Some(2), "same words", None),
            row(None, "just streamed", Some("live")),
        ];
        let mut page = vec![
            row(Some(1), "", None),
            row(Some(2), "same words", None),
            row(Some(3), "just streamed", None),
            row(Some(4), "", None),
        ];
        page.iter_mut().for_each(|row| row.has_reasoning = true);
        keep_thinking(&held, &mut page);
        let read: Vec<_> = page.iter().map(|row| row.reasoning.as_deref()).collect();
        assert_eq!(read, [Some("first"), None, Some("live"), None]);
        assert!(page.iter().all(Message::has_reasoning));
    }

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
