//! Oracle as orchestrator (`home-overview-v1`), its state: the Oracle conversation gets the
//! project view's pane (the same `Split`, divider and toggle), and the pane shows the overview
//! from `home.overview`, or one thread in its place. A thread opens through the board's own
//! thread host (`board_show_session`), so its tile, draft parking and keys work exactly as a
//! project thread's. Drawing lives in `oracle_overview_ui.rs`, the pure pieces in
//! `hermes_desktop_gpui::oracle_overview`.
use super::{Boot, Operation, Workspace, board::BoardOp, manager::Pane, manager::Split};
use gpui::{Context, ScrollHandle, Window};
use hermes_desktop_gpui::{
    gateway::Reply, oracle_overview as model, project_board as board_model, sidebar_motion::Motion,
};
use std::time::Instant;

/// One thread open in Oracle's pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OracleThread {
    pub session: String,
    pub title: String,
    /// Where it comes from, quietly: its project's name, or Oracle's own.
    pub context: String,
}

pub(crate) struct Overview {
    /// The last answer, cleaned and ordered.
    pub read: Option<model::Overview>,
    /// Why the last read failed (the previous answer stays on screen).
    pub error: Option<String>,
    refresh: model::Refresh,
    /// A change was announced while Oracle was not on screen: read when it is.
    stale: bool,
    /// Answers received (for the probe).
    pub reads: u64,
    pub split: Split,
    pub thread: Option<OracleThread>,
    /// The thread sliding out.
    pub closing: Option<OracleThread>,
    motion: Motion,
    pub thread_progress: f32,
    /// The overview keeps its place while a thread covers it.
    pub scroll: ScrollHandle,
}

impl Default for Overview {
    fn default() -> Self {
        Self {
            read: None,
            error: None,
            refresh: model::Refresh::default(),
            stale: true,
            reads: 0,
            split: Split::default(),
            thread: None,
            closing: None,
            motion: Motion::new(false),
            thread_progress: 0.,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Overview {
    pub(crate) fn loading(&self) -> bool {
        self.refresh.in_flight()
    }

    /// Everything waiting on the person (zero before the first answer).
    pub(crate) fn attention(&self) -> usize {
        self.read.as_ref().map_or(0, model::Overview::attention)
    }
}

impl Workspace {
    /// Oracle's hidden pane carries a dot while anything waits on the person.
    pub(crate) fn oracle_needs_you(&self) -> bool {
        if self.attention_supported() {
            return self.home.attention.needs_you() > 0;
        }
        self.home.overview.attention() > 0
    }
}

impl Workspace {
    pub(crate) fn overview_supported(&self) -> bool {
        self.home_enabled()
            && !self.classic
            && match &self.runtime {
                Some(runtime) => runtime
                    .capabilities
                    .iter()
                    .any(|cap| cap == model::CAPABILITY),
                None => self.home.offered.overview,
            }
    }

    /// Before the connection's runtime and features are cleared: Oracle's view stays as it is
    /// until the next gateway answers.
    pub(super) fn hold_oracle(&mut self) {
        if let Some(runtime) = &self.runtime {
            self.home.offered = crate::workspace::home::Offered {
                conclave: self.home.offered.conclave,
                overview: runtime
                    .capabilities
                    .iter()
                    .any(|cap| cap == model::CAPABILITY),
                attention: self
                    .gateway_features
                    .contains(hermes_desktop_gpui::oracle_attention::FEATURE),
            };
        }
    }

    /// Oracle's own tile, where it covers the chats instead of being tiled among them. Like the
    /// project view's chats, it is in `tabs` and never in the layout.
    pub(crate) fn oracle_key(&self) -> Option<u64> {
        self.home
            .saved
            .key
            .filter(|_| self.overview_supported())
            .filter(|key| self.tabs.iter().any(|tile| tile.key == *key))
    }

    /// Oracle covers the stage whenever its chat is the active one. The chats underneath keep
    /// their tiles, streams and drafts, and show again when another chat is picked.
    pub(crate) fn oracle_view(&self) -> bool {
        self.overview_supported()
            && self.opened_chat
            && matches!(self.boot, Boot::Ready | Boot::Reconnecting | Boot::Offline)
            && self.is_home(self.stage_tile())
    }

    /// The Oracle tile's key while a thread in its pane holds the keys: the stage keeps
    /// showing Oracle, as the project view keeps showing its Project Manager.
    pub(super) fn oracle_stage_key(&self) -> Option<u64> {
        let host = self.boards.shown?;
        if self.boards.open || self.home.overview.thread.is_none() || self.active != host {
            return None;
        }
        self.home
            .saved
            .key
            .filter(|key| self.tabs.iter().any(|tile| tile.key == *key))
    }

    // --- reading -----------------------------------------------------------------------------

    pub(crate) fn read_overview(&mut self, cx: &mut Context<Self>) {
        // The attention panel takes the overview's place where the gateway has it.
        if !self.overview_supported() || self.attention_supported() || self.boot != Boot::Ready {
            return;
        }
        self.home.overview.stale = false;
        if !self.home.overview.refresh.request() {
            return;
        }
        if !self.call(
            Operation::Board(BoardOp::Overview),
            model::ReadOverview {},
            cx,
        ) {
            self.home.overview.refresh.reset();
            self.home.overview.error = Some("Offline".into());
        }
    }

    pub(super) fn finish_overview(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let overview = &mut self.home.overview;
        match reply.decode::<model::ReadOverview>() {
            Ok(read) => {
                overview.read = Some(read.cleaned());
                overview.error = None;
                overview.reads += 1;
            }
            Err(reason) => overview.error = Some(board_model::short(&reason)),
        }
        if overview.refresh.finished() {
            self.read_overview(cx);
        }
        cx.notify();
    }

    /// `session.updated {overview_changed}` on Oracle's conversation: read now if it shows,
    /// else when it next does.
    pub(super) fn overview_changed(&mut self, cx: &mut Context<Self>) {
        if self.oracle_view() {
            self.read_overview(cx);
        } else {
            self.home.overview.stale = true;
        }
    }

    pub(crate) fn retry_overview(&mut self, cx: &mut Context<Self>) {
        self.home.overview.error = None;
        self.read_overview(cx);
        cx.notify();
    }

    /// A (re)connected gateway: the overview is read again when Oracle shows.
    pub(crate) fn oracle_connected(&mut self, cx: &mut Context<Self>) {
        self.home.overview.refresh.reset();
        self.home.overview.stale = true;
        if self.oracle_view() {
            self.read_overview(cx);
        }
        self.attention_connected(cx);
    }

    pub(super) fn oracle_disconnected(&mut self, cx: &mut Context<Self>) {
        self.home.overview.refresh.reset();
        self.home.overview.stale = true;
        self.attention_disconnected(cx);
    }

    // --- a thread in the pane ------------------------------------------------------------------

    /// Open a thread in Oracle's pane, the overview kept underneath. Outside Oracle's view it
    /// opens as an ordinary chat.
    pub(crate) fn open_oracle_thread(
        &mut self,
        session: String,
        title: String,
        context: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.oracle_view() {
            self.open_stored(session, title, window, cx);
            return;
        }
        self.reveal_pane(Pane::Oracle, cx);
        let same = self
            .home
            .overview
            .thread
            .as_ref()
            .is_some_and(|open| open.session == session);
        if !same {
            self.home.overview.thread = Some(OracleThread {
                session: session.clone(),
                title: title.clone(),
                context,
            });
            self.home.overview.closing = None;
            if !self.home.overview.motion.open() {
                self.home.overview.motion.set(
                    true,
                    Instant::now(),
                    !crate::shell_widgets::reduced_motion(),
                );
            }
            // Reading its chat is reading it, as anywhere.
            if self.boards.mark_session_read(&session) {
                self.schedule_save(cx);
            }
            self.board_show_session(session, title, cx);
        }
        if let Some((key, focus)) = self
            .boards
            .shown
            .and_then(|key| self.tile_ref(key))
            .map(|tile| (tile.key, tile.draft.read(cx).focus.clone()))
        {
            self.active = key;
            self.focus_board_next_frame(focus, window, cx);
        }
        cx.notify();
    }

    /// Back to the overview. The thread's unsent words are parked for its chat; the keys go
    /// back to Oracle.
    pub(crate) fn close_oracle_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.home.overview.thread.take() else {
            return;
        };
        self.oracle_unshow(cx);
        self.home.overview.motion.set(
            false,
            Instant::now(),
            !crate::shell_widgets::reduced_motion(),
        );
        self.home.overview.closing = Some(thread);
        if let Some(tile) = self.home.saved.key.and_then(|key| self.tile_ref(key)) {
            let focus = tile.draft.read(cx).focus.clone();
            self.focus_board_next_frame(focus, window, cx);
        }
        cx.notify();
    }

    /// Something else takes the stage (another chat, a project): the thread goes without a
    /// slide, and the overview is what Oracle shows next time.
    pub(super) fn release_oracle_thread(&mut self, cx: &mut Context<Self>) {
        let overview = &mut self.home.overview;
        overview.closing = None;
        overview.motion = Motion::new(false);
        overview.thread_progress = 0.;
        if overview.thread.take().is_some() {
            self.oracle_unshow(cx);
        }
    }

    fn oracle_unshow(&mut self, cx: &mut Context<Self>) {
        if !self.boards.open && self.boards.panel.is_none() {
            self.board_unshow_tile(cx);
        }
        if let Some(key) = self
            .home
            .saved
            .key
            .filter(|key| self.tabs.iter().any(|tile| tile.key == *key))
        {
            self.active = key;
        }
    }

    /// Escape in Oracle's view: a thread in the pane closes first.
    pub(crate) fn oracle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.boards.open || self.home.overview.thread.is_none() || !self.oracle_view() {
            return false;
        }
        self.close_oracle_thread(window, cx);
        true
    }

    /// A project from the overview or a note: its view, the Project Manager beside its board.
    pub(crate) fn open_oracle_project(
        &mut self,
        project: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.release_oracle_thread(cx);
        self.open_board(project, window, cx);
    }

    // --- per frame -------------------------------------------------------------------------

    /// Before layout: the thread slides; a stale overview is read once Oracle shows.
    pub(super) fn advance_oracle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let overview = &mut self.home.overview;
        overview.thread_progress = overview.motion.progress(now);
        if overview.motion.moving(now) {
            window.request_animation_frame();
        } else {
            overview.motion.settle(now);
            if overview.thread.is_none() {
                overview.closing = None;
            }
        }
        if self.attention_supported() {
            // The attention panel takes the overview's place: only its feed is read.
            self.advance_attention(cx);
        } else if self.home.overview.stale && self.oracle_view() && self.boot == Boot::Ready {
            self.read_overview(cx);
        }
    }

    pub(crate) fn oracle_observation(&self) -> serde_json::Value {
        let overview = &self.home.overview;
        let split = &overview.split;
        let read = overview.read.as_ref();
        let needs: Vec<serde_json::Value> = read
            .map(model::needs_you)
            .unwrap_or_default()
            .into_iter()
            .map(|item| match item {
                model::NeedItem::Card(card) => serde_json::json!({
                    "key": card.key, "title": card.title, "detail": card.detail,
                    "session": card.session, "stalled": card.stalled,
                    "project": match card.origin {
                        model::Origin::Project { name, .. } => Some(name),
                        model::Origin::Oracle => None,
                    },
                }),
                model::NeedItem::More { project, count, .. } => {
                    serde_json::json!({"more": project, "count": count})
                }
            })
            .collect();
        let working: Vec<serde_json::Value> = read
            .map(model::working)
            .unwrap_or_default()
            .into_iter()
            .map(|item| match item {
                model::WorkItem::Thread {
                    session,
                    title,
                    step,
                } => serde_json::json!({"session": session, "title": title, "step": step}),
                model::WorkItem::Project { id, name, counts } => serde_json::json!({
                    "project": id, "name": name, "running": counts.running}),
            })
            .collect();
        let projects: Vec<serde_json::Value> = read
            .map(|read| {
                read.projects
                    .iter()
                    .map(|project| {
                        serde_json::json!({
                            "id": project.id, "name": project.name,
                            "chips": project.counts.chips().iter()
                                .map(|(chip, count)| serde_json::json!([chip.id(), count]))
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut state = serde_json::json!({
            "supported": self.overview_supported(),
            "view": self.oracle_view(),
            "loaded": read.is_some(),
            "loading": overview.loading(),
            "reads": overview.reads,
            "error": overview.error,
            "attention": overview.attention(),
            "dot": !split.wanted() && split.progress == 0. && self.oracle_needs_you(),
            "needs": needs,
            "working": working,
            "projects": projects,
            "thread": overview.thread.as_ref().map(|thread| serde_json::json!({
                "session": thread.session, "title": thread.title, "context": thread.context,
                "tile": self.boards.shown,
            })),
            "threadProgress": overview.thread_progress,
            "panel": self.attention_observation(),
            "stageKey": self.stage_key(),
            "homeKey": self.home.saved.key,
        });
        if let (Some(state), serde_json::Value::Object(fields)) =
            (state.as_object_mut(), split.observation())
        {
            state.extend(fields);
        }
        state
    }
}
