//! The project view (`project-manager-v1`): a project opens as its Project Manager conversation
//! on the left and its board in a pane on the right. The conversation is a real chat in a tile
//! of its own (in `tabs`, never in the layout, like the board panel's chat); the pane is the
//! board, or one thread's chat in its place. Drawing lives in `project_manager_ui.rs`, the pure
//! pieces in `hermes_desktop_gpui::project_manager`.
use super::{Operation, Tile, Workspace, board::BoardOp};
use gpui::{Context, ScrollHandle, Window};
use hermes_desktop_gpui::{
    gateway::Reply,
    project_board::{self as model, Status},
    project_manager as pm,
    sidebar_motion::Motion,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

/// The Project Manager composer's placeholder.
pub(crate) const MANAGER_HINT: &str = "Tell the Project Manager what needs doing";

/// The divider while the person drags it: where the press began and the pane's width then.
pub(crate) struct Divider {
    start: f32,
    width: f32,
}

pub(crate) struct Manager {
    /// Each project's Project Manager session, as the gateway resolved it.
    sessions: BTreeMap<String, String>,
    /// The resolve on its way: (project, token).
    resolving: Option<(String, u64)>,
    /// A resolve the gateway refused: (project, why).
    pub error: Option<(String, String)>,
    token: u64,
    /// The conversation's own tile, when the project view made it.
    pub tile: Option<u64>,
    /// The tile showing the conversation: its own, or a workspace tile already showing it.
    pub shown: Option<u64>,
    /// The person hid the pane in a wide view (it is open by default).
    pub hidden: bool,
    /// A view too narrow to share: the board slid over the conversation.
    pub narrow_board: bool,
    motion: Motion,
    pub progress: f32,
    pub moving: bool,
    /// Side by side last frame: crossing the width threshold lands without a slide.
    beside: bool,
    /// The pane's share in thousandths once the divider was dragged.
    pub permille: Option<u16>,
    pub divider: Option<Divider>,
    /// The project view's width as last drawn (the split is laid out from it).
    pub width: Cell<f32>,
    /// Empty lanes the person opened.
    pub expanded: BTreeSet<Status>,
    /// Each lane's own scroll, kept while a thread covers the board.
    pub lanes: Vec<ScrollHandle>,
    /// Board re-reads a `threads_changed` update started (for the probe).
    pub threads_changed: u64,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            sessions: BTreeMap::new(),
            resolving: None,
            error: None,
            token: 0,
            tile: None,
            shown: None,
            hidden: false,
            narrow_board: false,
            motion: Motion::new(true),
            progress: 1.,
            moving: false,
            beside: true,
            permille: None,
            divider: None,
            width: Cell::new(0.),
            expanded: BTreeSet::new(),
            lanes: lane_scrolls(),
            threads_changed: 0,
        }
    }
}

fn lane_scrolls() -> Vec<ScrollHandle> {
    pm::PANE_LANES.iter().map(|_| ScrollHandle::new()).collect()
}

impl Manager {
    /// Another project's board: its lanes start folded as their cards say, scrolled to the top.
    pub(crate) fn switch_project(&mut self) {
        self.expanded.clear();
        self.lanes = lane_scrolls();
    }

    /// A thread note's width in the conversation: its cap, or the stage's reading width when
    /// that is narrower. GPUI measures wrapped text before a max width applies, so a note gets
    /// a definite width rather than a full width capped.
    pub(crate) fn note_width(&self, cap: f32) -> f32 {
        let total = self.width.get();
        let pane = if pm::side_by_side(total) {
            self.pane_width(total) * self.progress + 1.
        } else {
            0.
        };
        (total - pane - 2. * (16. + crate::theme::CONTENT_PAD)).clamp(220., cap)
    }

    pub(crate) fn ratio(&self) -> f32 {
        pm::clean_ratio(self.permille.map(|permille| f32::from(permille) / 1000.))
    }

    /// The pane's width in a view `total` wide, at full extent.
    pub(crate) fn pane_width(&self, total: f32) -> f32 {
        pm::pane_width(total, self.ratio())
    }

    /// Whether the pane should show: the person's choice when wide; asked for when narrow.
    pub(crate) fn wanted(&self) -> bool {
        if pm::side_by_side(self.width.get()) {
            !self.hidden
        } else {
            self.narrow_board
        }
    }

    pub(crate) fn resolving(&self) -> bool {
        self.resolving.is_some()
    }

    pub(crate) fn remember(&mut self, permille: Option<u16>, hidden: bool) {
        self.permille = permille.filter(|permille| (1..1000).contains(permille));
        self.hidden = hidden;
        self.motion = Motion::new(!hidden);
        self.progress = if hidden { 0. } else { 1. };
    }
}

impl Tile {
    /// One message's reactions changed: measure only its row again.
    fn remeasure_message(&self, msg_ix: usize) {
        if let Ok(position) = self.visible_messages.binary_search(&msg_ix) {
            super::invalidate_stream_row(&self.list, position + usize::from(self.is_updates()));
        }
    }
}

impl Workspace {
    pub(crate) fn manager_supported(&self) -> bool {
        self.board_supported()
            && self
                .runtime
                .as_ref()
                .is_some_and(|runtime| runtime.capabilities.iter().any(|cap| cap == pm::CAPABILITY))
    }

    /// The board shows as the project view: conversation left, board pane right.
    pub(crate) fn manager_view(&self) -> bool {
        self.manager_supported() && (self.boards.open || self.boards.moving)
    }

    pub(crate) fn is_manager_tile(&self, key: u64) -> bool {
        self.boards.pm.shown == Some(key) || self.boards.pm.tile == Some(key)
    }

    /// A chat drawn in the project view: the Project Manager, or the thread open in the pane.
    /// Its composer's activity pill (and a thread's card) already says it is working, so the
    /// transcript does not say it a second time.
    pub(crate) fn in_project_view(&self, key: u64) -> bool {
        self.manager_view() && (self.boards.pm.shown == Some(key) || self.boards.shown == Some(key))
    }

    // --- the conversation ---------------------------------------------------------------

    /// Find the project's Project Manager and show it (once per project; the id is kept).
    pub(super) fn resolve_manager(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        if let Some(sid) = self.boards.pm.sessions.get(&project).cloned() {
            self.manager_show_session(sid, cx);
            return;
        }
        if self
            .boards
            .pm
            .resolving
            .as_ref()
            .is_some_and(|(asked, _)| *asked == project)
        {
            return;
        }
        self.boards.pm.token += 1;
        let token = self.boards.pm.token;
        self.boards.pm.error = None;
        if self.call(
            Operation::Board(BoardOp::Manager {
                project: project.clone(),
                token,
            }),
            pm::ResolveManager {
                project_id: project.clone(),
            },
            cx,
        ) {
            self.boards.pm.resolving = Some((project, token));
        } else {
            self.boards.pm.error = Some((project, "Offline".into()));
        }
    }

    pub(crate) fn retry_manager(&mut self, cx: &mut Context<Self>) {
        self.boards.pm.error = None;
        self.resolve_manager(cx);
        cx.notify();
    }

    pub(super) fn finish_manager(
        &mut self,
        project: String,
        token: u64,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .boards
            .pm
            .resolving
            .as_ref()
            .is_some_and(|(asked, sent)| *asked == project && *sent == token);
        if !current {
            return;
        }
        self.boards.pm.resolving = None;
        match reply.decode::<pm::ResolveManager>() {
            Ok(found) => {
                self.boards
                    .pm
                    .sessions
                    .insert(project.clone(), found.session_id.clone());
                if self.boards.open && self.boards.project.as_deref() == Some(project.as_str()) {
                    self.manager_show_session(found.session_id, cx);
                }
            }
            Err(reason) => self.boards.pm.error = Some((project, model::short(&reason))),
        }
        cx.notify();
    }

    /// Show the conversation: the very tile already showing it, else its own tile with the
    /// chat's kept draft. It takes the keys unless a thread in the pane has them.
    fn manager_show_session(&mut self, sid: String, cx: &mut Context<Self>) {
        if let Some(key) = self.boards.pm.shown
            && self
                .tile_ref(key)
                .is_some_and(|tile| tile.stored.as_deref() == Some(sid.as_str()))
        {
            self.manager_takes_keys(key);
            return;
        }
        let existing = self
            .tabs
            .iter()
            .find(|tile| tile.stored.as_deref() == Some(sid.as_str()))
            .map(|tile| (tile.key, tile.session.is_none()));
        let key = if let Some((key, needs_resume)) = existing {
            if self.boards.pm.tile != Some(key) {
                let retained = self.boards.retired.contains(&key);
                self.boards.retired.retain(|other| *other != key);
                self.drop_manager_tile(cx);
                if retained {
                    self.boards.pm.tile = Some(key);
                }
            }
            if needs_resume {
                self.resume(key, cx);
            }
            key
        } else {
            self.drop_manager_tile(cx);
            let parked = self
                .parked_drafts
                .iter()
                .position(|draft| draft.stored.as_deref() == Some(sid.as_str()));
            let key = if let Some(index) = parked {
                let saved = self.parked_drafts.remove(index);
                let key = saved.key;
                self.tabs.push(Self::restore_tile(saved, cx));
                key
            } else {
                self.next_tile += 1;
                let mut tile = Tile::new(self.next_tile, cx);
                tile.title = "Project Manager".into();
                tile.stored = Some(sid);
                Self::watch_draft(&tile.draft, cx);
                self.tabs.push(tile);
                self.next_tile
            };
            self.boards.pm.tile = Some(key);
            self.resume(key, cx);
            key
        };
        self.boards.pm.shown = Some(key);
        self.manager_takes_keys(key);
    }

    fn manager_takes_keys(&mut self, key: u64) {
        if self.boards.shown.is_none() {
            self.active = key;
            self.boards.focus_manager();
        }
    }

    /// The tile the keys go back to when a thread in the pane closes.
    pub(super) fn manager_key(&self) -> Option<u64> {
        self.boards
            .pm
            .shown
            .filter(|key| self.manager_view() && self.tabs.iter().any(|tile| tile.key == *key))
    }

    /// Let go of the conversation's own tile: its unsent words are parked for that chat.
    pub(super) fn drop_manager_tile(&mut self, cx: &mut Context<Self>) {
        self.boards.pm.shown = None;
        if let Some(key) = self.boards.pm.tile.take() {
            self.boards.retired.push(key);
            self.retire_board_tiles(cx);
        }
    }

    pub(super) fn manager_disconnected(&mut self) {
        self.boards.pm.resolving = None;
    }

    // --- the pane --------------------------------------------------------------------------

    pub(crate) fn toggle_board_pane(&mut self, cx: &mut Context<Self>) {
        let pm = &mut self.boards.pm;
        if pm::side_by_side(pm.width.get()) {
            pm.hidden = !pm.hidden;
            self.schedule_save(cx);
        } else {
            pm.narrow_board = !pm.narrow_board;
        }
        cx.notify();
    }

    /// The pane comes into view (a thread opened in it while it was away).
    pub(super) fn reveal_board_pane(&mut self, cx: &mut Context<Self>) {
        let pm = &mut self.boards.pm;
        if pm::side_by_side(pm.width.get()) {
            if pm.hidden {
                pm.hidden = false;
                self.schedule_save(cx);
            }
        } else {
            pm.narrow_board = true;
        }
    }

    /// Any card waits on the person: the hidden pane's toggle carries a dot.
    pub(crate) fn board_needs_you(&self) -> bool {
        self.boards.current().is_some_and(|(project, board)| {
            board
                .views(project)
                .iter()
                .any(|view| view.status == Status::NeedsYou)
        })
    }

    pub(crate) fn begin_divider(&mut self, x: f32) {
        let total = self.boards.pm.width.get();
        self.boards.pm.divider = Some(Divider {
            start: x,
            width: self.boards.pm.pane_width(total),
        });
    }

    /// The divider follows the pointer; both sides keep their minimum widths.
    pub(crate) fn drag_divider(&mut self, x: f32, cx: &mut Context<Self>) -> bool {
        let Some(divider) = &self.boards.pm.divider else {
            return false;
        };
        let total = self.boards.pm.width.get();
        let ratio = pm::ratio_for(total, divider.width + (divider.start - x));
        self.boards.pm.permille = Some((ratio * 1000.).round() as u16);
        cx.notify();
        true
    }

    pub(crate) fn end_divider(&mut self, cx: &mut Context<Self>) -> bool {
        if self.boards.pm.divider.take().is_none() {
            return false;
        }
        self.schedule_save(cx);
        true
    }

    /// Double-click: the split goes back to its default.
    pub(crate) fn reset_divider(&mut self, cx: &mut Context<Self>) {
        self.boards.pm.divider = None;
        self.boards.pm.permille = None;
        self.schedule_save(cx);
        cx.notify();
    }

    pub(crate) fn toggle_lane(&mut self, status: Status, cx: &mut Context<Self>) {
        let expanded = &mut self.boards.pm.expanded;
        if !expanded.remove(&status) {
            expanded.insert(status);
            // A lane opened at the pane's edge comes into view whole.
            if let Some(index) = pm::pane_lane(status) {
                self.boards.scroll.scroll_to_item(index);
            }
        }
        cx.notify();
    }

    /// A thread note in the conversation: its thread opens in the pane. A note whose thread is
    /// no longer on the board opens its chat in the workspace instead.
    pub(crate) fn open_thread_note(
        &mut self,
        session: String,
        card: Option<String>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.boards.current().and_then(|(project, board)| {
            let views = board.views(project);
            card.as_deref()
                .and_then(|id| views.iter().find(|view| view.card.id == id))
                .or_else(|| {
                    views
                        .iter()
                        .find(|view| view.card.session_id.as_deref() == Some(session.as_str()))
                })
                .map(|view| view.card.id.clone())
        });
        match found {
            Some(id) => self.open_board_card(id, window, cx),
            None => self.open_stored(session, title, window, cx),
        }
    }

    /// `session.updated` with `threads_changed` on the open project's Project Manager (`key`):
    /// the board changed, so read it now rather than at the next poll.
    pub(super) fn manager_threads_changed(&mut self, key: u64, cx: &mut Context<Self>) {
        if !self.boards.open || !self.is_manager_tile(key) {
            return;
        }
        self.boards.pm.threads_changed += 1;
        self.list_board(cx);
        cx.notify();
    }

    /// A live `message.reaction` on a chat: the chip pops onto its message.
    pub(super) fn apply_reaction(&mut self, key: u64, payload: &serde_json::Value) {
        let Some(row_id) = payload["row_id"].as_u64() else {
            return;
        };
        let role = payload["role"].as_str().unwrap_or("user").to_owned();
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if let Some(index) = hermes_desktop_gpui::message_reactions::apply(
            &mut tile.messages,
            row_id,
            &role,
            &payload["reactions"],
            Instant::now(),
        ) {
            tile.remeasure_message(index);
        }
    }

    // --- per frame -------------------------------------------------------------------------

    /// Before layout: carry the pane toward where it should be.
    pub(super) fn advance_manager(&mut self, window: &mut Window) {
        let now = Instant::now();
        let pm = &mut self.boards.pm;
        let beside = pm::side_by_side(pm.width.get());
        let wanted = pm.wanted();
        if wanted != pm.motion.open() {
            // A resize across the threshold re-lays the view; only the person's toggle slides.
            let animate = beside == pm.beside && !crate::shell_widgets::reduced_motion();
            pm.motion.set(wanted, now, animate);
        }
        pm.beside = beside;
        pm.progress = pm.motion.progress(now);
        pm.moving = pm.motion.moving(now);
        if pm.moving {
            window.request_animation_frame();
        } else {
            pm.motion.settle(now);
        }
    }

    pub(crate) fn manager_observation(&self, cx: &gpui::App) -> serde_json::Value {
        let pm = &self.boards.pm;
        let width = pm.width.get();
        let lanes: Vec<serde_json::Value> = self
            .boards
            .current()
            .map(|(project, board)| {
                let views = board.views(project);
                let loaded = board.loaded;
                pm::PANE_LANES
                    .iter()
                    .map(|status| {
                        let count = views.iter().filter(|view| view.status == *status).count();
                        let over = self
                            .boards
                            .drag
                            .as_ref()
                            .is_some_and(|drag| drag.over == Some(*status));
                        serde_json::json!({
                            "status": status.id(), "cards": count,
                            "collapsed": pm::lane_collapsed(
                                count, loaded, pm.expanded.contains(status), over),
                            "lines": views.iter().filter(|view| view.status == *status)
                                .map(|view| serde_json::json!({
                                    "id": view.card.id, "title": view.title,
                                    "line": pm::card_line(view).map(|line| line.text),
                                    "tone": pm::card_line(view).map(|line| format!("{:?}", line.tone)),
                                }))
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        serde_json::json!({
            "view": self.manager_view(),
            "supported": self.manager_supported(),
            "session": pm.shown.and_then(|key| self.tile_ref(key)).and_then(|tile| tile.stored.clone()),
            "tile": pm.shown, "ownTile": pm.tile.is_some() && pm.tile == pm.shown,
            "active": pm.shown.is_some() && pm.shown == Some(self.active),
            "resolving": pm.resolving(), "error": pm.error.as_ref().map(|(_, why)| why),
            "placeholder": pm.shown.and_then(|key| self.tile_ref(key))
                .map(|tile| tile.draft.read(cx).placeholder.to_string()),
            "width": width, "beside": pm::side_by_side(width),
            "paneWidth": if pm::side_by_side(width) { pm.pane_width(width) } else { width },
            "paneOpen": pm.wanted(), "paneProgress": pm.progress,
            "ratio": pm.ratio(), "permille": pm.permille,
            "needsYou": self.board_needs_you(),
            "dot": !pm.wanted() && pm.progress == 0. && self.board_needs_you(),
            "lanes": lanes,
            "threadsChanged": pm.threads_changed,
        })
    }
}
