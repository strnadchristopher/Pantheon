//! Project boards: request plumbing, the panel's chat, and how the board sets
//! the workspace aside and puts it back. The board slides over the sessions
//! without changing them; its panel shows one real chat at a time. Drawing
//! lives in `project_board_ui.rs`, the pure model in
//! `hermes_desktop_gpui::project_board`.
use super::{Boot, Operation, Tile, Workspace};
use crate::editor::Editor;
use gpui::{
    AppContext, Bounds, Context, Entity, FocusHandle, Pixels, Point, ScrollHandle, Size, Window,
};
use hermes_desktop_gpui::{
    card_motion::{self, CardMotion},
    gateway::Reply,
    model_catalog::ModelChoice,
    project_board::{
        self as model, Action, Begin, Board, BoardSettings, Delete, Memory, PrMode, SavedDraft,
        Status,
    },
    sidebar_motion::Motion,
    workspace_lifecycle::OverlayAction,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

/// Typing pauses this long before the text goes to the gateway.
const SAVE_AFTER: Duration = Duration::from_millis(450);
/// How often boards that are not on screen are read for their unread marks.
const BOARD_SWEEP: Duration = Duration::from_secs(60);
/// Settings fields save a moment after typing stops.
const FIELDS_AFTER: Duration = Duration::from_millis(700);
/// A press that travels this far is a drag, not a click.
const DRAG_SLOP: f32 = 4.;
/// A click this soon after a drop belongs to the drop.
pub(super) const CLICK_AFTER_DROP: Duration = Duration::from_millis(300);

pub(crate) enum BoardOp {
    List {
        project: String,
        epoch: u64,
    },
    Save {
        project: String,
        id: String,
    },
    Act {
        project: String,
        id: String,
        token: u64,
    },
    Settings {
        project: Option<String>,
    },
    Configure {
        project: Option<String>,
        token: u64,
    },
    Delete {
        project: String,
        id: String,
    },
    Attach {
        project: String,
        id: String,
    },
    Detach {
        project: String,
        id: String,
    },
    /// `projects.manager.resolve` for the project view.
    Manager {
        project: String,
        token: u64,
    },
    /// `home.overview` for Oracle's pane.
    Overview,
}

/// The right-click menu on a card: Delete on To Do, Mark done on Needs You.
pub(crate) struct CardMenu {
    pub card: String,
    pub position: Point<Pixels>,
    /// A Needs You card: the menu offers Mark done instead of Delete.
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Panel {
    pub project: String,
    pub card: String,
}

/// The workspace as the board found it.
struct SavedView {
    active: u64,
    back: Vec<u64>,
    forward: Vec<u64>,
    focus: Option<FocusHandle>,
}

pub(crate) struct Press {
    card: String,
    from: Status,
    origin: Point<Pixels>,
    offset: Point<Pixels>,
    size: Size<Pixels>,
}

pub(crate) struct Drag {
    pub card: String,
    pub from: Status,
    pub pointer: Point<Pixels>,
    pub offset: Point<Pixels>,
    pub size: Size<Pixels>,
    pub over: Option<Status>,
    /// Over a chat composer the board shows: let go, the card's reference goes in there.
    pub composer: Option<u64>,
}

/// A merge the person is looking at: exactly what they confirm is what is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergeConfirm {
    pub card: String,
    pub repo: String,
    pub number: i64,
    pub base: String,
    pub head_sha: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Load<T> {
    pub(crate) fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }
}

/// Where keyboard focus goes on the next frame.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FocusNext {
    Body,
    Draft,
    Card(String),
    Board,
    /// The Project Manager's composer.
    Manager,
}

/// Settings → a project's repository and base branch fields.
pub(crate) struct Fields {
    pub project: String,
    pub repo: Entity<Editor>,
    pub branch: Entity<Editor>,
    /// The command the agent is told to run before a pull request.
    pub quick_check: Entity<Editor>,
    /// The fields hold the gateway's values (or the person's edits).
    filled: bool,
    token: u64,
}

/// One settings change on its way: what to show again if it is refused.
struct Configuring {
    token: u64,
    previous: Option<BoardSettings>,
}

/// A chat to open in the project view once its board has been read.
#[derive(Clone, Debug)]
pub(crate) struct ChatToOpen {
    pub project: String,
    pub card: Option<String>,
    pub session: Option<String>,
    pub title: String,
}

pub(crate) struct Boards {
    pub open: bool,
    pub project: Option<String>,
    pub boards: BTreeMap<String, Board>,
    /// Unsent text from before a restart, for boards not read yet.
    restore: Vec<SavedDraft>,
    pub menu_open: bool,
    motion: Motion,
    pub progress: f32,
    pub moving: bool,
    pub panel: Option<Panel>,
    /// The panel that is sliding out.
    pub closing: Option<Panel>,
    panel_motion: Motion,
    pub panel_progress: f32,
    pub picker: bool,
    pub(super) project_picker: super::project_picker::ProjectPicker,
    /// The chat the project view was opened for, until its board says which card it is.
    chat_next: Option<ChatToOpen>,
    listing: Option<String>,
    relist: bool,
    /// The To Do editor and the card it edits.
    pub body: Option<(Panel, Entity<Editor>)>,
    save_token: u64,
    token: u64,
    saved: Option<SavedView>,
    /// The panel's own chat tile: in `tabs`, never in the layout.
    pub tile: Option<u64>,
    /// Panel tiles whose parked draft was listed in the sidebar before the board
    /// took it: parked again, it is listed again.
    listed: Vec<u64>,
    /// Earlier panel tiles still holding attachments or waiting to park.
    pub(super) retired: Vec<u64>,
    /// The tile the panel shows: its own, or a workspace tile already showing that chat.
    pub shown: Option<u64>,
    pub press: Option<Press>,
    pub drag: Option<Drag>,
    dropped_at: Option<Instant>,
    /// Each lane's drop target as last painted.
    pub column_bounds: Rc<RefCell<Vec<(Status, Bounds<Pixels>)>>>,
    pub card_bounds: Rc<RefCell<BTreeMap<String, Bounds<Pixels>>>>,
    /// Chat composers as last painted: a held card can drop a reference on one the board shows.
    pub composer_bounds: Rc<RefCell<Vec<(u64, Bounds<Pixels>)>>>,
    /// Cards travelling between slots, rising in and fading out.
    pub card_motion: Rc<RefCell<CardMotion>>,
    /// The lanes as last painted: a card travelling between them is clipped to them.
    pub lanes_clip: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub scroll: ScrollHandle,
    pub focus: Option<FocusHandle>,
    pub picker_focus: Option<FocusHandle>,
    pub card_focus: BTreeMap<String, FocusHandle>,
    focused_card: Option<String>,
    focus_next: Option<FocusNext>,
    pub confirm: Option<MergeConfirm>,
    pub card_menu: Option<CardMenu>,
    pub card_menu_focus: Option<FocusHandle>,
    pub global: Load<BoardSettings>,
    pub settings: BTreeMap<String, Load<BoardSettings>>,
    /// A refused settings change, by project ("" for the global default).
    pub settings_note: BTreeMap<String, String>,
    configuring: BTreeMap<String, Configuring>,
    pub fields: Option<Fields>,
    /// The composer at the bottom: each send is a new task, straight to Triage.
    pub composer: Option<Entity<Editor>>,
    /// The composer's model; `None` lets triage route it.
    pub composer_model: Option<ModelChoice>,
    pub composer_menu: bool,
    composer_menu_closed: Option<Instant>,
    /// Files in the composer, and new tasks' files on their way up.
    pub files: super::board_files::BoardFiles,
    /// Model picks waiting for their task's Start, by card id.
    picks: BTreeMap<String, ModelChoice>,
    /// The last background read of boards not on screen (see `board_poll`).
    swept_at: Option<Instant>,
    /// Merge all: the open PRs the person confirmed, merged one at a time.
    pub merge_all: Option<MergeAll>,
    /// The project view's conversation and pane (`project-manager-v1`).
    pub pm: super::manager::Manager,
}

/// Merge all, after its one confirmation: each card is merged at the head and base the
/// person saw, one after another; the first refusal stops the rest.
#[derive(Clone, Debug)]
pub(crate) struct MergeAll {
    /// The board it was confirmed on; switching boards never redirects it.
    pub project: String,
    /// Confirmed but not sent: (card id, revision, expected head, expected base).
    pub queue: Vec<(String, i64, String, String)>,
    pub confirmed: bool,
    pub merged: usize,
    pub stopped: Option<String>,
    /// The merge on its way: (card id, token).
    pub current: Option<(String, u64)>,
    /// Open PRs left out because GitHub says they can't merge yet.
    pub skipped: usize,
}

#[test]
fn finished_batch_only_blocks_its_own_board() {
    let mut boards = Boards::new();
    boards.project = Some("other".into());
    boards.merge_all = Some(MergeAll {
        project: "source".into(),
        queue: Vec::new(),
        confirmed: true,
        merged: 1,
        stopped: None,
        current: Some(("pending".into(), 2)),
        skipped: 0,
    });
    assert!(!boards.can_begin_merge_all());
    boards.merge_all.as_mut().unwrap().current = None;
    assert!(boards.can_begin_merge_all());
    boards.project = Some("source".into());
    assert!(!boards.can_begin_merge_all());
}

impl Boards {
    pub(crate) fn can_begin_merge_all(&self) -> bool {
        self.merge_all.as_ref().is_none_or(|batch| {
            batch.confirmed
                && batch.current.is_none()
                && batch.queue.is_empty()
                && self.project.as_deref() != Some(batch.project.as_str())
        })
    }

    pub(crate) fn new() -> Self {
        Self {
            open: false,
            project: None,
            boards: BTreeMap::new(),
            restore: Vec::new(),
            menu_open: false,
            motion: Motion::new(false),
            progress: 0.,
            moving: false,
            panel: None,
            closing: None,
            panel_motion: Motion::new(false),
            panel_progress: 0.,
            picker: false,
            project_picker: Default::default(),
            listing: None,
            relist: false,
            body: None,
            save_token: 0,
            token: 0,
            saved: None,
            tile: None,
            listed: Vec::new(),
            retired: Vec::new(),
            shown: None,
            press: None,
            drag: None,
            dropped_at: None,
            column_bounds: Rc::default(),
            card_bounds: Rc::default(),
            composer_bounds: Rc::default(),
            card_motion: Rc::default(),
            lanes_clip: Rc::default(),
            scroll: ScrollHandle::new(),
            focus: None,
            picker_focus: None,
            card_focus: BTreeMap::new(),
            focused_card: None,
            focus_next: None,
            chat_next: None,
            confirm: None,
            card_menu: None,
            card_menu_focus: None,
            global: Load::Idle,
            settings: BTreeMap::new(),
            settings_note: BTreeMap::new(),
            configuring: BTreeMap::new(),
            fields: None,
            composer: None,
            composer_model: None,
            composer_menu: false,
            composer_menu_closed: None,
            files: Default::default(),
            picks: BTreeMap::new(),
            swept_at: None,
            merge_all: None,
            pm: Default::default(),
        }
    }

    /// The Project Manager's composer takes the keys on the next frame.
    pub(super) fn focus_manager(&mut self) {
        self.focus_next = Some(FocusNext::Manager);
    }

    fn next_token(&mut self) -> u64 {
        self.token += 1;
        self.token
    }

    pub(super) fn board(&mut self, project: &str) -> &mut Board {
        if !self.boards.contains_key(project) {
            let mut board = Board::default();
            let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.restore)
                .into_iter()
                .partition(|draft| draft.project_id == project);
            self.restore = rest;
            for draft in mine {
                board.restore(draft);
            }
            self.boards.insert(project.to_owned(), board);
        }
        self.boards.get_mut(project).expect("inserted")
    }

    pub(crate) fn current(&self) -> Option<(&str, &Board)> {
        let project = self.project.as_deref()?;
        Some((project, self.boards.get(project)?))
    }

    /// A press outside the composer's model menu closed it.
    pub(crate) fn close_composer_menu(&mut self) {
        if std::mem::take(&mut self.composer_menu) {
            self.composer_menu_closed = Some(Instant::now());
        }
    }

    /// The model pill's own click that follows a press which just closed its menu.
    pub(crate) fn composer_menu_just_closed(&self) -> bool {
        self.composer_menu_closed
            .is_some_and(|at| at.elapsed() < CLICK_AFTER_DROP)
    }

    /// A click this soon after a drag ended is the drop, not a click.
    pub(crate) fn just_dropped(&self) -> bool {
        self.drag.is_some()
            || self
                .dropped_at
                .is_some_and(|at| at.elapsed() < CLICK_AFTER_DROP)
    }

    /// What survives a restart.
    pub(crate) fn memory(&self) -> Memory {
        let mut drafts: Vec<SavedDraft> = self
            .boards
            .iter()
            .flat_map(|(project, board)| board.saved_drafts(project))
            .chain(self.restore.iter().cloned())
            .collect();
        drafts.truncate(model::SAVED_DRAFTS);
        let mut seen = BTreeMap::new();
        let mut unread = BTreeMap::new();
        for (project, board) in &self.boards {
            let (statuses, news) = board.seen_state();
            if !statuses.is_empty() {
                seen.insert(project.clone(), statuses);
            }
            if !news.is_empty() {
                unread.insert(project.clone(), news);
            }
        }
        Memory {
            menu_open: self.menu_open,
            project: self.project.clone(),
            drafts,
            seen,
            unread,
            pane_permille: self.pm.split.permille,
            pane_hidden: self.pm.split.hidden,
        }
    }

    pub(crate) fn remember(&mut self, memory: Memory) {
        self.menu_open = memory.menu_open;
        self.project = memory.project;
        self.pm
            .split
            .remember(memory.pane_permille, memory.pane_hidden);
        self.restore = memory
            .drafts
            .into_iter()
            .filter(|draft| draft.body.len() <= model::BODY_LIMIT)
            .take(model::SAVED_DRAFTS)
            .collect();
        let mut unread = memory.unread;
        for (project, statuses) in memory.seen {
            let news = unread.remove(&project).unwrap_or_default();
            self.board(&project).restore_seen(statuses, news);
        }
    }

    /// Unread cards on one project's board (zero for a board never read here).
    pub(crate) fn unread_in(&self, project: &str) -> usize {
        self.boards.get(project).map_or(0, Board::unread_count)
    }

    pub(crate) fn unread_total(&self) -> usize {
        self.boards.values().map(Board::unread_count).sum()
    }

    /// The person opened `session`'s chat: the cards it runs, on any board, are read.
    pub(crate) fn mark_session_read(&mut self, session: &str) -> bool {
        self.boards
            .values_mut()
            .fold(false, |any, board| board.mark_session_read(session) || any)
    }

    /// Every chat parked in To Do on a board this window has read.
    pub(crate) fn shelved(&self, session_id: &str) -> bool {
        self.boards
            .values()
            .any(|board| board.shelved_sessions().any(|id| id == session_id))
    }
}

impl Workspace {
    /// Older gateways have no `projects.board.delete`: they get no Delete.
    pub(crate) fn board_delete_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|cap| cap == "project-board-delete-v1")
        })
    }

    pub(crate) fn board_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|cap| cap == "project-board-v1")
        })
    }

    pub(crate) fn board_open(&self) -> bool {
        self.boards.open
    }

    /// The board covers the sessions entirely and has stopped moving: the
    /// sessions underneath need not be drawn.
    pub(crate) fn board_covers(&self) -> bool {
        self.board_supported()
            && self.boards.open
            && !self.boards.moving
            && self.boards.progress >= 1.
    }

    pub(crate) fn is_board_tile(&self, key: u64) -> bool {
        self.boards.tile == Some(key)
            || self.boards.pm.tile == Some(key)
            || self.boards.retired.contains(&key)
    }

    /// The tiles the layout arranges: the board's own chat is never one, nor is Oracle.
    pub(super) fn layout_tiles(&self) -> impl Iterator<Item = &Tile> {
        let oracle = self.oracle_key();
        self.tabs
            .iter()
            .filter(move |tile| !self.is_board_tile(tile.key) && oracle != Some(tile.key))
    }

    pub(crate) fn layout_count(&self) -> usize {
        self.layout_tiles().count()
    }

    pub(super) fn claim_retired_tile(&mut self, key: u64) {
        self.boards.retired.retain(|other| *other != key);
        self.boards.listed.retain(|other| *other != key);
    }

    pub(crate) fn layout_keys(&self) -> Vec<u64> {
        self.layout_tiles().map(|tile| tile.key).collect()
    }

    /// The tile the sessions area shows. While the board's own chat is the
    /// active tile, the sessions keep showing what the board set aside.
    pub(crate) fn stage_key(&self) -> u64 {
        // A thread in Oracle's pane holds the keys; the stage keeps showing Oracle.
        if let Some(key) = self.oracle_stage_key() {
            return key;
        }
        if self.is_board_tile(self.active)
            || (self.boards.open && self.boards.shown == Some(self.active))
        {
            if let Some(saved) = &self.boards.saved
                && self
                    .tabs
                    .iter()
                    .any(|tile| tile.key == saved.active && !self.is_board_tile(tile.key))
            {
                return saved.active;
            }
            if let Some(key) = self.layout_keys().first() {
                return *key;
            }
        }
        self.active
    }

    pub(crate) fn stage_tile(&self) -> &Tile {
        let key = self.stage_key();
        self.tabs
            .iter()
            .find(|tile| tile.key == key)
            .unwrap_or_else(|| self.tile())
    }

    /// The active tile the saved workspace records.
    pub(super) fn persisted_active(&self) -> u64 {
        if self.boards.open || self.is_board_tile(self.active) {
            self.stage_key()
        } else {
            self.active
        }
    }

    // --- opening and closing ---------------------------------------------------

    pub(crate) fn toggle_projects_menu(&mut self, cx: &mut Context<Self>) {
        self.boards.menu_open = !self.boards.menu_open;
        if self.boards.menu_open {
            self.load_projects(cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Slide the board over the sessions, showing `project`. The sessions,
    /// tiles, streams and drafts underneath are left exactly as they are.
    pub(crate) fn open_board(
        &mut self,
        project: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.board_supported()
            || self.boot != Boot::Ready
            || self.classic
            || self.pantheon.project(&project).is_none()
        {
            return;
        }
        if self.current_overlay().is_some() {
            self.dismiss(window, cx);
        }
        if self.sidebar_sheet_open() {
            self.transition_overlay(OverlayAction::DismissSidebarSheet);
        }
        // The board's thread host is the project's now; Oracle's pane goes back to its overview.
        self.release_oracle_thread(cx);
        if !self.boards.open {
            self.boards.saved = Some(SavedView {
                active: self.active,
                back: self.route_back.clone(),
                forward: self.route_forward.clone(),
                focus: window.focused(cx),
            });
            self.boards.open = true;
            self.boards.motion.set(
                true,
                Instant::now(),
                !crate::shell_widgets::reduced_motion(),
            );
        }
        if self.boards.project.as_deref() != Some(project.as_str()) {
            self.close_board_panel(window, cx);
            // Each project has its own Project Manager.
            self.drop_manager_tile(cx);
            self.boards.pm.switch_project();
            self.boards.scroll = ScrollHandle::new();
            self.boards.project = Some(project.clone());
            // An unconfirmed Merge all belonged to the board the person was looking at.
            if self
                .boards
                .merge_all
                .as_ref()
                .is_some_and(|all| !all.confirmed)
            {
                self.boards.merge_all = None;
            }
        }
        self.boards.picker = false;
        self.boards.confirm = None;
        self.boards.card_menu = None;
        self.boards.board(&project);
        self.list_board(cx);
        self.read_board_settings(Some(project), cx);
        self.boards.focus_next = Some(FocusNext::Board);
        if self.manager_supported() {
            // The project view: its Project Manager conversation, with the board beside it.
            self.resolve_manager(cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// Open a project with one of its chats showing. False if the project cannot be shown here.
    pub(crate) fn open_project_chat(
        &mut self,
        project: String,
        chat: Option<ChatToOpen>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_board(project.clone(), window, cx);
        if !self.boards.open || self.boards.project.as_deref() != Some(project.as_str()) {
            return false;
        }
        self.boards.chat_next = chat;
        self.advance_chat_next(window, cx);
        true
    }

    /// Open the waiting chat as soon as the board shows its card. A finished read without the
    /// card (its task was dismissed) goes back and opens the chat where it was asked for.
    fn advance_chat_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.boards.chat_next.clone() else {
            return;
        };
        if self.boards.project.as_deref() != Some(chat.project.as_str()) {
            self.boards.chat_next = None;
            return;
        }
        let found = self.boards.current().and_then(|(project, board)| {
            let views = board.views(project);
            views
                .iter()
                .find(|view| chat.card.as_deref() == Some(view.card.id.as_str()))
                .or_else(|| {
                    views
                        .iter()
                        .find(|view| chat.session.is_some() && view.card.session_id == chat.session)
                })
                .map(|view| view.card.id.clone())
        });
        if let Some(id) = found {
            self.boards.chat_next = None;
            self.open_board_card(id, window, cx);
        } else if self.boards.listing.is_none() && self.boot == Boot::Ready {
            self.boards.chat_next = None;
            if let Some(session) = chat.session {
                let name = self
                    .pantheon
                    .project(&chat.project)
                    .map(|project| project.name.clone())
                    .unwrap_or_default();
                self.close_board(window, cx);
                self.open_oracle_thread(session, chat.title, name, window, cx);
            }
        }
    }

    /// Slide the board away and put the workspace back as it was: the active
    /// chat, the back/forward history and where the keyboard was.
    pub(crate) fn close_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.boards.open {
            return;
        }
        self.close_board_panel(window, cx);
        self.drop_manager_tile(cx);
        self.boards.pm.split.leave();
        self.boards.closing = None;
        self.boards.panel_motion = Motion::new(false);
        self.boards.panel_progress = 0.;
        self.boards.open = false;
        self.boards.picker = false;
        self.boards.confirm = None;
        self.boards.card_menu = None;
        self.boards.press = None;
        self.boards.drag = None;
        self.boards.focus_next = None;
        self.boards.chat_next = None;
        self.boards.motion.set(
            false,
            Instant::now(),
            !crate::shell_widgets::reduced_motion(),
        );
        let saved = self.boards.saved.take();
        let exists = |app: &Self, key: u64| {
            app.tabs.iter().any(|tile| tile.key == key) && !app.is_board_tile(key)
        };
        if let Some(saved) = saved {
            if exists(self, saved.active) {
                self.active = saved.active;
            }
            self.route_back = saved
                .back
                .into_iter()
                .filter(|key| exists(self, *key))
                .collect();
            self.route_forward = saved
                .forward
                .into_iter()
                .filter(|key| exists(self, *key))
                .collect();
            let focus = saved.focus.unwrap_or_else(|| self.focus.clone());
            self.focus_board_next_frame(focus, window, cx);
        }
        self.settle_active();
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn focus_board_next_frame(
        &self,
        focus: FocusHandle,
        window: &mut Window,
        cx: &Context<Self>,
    ) {
        let workspace = cx.entity().downgrade();
        let generation = self.connection;
        window.on_next_frame(move |window, cx| {
            if workspace
                .upgrade()
                .is_some_and(|app| app.read(cx).connection == generation)
            {
                focus.focus(window);
            }
        });
    }

    /// Keep the current panel or layout tile active if it still exists.
    fn settle_active(&mut self) {
        if self.tabs.iter().any(|tile| {
            tile.key == self.active
                && (!self.is_board_tile(tile.key)
                    || self.boards.shown == Some(tile.key)
                    || self.manager_key() == Some(tile.key))
        }) {
            return;
        }
        let keys = self.layout_keys();
        if let Some(key) = self
            .boards
            .saved
            .as_ref()
            .map(|saved| saved.active)
            .filter(|key| keys.contains(key) || self.oracle_key() == Some(*key))
            .or_else(|| keys.first().copied())
            .or_else(|| self.oracle_key())
        {
            self.active = key;
        }
    }

    // --- the panel ---------------------------------------------------------------

    /// Show one card in the panel: its text (To Do) or its real chat.
    pub(crate) fn open_board_card(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        let panel = Panel {
            project: project.clone(),
            card: id.clone(),
        };
        // Opening a card is reading it: its unread mark (and the project's) goes.
        if self.boards.board(&project).mark_read(&id) {
            self.schedule_save(cx);
        }
        // The project view opens a thread in its pane, so the pane comes into view.
        if self.manager_view() {
            self.reveal_pane(super::manager::Pane::Project, cx);
        }
        if self.boards.panel.as_ref() == Some(&panel) {
            self.focus_board_panel();
            cx.notify();
            return;
        }
        self.flush_board_body(cx);
        if let Some(previous) = self.boards.panel.replace(panel) {
            self.boards.board(&previous.project).release(&previous.card);
        }
        self.boards.closing = None;
        self.boards.confirm = None;
        self.boards.picker = false;
        self.boards.card_menu = None;
        if !self.boards.panel_motion.open() {
            self.boards.panel_motion.set(
                true,
                Instant::now(),
                !crate::shell_widgets::reduced_motion(),
            );
        }
        self.sync_board_panel(cx);
        self.focus_board_panel();
        let _ = window;
        cx.notify();
    }

    pub(super) fn focus_board_panel(&mut self) {
        self.boards.focus_next = Some(if self.boards.body.is_some() {
            FocusNext::Body
        } else if self.boards.shown.is_some() {
            FocusNext::Draft
        } else {
            FocusNext::Board
        });
    }

    /// A new To Do item at the top of To Do, open in the panel.
    /// Close the panel. Its text and chat draft are kept; the card keeps focus.
    pub(crate) fn close_board_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.boards.panel.take() else {
            return;
        };
        self.flush_board_body(cx);
        self.boards.body = None;
        self.boards.confirm = None;
        self.boards.board(&panel.project).release(&panel.card);
        self.board_unshow_tile(cx);
        self.boards.panel_motion.set(
            false,
            Instant::now(),
            !crate::shell_widgets::reduced_motion(),
        );
        let gone = self
            .boards
            .boards
            .get(&panel.project)
            .and_then(|board| board.view(&panel.project, &panel.card))
            .is_none();
        self.boards.focus_next = Some(if gone {
            FocusNext::Board
        } else {
            FocusNext::Card(panel.card.clone())
        });
        self.boards.closing = Some(panel);
        let _ = window;
        cx.notify();
    }

    /// Fit the panel to its card as it is now: To Do text, the chat, or waiting
    /// for the routing agent to start one.
    fn sync_board_panel(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.boards.panel.clone() else {
            return;
        };
        let view = self
            .boards
            .boards
            .get(&panel.project)
            .and_then(|board| board.view(&panel.project, &panel.card));
        let Some(view) = view else {
            // The card left the board.
            self.boards.panel = None;
            self.boards.body = None;
            self.board_unshow_tile(cx);
            self.boards.panel_motion.set(
                false,
                Instant::now(),
                !crate::shell_widgets::reduced_motion(),
            );
            return;
        };
        let starting = view.pending == Some(Action::Triage);
        if view.local || (view.status == Status::Todo && !starting) {
            self.board_unshow_tile(cx);
            let current = self
                .boards
                .body
                .as_ref()
                .is_some_and(|(open, _)| *open == panel);
            if !current {
                self.open_board_body(panel, cx);
            } else if let Some((_, editor)) = &self.boards.body {
                // Clean text follows the gateway; the person's edits stay as typed.
                let body = self
                    .boards
                    .boards
                    .get(&panel.project)
                    .and_then(|board| board.body(&panel.card))
                    .unwrap_or_default();
                let editor = editor.clone();
                if editor.read(cx).text != body && !editor.read(cx).is_composing() {
                    let typed = self
                        .boards
                        .boards
                        .get(&panel.project)
                        .is_some_and(|board| board.dirty_ids().contains(&panel.card));
                    if !typed {
                        editor.update(cx, |editor, cx| editor.set_text(body, cx));
                    }
                }
            }
            return;
        }
        self.flush_board_body(cx);
        self.boards.body = None;
        match view.card.session_id.clone() {
            Some(sid) => self.board_show_session(sid, view.title, cx),
            None => self.board_unshow_tile(cx),
        }
    }

    fn open_board_body(&mut self, panel: Panel, cx: &mut Context<Self>) {
        let text = self
            .boards
            .board(&panel.project)
            .body(&panel.card)
            .unwrap_or_default();
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(cx, "What needs doing?", false);
            editor.min_height = gpui::px(160.);
            editor.set_text(text, cx);
            editor
        });
        let watched = panel.clone();
        cx.observe(&editor, move |app, editor, cx| {
            app.board_body_changed(&watched, &editor, cx)
        })
        .detach();
        self.boards.body = Some((panel, editor));
    }

    /// The To Do editor changed: keep the text, save it once typing pauses.
    fn board_body_changed(
        &mut self,
        panel: &Panel,
        editor: &Entity<Editor>,
        cx: &mut Context<Self>,
    ) {
        if !self
            .boards
            .body
            .as_ref()
            .is_some_and(|(open, current)| open == panel && current == editor)
        {
            return;
        }
        let editor = editor.read(cx);
        if editor.is_composing() {
            return;
        }
        let text = editor.text.clone();
        let board = self.boards.board(&panel.project);
        if board.body(&panel.card).as_deref() == Some(text.as_str()) {
            return;
        }
        board.edit(&panel.card, &text);
        self.boards.save_token += 1;
        let token = self.boards.save_token;
        let generation = self.connection;
        let (project, id) = (panel.project.clone(), panel.card.clone());
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = app.update(cx, |app, cx| {
                if app.connection == generation && app.boards.save_token == token {
                    app.send_board_save(project, id, cx);
                }
            });
        })
        .detach();
        self.schedule_save(cx);
        cx.notify();
    }

    /// Capture the latest committed words before saving the owning profile.
    pub(super) fn capture_board_body(&mut self, cx: &mut Context<Self>) {
        let Some((panel, editor)) = self.boards.body.clone() else {
            return;
        };
        let editor = editor.read(cx);
        if !editor.is_composing() {
            let text = editor.text.clone();
            self.boards.board(&panel.project).edit(&panel.card, &text);
        }
    }

    fn flush_board_body(&mut self, cx: &mut Context<Self>) {
        self.capture_board_body(cx);
        if let Some((panel, _)) = &self.boards.body {
            self.boards.save_token += 1;
            self.send_board_save(panel.project.clone(), panel.card.clone(), cx);
        }
    }

    /// Enter in the board's composer: the words become a new To Do task; Start
    /// later runs it with the chosen model. True when the composer had focus.
    pub(crate) fn board_composer_send(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(editor) = self.boards.composer.clone() else {
            return false;
        };
        if !editor.read(cx).focus.is_focused(window) {
            return false;
        }
        self.submit_board_composer(cx);
        true
    }

    pub(crate) fn submit_board_composer(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.boards.composer.clone() else {
            return;
        };
        let (text, composing) = {
            let editor = editor.read(cx);
            (editor.text.trim().to_owned(), editor.is_composing())
        };
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        // Files still being read go with the task, so it waits for them.
        if composing || text.is_empty() || self.boot != Boot::Ready || self.boards.files.reading() {
            return;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let board = self.boards.board(&project);
        board.create(id.clone());
        board.edit(&id, &text);
        self.boards.files.take_for(&project, &id);
        if let Some(choice) = self.boards.composer_model.clone() {
            self.boards.picks.insert(id.clone(), choice);
        }
        editor.update(cx, |editor, cx| editor.set_text(String::new(), cx));
        // A new task lands in To Do, the person's own list: nothing runs until they Start it
        // (the model picked beside the composer is kept for that Start). The text is kept on
        // this device until the gateway has it, exactly as a To Do card typed in the panel.
        self.boards.save_token += 1;
        self.send_board_save(project, id, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    pub(crate) fn choose_composer_model(
        &mut self,
        choice: Option<ModelChoice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.boards.composer_model = choice;
        self.boards.composer_menu = false;
        if let Some(editor) = &self.boards.composer {
            editor.read(cx).focus.focus(window);
        }
        cx.notify();
    }

    pub(crate) fn toggle_composer_menu(&mut self, cx: &mut Context<Self>) {
        if !self.boards.composer_menu && !self.boards.composer_menu_just_closed() {
            self.boards.composer_menu = true;
            if self.models.catalog.is_none() {
                self.warm_model_catalog(cx);
            }
        } else {
            self.boards.composer_menu = false;
        }
        cx.notify();
    }

    /// Enter in the To Do editor starts the todo, like Start (Shift+Enter
    /// still writes a new line). Empty text or a composing IME does nothing.
    pub(crate) fn board_body_enter(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some((panel, editor)) = &self.boards.body else {
            return false;
        };
        let (focused, ready) = {
            let editor = editor.read(cx);
            (
                editor.focus.is_focused(window),
                !editor.is_composing() && !editor.text.trim().is_empty(),
            )
        };
        if !focused {
            return false;
        }
        if ready {
            let id = panel.card.clone();
            self.board_act(id, Action::Triage, cx);
        }
        true
    }

    // --- the panel's chat ---------------------------------------------------------

    /// Show the card's chat in the panel: the very tile already showing it, else
    /// the panel's own tile with the chat's saved draft.
    pub(super) fn board_show_session(
        &mut self,
        sid: String,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let existing = self
            .tabs
            .iter()
            .find(|tile| tile.stored.as_deref() == Some(&sid))
            .map(|tile| (tile.key, tile.session.is_none()));
        if let Some((key, needs_resume)) = existing {
            if self.boards.tile != Some(key) {
                // Reclaim the retained owner before retiring the current panel.
                let retained = self.boards.retired.contains(&key);
                self.boards.retired.retain(|other| *other != key);
                self.drop_board_tile(cx);
                if retained {
                    self.boards.tile = Some(key);
                    if needs_resume {
                        self.resume(key, cx);
                    }
                }
            }
            self.boards.shown = Some(key);
        } else {
            self.drop_board_tile(cx);
            let parked = self
                .parked_drafts
                .iter()
                .position(|draft| draft.stored.as_deref() == Some(sid.as_str()));
            let key = if let Some(index) = parked {
                let saved = self.parked_drafts.remove(index);
                let key = saved.key;
                if !saved.board {
                    self.boards.listed.push(key);
                }
                self.tabs.push(Self::restore_tile(saved, cx));
                key
            } else {
                self.next_tile += 1;
                let mut tile = Tile::new(self.next_tile, cx);
                tile.title = title;
                tile.draft_model = self.models.selections.get(&sid).cloned();
                tile.subscription_pinned = self.models.pins.contains(&sid);
                if let Some(index) = self.closed_transcripts.iter().position(|c| c.stored == sid)
                    && let Some(closed) = self.closed_transcripts.remove(index)
                {
                    tile.install_preview(closed);
                }
                tile.stored = Some(sid);
                Self::watch_draft(&tile.draft, cx);
                self.tabs.push(tile);
                self.next_tile
            };
            self.boards.tile = Some(key);
            self.boards.shown = Some(key);
            self.resume(key, cx);
        }
        if let Some(key) = self.boards.shown {
            // The panel's chat takes the keys (send, stop, approvals) while it shows;
            // the workspace's own active chat is put back when the board closes.
            self.active = key;
        }
    }

    /// The panel stops showing a chat.
    pub(super) fn board_unshow_tile(&mut self, cx: &mut Context<Self>) {
        self.boards.shown = None;
        self.drop_board_tile(cx);
        // The keys go back to the Project Manager, else to the chat the board set aside.
        if let Some(key) = self.manager_key() {
            self.active = key;
        } else if let Some(saved) = &self.boards.saved
            && self
                .tabs
                .iter()
                .any(|tile| tile.key == saved.active && !self.is_board_tile(tile.key))
        {
            self.active = saved.active;
        }
        self.settle_active();
    }

    /// Let go of the panel's own tile: its unsent words are parked for that chat.
    fn drop_board_tile(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.boards.tile.take() else {
            return;
        };
        if self.boards.shown == Some(key) {
            self.boards.shown = None;
        }
        self.boards.retired.push(key);
        self.retire_board_tiles(cx);
    }

    /// Keep attachments on their live tile. Only text and sends can be parked.
    pub(super) fn retire_board_tiles(&mut self, cx: &mut Context<Self>) {
        let retired = std::mem::take(&mut self.boards.retired);
        let mut changed = false;
        for key in retired {
            let Some(index) = self.tabs.iter().position(|tile| tile.key == key) else {
                continue;
            };
            let tile = &self.tabs[index];
            let busy = tile.picking_attachments
                || tile.staging
                || !tile.images.is_empty()
                || !tile.draft.read(cx).pasted.is_empty()
                || tile.submission.pending().is_some()
                || tile.refreshing
                || tile.creating.is_some()
                || tile.outbox.first().is_some_and(|entry| {
                    entry.delivery == hermes_desktop_gpui::drafts::OutboxDelivery::Sending
                });
            // Any text at all: moving between cards must not lose a word just begun. Text not
            // worth saving waits in memory only; it is never listed or written to disk.
            let keep = tile.submission.recovery().is_some()
                || tile.optimistic.as_ref().is_some_and(|send| send.visible())
                || !tile.draft.read(cx).text.is_empty()
                || !tile.outbox.is_empty();
            if busy || (keep && !self.make_parking_room()) {
                self.boards.retired.push(key);
                continue;
            }
            let tile = self.tabs.remove(index);
            changed = true;
            let listed = self.boards.listed.contains(&key);
            self.boards.listed.retain(|other| *other != key);
            if keep {
                let mut saved = Self::draft_values(&tile, cx);
                saved.board = !listed;
                self.parked_drafts.push(saved);
            }
            let detach = tile.session.as_ref().map(|snapshot| {
                (
                    snapshot.session_id.clone(),
                    snapshot.subscription_id.clone(),
                )
            });
            if let Some(closed) = tile.closed_transcript() {
                self.closed_transcripts
                    .retain(|other| other.stored != closed.stored);
                self.closed_transcripts.push_front(closed);
                self.closed_transcripts.truncate(super::CLOSED_TRANSCRIPTS);
            }
            if let Some((session_id, subscription_id)) = detach
                && !self.tabs.iter().any(|other| {
                    other
                        .session
                        .as_ref()
                        .is_some_and(|s| s.subscription_id == subscription_id)
                })
            {
                self.call(
                    Operation::Detach,
                    hermes_desktop_gpui::wire::Detach {
                        session_id,
                        subscription_id,
                    },
                    cx,
                );
            }
            self.route_back.retain(|id| *id != key);
            self.route_forward.retain(|id| *id != key);
        }
        if changed {
            self.settle_active();
            self.schedule_save(cx);
        }
    }

    /// Room for one more parked draft: the oldest one not worth saving gives way.
    pub(super) fn make_parking_room(&mut self) -> bool {
        if self.parked_drafts.len() < 32 {
            return true;
        }
        if let Some(index) = self
            .parked_drafts
            .iter()
            .position(|draft| !draft.worth_saving())
        {
            self.parked_drafts.remove(index);
            return true;
        }
        false
    }

    /// The panel's chat draft to save with the workspace (it is not a layout tile).
    pub(super) fn board_parked_drafts(
        &self,
        cx: &gpui::App,
    ) -> Vec<hermes_desktop_gpui::drafts::TileDraft> {
        self.tabs
            .iter()
            .filter(|tile| self.is_board_tile(tile.key))
            .filter(|tile| {
                tile.submission.recovery().is_some()
                    || tile.submission.pending().is_some()
                    || tile.optimistic.as_ref().is_some_and(|send| send.visible())
                    || !tile.draft.read(cx).text.is_empty()
                    || !tile.outbox.is_empty()
            })
            .map(|tile| {
                let mut saved = Self::draft_values(tile, cx);
                saved.board = !self.boards.listed.contains(&tile.key);
                saved
            })
            .collect()
    }

    // --- actions -------------------------------------------------------------------

    /// Start, Stop, Retry, Reopen or Dismiss. Merge first asks (see `begin_merge`).
    pub(crate) fn board_act(&mut self, id: String, action: Action, cx: &mut Context<Self>) {
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        if action == Action::Merge {
            self.begin_merge(id, cx);
            return;
        }
        if action == Action::Triage
            && self
                .boards
                .body
                .as_ref()
                .is_some_and(|(panel, _)| panel.card == id)
        {
            // Start takes the words exactly as typed.
            self.flush_board_body(cx);
        }
        if action == Action::Triage && self.boards.files.uploading(&id) {
            // Start goes once the task's files are up.
            self.boards.board(&project).queue(&id, action);
            self.sync_board_panel(cx);
            cx.notify();
            return;
        }
        let token = self.boards.next_token();
        match self.boards.board(&project).begin_act(&id, action, token) {
            Begin::Send(revision) => {
                self.send_board_act(project, id, action, revision, token, None, cx)
            }
            Begin::Wait => self.send_board_save(project, id, cx),
            Begin::Busy => {}
        }
        self.sync_board_panel(cx);
        cx.notify();
    }

    /// Clear the Done column: every finished card leaves the board, chats kept.
    pub(crate) fn dismiss_done(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        for id in self.boards.board(&project).dismissable() {
            let token = self.boards.next_token();
            if let Begin::Send(revision) =
                self.boards
                    .board(&project)
                    .begin_act(&id, Action::Dismiss, token)
            {
                self.send_board_act(
                    project.clone(),
                    id,
                    Action::Dismiss,
                    revision,
                    token,
                    None,
                    cx,
                );
            }
        }
        self.sync_board_panel(cx);
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn send_board_act(
        &mut self,
        project: String,
        id: String,
        action: Action,
        revision: i64,
        token: u64,
        merge: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let (expected_head_sha, expected_base) = merge.unzip();
        let pick = (action == Action::Triage)
            .then(|| self.boards.picks.get(&id).cloned())
            .flatten();
        let (pick_model, pick_provider) = pick.map(|c| (c.model, c.provider)).unzip();
        let sent = self.call(
            Operation::Board(BoardOp::Act {
                project: project.clone(),
                id: id.clone(),
                token,
            }),
            model::ActOnCard {
                project_id: project.clone(),
                id: id.clone(),
                revision,
                action,
                expected_head_sha,
                expected_base,
                model: pick_model,
                provider: pick_provider,
            },
            cx,
        );
        if !sent {
            self.boards
                .board(&project)
                .act_refused(&id, token, "Offline");
        }
    }

    /// Right-click (or the menu key) on a To Do or Needs You card.
    pub(crate) fn open_board_card_menu(
        &mut self,
        id: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.boards.drag.is_some() {
            return;
        }
        let status = self.boards.current().and_then(|(project, board)| {
            board
                .view(project, &id)
                .filter(|view| view.pending.is_none())
                .map(|view| view.status)
        });
        let complete = match status {
            Some(Status::Todo) if self.board_delete_supported() => false,
            Some(Status::NeedsYou) => true,
            _ => return,
        };
        self.boards.press = None;
        self.boards.picker = false;
        let focus = self
            .boards
            .card_menu_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        self.boards.card_menu = Some(CardMenu {
            card: id,
            position,
            complete,
        });
        focus.focus(window);
        cx.notify();
    }

    /// From the keyboard: at the card's lower right.
    pub(crate) fn board_card_menu_from_keys(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.boards.card_bounds.borrow().get(&id).copied();
        let position = bounds.map_or_else(
            || gpui::point(gpui::px(240.), gpui::px(120.)),
            |bounds| {
                gpui::point(
                    bounds.right() - gpui::px(6.),
                    bounds.bottom() - gpui::px(4.),
                )
            },
        );
        self.open_board_card_menu(id, position, window, cx);
    }

    /// Close the menu; focus goes back to its card.
    pub(crate) fn close_board_card_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.boards.card_menu.take() else {
            return false;
        };
        self.boards.focus_next = Some(FocusNext::Card(menu.card));
        cx.notify();
        true
    }

    /// Mark done from the card's menu: the same request as the panel's button.
    pub(crate) fn complete_board_card(&mut self, id: String, cx: &mut Context<Self>) {
        self.boards.card_menu = None;
        self.boards.focus_next = Some(FocusNext::Card(id.clone()));
        self.board_act(id, Action::Complete, cx);
    }

    /// Delete a To Do card. A chat it was shelved from stays a regular chat.
    pub(crate) fn delete_board_card(&mut self, id: String, cx: &mut Context<Self>) {
        self.boards.card_menu = None;
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        let editing = self
            .boards
            .body
            .as_ref()
            .is_some_and(|(panel, _)| panel.project == project && panel.card == id);
        if editing {
            // Its words go with it; nothing is saved on the way out.
            self.boards.body = None;
        }
        match self.boards.board(&project).delete(&id) {
            Delete::Gone | Delete::AfterSave => self.forget_board_files(&id),
            Delete::Send => {
                self.forget_board_files(&id);
                self.send_board_delete(project, id, cx)
            }
            Delete::Busy => {
                self.boards.focus_next = Some(FocusNext::Card(id));
                cx.notify();
                return;
            }
        }
        // The panel shows nothing now if it showed this card.
        self.sync_board_panel(cx);
        self.boards.focus_next = Some(FocusNext::Board);
        self.schedule_save(cx);
        cx.notify();
    }

    fn send_board_delete(&mut self, project: String, id: String, cx: &mut Context<Self>) {
        let sent = self.call(
            Operation::Board(BoardOp::Delete {
                project: project.clone(),
                id: id.clone(),
            }),
            model::DeleteCard {
                project_id: project.clone(),
                id: id.clone(),
            },
            cx,
        );
        if !sent {
            self.boards.board(&project).delete_refused(&id, "Offline");
        }
    }

    /// Merge shows exactly what will merge, and waits for the person.
    fn begin_merge(&mut self, id: String, cx: &mut Context<Self>) {
        let Some((project, board)) = self.boards.current() else {
            return;
        };
        let Some(view) = board.view(project, &id) else {
            return;
        };
        let Some(pr) = view.card.pr.filter(|pr| pr.mergeable) else {
            return;
        };
        self.boards.confirm = Some(MergeConfirm {
            card: id,
            repo: pr.repo,
            number: pr.number,
            base: pr.base,
            head_sha: pr.head_sha,
        });
        cx.notify();
    }

    pub(crate) fn confirm_merge(&mut self, cx: &mut Context<Self>) {
        let (Some(confirm), Some(project)) =
            (self.boards.confirm.take(), self.boards.project.clone())
        else {
            return;
        };
        let token = self.boards.next_token();
        if let Begin::Send(revision) =
            self.boards
                .board(&project)
                .begin_act(&confirm.card, Action::Merge, token)
        {
            self.send_board_act(
                project,
                confirm.card,
                Action::Merge,
                revision,
                token,
                Some((confirm.head_sha, confirm.base)),
                cx,
            );
        }
        cx.notify();
    }

    /// A card's own Merge…: its panel opens on the same confirmation the panel's button shows.
    pub(crate) fn merge_from_card(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_board_card(id.clone(), window, cx);
        self.begin_merge(id, cx);
    }

    /// Merge all: list exactly what will merge (each PR at the head and base shown now) and
    /// wait for one confirmation. Nothing is sent yet.
    pub(crate) fn begin_merge_all(&mut self, cx: &mut Context<Self>) {
        if !self.boards.can_begin_merge_all() {
            return;
        }
        let Some((project, board)) = self.boards.current() else {
            return;
        };
        let open: Vec<model::CardView> = board
            .views(project)
            .into_iter()
            .filter(|view| view.status == Status::PrOpen && view.pending.is_none())
            .collect();
        let queue: Vec<_> = open
            .iter()
            .filter_map(|view| {
                let pr = view.card.pr.as_ref().filter(|pr| pr.mergeable)?;
                Some((
                    view.card.id.clone(),
                    view.card.revision,
                    pr.head_sha.clone(),
                    pr.base.clone(),
                ))
            })
            .collect();
        if queue.is_empty() {
            return;
        }
        let project = project.to_owned();
        self.boards.confirm = None;
        self.boards.merge_all = Some(MergeAll {
            project,
            skipped: open.len() - queue.len(),
            queue,
            confirmed: false,
            merged: 0,
            stopped: None,
            current: None,
        });
        cx.notify();
    }

    pub(crate) fn confirm_merge_all(&mut self, cx: &mut Context<Self>) {
        if let Some(all) = &mut self.boards.merge_all {
            all.confirmed = true;
        }
        self.boards.focus_next = Some(FocusNext::Board);
        self.merge_all_next(cx);
    }

    /// The board header's Show sidebar: the sidebar slides back and the keys
    /// stay on the board (the button goes with the click).
    pub(crate) fn show_sidebar_from_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sidebar(window, cx);
        self.boards.focus_next = Some(FocusNext::Board);
        cx.notify();
    }

    pub(crate) fn cancel_merge_all(&mut self, cx: &mut Context<Self>) {
        // A merge already sent finishes; nothing after it goes.
        match &mut self.boards.merge_all {
            Some(all) if all.current.is_some() => {
                all.queue.clear();
                all.stopped = Some("Stopped after the merge in progress".into());
            }
            _ => self.boards.merge_all = None,
        }
        // Cancel's button goes with the confirmation: the keys go back to the board.
        self.boards.focus_next = Some(FocusNext::Board);
        cx.notify();
    }

    /// Send the next confirmed merge, fenced on what the person saw.
    fn merge_all_next(&mut self, cx: &mut Context<Self>) {
        let Some(all) = self.boards.merge_all.as_mut() else {
            return;
        };
        let project = all.project.clone();
        if !all.confirmed || all.current.is_some() || all.stopped.is_some() || all.queue.is_empty()
        {
            return;
        }
        let (id, seen_revision, head, base) = all.queue.remove(0);
        let token = self.boards.next_token();
        let board = self.boards.board(&project);
        let changed = board
            .card(&id)
            .is_none_or(|card| card.revision != seen_revision || card.status != Status::PrOpen);
        let stop = if changed {
            Some(
                "A pull request changed since you confirmed. Nothing after it was merged."
                    .to_owned(),
            )
        } else {
            match board.begin_act(&id, Action::Merge, token) {
                Begin::Send(revision) => {
                    if let Some(all) = self.boards.merge_all.as_mut() {
                        all.current = Some((id.clone(), token));
                    }
                    self.send_board_act(
                        project,
                        id,
                        Action::Merge,
                        revision,
                        token,
                        Some((head, base)),
                        cx,
                    );
                    None
                }
                _ => Some("Another change to a pull request is on its way.".to_owned()),
            }
        };
        if let Some(reason) = stop
            && let Some(all) = self.boards.merge_all.as_mut()
        {
            all.queue.clear();
            all.stopped = Some(reason);
        }
        cx.notify();
    }

    /// A merge answered: count it and send the next, or stop at the first refusal.
    fn merge_all_answered(
        &mut self,
        id: &str,
        token: u64,
        refused: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(all) = self.boards.merge_all.as_mut() else {
            return;
        };
        if all.current.as_ref() != Some(&(id.to_owned(), token)) {
            return;
        }
        all.current = None;
        match refused {
            None => all.merged += 1,
            Some(reason) => {
                all.queue.clear();
                all.stopped = Some(format!("Stopped · {}", model::short(reason)));
            }
        }
        if all.queue.is_empty() && all.stopped.is_none() {
            all.stopped = Some(String::new());
        }
        self.merge_all_next(cx);
    }

    pub(crate) fn retry_board_save(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        self.boards.board(&project).retry_save(&id);
        self.send_board_save(project, id, cx);
        cx.notify();
    }

    fn send_board_save(&mut self, project: String, id: String, cx: &mut Context<Self>) {
        let Some(save) = self.boards.board(&project).take_save(&id) else {
            return;
        };
        let sent = self.call(
            Operation::Board(BoardOp::Save {
                project: project.clone(),
                id: id.clone(),
            }),
            model::SaveCard {
                project_id: project.clone(),
                id: save.id,
                body: save.body,
                revision: save.revision,
            },
            cx,
        );
        if !sent {
            self.boards
                .board(&project)
                .save_refused(&id, "Offline · kept on this device".into());
        }
        cx.notify();
    }

    pub(super) fn send_queued_act(&mut self, project: String, id: String, cx: &mut Context<Self>) {
        // Start waits for the task's files (see `board_files_settled`).
        if self.boards.files.uploading(&id) {
            return;
        }
        let token = self.boards.next_token();
        if let Some((action, revision)) = self.boards.board(&project).send_queued(&id, token) {
            self.send_board_act(project, id, action, revision, token, None, cx);
        }
    }

    // --- reads -----------------------------------------------------------------------

    pub(crate) fn list_board(&mut self, cx: &mut Context<Self>) {
        if !self.board_supported() {
            return;
        }
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        if self.boards.listing.is_some() {
            self.boards.relist = true;
            return;
        }
        let epoch = self.boards.board(&project).begin_list();
        if self.call(
            Operation::Board(BoardOp::List {
                project: project.clone(),
                epoch,
            }),
            model::ListBoard {
                project_id: project.clone(),
            },
            cx,
        ) {
            self.boards.listing = Some(project);
        } else {
            self.boards.board(&project).list_failed("Offline".into());
        }
    }

    /// Every few seconds while the board is on screen. Boards that are not on screen are read
    /// at most once a minute, and only while this device last saw the agent working on one of
    /// their cards: that is what keeps the Projects menu's unread marks current.
    pub(super) fn board_poll(&mut self, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        if self.boards.open && self.boards.listing.is_none() {
            self.list_board(cx);
        }
        if !self.board_supported()
            || self
                .boards
                .swept_at
                .is_some_and(|at| at.elapsed() < BOARD_SWEEP)
        {
            return;
        }
        // The first sweep of a connection also reads boards this device has never read, once.
        let first = self.boards.swept_at.replace(Instant::now()).is_none();
        let shown = self
            .boards
            .open
            .then(|| self.boards.project.clone())
            .flatten();
        let mut due: Vec<String> = self
            .boards
            .boards
            .iter()
            .filter(|(project, board)| Some(*project) != shown.as_ref() && board.in_flight())
            .map(|(project, _)| project.clone())
            .collect();
        if first {
            due.extend(
                self.pantheon
                    .projects
                    .iter()
                    .filter(|project| !project.id.starts_with("new-"))
                    .filter(|project| !self.boards.boards.contains_key(&project.id))
                    .filter(|project| Some(&project.id) != shown.as_ref())
                    .map(|project| project.id.clone()),
            );
        }
        for project in due {
            let reading = self.requests.values().any(|op| {
                matches!(op, Operation::Board(BoardOp::List { project: asked, .. }) if *asked == project)
            });
            if reading {
                continue;
            }
            let epoch = self.boards.board(&project).begin_list();
            self.call(
                Operation::Board(BoardOp::List {
                    project: project.clone(),
                    epoch,
                }),
                model::ListBoard {
                    project_id: project,
                },
                cx,
            );
        }
    }

    pub(crate) fn read_board_settings(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if !self.board_supported() {
            return;
        }
        let reading = self.requests.values().any(|op| {
            matches!(op, Operation::Board(BoardOp::Settings { project: asked }) if *asked == project)
        });
        if reading {
            return;
        }
        let sent = self.call(
            Operation::Board(BoardOp::Settings {
                project: project.clone(),
            }),
            model::ReadBoardSettings {
                project_id: project.clone(),
            },
            cx,
        );
        let slot = match project {
            None => &mut self.boards.global,
            Some(id) => self.boards.settings.entry(id).or_default(),
        };
        // A fresh read keeps showing the last known values.
        if !sent {
            if slot.ready().is_none() {
                *slot = Load::Failed("Offline".into());
            }
        } else if slot.ready().is_none() {
            *slot = Load::Loading;
        }
    }

    /// One settings change: shown at once, put back if the gateway refuses.
    pub(crate) fn configure_board(
        &mut self,
        change: model::ConfigureBoard,
        cx: &mut Context<Self>,
    ) {
        if !self.board_supported() {
            return;
        }
        let key = change.project_id.clone().unwrap_or_default();
        let slot = match &change.project_id {
            None => &mut self.boards.global,
            Some(id) => self.boards.settings.entry(id.clone()).or_default(),
        };
        let previous = slot.ready().cloned();
        if let Load::Ready(settings) = slot {
            if let Some(open) = change.open_prs {
                settings.open_prs = open;
            }
            if let Some(repo) = &change.repo {
                settings.repo = repo.clone();
            }
            if let Some(branch) = &change.base_branch {
                settings.base_branch = branch.clone();
            }
            if let Some(mode) = change.pr_mode {
                settings.pr_mode = mode;
            }
            if let Some(check) = &change.quick_check {
                settings.quick_check = check.clone();
            }
        }
        let token = self.boards.next_token();
        // The first refused change's value is what comes back.
        let previous = self
            .boards
            .configuring
            .remove(&key)
            .map_or(previous, |pending| pending.previous);
        self.boards
            .configuring
            .insert(key.clone(), Configuring { token, previous });
        self.boards.settings_note.remove(&key);
        let project = change.project_id.clone();
        if !self.call(
            Operation::Board(BoardOp::Configure { project, token }),
            change,
            cx,
        ) {
            self.configure_failed(key, token, "Offline".into(), cx);
        }
        cx.notify();
    }

    fn configure_failed(
        &mut self,
        key: String,
        token: u64,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .boards
            .configuring
            .get(&key)
            .is_none_or(|pending| pending.token != token)
        {
            return;
        }
        let pending = self.boards.configuring.remove(&key).expect("checked");
        if let Some(previous) = pending.previous {
            let slot = if key.is_empty() {
                &mut self.boards.global
            } else {
                self.boards.settings.entry(key.clone()).or_default()
            };
            *slot = Load::Ready(previous);
            // The project's fields show what is saved again.
            if let Some(fields) = &mut self.boards.fields
                && fields.project == key
            {
                fields.filled = false;
            }
            self.fill_board_fields(cx);
        }
        self.boards
            .settings_note
            .insert(key, format!("Not saved · {}", model::short(&reason)));
    }

    pub(crate) fn set_global_open_prs(&mut self, on: bool, cx: &mut Context<Self>) {
        self.configure_board(
            model::ConfigureBoard {
                project_id: None,
                repo: None,
                base_branch: None,
                pr_mode: None,
                quick_check: None,
                open_prs: Some(on),
            },
            cx,
        );
    }

    pub(crate) fn set_project_pr_mode(
        &mut self,
        project: String,
        mode: PrMode,
        cx: &mut Context<Self>,
    ) {
        self.configure_board(
            model::ConfigureBoard {
                project_id: Some(project),
                repo: None,
                base_branch: None,
                pr_mode: Some(mode),
                quick_check: None,
                open_prs: None,
            },
            cx,
        );
    }

    // --- Settings → project fields ---------------------------------------------------

    /// The project editor opened: its repository, base branch and quick check fields.
    pub(crate) fn open_board_fields(&mut self, project: String, cx: &mut Context<Self>) {
        if !self.board_supported() {
            return;
        }
        if self
            .boards
            .fields
            .as_ref()
            .is_some_and(|fields| fields.project == project)
        {
            return;
        }
        self.save_board_fields(cx);
        let field = |placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| Editor::new(cx, placeholder, true))
        };
        let repo = field("owner/repo", cx);
        let branch = field("main", cx);
        let quick_check = field("scripts/quick-check", cx);
        for editor in [&repo, &branch, &quick_check] {
            cx.observe(editor, |app, editor, cx| {
                if app.boards.fields.as_ref().is_some_and(|f| {
                    f.repo == editor || f.branch == editor || f.quick_check == editor
                }) {
                    app.schedule_board_fields(cx);
                }
            })
            .detach();
        }
        self.boards.fields = Some(Fields {
            project: project.clone(),
            repo,
            branch,
            quick_check,
            filled: false,
            token: 0,
        });
        self.boards.settings.remove(&project);
        self.read_board_settings(Some(project), cx);
        self.read_board_settings(None, cx);
        self.fill_board_fields(cx);
    }

    /// Put the gateway's values in the fields, once, unless the person typed first.
    fn fill_board_fields(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = &self.boards.fields else {
            return;
        };
        if fields.filled {
            return;
        }
        let Some(settings) = self
            .boards
            .settings
            .get(&fields.project)
            .and_then(Load::ready)
            .cloned()
        else {
            return;
        };
        let (repo, branch, check) = (
            fields.repo.clone(),
            fields.branch.clone(),
            fields.quick_check.clone(),
        );
        repo.update(cx, |editor, cx| editor.set_text(settings.repo.clone(), cx));
        branch.update(cx, |editor, cx| {
            editor.set_text(settings.base_branch.clone(), cx)
        });
        check.update(cx, |editor, cx| {
            editor.set_text(settings.quick_check.clone(), cx)
        });
        if let Some(fields) = &mut self.boards.fields {
            fields.filled = true;
            fields.token += 1;
        }
    }

    fn schedule_board_fields(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = &mut self.boards.fields else {
            return;
        };
        if !fields.filled {
            return;
        }
        fields.token += 1;
        let token = fields.token;
        let editor = fields.repo.entity_id();
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(FIELDS_AFTER).await;
            let _ = app.update(cx, |app, cx| {
                if app
                    .boards
                    .fields
                    .as_ref()
                    .is_some_and(|f| f.repo.entity_id() == editor && f.token == token)
                {
                    app.save_board_fields(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Enter in a repository, branch or quick check field saves the fields now.
    pub(crate) fn board_fields_enter(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let focused = self.boards.fields.as_ref().is_some_and(|fields| {
            fields.repo.read(cx).focus.is_focused(window)
                || fields.branch.read(cx).focus.is_focused(window)
                || fields.quick_check.read(cx).focus.is_focused(window)
        });
        if focused {
            if let Some(fields) = &mut self.boards.fields {
                fields.token += 1;
            }
            self.save_board_fields(cx);
        }
        focused
    }

    /// Send the fields if they changed and read as a repository, a branch and one line of command.
    pub(crate) fn save_board_fields(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = &self.boards.fields else {
            return;
        };
        if !fields.filled {
            return;
        }
        let project = fields.project.clone();
        let repo_text = fields.repo.read(cx).text.clone();
        let branch_text = fields.branch.read(cx).text.clone();
        let check_text = fields.quick_check.read(cx).text.clone();
        let Some(saved) = self
            .boards
            .settings
            .get(&project)
            .and_then(Load::ready)
            .cloned()
        else {
            return;
        };
        let (Some(repo), Some(branch)) = (
            model::clean_repo(&repo_text),
            model::clean_branch(&branch_text),
        ) else {
            self.boards
                .settings_note
                .insert(project, "Use owner/repo and a branch name".into());
            cx.notify();
            return;
        };
        let Some(check) = model::clean_quick_check(&check_text) else {
            self.boards.settings_note.insert(
                project,
                format!(
                    "Quick check: one line, up to {} characters",
                    model::QUICK_CHECK_MAX
                ),
            );
            cx.notify();
            return;
        };
        let repo = (repo != saved.repo).then_some(repo);
        let base_branch = (branch != saved.base_branch).then_some(branch);
        let quick_check = (check != saved.quick_check).then_some(check);
        if repo.is_none() && base_branch.is_none() && quick_check.is_none() {
            self.boards.settings_note.remove(&project);
            cx.notify();
            return;
        }
        self.configure_board(
            model::ConfigureBoard {
                project_id: Some(project),
                repo,
                base_branch,
                pr_mode: None,
                quick_check,
                open_prs: None,
            },
            cx,
        );
    }

    // --- replies and connection ---------------------------------------------------------

    pub(super) fn finish_board(&mut self, op: BoardOp, reply: Reply, cx: &mut Context<Self>) {
        match op {
            BoardOp::List { project, epoch } => {
                if self.boards.listing.as_deref() == Some(project.as_str()) {
                    self.boards.listing = None;
                }
                match reply.decode::<model::ListBoard>() {
                    Ok(page) => {
                        let watching = self
                            .boards
                            .panel
                            .as_ref()
                            .filter(|panel| self.boards.open && panel.project == project)
                            .map(|panel| panel.card.clone());
                        let board = self.boards.board(&project);
                        board.apply_list(page.cards, epoch);
                        // A card the person is looking at as it moves is read already.
                        if let Some(card) = watching {
                            board.mark_read(&card);
                        }
                        // Text kept from before (a restart, a dropped connection) goes now.
                        for id in board.dirty_ids() {
                            self.send_board_save(project.clone(), id, cx);
                        }
                        self.send_board_files(cx);
                        self.sync_board_panel(cx);
                    }
                    Err(reason) => self
                        .boards
                        .board(&project)
                        .list_failed(model::short(&reason)),
                }
                if std::mem::take(&mut self.boards.relist) {
                    self.list_board(cx);
                }
            }
            BoardOp::Save { project, id } => match reply.decode::<model::SaveCard>() {
                Ok(saved) => {
                    let queued = self.boards.board(&project).save_done(saved.card);
                    // A new item deleted while its first save was out goes now.
                    if self.boards.board(&project).delete_after_save(&id) {
                        self.send_board_delete(project.clone(), id.clone(), cx);
                    }
                    // Words typed while that save was out follow it.
                    self.send_board_save(project.clone(), id.clone(), cx);
                    // A new task's files go once the gateway has the card.
                    self.send_board_files(cx);
                    if queued.is_some() {
                        self.send_queued_act(project, id, cx);
                    }
                    self.sync_board_panel(cx);
                }
                Err(reason) => {
                    self.boards
                        .board(&project)
                        .save_refused(&id, model::short(&reason));
                    // A stale revision: the next read rebases the kept words.
                    self.list_board(cx);
                }
            },
            BoardOp::Act { project, id, token } => {
                match reply.decode::<model::ActOnCard>() {
                    Ok(done) => {
                        self.boards.picks.remove(&id);
                        self.boards.board(&project).act_done(&id, token, done.card);
                        self.merge_all_answered(&id, token, None, cx);
                    }
                    Err(reason) => {
                        self.boards.board(&project).act_refused(&id, token, &reason);
                        self.merge_all_answered(&id, token, Some(&reason), cx);
                        self.list_board(cx);
                    }
                }
                self.sync_board_panel(cx);
            }
            BoardOp::Settings { project } => {
                let key = project.clone().unwrap_or_default();
                // A change on its way wins over a read that crossed it.
                if !self.boards.configuring.contains_key(&key) {
                    let slot = match &project {
                        None => &mut self.boards.global,
                        Some(id) => self.boards.settings.entry(id.clone()).or_default(),
                    };
                    match reply.decode::<model::ReadBoardSettings>() {
                        Ok(settings) => *slot = Load::Ready(settings),
                        // Known values stay; only a first read shows the failure.
                        Err(reason) if slot.ready().is_none() => {
                            *slot = Load::Failed(model::short(&reason))
                        }
                        Err(_) => {}
                    }
                }
                if project.is_some() {
                    self.fill_board_fields(cx);
                }
            }
            BoardOp::Configure { project, token } => {
                let key = project.clone().unwrap_or_default();
                match reply.decode::<model::ConfigureBoard>() {
                    Ok(settings) => {
                        if self
                            .boards
                            .configuring
                            .get(&key)
                            .is_some_and(|pending| pending.token == token)
                        {
                            self.boards.configuring.remove(&key);
                            match project {
                                None => self.boards.global = Load::Ready(settings),
                                Some(id) => {
                                    self.boards.settings.insert(id, Load::Ready(settings));
                                }
                            }
                        }
                    }
                    Err(reason) => self.configure_failed(key, token, reason, cx),
                }
            }
            BoardOp::Manager { project, token } => self.finish_manager(project, token, reply, cx),
            BoardOp::Overview => self.finish_overview(reply, cx),
            BoardOp::Attach { project, id } => self.finish_board_attach(project, id, reply, cx),
            BoardOp::Detach { project, id } => self.finish_board_detach(project, id, reply),
            BoardOp::Delete { project, id } => {
                match reply.decode::<model::DeleteCard>() {
                    Ok(_) => {
                        self.boards.board(&project).delete_done(&id);
                        // A chat it was shelved from is listed again.
                        self.refresh_list(false, cx);
                    }
                    Err(reason) => {
                        self.boards.board(&project).delete_refused(&id, &reason);
                        self.list_board(cx);
                    }
                }
                self.sync_board_panel(cx);
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }

    /// The connection dropped: nothing in flight will answer.
    pub(super) fn board_disconnected(&mut self) {
        self.manager_disconnected();
        self.oracle_disconnected();
        self.boards.listing = None;
        self.boards.files.disconnected();
        self.boards.relist = false;
        // The next connection reads every board once again.
        self.boards.swept_at = None;
        if let Some(all) = &mut self.boards.merge_all
            && (all.current.is_some() || all.confirmed)
            && all.stopped.is_none()
        {
            all.current = None;
            all.queue.clear();
            all.stopped =
                Some("Connection lost. Check each pull request before merging again.".into());
        }
        for board in self.boards.boards.values_mut() {
            board.interrupted();
        }
        if matches!(self.boards.global, Load::Loading) {
            self.boards.global = Load::Idle;
        }
        self.boards
            .settings
            .retain(|_, state| !matches!(state, Load::Loading));
        self.boards.configuring.clear();
    }

    /// A (re)connected gateway: read what is on screen again.
    pub(crate) fn board_connected(&mut self, cx: &mut Context<Self>) {
        if self.boards.open {
            self.list_board(cx);
            let project = self.boards.project.clone();
            self.read_board_settings(project, cx);
            if self.manager_supported() && self.boards.pm.shown.is_none() {
                self.resolve_manager(cx);
            }
        }
        if let Some(project) = self
            .boards
            .fields
            .as_ref()
            .map(|fields| fields.project.clone())
        {
            self.read_board_settings(Some(project), cx);
            self.read_board_settings(None, cx);
        }
    }

    // --- per frame ------------------------------------------------------------------------

    /// Before layout: advance the slides, place focus, retire the panel's old chat.
    pub(crate) fn advance_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let deleted = self.pantheon.projects_loaded
            && self
                .boards
                .project
                .as_ref()
                .is_some_and(|id| self.pantheon.project(id).is_none());
        // Its project was deleted, Classic took over, or the gateway is gone
        // (a brief reconnect keeps the board).
        let gone = !matches!(self.boot, Boot::Ready | Boot::Reconnecting);
        if self.boards.open
            && (deleted
                || self.classic
                || gone
                || (self.boot == Boot::Ready && !self.board_supported()))
        {
            self.close_board(window, cx);
        }
        let now = Instant::now();
        let held = self
            .probe
            .as_ref()
            .is_some_and(|probe| probe.hold_sidebar_motion());
        let frozen = held.then(|| self.boards.motion.midpoint()).flatten();
        self.boards.progress = self.boards.motion.progress(frozen.unwrap_or(now));
        self.boards.moving = frozen.is_some() || self.boards.motion.moving(now);
        self.boards.panel_progress = self.boards.panel_motion.progress(now);
        let panel_moving = self.boards.panel_motion.moving(now);
        if self.boards.moving || panel_moving {
            window.request_animation_frame();
        }
        if !self.boards.moving {
            self.boards.motion.settle(now);
        }
        if !panel_moving {
            self.boards.panel_motion.settle(now);
            if self.boards.panel.is_none() {
                self.boards.closing = None;
            }
        }
        if !self.boards.retired.is_empty() {
            self.retire_board_tiles(cx);
        }
        self.advance_chat_next(window, cx);
        self.advance_manager(window);
        self.advance_oracle(window, cx);
        // Read last frame's lanes before they are measured again.
        self.observe_card_motion();
        if self.boards.card_motion.borrow().moving() {
            window.request_animation_frame();
        }
        // Drop targets are measured again as this frame paints them.
        self.boards.column_bounds.borrow_mut().clear();
        self.boards.composer_bounds.borrow_mut().clear();
        if self.boards.drag.is_none() {
            self.boards.card_bounds.borrow_mut().clear();
        }
        if !self.boards.open {
            return;
        }
        if self.boards.focus.is_none() {
            // A stop in the tab order, so Tab from the board goes on into it.
            self.boards.focus = Some(cx.focus_handle().tab_stop(true));
        }
        if self.boards.picker_focus.is_none() {
            self.boards.picker_focus = Some(cx.focus_handle().tab_stop(true));
        }
        if self.boards.composer.is_none() {
            let editor = cx.new(|cx| {
                let mut editor = Editor::new(cx, "Describe a task — Enter adds it to To Do", false);
                editor.min_height = gpui::px(22.);
                editor
            });
            // A pasted image joins the task's files, as in a session composer.
            cx.observe(&editor, |app, editor, cx| {
                if !editor.read(cx).pasted.is_empty() {
                    app.adopt_board_paste(&editor, cx);
                }
            })
            .detach();
            self.boards.composer = Some(editor);
        }
        if let Some((project, board)) = self
            .boards
            .project
            .as_ref()
            .and_then(|project| Some((project.clone(), self.boards.boards.get(project)?)))
        {
            let ids: Vec<String> = board
                .views(&project)
                .into_iter()
                .map(|view| view.card.id)
                .collect();
            self.boards.card_focus.retain(|id, _| ids.contains(id));
            for id in ids {
                self.boards
                    .card_focus
                    .entry(id)
                    .or_insert_with(|| cx.focus_handle().tab_stop(true));
            }
        }
        if let Some(next) = self.boards.focus_next.take() {
            let handle = match next {
                FocusNext::Body => self
                    .boards
                    .body
                    .as_ref()
                    .map(|(_, editor)| editor.read(cx).focus.clone()),
                FocusNext::Draft => self
                    .boards
                    .shown
                    .and_then(|key| self.tile_ref(key))
                    .map(|tile| tile.draft.read(cx).focus.clone()),
                FocusNext::Card(id) => self.boards.card_focus.get(&id).cloned(),
                FocusNext::Manager => self
                    .manager_key()
                    .and_then(|key| self.tile_ref(key))
                    .map(|tile| tile.draft.read(cx).focus.clone()),
                FocusNext::Board => None,
            }
            .or_else(|| self.boards.focus.clone());
            if let Some(handle) = handle {
                self.focus_board_next_frame(handle, window, cx);
            }
        }
        // Tab onto a card in a column out of view: bring the column in.
        let focused = self
            .boards
            .card_focus
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(id, _)| id.clone());
        if focused != self.boards.focused_card {
            if let Some(id) = &focused
                && crate::ui::keyboard_focus()
                && let Some(column) = self.boards.current().and_then(|(project, board)| {
                    board
                        .view(project, id)
                        .and_then(|view| view.status.column())
                })
            {
                self.boards.scroll.scroll_to_item(column);
            }
            self.boards.focused_card = focused;
        }
    }

    // --- drag and drop ------------------------------------------------------------------------

    /// A press on a card: a drag if it travels, a click if it doesn't.
    pub(crate) fn board_press(&mut self, card: String, from: Status, position: Point<Pixels>) {
        // Suppress only the drag's own release, never a fresh click on the moved card.
        self.boards.dropped_at = None;
        let Some(bounds) = self.boards.card_bounds.borrow().get(&card).copied() else {
            return;
        };
        self.boards.press = Some(Press {
            card,
            from,
            origin: position,
            offset: position - bounds.origin,
            size: bounds.size,
        });
    }

    /// Every pointer move over the window while the left button is down.
    pub(crate) fn board_pointer(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let composer = self.composer_at(position);
        if let Some(drag) = &mut self.boards.drag {
            drag.pointer = position;
            drag.composer = composer;
            drag.over = composer
                .is_none()
                .then(|| column_at(&self.boards.column_bounds.borrow(), position))
                .flatten();
            cx.notify();
            return;
        }
        let Some(press) = &self.boards.press else {
            return;
        };
        let travelled =
            f32::from(position.x - press.origin.x).hypot(f32::from(position.y - press.origin.y));
        if travelled < DRAG_SLOP {
            return;
        }
        let press = self.boards.press.take().expect("checked");
        self.boards.picker = false;
        self.boards.drag = Some(Drag {
            over: composer
                .is_none()
                .then(|| column_at(&self.boards.column_bounds.borrow(), position))
                .flatten(),
            composer,
            card: press.card,
            from: press.from,
            pointer: position,
            offset: press.offset,
            size: press.size,
        });
        cx.notify();
    }

    /// The button came up: drop on the column under the pointer, if it takes the card, or
    /// the card's reference on the composer under it.
    pub(crate) fn board_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.boards.press = None;
        let Some(drag) = self.boards.drag.take() else {
            return;
        };
        self.boards.dropped_at = Some(Instant::now());
        // The card travels from where it was let go to wherever it lands (home, if refused).
        self.land_card(&drag);
        if let Some(key) = drag.composer {
            self.drop_card_reference(key, &drag.card, window, cx);
        } else if let Some(action) = drag.over.and_then(|to| model::drop_action(drag.from, to)) {
            self.board_act(drag.card, action, cx);
        }
        cx.notify();
    }

    fn land_card(&self, drag: &Drag) {
        let at = drag.pointer - drag.offset;
        self.boards.card_motion.borrow_mut().land(
            &drag.card,
            card_motion::Point::new(f32::from(at.x), f32::from(at.y)),
            !crate::shell_widgets::reduced_motion(),
            Instant::now(),
        );
    }

    /// Escape, or the button came up outside the window: nothing moves.
    pub(crate) fn board_cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        self.boards.press = None;
        if let Some(drag) = self.boards.drag.take() {
            self.land_card(&drag);
            self.boards.dropped_at = Some(Instant::now());
            cx.notify();
            return true;
        }
        false
    }

    /// Tab with nothing in particular focused, while the board is open, starts
    /// from the board, so the keyboard reaches its controls and cards rather
    /// than the sessions hidden under it.
    pub(crate) fn board_take_tab(&self, window: &mut Window, cx: &gpui::App) {
        if !self.boards.open || self.current_overlay().is_some() {
            return;
        }
        let Some(focus) = &self.boards.focus else {
            return;
        };
        if window
            .focused(cx)
            .is_none_or(|focused| focused == self.focus)
        {
            focus.focus(window);
        }
    }

    /// Escape on the board: the innermost thing closes first.
    pub(crate) fn board_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.boards.open {
            return false;
        }
        if self.board_cancel_drag(cx) {
            return true;
        }
        if self.close_board_card_menu(cx) {
            return true;
        }
        if self.boards.confirm.take().is_some() || std::mem::take(&mut self.boards.picker) {
            cx.notify();
            return true;
        }
        if self.boards.panel.is_some() {
            self.close_board_panel(window, cx);
        } else {
            self.close_board(window, cx);
        }
        true
    }

    /// The board's own text fields, for the theme's tint.
    pub(crate) fn board_editors(&self) -> Vec<Entity<Editor>> {
        self.boards
            .body
            .iter()
            .map(|(_, editor)| editor.clone())
            .chain(self.boards.fields.iter().flat_map(|fields| {
                [
                    fields.repo.clone(),
                    fields.branch.clone(),
                    fields.quick_check.clone(),
                ]
            }))
            .collect()
    }

    pub(crate) fn board_observation(&self, window: &Window, cx: &gpui::App) -> serde_json::Value {
        let boards = &self.boards;
        let current = boards.current();
        // Keyed by the card's own status (PR Open is still told apart inside the Done lane).
        let columns: serde_json::Map<String, serde_json::Value> = Status::ALL
            .iter()
            .map(|status| {
                let cards = current
                    .map(|(project, board)| {
                        board
                            .views(project)
                            .into_iter()
                            .filter(|view| view.status == *status)
                            .map(|view| {
                                serde_json::json!({
                                    "id": view.card.id, "title": view.title, "body": view.card.body,
                                    "revision": view.card.revision, "session": view.card.session_id,
                                    "local": view.local, "saving": view.saving,
                                    "saveError": view.save_error, "note": view.note,
                                    "pending": view.pending.map(Action::label),
                                    "detail": view.card.detail, "model": view.card.model,
                                    "shownDetail": view.card.detail.as_deref().and_then(model::shown_detail),
                                    "activity": view.card.activity,
                                    "attachments": view.card.attachments.iter()
                                        .map(|file| &file.name).collect::<Vec<_>>(),
                                    "lane": view.status.lane().id(),
                                    "unread": board.is_unread(&view.card.id),
                                    "age": model::card_age(&view.card, model::now()),
                                    "dates": model::card_dates(&view.card, view.status, model::now()),
                                    "pr": view.card.pr.as_ref().map(|pr| serde_json::json!({
                                        "number": pr.number, "repo": pr.repo, "base": pr.base,
                                        "headSha": pr.head_sha, "mergeable": pr.mergeable})),
                                    "focused": boards.card_focus.get(&view.card.id)
                                        .is_some_and(|handle| handle.is_focused(window)),
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                (status.id().to_owned(), serde_json::Value::from(cards))
            })
            .collect();
        let panel = boards.panel.as_ref().map(|panel| {
            let body = boards.body.as_ref().filter(|(open, _)| open == panel);
            serde_json::json!({
                "card": panel.card,
                "mode": if body.is_some() { "todo" } else if boards.shown.is_some() { "chat" } else { "waiting" },
                "body": body.map(|(_, editor)| editor.read(cx).text.clone()),
                "bodyFocused": body.is_some_and(|(_, editor)| editor.read(cx).focus.is_focused(window)),
                "tile": boards.shown,
                "ownTile": boards.tile.is_some() && boards.tile == boards.shown,
                "session": boards.shown.and_then(|key| self.tile_ref(key))
                    .and_then(|tile| tile.stored.clone()),
            })
        });
        let settings = |state: &Load<BoardSettings>| match state {
            Load::Idle => serde_json::json!("idle"),
            Load::Loading => serde_json::json!("loading"),
            Load::Failed(reason) => serde_json::json!({"error": reason}),
            Load::Ready(settings) => serde_json::json!({
                "openPrs": settings.open_prs, "repo": settings.repo,
                "baseBranch": settings.base_branch,
                "prMode": format!("{:?}", settings.pr_mode).to_lowercase(),
                "quickCheck": settings.quick_check}),
        };
        serde_json::json!({
            "open": boards.open, "settled": self.board_covers(), "progress": boards.progress,
            "project": boards.project, "menuOpen": boards.menu_open, "picker": boards.picker,
            "loaded": current.is_some_and(|(_, board)| board.loaded),
            "error": current.and_then(|(_, board)| board.error.clone()),
            "columns": columns, "panel": panel, "panelProgress": boards.panel_progress,
            "composer": boards.composer.as_ref().map(|editor| serde_json::json!({
                "text": editor.read(cx).text, "focused": editor.read(cx).focus.is_focused(window),
                "model": boards.composer_model.as_ref().map(|c| &c.model),
                "provider": boards.composer_model.as_ref().map(|c| &c.provider),
                "menu": boards.composer_menu,
                "files": boards.files.composer.iter().map(|file| serde_json::json!({
                    "name": file.name, "ready": file.bytes.is_some(), "error": file.error})).collect::<Vec<_>>(),
                "notice": boards.files.notice})),
            "drag": boards.drag.as_ref().map(|drag| serde_json::json!({
                "card": drag.card, "over": drag.over.map(Status::id), "composer": drag.composer})),
            "cardMotion": serde_json::json!({
                "flights": boards.card_motion.borrow().flights(),
                "leaving": boards.card_motion.borrow().leaving().iter()
                    .map(|leaving| leaving.id.as_str()).collect::<Vec<_>>(),
                "moving": boards.card_motion.borrow().moving()}),
            "mergeAll": boards.merge_all.as_ref().map(|all| serde_json::json!({
                "project": all.project, "queued": all.queue.len(), "confirmed": all.confirmed,
                "merged": all.merged, "skipped": all.skipped, "stopped": all.stopped,
                "current": all.current.as_ref().map(|(id, _)| id)})),
            "unread": current.map(|(_, board)| board.unread_count()),
            "unreadTotal": boards.unread_total(),
            "confirm": boards.confirm.as_ref().map(|confirm| serde_json::json!({
                "card": confirm.card, "repo": confirm.repo, "number": confirm.number,
                "base": confirm.base, "headSha": confirm.head_sha})),
            "global": settings(&boards.global),
            "projectSettings": boards.settings.iter()
                .map(|(id, state)| (id.clone(), settings(state)))
                .collect::<serde_json::Map<_, _>>(),
            "settingsNote": boards.settings_note,
            "fields": boards.fields.as_ref().map(|fields| serde_json::json!({
                "project": fields.project, "repo": fields.repo.read(cx).text,
                "branch": fields.branch.read(cx).text,
                "quickCheck": fields.quick_check.read(cx).text, "filled": fields.filled})),
            "boardTile": boards.tile, "stageKey": self.stage_key(),
            "savedActive": boards.saved.as_ref().map(|saved| saved.active),
            "layoutTiles": self.layout_keys().len(),
            "boardParked": self.parked_drafts.iter().filter(|draft| draft.board).count(),
            "manager": self.manager_observation(cx),
        })
    }
}

fn column_at(columns: &[(Status, Bounds<Pixels>)], point: Point<Pixels>) -> Option<Status> {
    columns
        .iter()
        .find(|(_, bounds)| bounds.contains(&point))
        .map(|(status, _)| *status)
}
