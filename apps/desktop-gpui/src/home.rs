use super::{Boot, Tile, Workspace};
use gpui::{Context, Window};
use hermes_desktop_gpui::drafts::Home as SavedHome;

#[derive(Clone, Copy, Default)]
pub(super) struct Offered {
    pub(super) overview: bool,
    pub(super) attention: bool,
    pub(super) conclave: bool,
}

#[derive(Default)]
pub(super) struct Home {
    pub(super) saved: SavedHome,
    pub(super) restored: bool,
    pub(super) resolved: bool,
    /// The tile whose resume in flight leaves the transcript out.
    pub(super) paged: Option<u64>,
    pub(super) opening: Option<super::older_messages::Opening>,
    pub(super) conclave_focus: std::cell::OnceCell<gpui::FocusHandle>,
    /// What the last connection offered, kept while the next one is dialled, so a dropped
    /// socket does not put Oracle back among the tiles.
    pub(super) offered: Offered,
    /// Oracle's overview pane (`home-overview-v1`).
    pub(super) overview: super::oracle::Overview,
    /// Oracle's attention panel in that pane (`home_attention`).
    pub(super) attention: super::attention::Attention,
}

impl Workspace {
    pub(crate) fn home_enabled(&self) -> bool {
        self.home.saved.enabled
    }

    pub(crate) fn toggle_home(&mut self, cx: &mut Context<Self>) {
        self.home.saved.enabled = !self.home.saved.enabled;
        if self.home_enabled() {
            self.default_home(cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub(crate) fn home_name(&self) -> &str {
        super::main_agent_name(
            self.agent_name.as_ref().map(|name| name.as_ref()),
            self.home.saved.agent_name.as_deref(),
        )
    }

    pub(crate) fn is_home(&self, tile: &Tile) -> bool {
        self.home.saved.owns(tile.key)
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
        // Other fixture journeys start on an ordinary unsent draft and exercise
        // session.create. The Home and Oracle overview journeys start on the server conversation.
        let starts_on_home = !matches!(self.launch.mode, super::Mode::Fixture { .. })
            || std::env::var("PARITY_HOME_ONLY").as_deref() == Ok("1")
            || std::env::var("PARITY_ORACLE_OVERVIEW_ONLY").as_deref() == Ok("1");
        if starts_on_home
            && self.home_enabled()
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
    }

    pub(crate) fn open_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_home_view(hermes_desktop_gpui::conclave::View::Main, window, cx);
    }

    pub(super) fn open_home_view(
        &mut self,
        view: hermes_desktop_gpui::conclave::View,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.home_enabled() || !view.is_main() && !self.conclave_supported() {
            return;
        }
        let replacement = self.navigation_replacement(cx);
        let key = if let Some(tile) = self.tabs.iter().find(|tile| {
            self.home.saved.key == Some(tile.key)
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
        } else if !self.overview_supported() && self.layout_count() >= 8 {
            // Oracle covers the chats and takes no place among them. Only where it is an ordinary
            // tile (Classic, a gateway without its overview) does the limit apply.
            let notice = format!("Close a tile to open {}.", self.home_name());
            if let Some(tile) = self.tile_mut(self.active) {
                tile.notice = Some(notice);
            }
            cx.notify();
            return;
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
        self.select_home_transcript(key, view, window, cx);
        self.select_navigation(key, replacement, window, cx);
        self.focus_draft(window, cx);
        self.resume(key, cx);
    }

    pub(super) fn resolve_home(&mut self, key: u64, created: bool, cx: &mut Context<Self>) {
        if self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .is_none_or(|tile| tile.refreshing)
        {
            return;
        }
        self.configure_home_views(key, cx);
        let paged = self.transcript_pages_supported() || self.conclave_supported();
        self.request_home(key, created, paged, cx);
    }

    /// `paged`: leave the transcript out and read its newest page next (`older_messages`).
    pub(super) fn request_home(
        &mut self,
        key: u64,
        created: bool,
        paged: bool,
        cx: &mut Context<Self>,
    ) {
        self.home.resolved = false;
        self.home.paged = paged.then_some(key);
        hermes_desktop_gpui::kpi::mark("resume_sent", "home");
        let operation = if created {
            super::Operation::Create(key)
        } else {
            super::Operation::Resume(key)
        };
        let accepted = self.call_hydrated(
            operation,
            hermes_desktop_gpui::wire::ResumeHome {
                session_id: self.home.saved.session.clone().unwrap_or_default(),
                home: true,
                display_projection: true,
                display_only: self.compact_wire_supported(),
                include_inventory: false,
                omit_messages: paged,
            },
            cx,
        );
        if let Some(tile) = self.tile_mut(key) {
            tile.refreshing = accepted;
        }
    }

    pub(super) fn home_disconnected(&mut self) {
        self.home.resolved = false;
        self.home.paged = None;
        self.home.opening = None;
    }

    pub(super) fn home_snapshot(&mut self, key: u64, id: &str) {
        if self.home.saved.key == Some(key) {
            // This is a cache of the resolved server identity, never create authority.
            self.home.saved.session = Some(id.into());
            self.home.resolved = true;
        }
    }

    pub(super) fn reuse_open_home(&mut self, key: u64, id: &str, sid: &str) -> u64 {
        if !self.home_enabled() || self.home.saved.key != Some(key) {
            return key;
        }
        let Some(existing) = self
            .tabs
            .iter()
            .find(|tile| {
                tile.key != key
                    && !self.is_board_tile(tile.key)
                    && (tile.stored.as_deref() == Some(id)
                        || tile
                            .session
                            .as_ref()
                            .is_some_and(|session| session.session_id == sid))
            })
            .map(|tile| tile.key)
        else {
            return key;
        };
        // The losing tile still belongs to its original chat. Leave its editor and sends there.
        if let Some(tile) = self.tile_mut(key) {
            tile.refreshing = false;
        }
        self.home.saved.key = Some(existing);
        if self.active == key {
            self.active = existing;
            self.focus_on_landing = true;
        }
        if self.tiling.fullscreen == Some(key) {
            self.tiling.fullscreen = Some(existing);
        }
        existing
    }

    pub(super) fn protect_home_outbox(&mut self, key: u64, id: &str, cx: &mut Context<Self>) {
        if !self.home_enabled() || self.home.saved.key != Some(key) {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tile| {
            tile.key == key
                && tile.stored.as_deref().is_some_and(|old| old != id)
                && (!tile.outbox.is_empty()
                    || tile.has_pending_submission()
                    || tile.submission.recovery().is_some())
        }) else {
            return;
        };
        // These sends belong to the old chat even when another client chose Home first.
        let mut old = Self::draft_values(&self.tabs[index], cx);
        self.next_tile += 1;
        old.key = self.next_tile;
        self.parked_drafts.push(old);
        self.tabs[index] = Tile::new(key, cx);
        Self::watch_draft(&self.tabs[index].draft, cx);
    }
}
