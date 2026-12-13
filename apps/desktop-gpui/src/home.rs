use super::{Boot, Tile, Workspace};
use gpui::{App, Context, Window};
use hermes_desktop_gpui::{
    drafts::{Home as SavedHome, HomeThread},
    routines::{self, Item},
};

pub(super) const FEED_LIMIT: usize = 12;
const LINK_LIMIT: usize = 32;

#[derive(Clone, Copy)]
pub(super) enum Linked {
    Thread,
    Chapter,
}

#[derive(Default)]
pub(super) struct Home {
    pub(super) saved: SavedHome,
    pub(super) restored: bool,
    pub(super) collapsed: bool,
    pub(super) links_open: bool,
    pending: Option<(u64, Linked)>,
    pub(super) notice: Option<&'static str>,
}

impl Workspace {
    pub(crate) fn home_enabled(&self) -> bool {
        self.home.saved.enabled
    }

    pub(crate) fn toggle_home(&mut self, cx: &mut Context<Self>) {
        self.home.saved.enabled = !self.home.saved.enabled;
        if self.home_enabled() {
            self.refresh_routines(true, cx);
            self.home_mark_seen(cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub(crate) fn home_name(&self) -> &str {
        "Home"
    }

    pub(crate) fn is_home(&self, tile: &Tile) -> bool {
        self.home_enabled()
            && self.home.saved.key == Some(tile.key)
            && self.home.saved.session.as_deref() == tile.stored.as_deref()
    }

    pub(crate) fn home_session(&self, id: &str) -> bool {
        self.home_enabled() && self.home.saved.session.as_deref() == Some(id)
    }

    pub(crate) fn home_draft(&self, key: u64, id: Option<&str>) -> bool {
        self.home_enabled()
            && self.home.saved.key == Some(key)
            && self.home.saved.session.as_deref() == id
    }

    pub(super) fn default_home(&mut self, cx: &mut Context<Self>) {
        if self.home_enabled()
            && !self.home.restored
            && self.layout_count() == 1
            && self.tile().stored.is_none()
            && self.tile().draft.read(cx).text.is_empty()
            && self.tile().outbox.is_empty()
            && self.route_back.is_empty()
        {
            self.home.saved.key = Some(self.active);
            self.schedule_save(cx);
        }
        self.home.restored = true;
        self.home_mark_seen(cx);
    }

    pub(crate) fn open_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.home_enabled() {
            return;
        }
        let replacement = self.navigation_replacement(cx);
        let key = if let Some(tile) = self.tabs.iter().find(|tile| {
            self.is_home(tile)
                || tile
                    .stored
                    .as_deref()
                    .is_some_and(|id| self.home_session(id))
        }) {
            tile.key
        } else if !self.opened_chat
            || !matches!(self.boot, Boot::Ready | Boot::Offline | Boot::Reconnecting)
        {
            return;
        } else if self.layout_count() >= 8 {
            if let Some(tile) = self.tile_mut(self.active) {
                tile.notice = Some("Close a tile to open Home.".into());
            }
            cx.notify();
            return;
        } else if let Some(id) = self.home.saved.session.clone() {
            self.stored_tile(id, self.home_name().to_owned(), cx)
        } else if let Some(index) = self
            .parked_drafts
            .iter()
            .position(|draft| self.home_draft(draft.key, draft.stored.as_deref()))
        {
            let saved = self.parked_drafts.remove(index);
            let key = saved.key;
            self.tabs.push(Self::restore_tile(saved, cx));
            key
        } else {
            self.blank_tile(cx)
        };
        self.home.saved.key = Some(key);
        self.select_navigation(key, replacement, window, cx);
        self.focus_draft(window, cx);
        self.refresh_routines(false, cx);
    }

    pub(super) fn home_closed(&mut self, key: u64) {
        if self.parked_drafts.iter().any(|tile| tile.key == key) {
            return;
        }
        if self.home.saved.key == Some(key) && self.home.saved.session.is_none() {
            self.home.saved.key = None;
        }
        self.home
            .saved
            .threads
            .retain(|thread| thread.key != key || thread.session.is_some());
    }

    pub(super) fn home_creating(&self, key: u64) -> bool {
        self.home.pending.is_some_and(|(pending, _)| pending == key)
    }

    pub(super) fn home_disconnected(&mut self) {
        if self.home.pending.take().is_some() {
            self.home.notice =
                Some("Opening the linked chat was interrupted. Try again when connected.");
        }
    }

    pub(super) fn home_snapshot(
        &mut self,
        key: u64,
        id: &str,
        prior: Option<&str>,
        created: bool,
        cx: &mut Context<Self>,
    ) {
        if created && self.home_creating(key) {
            match self.home.pending.take().map(|(_, kind)| kind) {
                Some(Linked::Thread) => {
                    self.home
                        .saved
                        .threads
                        .retain(|thread| !thread.matches(key, Some(id)));
                    self.home.saved.threads.insert(
                        0,
                        HomeThread {
                            key,
                            session: Some(id.into()),
                        },
                    );
                    self.home.saved.threads.truncate(LINK_LIMIT);
                }
                Some(Linked::Chapter) => {
                    self.home.saved.previous = self.home.saved.session.replace(id.into());
                    self.home.saved.key = Some(key);
                    self.home_mark_seen(cx);
                }
                None => {}
            }
        } else if self.home.saved.key == Some(key) {
            self.home.saved.session = Some(id.into());
        } else if let Some(thread) = self
            .home
            .saved
            .threads
            .iter_mut()
            .find(|thread| thread.matches(key, prior))
        {
            thread.key = key;
            thread.session = Some(id.into());
        }
    }

    pub(super) fn home_resume_failed(
        &mut self,
        key: u64,
        created: bool,
        reason: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if created && self.home_creating(key) {
            self.home.pending = None;
            self.home.notice = Some("Could not open the linked chat. Try again.");
        }
        if created || reason != "session not found" {
            return false;
        }
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
            return false;
        };
        // Never redirect admitted or uncertain input to a replacement session.
        if !tile.outbox.is_empty()
            || tile.submission.pending().is_some()
            || tile.submission.recovery().is_some()
        {
            return false;
        }
        if self.home.saved.key == Some(key) {
            self.home.saved.session = None;
        } else if let Some(thread) = self
            .home
            .saved
            .threads
            .iter_mut()
            .find(|thread| thread.matches(key, tile.stored.as_deref()))
        {
            thread.key = key;
            thread.session = None;
        } else {
            return false;
        }
        // The canonical gateway mints empty sessions in memory until their
        // first turn. Keep any unsent draft when that ID expires or is deleted.
        if let Some(tile) = self.tile_mut(key) {
            tile.stored = None;
            tile.canonical_bot_chat = false;
            tile.drop_preview();
            tile.messages.clear();
            tile.parsed_messages.clear();
            tile.artifacts.clear();
            tile.reset_list();
        }
        self.schedule_save(cx);
        true
    }

    pub(super) fn open_home_thread(
        &mut self,
        thread: &HomeThread,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.boot != Boot::Ready {
            return;
        }
        if let Some(tile) = self
            .tabs
            .iter()
            .find(|tile| thread.matches(tile.key, tile.stored.as_deref()))
        {
            self.select(tile.key, window, cx);
        } else if self.layout_count() >= 8 {
            if let Some(tile) = self.tile_mut(self.active) {
                tile.notice = Some("Close a tile to open this thread.".into());
            }
            cx.notify();
        } else if let Some(id) = thread.session.clone() {
            self.open_stored(id, title.to_owned(), window, cx);
        } else if self
            .parked_drafts
            .iter()
            .any(|draft| thread.matches(draft.key, draft.stored.as_deref()))
        {
            self.open_parked(thread.key, window, cx);
        }
    }

    pub(crate) fn home_has_room(&self) -> bool {
        self.layout_count() == 1 || self.fullscreen.is_some() || self.classic
    }

    pub(crate) fn home_mark_seen(&mut self, cx: &mut Context<Self>) {
        if !self.home_has_room()
            || self.home.collapsed
            || !self.is_home(self.tile())
            || self.current_overlay().is_some()
        {
            return;
        }
        let Some(snapshot) = &self.routines.snapshot else {
            return;
        };
        let seen: Vec<_> = snapshot
            .items
            .iter()
            .take(FEED_LIMIT)
            .map(|item| item.id.clone())
            .collect();
        if self.home.saved.seen != seen {
            self.home.saved.seen = seen;
            self.schedule_save(cx);
        }
    }

    pub(super) fn draft_clear(tile: &Tile, cx: &App) -> bool {
        tile.draft.read(cx).text.is_empty()
            && tile.images.is_empty()
            && tile.editing_message.is_none()
            && tile.submission.recovery().is_none()
    }

    pub(super) fn discuss_home(
        &mut self,
        item: &Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_home(self.tile()) {
            return;
        }
        if Self::draft_clear(self.tile(), cx) {
            self.tile().draft.update(cx, |editor, cx| {
                editor.set_text(routines::discussion(item), cx)
            });
            self.home.notice = None;
        } else {
            self.home.notice =
                Some("Your draft is still here. Use Continue separately to discuss this update.");
        }
        self.focus_draft(window, cx);
        cx.notify();
    }

    pub(super) fn home_linked_available(&self) -> bool {
        self.boot == Boot::Ready
            && self.runtime.is_some()
            && self.home.pending.is_none()
            && self.layout_count() < 8
    }

    pub(super) fn open_linked(
        &mut self,
        kind: Linked,
        draft: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_home(self.tile()) || !self.home_linked_available() {
            return;
        }
        let draft = match kind {
            Linked::Thread => draft,
            Linked::Chapter => self
                .tile()
                .messages
                .iter()
                .rev()
                .find(|message| message.role == "user")
                .map(|message| {
                    format!(
                        "Context from my previous Home chapter\n\n{}",
                        routines::quote(&message.text(), 500)
                    )
                }),
        };
        let key = self.blank_tile(cx);
        self.home.pending = Some((key, kind));
        self.home.notice = None;
        self.select(key, window, cx);
        if let Some(text) = draft {
            self.tile()
                .draft
                .update(cx, |editor, cx| editor.set_text(text, cx));
        }
        self.create_tile(key, None, cx);
        self.focus_draft(window, cx);
    }
}
