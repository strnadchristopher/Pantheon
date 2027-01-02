//! Round 5 (`pantheon-r5-v1`): projects, read state, the chat row menu,
//! Auto routing and prompt enhancement. Lives under `workspace` for its
//! request plumbing. Every change shows in the same frame; the gateway
//! catches up, and a refusal reverts with a quiet note on the row.
use super::{Operation, Workspace};
use crate::editor::Editor;
use gpui::{
    AppContext, Context, Entity, FocusHandle, Pixels, Point, ScrollAnchor, ScrollHandle, Window,
};
pub(crate) use hermes_desktop_gpui::wire::Project;
use hermes_desktop_gpui::{
    gateway::Reply,
    project_board::short as short_reason,
    wire::{ActivityState, ListProjects, Method, ProjectPage, ProjectRef, SessionRow},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

pub(crate) const CAPABILITY: &str = "pantheon-r5-v1";
/// How long a deleted chat waits for Undo before the gateway hears of it.
pub(crate) const UNDO_WINDOW: Duration = Duration::from_secs(6);
/// How long a refused change's note stays on its row.
const NOTE_FOR: Duration = Duration::from_secs(5);
/// Longest chat or project name the client sends.
pub(crate) const NAME_LIMIT: usize = 120;

/// Colors that read on glass, dark and light, used until the backend's
/// `projects.palette` answers (and alongside whatever it assigned).
pub(crate) const FALLBACK_COLORS: [&str; 10] = [
    "#4f9dff", "#34c38f", "#f5a524", "#f25f7a", "#a78bfa", "#2dd4bf", "#fb7c3c", "#e879c9",
    "#84cc16", "#94a3b8",
];

/// A `projects.list` reply as a page, or why it is not one. A shape mismatch carries serde's message
/// (which field, which type) so the sidebar can say more than "unexpected response".
pub(crate) fn decode_project_page(reply: Reply) -> Result<ProjectPage, String> {
    match reply {
        Reply::Result(result) => serde_json::from_value(result)
            .map_err(|err| format!("Unexpected projects.list response: {err}")),
        other @ Reply::HydratedSnapshot(_) | other @ Reply::Refused(_) => {
            other.decode::<ListProjects>()
        }
    }
}

/// One line of a load failure for the sidebar and Settings: whitespace collapsed, cut at `max` characters.
pub(crate) fn one_line_reason(reason: &str, max: usize) -> String {
    let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProjectReply {
    pub project: Project,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PaletteReply {
    #[serde(default)]
    pub colors: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct HelperChoice {
    pub provider: String,
    #[serde(default)]
    pub model: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct HelperOption {
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct HelperOptions {
    pub current: HelperChoice,
    #[serde(default)]
    pub effective: Option<HelperChoice>,
    #[serde(default)]
    pub options: Vec<HelperOption>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SetProjectReply {
    #[serde(default)]
    pub project: Option<ProjectRef>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RevisionInfo {
    #[serde(default)]
    pub revision: Option<u64>,
    #[serde(default)]
    pub execution_generation: Option<u64>,
}

macro_rules! r5_method {
    ($name:ident, $method:literal, $reply:ty, {$($fields:tt)*}) => {
        #[derive(Debug, Serialize)]
        pub(crate) struct $name { $($fields)* }
        impl Method for $name {
            const NAME: &'static str = $method;
            type Reply = $reply;
        }
    };
}

r5_method!(ProjectPalette, "projects.palette", PaletteReply, {});
r5_method!(CreateProject, "projects.create", ProjectReply, {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
});
r5_method!(UpdateProject, "projects.update", ProjectReply, {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
});
r5_method!(DeleteProject, "projects.delete", serde_json::Value, { pub id: String });
r5_method!(SetProject, "session.set_project", SetProjectReply, {
    pub session_id: String,
    /// Serialized as `null` to detach.
    pub project_id: Option<String>,
});
r5_method!(MarkRead, "session.read", serde_json::Value, { pub session_id: String });
r5_method!(ReadHelper, "helper.options", HelperOptions, {});
r5_method!(SetHelper, "helper.set", HelperOptions, { pub provider: String, pub model: String });
r5_method!(ReadRevision, "session.info", RevisionInfo, { pub session_id: String });
r5_method!(MutateRow, "session.mutate", serde_json::Value, {
    pub session_id: String,
    pub request_id: String,
    pub operation: &'static str,
    pub expected_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_generation: Option<u64>,
    pub payload: serde_json::Value,
});
r5_method!(LegacyDelete, "session.delete", serde_json::Value, { pub session_id: String });
r5_method!(LegacyTitle, "session.title", serde_json::Value, {
    pub session_id: String,
    pub title: String,
});

/// A chat-row change the menu makes through `session.mutate`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowChange {
    Rename(String),
    Pin(bool),
    Delete,
}

impl RowChange {
    fn mutation(&self) -> (&'static str, serde_json::Value) {
        match self {
            Self::Rename(title) => ("rename", serde_json::json!({ "title": title })),
            Self::Pin(pinned) => ("sidebar", serde_json::json!({ "pinned": pinned })),
            Self::Delete => ("delete", serde_json::json!({})),
        }
    }

    fn failed(&self) -> &'static str {
        match self {
            Self::Rename(_) => "Name not saved",
            Self::Pin(true) => "Not pinned",
            Self::Pin(false) => "Still pinned",
            Self::Delete => "Not deleted",
        }
    }
}

pub(crate) enum PantheonOp {
    Projects,
    Logo(super::project_logo::LogoOp),
    Palette,
    Helper,
    HelperSet {
        previous: Option<HelperOptions>,
    },
    ProjectCreate {
        temp: String,
    },
    ProjectUpdate {
        previous: Project,
    },
    ProjectDelete {
        project: Project,
        index: usize,
    },
    SetProject {
        sid: String,
        token: u64,
    },
    Read,
    Revision {
        sid: String,
        change: RowChange,
        token: u64,
    },
    /// A closed chat: attach briefly for its revision, then detach.
    Attach {
        sid: String,
        change: RowChange,
        token: u64,
    },
    Mutate {
        sid: String,
        change: RowChange,
        token: u64,
        /// Detach this `(session_id, subscription_id)` once answered.
        detach: Option<(String, String)>,
    },
}

/// Optimistic edits on one chat row, newest wins.
#[derive(Clone, Debug, Default)]
pub(crate) struct RowEdit {
    pub title: Option<String>,
    pub pinned: Option<bool>,
    pub project: Option<Option<ProjectRef>>,
    /// The change in flight for each field: a late reply of a superseded
    /// change neither clears nor reverts the newer one.
    title_token: u64,
    pin_token: u64,
    project_token: u64,
}

impl RowEdit {
    fn is_empty(&self) -> bool {
        self.title.is_none() && self.pinned.is_none() && self.project.is_none()
    }
}

/// What a chat row shows: the stored row with every optimistic edit on top.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RowView {
    pub title: String,
    pub project: Option<ProjectRef>,
    pub agent: Option<String>,
    pub pinned: bool,
    /// The row has activity nobody has seen. True when the backend can't say.
    pub unread: bool,
    /// The newest thing the chat did, one plain line (`session_latest`); none on older gateways.
    pub line: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuPage {
    Main,
    Projects,
    /// A project's own menu: `RowMenu::sid` is the project's id.
    Project,
}

pub(crate) struct RowMenu {
    pub sid: String,
    pub position: Point<Pixels>,
    pub page: MenuPage,
    /// Keyboard highlight within the page.
    pub index: usize,
}

pub(crate) struct Renaming {
    pub sid: String,
    pub editor: Entity<Editor>,
}

pub(crate) struct PendingDelete {
    pub sid: String,
    pub row: SessionRow,
    pub index: usize,
    pub token: u64,
}

pub(crate) struct ProjectEdit {
    pub id: String,
    pub name: Entity<Editor>,
    pub instructions: Entity<Editor>,
    pub confirm_delete: bool,
}

const PROJECT_RETRY_DELAYS_MS: [u64; 3] = [500, 1_000, 2_000];

#[derive(Default, PartialEq, Eq)]
enum ProjectRead {
    #[default]
    Idle,
    InFlight,
    Backoff,
}

#[derive(Default)]
struct ProjectRefresh {
    read: ProjectRead,
    retries: usize,
    invalidated: bool,
}

impl ProjectRefresh {
    fn begin(&mut self) -> bool {
        if self.read != ProjectRead::Idle {
            return false;
        }
        self.read = ProjectRead::InFlight;
        self.invalidated = false;
        true
    }

    fn failed(&mut self, transient: bool) -> Option<Duration> {
        let delay = PROJECT_RETRY_DELAYS_MS
            .get(self.retries)
            .filter(|_| transient);
        if let Some(delay) = delay {
            self.retries += 1;
            self.read = ProjectRead::Backoff;
            Some(Duration::from_millis(*delay))
        } else {
            *self = Self::default();
            None
        }
    }

    fn recovered(&mut self) -> bool {
        std::mem::take(self).invalidated
    }
}

#[cfg(test)]
#[test]
fn project_reads_coalesce_and_retry_with_a_fresh_budget_after_recovery() {
    let mut refresh = ProjectRefresh::default();
    assert!(refresh.begin());
    assert!(!refresh.begin());
    refresh.invalidated = true;
    assert!(refresh.recovered());

    for delay in PROJECT_RETRY_DELAYS_MS {
        assert!(refresh.begin());
        assert_eq!(refresh.failed(true), Some(Duration::from_millis(delay)));
        assert!(!refresh.begin());
        refresh.read = ProjectRead::Idle;
    }
    assert!(refresh.begin());
    assert_eq!(refresh.failed(true), None);
    assert!(refresh.begin());
    assert_eq!(refresh.failed(false), None);
    assert!(refresh.begin());
    assert_eq!(refresh.failed(true), Some(Duration::from_millis(500)));
    refresh.read = ProjectRead::Idle;
    assert!(refresh.begin());
    assert!(!refresh.recovered());
    assert!(refresh.begin());
    assert_eq!(refresh.failed(true), Some(Duration::from_millis(500)));
}

#[derive(Default)]
pub(crate) struct Pantheon {
    pub supported: bool,
    pub projects: Vec<Project>,
    /// The last full `projects.list` page and its etag.
    pub projects_etag: Option<(String, Vec<Project>)>,
    pub projects_loaded: bool,
    pub projects_error: Option<String>,
    project_refresh: ProjectRefresh,
    pub palette: Vec<String>,
    pub helper: Option<HelperOptions>,
    pub helper_error: Option<String>,
    pub edits: BTreeMap<String, RowEdit>,
    /// Quiet notes on rows whose change the gateway refused.
    pub notes: BTreeMap<String, (String, Instant)>,
    /// Chats this client marked read, and when (the next list may predate it).
    pub read_marks: BTreeMap<String, Instant>,
    pub menu: Option<RowMenu>,
    pub menu_focus: Option<FocusHandle>,
    /// Where each chat row was last painted, so the keyboard can open its menu.
    pub row_bounds: std::rc::Rc<std::cell::RefCell<BTreeMap<String, gpui::Bounds<Pixels>>>>,
    /// The chat row under the pointer: its title fades under the hover actions.
    pub hovered: Option<String>,
    pub renaming: Option<Renaming>,
    pub deleting: Option<PendingDelete>,
    /// Deletes the gateway is deciding on, to restore if it refuses.
    pub sending_deletes: BTreeMap<String, PendingDelete>,
    pub undo_focus: Option<FocusHandle>,
    pub editing: Option<ProjectEdit>,
    pub project_note: Option<String>,
    pub projects_place: ProjectsPlace,
    pub logos: super::project_logo::Logos,
    save_token: u64,
    /// Live `prompt.enhanced` texts by what was typed, until history carries them.
    pub enhanced: BTreeMap<String, String>,
    /// Transcript rows whose sent text is unfolded.
    pub enhanced_open: BTreeSet<(u64, usize)>,
    token: u64,
}

/// Where Projects sits in the Chats settings, which start above it.
pub(crate) struct ProjectsPlace {
    pub scroll: ScrollHandle,
    pub anchor: ScrollAnchor,
}

impl Default for ProjectsPlace {
    fn default() -> Self {
        let scroll = ScrollHandle::new();
        Self {
            anchor: ScrollAnchor::for_handle(scroll.clone()),
            scroll,
        }
    }
}

impl Pantheon {
    pub(super) fn disconnect_projects(&mut self) {
        self.project_refresh = ProjectRefresh::default();
    }

    pub(super) fn reset_profile(&mut self) {
        // Delayed edit and delete callbacks must never match the new profile.
        *self = Self {
            token: self.token,
            ..Self::default()
        };
    }

    fn next_token(&mut self) -> u64 {
        self.token += 1;
        self.token
    }

    pub(crate) fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    /// The palette Settings offers: the curated colors, then any color the
    /// backend assigned that isn't one of them.
    pub(crate) fn colors(&self) -> Vec<String> {
        let mut colors: Vec<String> = if self.palette.is_empty() {
            FALLBACK_COLORS.iter().map(|c| (*c).to_owned()).collect()
        } else {
            self.palette.clone()
        };
        for project in &self.projects {
            let color = project.color.to_ascii_lowercase();
            if parse_color(&color).is_some()
                && !colors.iter().any(|c| c.eq_ignore_ascii_case(&color))
            {
                colors.push(color);
            }
        }
        colors
    }

    pub(crate) fn note(&self, sid: &str) -> Option<&str> {
        self.notes
            .get(sid)
            .filter(|(_, at)| at.elapsed() < NOTE_FOR)
            .map(|(text, _)| text.as_str())
    }
}

/// `#rrggbb` to 0xRRGGBB.
pub(crate) fn parse_color(color: &str) -> Option<u32> {
    let hex = color.trim().strip_prefix('#')?;
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

/// A trimmed, single-line name within the limit; `None` when blank.
pub(crate) fn clean_name(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed: String = line.chars().take(NAME_LIMIT).collect();
    let trimmed = trimmed.trim().to_owned();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Merge a stored row with its optimistic edits.
pub(crate) fn row_view(row: &SessionRow, edit: Option<&RowEdit>, read_locally: bool) -> RowView {
    RowView {
        title: edit
            .and_then(|edit| edit.title.clone())
            .unwrap_or_else(|| row.display_title()),
        project: edit
            .and_then(|edit| edit.project.clone())
            .unwrap_or_else(|| row.project.clone()),
        agent: row.agent_name.clone(),
        pinned: edit
            .and_then(|edit| edit.pinned)
            .unwrap_or(row.pinned == Some(true)),
        unread: row.unread.unwrap_or(true) && !read_locally,
        line: None,
    }
}

impl Workspace {
    pub(crate) fn pantheon_supported(&self) -> bool {
        self.pantheon.supported
    }

    /// `prompt.submit { enhance }`: only when this backend offers it.
    pub(crate) fn enhance_flag(&self) -> Option<bool> {
        (self.pantheon.supported && self.ui_settings.enhance_prompts).then_some(true)
    }

    /// After `runtime.describe`: learn whether this backend speaks round 5.
    pub(crate) fn mark_pantheon_supported(&mut self) {
        self.pantheon.supported = self.has_capability(CAPABILITY);
    }

    pub(crate) fn pantheon_connected(&mut self, cx: &mut Context<Self>) {
        self.mark_pantheon_supported();
        self.oracle_connected(cx);
        if self.pantheon.supported {
            self.load_projects(cx);
            if self.pantheon.palette.is_empty() {
                self.call(
                    Operation::Pantheon(PantheonOp::Palette),
                    ProjectPalette {},
                    cx,
                );
            }
            self.load_helper(cx);
            self.board_connected(cx);
        }
        cx.notify();
    }

    pub(crate) fn load_projects(&mut self, cx: &mut Context<Self>) {
        if !self.pantheon.supported
            || self.runtime.is_none()
            || !self.pantheon.project_refresh.begin()
        {
            return;
        }
        let if_none_match = self.compact_wire_supported().then(|| {
            self.pantheon
                .projects_etag
                .as_ref()
                .map_or_else(String::new, |(etag, _)| etag.clone())
        });
        if !self.call(
            Operation::Pantheon(PantheonOp::Projects),
            ListProjects { if_none_match },
            cx,
        ) {
            self.fail_projects(
                "Gateway connection cannot accept the request".into(),
                true,
                cx,
            );
        }
    }

    fn invalidate_projects(&mut self, cx: &mut Context<Self>) {
        if self.pantheon.project_refresh.read == ProjectRead::InFlight {
            self.pantheon.project_refresh.invalidated = true;
        }
        self.load_projects(cx);
    }

    pub(super) fn fail_projects(
        &mut self,
        reason: String,
        transient: bool,
        cx: &mut Context<Self>,
    ) {
        self.pantheon.projects_error = Some(reason);
        if let Some(delay) = self.pantheon.project_refresh.failed(transient) {
            let connection = self.connection;
            cx.spawn(async move |app, cx| {
                cx.background_executor().timer(delay).await;
                let _ = app.update(cx, |app, cx| {
                    if app.connection == connection
                        && app.pantheon.project_refresh.read == ProjectRead::Backoff
                    {
                        app.pantheon.project_refresh.read = ProjectRead::Idle;
                        app.load_projects(cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn load_helper(&mut self, cx: &mut Context<Self>) {
        if self.pantheon.supported {
            self.call(Operation::Pantheon(PantheonOp::Helper), ReadHelper {}, cx);
        }
    }

    /// What a chat is doing now: its live activity, else what the listed page said. The row's dot
    /// and its group both read this, so a chat with a live dot never sits under Done.
    pub(crate) fn row_activity(&self, row: &SessionRow) -> ActivityState {
        let sid = super::shell_state::session_id(row);
        self.activity
            .get(&sid)
            .map(|(activity, _)| activity.summary.state)
            .or_else(|| self.activity_rows.get(&sid).map(|activity| activity.state))
            .unwrap_or(if row.running {
                ActivityState::Working
            } else {
                ActivityState::Idle
            })
    }

    /// What a chat row shows right now.
    pub(crate) fn row_view(&self, row: &SessionRow) -> RowView {
        let sid = super::shell_state::session_id(row);
        let mut view = row_view(
            row,
            self.pantheon.edits.get(&sid),
            self.pantheon.read_marks.contains_key(&sid),
        );
        // A renamed project shows its new name everywhere at once.
        if let Some(project) = &mut view.project
            && let Some(known) = self.pantheon.project(&project.id)
        {
            *project = known.reference();
        }
        if !self.pantheon.supported {
            view.unread = true;
        }
        view.line = self.active_chats.line(row);
        view
    }

    /// The project shown for a tile: its row's (with edits), else the
    /// session info's (a brand-new chat before the list catches up).
    pub(crate) fn tile_project(&self, tile: &super::Tile) -> Option<ProjectRef> {
        if !self.pantheon.supported || self.is_home(tile) {
            return None;
        }
        let sid = tile.stored.as_deref()?;
        let from_row = self
            .rows
            .iter()
            .find(|row| super::shell_state::session_id(row) == sid || row.session_id == sid)
            .map(|row| self.row_view(row).project);
        let project = match from_row {
            Some(project) => project,
            None => self
                .pantheon
                .edits
                .get(sid)
                .and_then(|edit| edit.project.clone())
                .or_else(|| {
                    tile.session
                        .as_ref()
                        .map(|session| session.info.session_project.clone())
                })
                .flatten(),
        };
        project.map(|project| {
            self.pantheon
                .project(&project.id)
                .map(Project::reference)
                .unwrap_or(project)
        })
    }

    /// The agent who owns a tile's thread: its row's, else the session info's.
    pub(crate) fn tile_agent(&self, tile: &super::Tile) -> Option<String> {
        let sid = tile.stored.as_deref()?;
        self.rows
            .iter()
            .find(|row| super::shell_state::session_id(row) == sid || row.session_id == sid)
            .and_then(|row| row.agent_name.clone())
            .or_else(|| tile.session.as_ref()?.info.agent_name.clone())
    }

    /// The chat's name as rows show it (edits included), for headers.
    pub(crate) fn tile_title(&self, tile: &super::Tile) -> String {
        if self.is_home(tile) {
            return self.home_name().to_owned();
        }
        tile.stored
            .as_deref()
            .and_then(|sid| self.pantheon.edits.get(sid))
            .and_then(|edit| edit.title.clone())
            .unwrap_or_else(|| tile.title.clone())
    }

    /// A row that belongs in a chat list: never a Project Manager, by the gateway's mark or by the
    /// manager sessions this window resolved for its projects (G1).
    pub(crate) fn listed_chat(&self, row: &SessionRow) -> bool {
        row.is_chat()
            && !self.boards.pm.is_manager_session(&row.session_id)
            && !row
                .resolved_id
                .as_deref()
                .is_some_and(|resolved| self.boards.pm.is_manager_session(resolved))
    }

    /// Stored chats open in a tile right now.
    pub(crate) fn open_chats(&self) -> BTreeSet<String> {
        self.tabs
            .iter()
            .filter(|tile| !self.is_board_tile(tile.key))
            .filter_map(|tile| tile.stored.clone())
            .collect()
    }

    /// Chats on screen: every tile, or only the fullscreen one.
    pub(super) fn visible_chats(&self) -> Vec<String> {
        self.tabs
            .iter()
            // Conclave shows a different audience. It does not read main-chat notices or marks.
            .filter(|tile| !tile.showing_conclave())
            .filter(|tile| {
                if self.board_open() {
                    self.boards.shown == Some(tile.key)
                } else {
                    !self.is_board_tile(tile.key) && !self.tile_hidden(tile.key)
                }
            })
            .filter_map(|tile| tile.stored.clone())
            .collect()
    }

    /// Each frame: a chat visible in an open tile of a focused window is
    /// read. Marked here at once; `session.read` tells the other clients.
    pub(crate) fn sync_read_marks(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.pantheon.supported || !window.is_window_active() {
            return;
        }
        for sid in self.visible_chats() {
            let unread = self.rows.iter().any(|row| {
                (super::shell_state::session_id(row) == sid || row.session_id == sid)
                    && row.unread == Some(true)
            });
            let recent = self
                .pantheon
                .read_marks
                .get(&sid)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
            if unread && !recent {
                self.pantheon.read_marks.insert(sid.clone(), Instant::now());
                self.call(
                    Operation::Pantheon(PantheonOp::Read),
                    MarkRead { session_id: sid },
                    cx,
                );
                cx.notify();
            }
        }
    }

    /// A fresh list arrived: hide chats being deleted, settle read marks,
    /// and learn any project this client hasn't seen yet.
    pub(crate) fn pantheon_listed(&mut self, cx: &mut Context<Self>) {
        let hidden: BTreeSet<String> = self
            .pantheon
            .deleting
            .iter()
            .map(|pending| pending.sid.clone())
            .chain(self.pantheon.sending_deletes.keys().cloned())
            .collect();
        if !hidden.is_empty() {
            self.rows
                .retain(|row| !hidden.contains(&super::shell_state::session_id(row)));
        }
        self.settle_read_marks();
        let known = |id: &str| self.pantheon.projects.iter().any(|p| p.id == id);
        let unknown = self.rows.iter().any(|row| {
            row.project
                .as_ref()
                .is_some_and(|project| !known(&project.id))
        });
        if unknown && self.pantheon.projects_error.is_none() {
            self.load_projects(cx);
        }
    }

    /// Read marks older than the list are the backend's word now.
    fn settle_read_marks(&mut self) {
        let open = self.visible_chats();
        self.pantheon
            .read_marks
            .retain(|sid, at| at.elapsed() < Duration::from_secs(3) || open.contains(sid));
        // An open chat that stays on screen keeps its mark; a closed one
        // follows the backend's word from now on.
        let rows = &self.rows;
        self.pantheon.read_marks.retain(|sid, _| {
            rows.iter()
                .find(|row| super::shell_state::session_id(row) == *sid || row.session_id == *sid)
                .is_none_or(|row| row.unread == Some(true) || open.contains(sid))
        });
    }

    // --- the row menu -------------------------------------------------------

    pub(crate) fn open_row_menu(
        &mut self,
        sid: String,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(sid, MenuPage::Main, position, window, cx);
    }

    /// A chat's menu, or a project's when `page` says so.
    pub(crate) fn open_menu(
        &mut self,
        sid: String,
        page: MenuPage,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_rename(cx);
        let focus = self
            .pantheon
            .menu_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        self.pantheon.menu = Some(RowMenu {
            sid,
            position,
            page,
            index: 0,
        });
        focus.focus(window);
        cx.notify();
    }

    pub(crate) fn close_row_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pantheon.menu.take().is_some() {
            self.focus_draft(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn row(&self, sid: &str) -> Option<&SessionRow> {
        self.rows
            .iter()
            .find(|row| super::shell_state::session_id(row) == sid || row.session_id == sid)
    }

    fn edit(&mut self, sid: &str) -> &mut RowEdit {
        self.pantheon.edits.entry(sid.to_owned()).or_default()
    }

    fn drop_empty_edit(&mut self, sid: &str) {
        if self.pantheon.edits.get(sid).is_some_and(RowEdit::is_empty) {
            self.pantheon.edits.remove(sid);
        }
    }

    fn refuse(&mut self, sid: &str, note: impl Into<String>, cx: &mut Context<Self>) {
        self.pantheon
            .notes
            .insert(sid.to_owned(), (note.into(), Instant::now()));
        // Repaint once the note has had its time, so it leaves on its own.
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(NOTE_FOR).await;
            let _ = app.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn start_rename(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pantheon.menu = None;
        let title = self
            .row(&sid)
            .map(|row| self.row_view(row).title)
            .unwrap_or_default();
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(cx, "Chat name", true);
            editor.set_text(title, cx);
            editor
        });
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        editor.read(cx).focus.focus(window);
        editor.update(cx, |editor, cx| editor.select_all(cx));
        self.pantheon.renaming = Some(Renaming { sid, editor });
        cx.notify();
    }

    pub(crate) fn cancel_rename(&mut self, cx: &mut Context<Self>) -> bool {
        let had = self.pantheon.renaming.take().is_some();
        if had {
            cx.notify();
        }
        had
    }

    /// Enter in the inline rename: an empty name keeps the old one.
    pub(crate) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.pantheon.renaming.take() else {
            return;
        };
        let text = renaming.editor.read(cx).text.clone();
        let sid = renaming.sid;
        self.focus_draft(window, cx);
        let current = self.row(&sid).map(|row| self.row_view(row).title);
        match clean_name(&text) {
            None => self.refuse(&sid, "A chat needs a name", cx),
            Some(title) if Some(&title) == current.as_ref() => {}
            Some(title) => self.change_row(sid, RowChange::Rename(title), cx),
        }
        cx.notify();
    }

    pub(crate) fn toggle_pin(&mut self, sid: String, cx: &mut Context<Self>) {
        let pinned = self.row(&sid).is_some_and(|row| self.row_view(row).pinned);
        self.change_row(sid, RowChange::Pin(!pinned), cx);
    }

    /// Show the change now, then find the row's revision and send it.
    fn change_row(&mut self, sid: String, change: RowChange, cx: &mut Context<Self>) {
        let token = self.pantheon.next_token();
        match &change {
            RowChange::Rename(title) => {
                let edit = self.edit(&sid);
                edit.title = Some(title.clone());
                edit.title_token = token;
            }
            RowChange::Pin(pinned) => {
                let edit = self.edit(&sid);
                edit.pinned = Some(*pinned);
                edit.pin_token = token;
            }
            RowChange::Delete => {}
        }
        self.pantheon.notes.remove(&sid);
        // Ask for the current revision first, open chat or not: an open tile's copy goes stale as
        // soon as the gateway edits the chat itself (a project set, another window's rename).
        let sent = self.call(
            Operation::Pantheon(PantheonOp::Revision {
                sid: sid.clone(),
                change: change.clone(),
                token,
            }),
            ReadRevision {
                session_id: sid.clone(),
            },
            cx,
        );
        if !sent {
            self.change_failed(&sid, &change, token, "Offline".into(), cx);
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn send_mutation(
        &mut self,
        sid: String,
        session_id: String,
        change: RowChange,
        revision: u64,
        generation: Option<u64>,
        token: u64,
        detach: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let (operation, payload) = change.mutation();
        self.call(
            Operation::Pantheon(PantheonOp::Mutate {
                sid,
                change,
                token,
                detach,
            }),
            MutateRow {
                session_id,
                request_id: uuid::Uuid::new_v4().to_string(),
                operation,
                expected_revision: revision,
                expected_generation: generation.filter(|_| operation == "delete"),
                payload,
            },
            cx,
        )
    }

    fn change_failed(
        &mut self,
        sid: &str,
        change: &RowChange,
        token: u64,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        let current = match change {
            RowChange::Rename(_) => {
                let edit = self.edit(sid);
                let current = edit.title_token == token;
                if current {
                    edit.title = None;
                }
                current
            }
            RowChange::Pin(_) => {
                let edit = self.edit(sid);
                let current = edit.pin_token == token;
                if current {
                    edit.pinned = None;
                }
                current
            }
            RowChange::Delete => {
                self.restore_deleted(sid);
                true
            }
        };
        self.drop_empty_edit(sid);
        if current {
            let reason = short_reason(&reason);
            self.refuse(sid, format!("{} · {reason}", change.failed()), cx);
        }
    }

    fn change_saved(&mut self, sid: &str, change: &RowChange, token: u64, cx: &mut Context<Self>) {
        match change {
            RowChange::Rename(title) => {
                for row in self.rows.iter_mut().chain(self.history.rows.iter_mut()) {
                    if super::shell_state::session_id(row) == sid || row.session_id == sid {
                        row.title = title.clone();
                    }
                }
                for tile in &mut self.tabs {
                    if tile.stored.as_deref() == Some(sid) {
                        tile.title = title.clone();
                    }
                }
                let edit = self.edit(sid);
                if edit.title_token == token {
                    edit.title = None;
                }
            }
            RowChange::Pin(pinned) => {
                for row in &mut self.rows {
                    if super::shell_state::session_id(row) == sid || row.session_id == sid {
                        row.pinned = Some(*pinned);
                    }
                }
                let edit = self.edit(sid);
                if edit.pin_token == token {
                    edit.pinned = None;
                }
            }
            RowChange::Delete => {
                self.forget_page(sid);
                self.history
                    .rows
                    .retain(|row| super::shell_state::session_id(row) != sid);
                self.refresh_list(false, cx);
            }
        }
        self.drop_empty_edit(sid);
    }

    /// Change project (or `None` for no project). Two quick changes: the
    /// later one wins, and only its outcome is shown.
    pub(crate) fn set_row_project(
        &mut self,
        sid: String,
        project: Option<ProjectRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pantheon.menu = None;
        self.focus_draft(window, cx);
        let token = self.pantheon.next_token();
        let project_id = project.as_ref().map(|project| project.id.clone());
        let edit = self.edit(&sid);
        edit.project = Some(project);
        edit.project_token = token;
        self.pantheon.notes.remove(&sid);
        if !self.call(
            Operation::Pantheon(PantheonOp::SetProject {
                sid: sid.clone(),
                token,
            }),
            SetProject {
                session_id: sid.clone(),
                project_id,
            },
            cx,
        ) {
            self.project_failed(&sid, token, "Offline".into(), cx);
        }
        cx.notify();
    }

    fn project_failed(&mut self, sid: &str, token: u64, reason: String, cx: &mut Context<Self>) {
        let edit = self.edit(sid);
        if edit.project_token != token {
            return;
        }
        edit.project = None;
        self.drop_empty_edit(sid);
        self.refuse(
            sid,
            format!("Project unchanged · {}", short_reason(&reason)),
            cx,
        );
    }

    // --- delete with undo ---------------------------------------------------

    /// Delete hides the row at once and offers Undo above the list; the
    /// gateway hears of it when the undo window closes.
    pub(crate) fn delete_row(&mut self, sid: String, window: &mut Window, cx: &mut Context<Self>) {
        self.pantheon.menu = None;
        self.commit_pending_delete(cx);
        let Some(index) = self
            .rows
            .iter()
            .position(|row| super::shell_state::session_id(row) == sid || row.session_id == sid)
        else {
            return;
        };
        let row = self.rows.remove(index);
        // An open chat closes now: the gateway refuses to delete a live one,
        // and a deleted chat shouldn't stay on screen.
        let keys: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tile| tile.stored.as_deref() == Some(sid.as_str()))
            .map(|tile| tile.key)
            .collect();
        for key in keys {
            self.close_tile(key, window, cx);
        }
        let token = self.pantheon.next_token();
        self.pantheon.deleting = Some(PendingDelete {
            sid: sid.clone(),
            row,
            index,
            token,
        });
        let focus = self
            .pantheon
            .undo_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        // Next frame: the keystroke that chose Delete must not also press Undo.
        window.on_next_frame(move |window, _| focus.focus(window));
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(UNDO_WINDOW).await;
            let _ = app.update(cx, |app, cx| {
                if app
                    .pantheon
                    .deleting
                    .as_ref()
                    .is_some_and(|pending| pending.token == token)
                {
                    app.commit_pending_delete(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn undo_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = self.pantheon.deleting.take() {
            let index = pending.index.min(self.rows.len());
            self.rows.insert(index, pending.row);
            self.focus_draft(window, cx);
            cx.notify();
        }
    }

    /// Send the pending delete now (its window closed, or another began).
    pub(crate) fn commit_pending_delete(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pantheon.deleting.take() else {
            return;
        };
        let sid = pending.sid.clone();
        let token = pending.token;
        let change = RowChange::Delete;
        // The row stays hidden while the request runs; a refusal restores it.
        self.pantheon.sending_deletes.insert(sid.clone(), pending);
        if !self.call(
            Operation::Pantheon(PantheonOp::Revision {
                sid: sid.clone(),
                change: change.clone(),
                token,
            }),
            ReadRevision {
                session_id: sid.clone(),
            },
            cx,
        ) {
            self.change_failed(&sid, &change, token, "Offline".into(), cx);
        }
        cx.notify();
    }

    fn restore_deleted(&mut self, sid: &str) {
        if let Some(pending) = self.pantheon.sending_deletes.remove(sid) {
            let index = pending.index.min(self.rows.len());
            self.rows.insert(index, pending.row);
        }
    }

    // --- projects in Settings -----------------------------------------------

    /// Settings opened at Projects, scrolled into view.
    pub(crate) fn show_project_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(super::Overlay::Appearance, window, cx);
        self.settings_tab = 1;
        // The anchor knows its place only once Settings has been drawn.
        cx.on_next_frame(window, |_, window, cx| {
            cx.on_next_frame(window, |app, window, cx| {
                app.pantheon.projects_place.anchor.scroll_to(window, cx);
                cx.on_next_frame(window, |_, _, cx| cx.notify());
                cx.notify();
            });
            cx.notify();
        });
    }

    pub(crate) fn create_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pantheon.supported {
            return;
        }
        let colors = self.pantheon.colors();
        let used: BTreeSet<String> = self
            .pantheon
            .projects
            .iter()
            .map(|project| project.color.to_ascii_lowercase())
            .collect();
        let color = colors
            .iter()
            .find(|color| !used.contains(&color.to_ascii_lowercase()))
            .or(colors.first())
            .cloned()
            .unwrap_or_else(|| FALLBACK_COLORS[0].into());
        let temp = format!("new-{}", self.pantheon.next_token());
        let name = next_project_name(&self.pantheon.projects);
        self.pantheon.projects.push(Project {
            id: temp.clone(),
            name: name.clone(),
            color: color.clone(),
            instructions: None,
            auto_created: false,
            manager_name: None,
            icon: None,
        });
        self.pantheon.project_note = None;
        if !self.call(
            Operation::Pantheon(PantheonOp::ProjectCreate { temp: temp.clone() }),
            CreateProject {
                name,
                color: Some(color),
            },
            cx,
        ) {
            self.pantheon.projects.retain(|project| project.id != temp);
            self.pantheon.project_note = Some("Offline · project not created".into());
            cx.notify();
            return;
        }
        self.open_project_editor(temp, window, cx);
    }

    /// Settings → Projects, with this project's editor open.
    pub(crate) fn open_project_settings(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_project_settings(window, cx);
        if self
            .pantheon
            .editing
            .as_ref()
            .is_none_or(|edit| edit.id != id)
        {
            self.open_project_editor(id, window, cx);
        }
    }

    pub(crate) fn open_project_editor(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_project_edit(cx);
        if self
            .pantheon
            .editing
            .as_ref()
            .is_some_and(|edit| edit.id == id)
        {
            self.pantheon.editing = None;
            self.boards.fields = None;
            cx.notify();
            return;
        }
        if !id.starts_with("new-") {
            self.open_board_fields(id.clone(), cx);
        }
        let Some(project) = self.pantheon.project(&id).cloned() else {
            return;
        };
        let name = cx.new(|cx| {
            let mut editor = Editor::new(cx, "Project name", true);
            editor.set_text(project.name.clone(), cx);
            editor
        });
        let instructions = cx.new(|cx| {
            let mut editor = Editor::new(cx, "Special instructions for this project", false);
            editor.set_text(project.instructions.clone().unwrap_or_default(), cx);
            editor.min_height = gpui::px(66.);
            editor
        });
        // Typing saves itself a moment after it pauses.
        cx.observe(&name, |app, _, cx| app.schedule_project_save(cx))
            .detach();
        cx.observe(&instructions, |app, _, cx| app.schedule_project_save(cx))
            .detach();
        name.read(cx).focus.focus(window);
        name.update(cx, |editor, cx| editor.select_all(cx));
        self.pantheon.editing = Some(ProjectEdit {
            id,
            name,
            instructions,
            confirm_delete: false,
        });
        cx.notify();
    }

    fn schedule_project_save(&mut self, cx: &mut Context<Self>) {
        let token = self.pantheon.next_token();
        self.pantheon.save_token = token;
        cx.spawn(async move |app, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(700))
                .await;
            let _ = app.update(cx, |app, cx| {
                if app.pantheon.save_token == token {
                    app.write_project_edit(false, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Enter, or the editor closing: save now, and a blank name snaps back.
    pub(crate) fn save_project_edit(&mut self, cx: &mut Context<Self>) {
        self.pantheon.save_token = 0;
        self.write_project_edit(true, cx);
        self.save_board_fields(cx);
    }

    /// Write the open editor's name and instructions if they changed.
    fn write_project_edit(&mut self, settle: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.pantheon.editing.as_ref() else {
            return;
        };
        let id = edit.id.clone();
        let name_text = edit.name.read(cx).text.clone();
        let instructions = edit.instructions.read(cx).text.trim().to_owned();
        let Some(project) = self.pantheon.project(&id).cloned() else {
            return;
        };
        let name = clean_name(&name_text);
        let name_changed = name.as_ref().is_some_and(|name| *name != project.name);
        let instructions_changed = instructions != project.instructions.clone().unwrap_or_default();
        if name.is_none() && settle {
            // A blank name keeps the old one; the field shows it again.
            let old = project.name.clone();
            edit.name.update(cx, |editor, cx| editor.set_text(old, cx));
            self.pantheon.project_note = Some("A project needs a name".into());
        }
        if !name_changed && !instructions_changed {
            return;
        }
        self.update_project(
            project,
            name.filter(|_| name_changed),
            None,
            instructions_changed.then_some(instructions),
            cx,
        );
    }

    pub(crate) fn set_project_color(&mut self, id: String, color: String, cx: &mut Context<Self>) {
        if let Some(project) = self.pantheon.project(&id).cloned()
            && !project.color.eq_ignore_ascii_case(&color)
        {
            self.update_project(project, None, Some(color), None, cx);
        }
    }

    fn update_project(
        &mut self,
        previous: Project,
        name: Option<String>,
        color: Option<String>,
        instructions: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // A project still being created has no id the gateway knows yet.
        if previous.id.starts_with("new-") {
            if let Some(project) = self
                .pantheon
                .projects
                .iter_mut()
                .find(|project| project.id == previous.id)
            {
                if let Some(name) = name {
                    project.name = name;
                }
                if let Some(color) = color {
                    project.color = color;
                }
                if let Some(instructions) = instructions {
                    project.instructions = Some(instructions);
                }
            }
            cx.notify();
            return;
        }
        if let Some(project) = self
            .pantheon
            .projects
            .iter_mut()
            .find(|project| project.id == previous.id)
        {
            if let Some(name) = &name {
                project.name = name.clone();
            }
            if let Some(color) = &color {
                project.color = color.clone();
            }
            if let Some(instructions) = &instructions {
                project.instructions = Some(instructions.clone());
            }
        }
        self.pantheon.project_note = None;
        if !self.call(
            Operation::Pantheon(PantheonOp::ProjectUpdate {
                previous: previous.clone(),
            }),
            UpdateProject {
                id: previous.id.clone(),
                name,
                color,
                instructions,
            },
            cx,
        ) {
            self.revert_project(previous, "Offline".into());
        }
        cx.notify();
    }

    fn revert_project(&mut self, previous: Project, reason: String) {
        let name = previous.name.clone();
        if let Some(project) = self
            .pantheon
            .projects
            .iter_mut()
            .find(|project| project.id == previous.id)
        {
            *project = previous;
        }
        self.pantheon.project_note = Some(format!(
            "{name}: change not saved · {}",
            short_reason(&reason)
        ));
    }

    pub(crate) fn delete_project(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(edit) = self.pantheon.editing.as_mut().filter(|edit| edit.id == id) else {
            return;
        };
        if !edit.confirm_delete {
            edit.confirm_delete = true;
            cx.notify();
            return;
        }
        self.pantheon.editing = None;
        let Some(index) = self.pantheon.projects.iter().position(|p| p.id == id) else {
            return;
        };
        let project = self.pantheon.projects.remove(index);
        if project.id.starts_with("new-") {
            cx.notify();
            return;
        }
        if !self.call(
            Operation::Pantheon(PantheonOp::ProjectDelete {
                project: project.clone(),
                index,
            }),
            DeleteProject {
                id: project.id.clone(),
            },
            cx,
        ) {
            self.pantheon.projects.insert(index, project);
            self.pantheon.project_note = Some("Offline · project not deleted".into());
        }
        cx.notify();
    }

    pub(crate) fn choose_helper(&mut self, choice: HelperChoice, cx: &mut Context<Self>) {
        let previous = self.pantheon.helper.clone();
        if let Some(helper) = &mut self.pantheon.helper {
            if helper.current == choice {
                return;
            }
            helper.current = choice.clone();
        }
        self.pantheon.helper_error = None;
        if !self.call(
            Operation::Pantheon(PantheonOp::HelperSet {
                previous: previous.clone(),
            }),
            SetHelper {
                provider: choice.provider,
                model: choice.model,
            },
            cx,
        ) {
            self.pantheon.helper = previous;
            self.pantheon.helper_error = Some("Offline · helper unchanged".into());
        }
        cx.notify();
    }

    // --- events -------------------------------------------------------------

    /// `session.updated` (Auto routing, project detection) and
    /// `prompt.enhanced` on a chat open in tile `key`.
    pub(crate) fn pantheon_event(
        &mut self,
        key: u64,
        kind: &str,
        payload: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        match kind {
            "session.updated" => {
                let project: Option<Option<ProjectRef>> = payload
                    .get("project")
                    .map(|value| serde_json::from_value(value.clone()).ok().flatten());
                let sid = self
                    .tabs
                    .iter()
                    .find(|tile| tile.key == key)
                    .and_then(|tile| tile.stored.clone());
                if let Some(tile) = self.tile_mut(key)
                    && let Some(session) = &mut tile.session
                {
                    let info = &mut session.info;
                    let text = |name: &str| {
                        payload
                            .get(name)
                            .and_then(|v| v.as_str())
                            .map(str::to_owned)
                    };
                    if let Some(routed) = payload.get("auto_routed").and_then(|v| v.as_bool()) {
                        info.auto_routed = Some(routed);
                        info.route_reason = text("route_reason");
                        info.route_tier = text("route_tier");
                    }
                    if let Some(model) = text("model") {
                        info.model = Some(model);
                    }
                    if let Some(provider) = text("provider") {
                        info.provider = Some(provider);
                    }
                    if let Some(effort) = text("reasoning_effort") {
                        info.reasoning_effort = Some(effort);
                    }
                    if let Some(project) = &project {
                        info.session_project = project.clone();
                    }
                    // The gateway moved the chat to a seat that runs its model: the composer
                    // follows, and says so once.
                    if let Some(note) = text("route_notice") {
                        if let Some(choice) = tile.draft_model.as_mut()
                            && let (Some(model), Some(provider)) = (&info.model, &info.provider)
                            && choice.model == *model
                        {
                            choice.provider = provider.clone();
                        }
                        tile.quiet_notice = Some(note.clone());
                        tile.notice = Some(note);
                    }
                }
                if payload.get("route_notice").is_some() {
                    // A learned seat refusal changes which seats offer the model.
                    self.warm_model_catalog(cx);
                }
                if let Some(title) = payload
                    .get("title")
                    .and_then(|v| v.as_str())
                    .filter(|title| !title.trim().is_empty())
                    && let Some(tile) = self.tile_mut(key)
                {
                    tile.title = title.to_owned();
                }
                if let (Some(sid), Some(project)) = (sid, project) {
                    // Detection never overrides a hand-picked project in flight.
                    let picking = self
                        .pantheon
                        .edits
                        .get(&sid)
                        .is_some_and(|edit| edit.project.is_some());
                    if !picking {
                        for row in &mut self.rows {
                            if super::shell_state::session_id(row) == sid || row.session_id == sid {
                                row.project = project.clone();
                            }
                        }
                    }
                    let unknown = project
                        .as_ref()
                        .is_some_and(|p| self.pantheon.project(&p.id).is_none());
                    if unknown
                        || payload.get("project_created").and_then(|v| v.as_bool()) == Some(true)
                    {
                        if let Some(project) = &project
                            && self.pantheon.project(&project.id).is_none()
                        {
                            // Shown at once; projects.list fills in the rest.
                            self.pantheon.projects.push(Project {
                                id: project.id.clone(),
                                name: project.name.clone(),
                                color: project.color.clone(),
                                instructions: None,
                                auto_created: true,
                                manager_name: None,
                                icon: None,
                            });
                        }
                        self.invalidate_projects(cx);
                    }
                }
                cx.notify();
            }
            "prompt.enhanced" => {
                let text = payload.get("text").and_then(|v| v.as_str());
                let original = payload
                    .get("original_text")
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        // Older payloads: the pending send is what was typed.
                        self.tabs
                            .iter()
                            .find(|tile| tile.key == key)
                            .and_then(|tile| tile.optimistic.as_ref())
                            .map(|send| send.text.as_str())
                    });
                if let (Some(text), Some(original)) = (text, original)
                    && text != original
                {
                    self.pantheon
                        .enhanced
                        .insert(original.to_owned(), text.to_owned());
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// The enhanced prompt behind a user row: from history, else live.
    pub(crate) fn enhanced_text(
        &self,
        message: &hermes_desktop_gpui::wire::Message,
    ) -> Option<String> {
        if message.role != "user" {
            return None;
        }
        message
            .enhanced_text()
            .or_else(|| self.pantheon.enhanced.get(&message.text()).cloned())
    }

    // --- replies ------------------------------------------------------------

    pub(super) fn finish_pantheon(&mut self, op: PantheonOp, reply: Reply, cx: &mut Context<Self>) {
        match op {
            PantheonOp::Projects => match decode_project_page(reply) {
                Ok(mut page) => {
                    // `not_modified` stands for the cached page it matched: install that page as a
                    // full reply would be (optimistic local edits are replaced either way).
                    if page.not_modified == Some(true) {
                        let Some((_, projects)) = self
                            .pantheon
                            .projects_etag
                            .as_ref()
                            .filter(|(etag, _)| page.etag.as_ref() == Some(etag))
                        else {
                            self.pantheon.projects_etag = None;
                            self.fail_projects(
                                "Unexpected projects.list response".into(),
                                false,
                                cx,
                            );
                            return;
                        };
                        page.projects = projects.clone();
                    } else {
                        self.pantheon.projects_etag =
                            page.etag.clone().map(|etag| (etag, page.projects.clone()));
                    }
                    // Keep projects still being created, so their editor stays.
                    let pending: Vec<Project> = self
                        .pantheon
                        .projects
                        .iter()
                        .filter(|project| project.id.starts_with("new-"))
                        .cloned()
                        .collect();
                    self.pantheon.projects = page.projects;
                    self.pantheon.projects.extend(pending);
                    self.pantheon.projects_loaded = true;
                    self.pantheon.projects_error = None;
                    self.load_logos(cx);
                    if self.pantheon.project_refresh.recovered() {
                        self.load_projects(cx);
                    }
                }
                Err(reason) => {
                    let transient = matches!(
                        reason.as_str(),
                        "projects busy" | "runtime draining" | "queue full"
                    );
                    self.fail_projects(reason, transient, cx);
                }
            },
            PantheonOp::Logo(op) => self.finish_logo(op, reply),
            PantheonOp::Palette => {
                if let Ok(palette) = reply.decode::<ProjectPalette>() {
                    self.pantheon.palette = palette
                        .colors
                        .into_iter()
                        .filter(|color| parse_color(color).is_some())
                        .collect();
                }
            }
            PantheonOp::Helper => match reply.decode::<ReadHelper>() {
                Ok(helper) => {
                    self.pantheon.helper = Some(helper);
                    self.pantheon.helper_error = None;
                }
                Err(reason) => self.pantheon.helper_error = Some(short_reason(&reason)),
            },
            PantheonOp::HelperSet { previous } => match reply.decode::<SetHelper>() {
                Ok(helper) => self.pantheon.helper = Some(helper),
                Err(reason) => {
                    self.pantheon.helper = previous;
                    self.pantheon.helper_error =
                        Some(format!("Helper unchanged · {}", short_reason(&reason)));
                }
            },
            PantheonOp::ProjectCreate { temp } => match reply.decode::<CreateProject>() {
                Ok(created) => {
                    let local = self
                        .pantheon
                        .projects
                        .iter()
                        .find(|project| project.id == temp)
                        .cloned();
                    let id = created.project.id.clone();
                    if let Some(project) = self
                        .pantheon
                        .projects
                        .iter_mut()
                        .find(|project| project.id == temp)
                    {
                        *project = created.project.clone();
                    }
                    if let Some(edit) = &mut self.pantheon.editing
                        && edit.id == temp
                    {
                        edit.id = id.clone();
                        self.open_board_fields(id.clone(), cx);
                    }
                    self.invalidate_projects(cx);
                    // Edits made while it was being created follow now.
                    if let Some(local) = local {
                        let name = (local.name != created.project.name).then_some(local.name);
                        let color = (local.color != created.project.color).then_some(local.color);
                        let instructions = local.instructions.filter(|text| !text.is_empty());
                        if name.is_some() || color.is_some() || instructions.is_some() {
                            self.update_project(created.project, name, color, instructions, cx);
                        }
                    }
                }
                Err(reason) => {
                    self.pantheon.projects.retain(|project| project.id != temp);
                    if self
                        .pantheon
                        .editing
                        .as_ref()
                        .is_some_and(|edit| edit.id == temp)
                    {
                        self.pantheon.editing = None;
                    }
                    self.pantheon.project_note =
                        Some(format!("Project not created · {}", short_reason(&reason)));
                }
            },
            PantheonOp::ProjectUpdate { previous } => match reply.decode::<UpdateProject>() {
                Ok(updated) => {
                    if let Some(project) = self
                        .pantheon
                        .projects
                        .iter_mut()
                        .find(|project| project.id == updated.project.id)
                    {
                        *project = updated.project;
                    }
                }
                Err(reason) => {
                    let edit_open = self
                        .pantheon
                        .editing
                        .as_ref()
                        .filter(|edit| edit.id == previous.id)
                        .map(|edit| (edit.name.clone(), edit.instructions.clone()));
                    let (name, instructions) = (
                        previous.name.clone(),
                        previous.instructions.clone().unwrap_or_default(),
                    );
                    self.revert_project(previous, reason);
                    if let Some((name_editor, instructions_editor)) = edit_open {
                        name_editor.update(cx, |editor, cx| editor.set_text(name, cx));
                        instructions_editor
                            .update(cx, |editor, cx| editor.set_text(instructions, cx));
                    }
                }
            },
            PantheonOp::ProjectDelete { project, index } => {
                match reply.decode::<DeleteProject>() {
                    Ok(_) => {
                        self.invalidate_projects(cx);
                        // Its chats stay, without a project.
                        for row in self.rows.iter_mut().chain(self.history.rows.iter_mut()) {
                            if row.project.as_ref().is_some_and(|p| p.id == project.id) {
                                row.project = None;
                            }
                        }
                        for tile in &mut self.tabs {
                            if let Some(session) = &mut tile.session
                                && session
                                    .info
                                    .session_project
                                    .as_ref()
                                    .is_some_and(|p| p.id == project.id)
                            {
                                session.info.session_project = None;
                            }
                        }
                    }
                    Err(reason) => {
                        let index = index.min(self.pantheon.projects.len());
                        let name = project.name.clone();
                        self.pantheon.projects.insert(index, project);
                        self.pantheon.project_note =
                            Some(format!("{name} not deleted · {}", short_reason(&reason)));
                    }
                }
            }
            PantheonOp::SetProject { sid, token } => match reply.decode::<SetProject>() {
                Ok(answer) => {
                    let current = self
                        .pantheon
                        .edits
                        .get(&sid)
                        .is_some_and(|edit| edit.project_token == token);
                    if current {
                        for row in self.rows.iter_mut().chain(self.history.rows.iter_mut()) {
                            if super::shell_state::session_id(row) == sid || row.session_id == sid {
                                row.project = answer.project.clone();
                            }
                        }
                        for tile in &mut self.tabs {
                            if tile.stored.as_deref() == Some(sid.as_str())
                                && let Some(session) = &mut tile.session
                            {
                                session.info.session_project = answer.project.clone();
                            }
                        }
                        if let Some(edit) = self.pantheon.edits.get_mut(&sid) {
                            edit.project = None;
                        }
                        self.drop_empty_edit(&sid);
                    }
                }
                Err(reason) => self.project_failed(&sid, token, reason, cx),
            },
            PantheonOp::Read => {}
            PantheonOp::Revision { sid, change, token } => match reply.decode::<ReadRevision>() {
                Ok(RevisionInfo {
                    revision: Some(revision),
                    execution_generation,
                }) => {
                    if !self.send_mutation(
                        sid.clone(),
                        sid.clone(),
                        change.clone(),
                        revision,
                        execution_generation,
                        token,
                        None,
                        cx,
                    ) {
                        self.change_failed(&sid, &change, token, "Offline".into(), cx);
                    }
                }
                // A gateway whose `session.info` has no revision: an open tile's copy, else
                // attach briefly for it.
                _ => {
                    let open = self.tabs.iter().find_map(|tile| {
                        (tile.stored.as_deref() == Some(sid.as_str()))
                            .then(|| tile.session.as_ref())
                            .flatten()
                            .and_then(|session| {
                                session.revision.map(|revision| {
                                    (session.session_id.clone(), revision, tile.generation)
                                })
                            })
                    });
                    if let Some((session_id, revision, generation)) = open {
                        if !self.send_mutation(
                            sid.clone(),
                            session_id,
                            change.clone(),
                            revision,
                            Some(generation),
                            token,
                            None,
                            cx,
                        ) {
                            self.change_failed(&sid, &change, token, "Offline".into(), cx);
                        }
                    } else if !self.call(
                        Operation::Pantheon(PantheonOp::Attach {
                            sid: sid.clone(),
                            change: change.clone(),
                            token,
                        }),
                        hermes_desktop_gpui::wire::Resume {
                            session_id: sid.clone(),
                            display_projection: false,
                            omit_messages: true,
                            display_only: false,
                            include_inventory: self.compact_wire_supported().then_some(false),
                            if_none_match: None,
                            after_message_count: None,
                            after_display_count: None,
                            prefix_etag: None,
                            compact_artifacts: false,
                        },
                        cx,
                    ) {
                        self.change_failed(&sid, &change, token, "Offline".into(), cx);
                    }
                }
            },
            PantheonOp::Attach { sid, change, token } => {
                match reply.decode::<hermes_desktop_gpui::wire::Resume>() {
                    Ok(snapshot) => {
                        let detach = Some((
                            snapshot.session_id.clone(),
                            snapshot.subscription_id.clone(),
                        ));
                        match snapshot.revision {
                            Some(revision) => {
                                if !self.send_mutation(
                                    sid.clone(),
                                    snapshot.session_id.clone(),
                                    change.clone(),
                                    revision,
                                    Some(snapshot.execution_generation),
                                    token,
                                    detach,
                                    cx,
                                ) {
                                    self.change_failed(&sid, &change, token, "Offline".into(), cx);
                                }
                            }
                            None => {
                                self.detach_quietly(detach, cx);
                                self.legacy_change(sid, change, token, cx);
                            }
                        }
                    }
                    Err(_) => self.legacy_change(sid, change, token, cx),
                }
            }
            PantheonOp::Mutate {
                sid,
                change,
                token,
                detach,
            } => {
                let legacy_after = detach.is_some();
                self.detach_quietly(detach, cx);
                match reply.decode::<MutateRow>() {
                    Ok(_) => {
                        if change == RowChange::Delete {
                            self.pantheon.sending_deletes.remove(&sid);
                        }
                        self.change_saved(&sid, &change, token, cx);
                    }
                    // A brief attach may itself block a delete; the stored
                    // verb takes over once detached.
                    Err(_) if legacy_after && change == RowChange::Delete => {
                        self.legacy_change(sid, change, token, cx)
                    }
                    Err(reason) => self.change_failed(&sid, &change, token, reason, cx),
                }
            }
        }
        cx.notify();
    }

    fn detach_quietly(&mut self, detach: Option<(String, String)>, cx: &mut Context<Self>) {
        let Some((session_id, subscription_id)) = detach else {
            return;
        };
        // A tile that opened the chat meanwhile keeps its own subscription.
        if self.tabs.iter().any(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|session| session.subscription_id == subscription_id)
        }) {
            return;
        }
        self.call(
            Operation::Detach,
            hermes_desktop_gpui::wire::Detach {
                session_id,
                subscription_id,
            },
            cx,
        );
    }

    fn legacy_change(
        &mut self,
        sid: String,
        change: RowChange,
        token: u64,
        cx: &mut Context<Self>,
    ) {
        let sent = match &change {
            RowChange::Rename(title) => self.call(
                Operation::Pantheon(PantheonOp::Mutate {
                    sid: sid.clone(),
                    change: change.clone(),
                    token,
                    detach: None,
                }),
                LegacyTitle {
                    session_id: sid.clone(),
                    title: title.clone(),
                },
                cx,
            ),
            RowChange::Delete => self.call(
                Operation::Pantheon(PantheonOp::Mutate {
                    sid: sid.clone(),
                    change: change.clone(),
                    token,
                    detach: None,
                }),
                LegacyDelete {
                    session_id: sid.clone(),
                },
                cx,
            ),
            RowChange::Pin(_) => false,
        };
        if !sent {
            self.change_failed(
                &sid,
                &change,
                token,
                "This chat can't be changed here".into(),
                cx,
            );
        }
    }

    pub(crate) fn pantheon_observation(&self) -> serde_json::Value {
        let pantheon = &self.pantheon;
        serde_json::json!({
            "supported": pantheon.supported,
            "projects": pantheon.projects.iter().map(|p| serde_json::json!({
                "id": p.id, "name": p.name, "color": p.color,
                "instructions": p.instructions, "auto": p.auto_created,
                "icon": p.icon})).collect::<Vec<_>>(),
            "helper": pantheon.helper.as_ref().map(|h| serde_json::json!({
                "provider": h.current.provider, "model": h.current.model,
                "options": h.options.len()})),
            "rows": self.rows.iter().take(60).map(|row| {
                let view = self.row_view(row);
                let sid = super::shell_state::session_id(row);
                let working = self.row_activity(row) != ActivityState::Idle;
                serde_json::json!({"id": sid, "title": view.title, "agent": view.agent,
                    "project": view.project.map(|p| p.name), "pinned": view.pinned,
                    "unread": view.unread, "running": working})
            }).collect::<Vec<_>>(),
            "tiles": self.tabs.iter().map(|tile| serde_json::json!({
                "sid": tile.stored, "title": self.tile_title(tile),
                "agent": self.tile_agent(tile),
                "project": self.tile_project(tile).map(|p| p.name)})).collect::<Vec<_>>(),
            "notes": pantheon.notes.iter().filter(|(_, (_, at))| at.elapsed() < NOTE_FOR)
                .map(|(sid, (note, _))| (sid.clone(), note.clone())).collect::<BTreeMap<_, _>>(),
            "menu": pantheon.menu.as_ref().map(|menu| serde_json::json!({
                "sid": menu.sid, "page": format!("{:?}", menu.page), "index": menu.index})),
            "renaming": pantheon.renaming.as_ref().map(|r| r.sid.clone()),
            "deleting": pantheon.deleting.as_ref().map(|d| d.sid.clone()),
            "editingProject": pantheon.editing.as_ref().map(|e| e.id.clone()),
            "confirmDelete": pantheon.editing.as_ref().is_some_and(|e| e.confirm_delete),
            "projectNote": pantheon.project_note,
            "logoNote": pantheon.logos.note(),
            "enhance": self.ui_settings.enhance_prompts,
            "enhanced": pantheon.enhanced.len(),
            "enhancedOpen": pantheon.enhanced_open.len(),
            "readMarks": pantheon.read_marks.keys().collect::<Vec<_>>(),
        })
    }
}

/// Whether a turn started or finished between two `session.active_list` polls. A chat out of sight,
/// or open in another window, has no stream here: its row's order, running dot and unread ink are
/// stale until the list is read again.
pub(crate) fn turns_changed(
    before: &BTreeMap<String, hermes_desktop_gpui::wire::ActivitySummary>,
    after: &BTreeMap<String, hermes_desktop_gpui::wire::ActivitySummary>,
) -> bool {
    use hermes_desktop_gpui::wire::ActivityState;
    let busy = |rows: &BTreeMap<String, hermes_desktop_gpui::wire::ActivitySummary>,
                sid: &String| {
        rows.get(sid)
            .is_some_and(|activity| activity.state != ActivityState::Idle)
    };
    before
        .keys()
        .chain(after.keys())
        .any(|sid| busy(before, sid) != busy(after, sid))
}

fn next_project_name(projects: &[Project]) -> String {
    (1..)
        .map(|n| {
            if n == 1 {
                "New project".to_owned()
            } else {
                format!("New project {n}")
            }
        })
        .find(|name| !projects.iter().any(|project| &project.name == name))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(json: serde_json::Value) -> SessionRow {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn the_list_is_read_again_when_a_turn_starts_or_finishes_elsewhere() {
        use hermes_desktop_gpui::wire::{ActivityState, ActivitySummary};
        let polled = |rows: &[(&str, ActivityState)]| -> BTreeMap<String, ActivitySummary> {
            rows.iter()
                .map(|(sid, state)| {
                    (
                        (*sid).to_owned(),
                        ActivitySummary {
                            state: *state,
                            name: String::new(),
                            reason: String::new(),
                            last_activity_at: None,
                        },
                    )
                })
                .collect()
        };
        let idle = polled(&[("a", ActivityState::Idle)]);
        let working = polled(&[("a", ActivityState::Working)]);
        assert!(turns_changed(&idle, &working), "a turn started");
        assert!(turns_changed(&working, &idle), "a turn finished");
        assert!(
            turns_changed(&working, &polled(&[])),
            "a running chat left the feed"
        );
        assert!(
            !turns_changed(&working, &working),
            "still running: no refresh every poll"
        );
        assert!(
            !turns_changed(&idle, &polled(&[])),
            "an idle chat closing changes nothing"
        );
    }

    #[test]
    fn rows_merge_optimistic_edits_and_read_marks() {
        let stored = row(serde_json::json!({
            "session_id": "s", "title": "Add streak badges", "running": false, "resolved_id": null,
            "project": {"id": "p", "name": "Gimme", "color": "#4f9dff"}, "unread": true,
            "pinned": false}));
        let plain = row_view(&stored, None, false);
        assert_eq!(plain.title, "Add streak badges");
        assert_eq!(plain.project.as_ref().unwrap().name, "Gimme");
        assert!(plain.unread && !plain.pinned);
        let edit = RowEdit {
            title: Some("Streaks".into()),
            pinned: Some(true),
            project: Some(None),
            ..Default::default()
        };
        let edited = row_view(&stored, Some(&edit), true);
        assert_eq!(edited.title, "Streaks");
        assert!(edited.project.is_none() && edited.pinned && !edited.unread);
        // An older backend says nothing about read state: rows stay at full ink.
        let old = row(serde_json::json!({
            "session_id": "s", "title": "x", "running": false, "resolved_id": null}));
        assert!(row_view(&old, None, false).unread);
    }

    #[test]
    fn names_are_one_trimmed_line_within_the_limit() {
        assert_eq!(
            clean_name("  Fix   the\nlauncher "),
            Some("Fix the launcher".into())
        );
        assert_eq!(clean_name("   \n "), None);
        assert_eq!(
            clean_name(&"x".repeat(500)).unwrap().chars().count(),
            NAME_LIMIT
        );
    }

    #[test]
    fn colors_parse_and_the_palette_keeps_assigned_ones() {
        assert_eq!(parse_color("#4f9dff"), Some(0x4f9dff));
        assert_eq!(parse_color("4f9dff"), None);
        assert_eq!(parse_color("#4f9"), None);
        let mut pantheon = Pantheon::default();
        assert_eq!(pantheon.colors().len(), FALLBACK_COLORS.len());
        pantheon.projects.push(Project {
            id: "p".into(),
            name: "Odd".into(),
            color: "#123456".into(),
            instructions: None,
            auto_created: true,
            manager_name: None,
            icon: None,
        });
        assert!(pantheon.colors().iter().any(|color| color == "#123456"));
    }

    #[test]
    fn requests_match_the_round_five_contract() {
        let detach = serde_json::to_value(SetProject {
            session_id: "s".into(),
            project_id: None,
        })
        .unwrap();
        assert_eq!(
            detach,
            serde_json::json!({"session_id": "s", "project_id": null})
        );
        let pin = RowChange::Pin(true).mutation();
        assert_eq!(pin, ("sidebar", serde_json::json!({"pinned": true})));
        assert_eq!(RowChange::Rename("A".into()).mutation().0, "rename");
        let update = serde_json::to_value(UpdateProject {
            id: "p".into(),
            name: None,
            color: Some("#34c38f".into()),
            instructions: None,
        })
        .unwrap();
        assert_eq!(update, serde_json::json!({"id": "p", "color": "#34c38f"}));
        assert_eq!(SetProject::NAME, "session.set_project");
        assert_eq!(MarkRead::NAME, "session.read");
        assert_eq!(ReadHelper::NAME, "helper.options");
        let helper: HelperOptions = serde_json::from_value(serde_json::json!({
            "current": {"provider": "auto", "model": ""},
            "effective": {"provider": "claude-max", "model": "claude-haiku-5-5"},
            "options": [{"provider": "auto", "model": "", "label": "Automatic (first available)"}]}))
        .unwrap();
        assert_eq!(helper.options[0].label, "Automatic (first available)");
    }

    #[test]
    fn new_projects_get_a_free_name_and_refusals_a_short_reason() {
        let mut projects = Vec::new();
        assert_eq!(next_project_name(&projects), "New project");
        projects.push(Project {
            id: "a".into(),
            name: "New project".into(),
            color: String::new(),
            instructions: None,
            auto_created: false,
            manager_name: None,
            icon: None,
        });
        assert_eq!(next_project_name(&projects), "New project 2");
        assert_eq!(
            short_reason("revision_conflict\ntrace"),
            "revision_conflict"
        );
        assert_eq!(short_reason(""), "refused");
    }

    /// `projects.list` exactly as tui_gateway/methods_projects.py answers a client that sends no
    /// `if_none_match` (tests/tui_gateway/test_projects_list_wire_shape.py pins the same shape):
    /// no `etag`, a folder project's `color` is an explicit null, and a Windows folder path.
    fn non_compact_projects_list() -> serde_json::Value {
        serde_json::json!({
            "projects": [
                {
                    "id": "p1", "slug": "plain", "name": "Plain", "description": null, "icon": null,
                    "color": null, "board_slug": null, "primary_path": "C:\\Users\\Noah\\src\\plain",
                    "instructions": "", "auto_created": false, "archived": false, "created_at": 1,
                    "folders": [{
                        "path": "C:\\Users\\Noah\\src\\plain", "label": null,
                        "is_primary": true, "added_at": 1
                    }]
                },
                {
                    "id": "p2", "slug": "tinted", "name": "Tinted", "description": null, "icon": null,
                    "color": "#4f9dff", "board_slug": null, "primary_path": null,
                    "instructions": "Be brief", "auto_created": true, "archived": false,
                    "created_at": 2, "folders": []
                }
            ],
            "active_id": null
        })
    }

    #[test]
    fn the_non_compact_projects_list_decodes() {
        let page = decode_project_page(Reply::Result(non_compact_projects_list()))
            .expect("the gateway's own projects.list reply decodes");
        assert_eq!(page.etag, None);
        assert_eq!(page.not_modified, None);
        assert_eq!(page.projects.len(), 2);
        assert_eq!(page.projects[0].color, "");
        assert!(!page.projects[0].auto_created);
        assert_eq!(page.projects[1].color, "#4f9dff");
        assert_eq!(page.projects[1].instructions.as_deref(), Some("Be brief"));
        assert!(page.projects[1].auto_created);
    }

    #[test]
    fn the_compact_projects_list_still_decodes() {
        let mut reply = non_compact_projects_list();
        reply["etag"] = "0123456789abcdef".into();
        let page = decode_project_page(Reply::Result(reply)).unwrap();
        assert_eq!(page.etag.as_deref(), Some("0123456789abcdef"));
        let page = decode_project_page(Reply::Result(
            serde_json::json!({"projects": [], "etag": "0123456789abcdef", "not_modified": true}),
        ))
        .unwrap();
        assert_eq!(page.not_modified, Some(true));
    }

    #[test]
    fn a_shape_mismatch_names_the_field_and_a_refusal_keeps_its_reason() {
        let reason = decode_project_page(Reply::Result(
            serde_json::json!({"projects": [{"id": "p", "name": null}]}),
        ))
        .unwrap_err();
        assert!(reason.starts_with("Unexpected projects.list response: "));
        assert!(reason.contains("expected a string"), "{reason}");
        assert_eq!(
            decode_project_page(Reply::Refused("permission denied".into())).unwrap_err(),
            "permission denied"
        );
    }

    #[test]
    fn a_load_failure_shows_as_one_truncated_line() {
        assert_eq!(
            one_line_reason("permission\n denied", 40),
            "permission denied"
        );
        let long = "x".repeat(100);
        let line = one_line_reason(&long, 20);
        assert_eq!(line.chars().count(), 20);
        assert!(line.ends_with('…'));
    }
}
