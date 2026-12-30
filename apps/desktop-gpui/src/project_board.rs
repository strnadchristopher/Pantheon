//! Project boards (`projects.board.*`): the exact wire contract and the pure
//! model the window draws. A board is a lens over the project's own chats: a
//! card's chat is the real session, never a copy, and To Do is the person's
//! own list that no agent reads.
use crate::approvals::WaitKind;
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The longest task text the client keeps or sends (the composer's own limit).
pub const BODY_LIMIT: usize = 64 * 1024;
/// Unsent To Do texts kept on this device, across every project.
pub const SAVED_DRAFTS: usize = 64;
const TITLE_LIMIT: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Todo,
    Triage,
    Running,
    NeedsYou,
    PrOpen,
    Done,
    /// A status this client does not know yet: never shown, never moved.
    #[serde(other)]
    Unknown,
}

/// The board's lanes. PR Open shares Done's lane: finished work, with an open pull
/// request still marked on its card and its Merge kept behind the confirmation.
pub const LANES: usize = 5;

impl Status {
    pub const COLUMNS: [Status; LANES] = [
        Status::Todo,
        Status::Triage,
        Status::Running,
        Status::NeedsYou,
        Status::Done,
    ];

    /// Every status the gateway sends, in board order (observations and tests).
    pub const ALL: [Status; 6] = [
        Status::Todo,
        Status::Triage,
        Status::Running,
        Status::NeedsYou,
        Status::PrOpen,
        Status::Done,
    ];

    /// The lane a card of this status is drawn in.
    pub fn lane(self) -> Status {
        match self {
            Self::PrOpen => Self::Done,
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Todo => "To Do",
            Self::Triage => "Triage",
            Self::Running => "In Progress",
            Self::NeedsYou => "Needs You",
            Self::PrOpen => "PR Open",
            Self::Done => "Done",
            Self::Unknown => "",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Triage => "triage",
            Self::Running => "running",
            Self::NeedsYou => "needs_you",
            Self::PrOpen => "pr_open",
            Self::Done => "done",
            Self::Unknown => "unknown",
        }
    }

    pub fn column(self) -> Option<usize> {
        let lane = self.lane();
        Self::COLUMNS.iter().position(|status| *status == lane)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Triage,
    Shelve,
    Retry,
    Reopen,
    Merge,
    /// Take Done work off the board. The chat itself is kept.
    Dismiss,
    /// Mark done: the person read the result and nothing is left to do. It
    /// holds until they send the chat something new.
    Complete,
}

impl Action {
    /// The column a card shows in while the gateway decides. A merge stays put:
    /// it is never shown as done before the gateway says so.
    pub fn target(self, from: Status) -> Status {
        match self {
            Self::Triage | Self::Retry | Self::Reopen => Status::Triage,
            Self::Shelve => Status::Todo,
            Self::Complete => Status::Done,
            Self::Merge | Self::Dismiss => from,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Triage => "Start",
            Self::Shelve => "Stop",
            Self::Retry => "Retry",
            Self::Reopen => "Reopen",
            Self::Merge => "Merge…",
            Self::Dismiss => "Dismiss",
            Self::Complete => "Mark done",
        }
    }

    /// The `board-action:<name>` probe and test name.
    pub fn name(self) -> String {
        self.label()
            .trim_end_matches('…')
            .to_lowercase()
            .replace(' ', "-")
    }

    pub fn pending(self) -> &'static str {
        match self {
            Self::Triage => "Starting…",
            Self::Shelve => "Stopping…",
            Self::Retry => "Retrying…",
            Self::Reopen => "Reopening…",
            Self::Merge => "Merging…",
            Self::Dismiss => "Dismissing…",
            Self::Complete => "Marking done…",
        }
    }

    pub fn refused(self) -> &'static str {
        match self {
            Self::Triage => "Not started",
            Self::Shelve => "Not stopped",
            Self::Retry => "Not retried",
            Self::Reopen => "Not reopened",
            Self::Merge => "Not merged",
            Self::Dismiss => "Not dismissed",
            Self::Complete => "Not marked done",
        }
    }
}

/// What dropping a card of `from` on the `to` column asks for. Only the
/// person's moves are offered: To Do (a real stop, work kept) and Triage
/// (start, retry or reopen). The agent owns the other columns.
pub fn drop_action(from: Status, to: Status) -> Option<Action> {
    match (from, to) {
        (Status::Unknown, _) | (_, Status::Unknown) => None,
        (from, to) if from == to => None,
        (_, Status::Todo) => Some(Action::Shelve),
        (Status::Todo, Status::Triage) => Some(Action::Triage),
        (Status::NeedsYou, Status::Triage) => Some(Action::Retry),
        (Status::Done, Status::Triage) => Some(Action::Reopen),
        _ => None,
    }
}

/// The explicit buttons a card in `status` offers (the keyboard and pointer
/// fallback for every drag).
pub fn actions(status: Status) -> &'static [Action] {
    match status {
        Status::Todo => &[Action::Triage],
        Status::Triage | Status::Running => &[Action::Shelve],
        Status::NeedsYou => &[Action::Retry, Action::Complete, Action::Shelve],
        Status::PrOpen => &[Action::Merge, Action::Shelve],
        Status::Done => &[Action::Reopen, Action::Dismiss],
        Status::Unknown => &[],
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: i64,
    pub url: String,
    pub repo: String,
    pub base: String,
    pub head_sha: String,
    pub mergeable: bool,
    #[serde(default)]
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub title: String,
    /// The agent who owns the thread; `title` never contains it.
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default)]
    pub body: String,
    pub status: Status,
    pub revision: i64,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// In Progress only: the chat's latest step, projected at read time (never stored).
    #[serde(default)]
    pub activity: Option<String>,
    /// Needs You only: what kind of wait it is (projected like `activity`).
    #[serde(default)]
    pub waiting_on: Option<WaitKind>,
    #[serde(default)]
    pub pr: Option<PullRequest>,
    /// Epoch seconds; `None` on cards made before the board kept time.
    #[serde(default)]
    pub created_at: Option<i64>,
    /// When the card last changed column.
    #[serde(default)]
    pub moved_at: Option<i64>,
    /// Set once Done work is dismissed: the card leaves the board.
    #[serde(default)]
    pub dismissed_at: Option<i64>,
    /// To Do only: files the task gives its chat when it starts.
    #[serde(default)]
    pub attachments: Vec<CardAttachment>,
}

/// A file kept on a To Do card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardAttachment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub size: u64,
}

impl Card {
    /// The name a card shows: the gateway's title, else the task's first line.
    pub fn shown_title(&self) -> String {
        let title = self.title.trim();
        if title.is_empty() {
            title_from_body(&self.body)
        } else {
            title.to_owned()
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CardPage {
    #[serde(default)]
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CardReply {
    pub card: Card,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DeleteReply {
    /// False when the card was already gone.
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrMode {
    #[default]
    Inherit,
    On,
    Off,
}

impl PrMode {
    pub const ALL: [PrMode; 3] = [PrMode::Inherit, PrMode::On, PrMode::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Inherit => "Default",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct BoardSettings {
    pub open_prs: bool,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub base_branch: String,
    #[serde(default)]
    pub pr_mode: PrMode,
    /// What the agent is told to run before opening a pull request. Text only: Pantheon never runs it.
    #[serde(default)]
    pub quick_check: String,
}

macro_rules! board_method {
    ($name:ident, $method:literal, $reply:ty, {$($fields:tt)*}) => {
        #[derive(Debug, Serialize)]
        pub struct $name { $($fields)* }
        impl Method for $name {
            const NAME: &'static str = $method;
            type Reply = $reply;
        }
    };
}

board_method!(ListBoard, "projects.board.list", CardPage, { pub project_id: String });
board_method!(SaveCard, "projects.board.save", CardReply, {
    pub project_id: String,
    pub id: String,
    pub body: String,
    /// Omitted only when the card is created.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
});
board_method!(ActOnCard, "projects.board.act", CardReply, {
    pub project_id: String,
    pub id: String,
    pub revision: i64,
    pub action: Action,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_head_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_base: Option<String>,
    /// Triage only: the person's model pick. Absent keeps automatic routing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
});
board_method!(AttachToCard, "projects.board.attach", CardReply, {
    pub project_id: String,
    pub id: String,
    pub name: String,
    pub content_base64: String,
});
board_method!(DetachFromCard, "projects.board.detach", CardReply, {
    pub project_id: String,
    pub id: String,
    pub attachment_id: String,
});
board_method!(DeleteCard, "projects.board.delete", DeleteReply, {
    pub project_id: String,
    pub id: String,
});
board_method!(ReadBoardSettings, "projects.board.settings", BoardSettings, {
    /// Absent: the profile's global `open_prs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
});
board_method!(ConfigureBoard, "projects.board.configure", BoardSettings, {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// `owner/repo`; an empty string clears it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_mode: Option<PrMode>,
    /// One line; an empty string clears it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_check: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_prs: Option<bool>,
});

/// A card's detail as shown: never a silence marker. Older gateways stored the autonomous
/// lane's `[SILENT] …` replies as the detail; the marker is a control token, not news.
pub fn shown_detail(detail: &str) -> Option<String> {
    let mut text = detail.trim();
    for marker in ["[SILENT]", "[NO_REPLY]"] {
        if text.len() >= marker.len()
            && text.is_char_boundary(marker.len())
            && text[..marker.len()].eq_ignore_ascii_case(marker)
        {
            text = text[marker.len()..]
                .trim_start_matches([':', '-', '–', '—', ' '])
                .trim();
        }
    }
    let upper = text.to_ascii_uppercase();
    if text.is_empty()
        || matches!(
            upper.trim_end_matches('.'),
            "SILENT" | "NO_REPLY" | "NO REPLY"
        )
    {
        return None;
    }
    Some(text.to_owned())
}

/// The task's first non-empty line, for a card the gateway has not titled yet.
pub fn title_from_body(body: &str) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .trim_start_matches('#')
        .trim();
    let mut title: String = line.chars().take(TITLE_LIMIT).collect();
    if line.chars().count() > TITLE_LIMIT {
        title.push('…');
    }
    title
}

/// `owner/repo`, trimmed; `None` when it isn't one. Empty clears.
pub fn clean_repo(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches(".git");
    let text = text
        .strip_prefix("https://github.com/")
        .unwrap_or(text)
        .trim_matches('/');
    if text.is_empty() {
        return Some(String::new());
    }
    let mut parts = text.split('/');
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(repo), None) if valid(owner) && valid(repo) => {
            Some(format!("{owner}/{repo}"))
        }
        _ => None,
    }
}

/// A branch name, trimmed; `None` when it can't be one. Empty clears.
pub fn clean_branch(text: &str) -> Option<String> {
    let text = text.trim();
    let invalid = text.chars().any(|c| c.is_whitespace() || c.is_control())
        || text.contains("..")
        || text.starts_with('-')
        || text.ends_with('/');
    (!invalid).then(|| text.to_owned())
}

/// The gateway's cap on a project's quick check, in characters.
pub const QUICK_CHECK_MAX: usize = 200;

/// A quick check command, trimmed; `None` when it is not one short line the person can read in
/// full (line breaks, control characters and invisible formatting are refused). Empty clears.
pub fn clean_quick_check(text: &str) -> Option<String> {
    let text = text.trim();
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}')
    };
    (text.chars().count() <= QUICK_CHECK_MAX && !text.chars().any(hidden)).then(|| text.to_owned())
}

/// Unsent task text for one To Do card, kept on this device until the gateway has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDraft {
    pub project_id: String,
    pub id: String,
    pub body: String,
    /// The revision the text was written over; absent for a card not created yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
}

/// What the board remembers between launches, per profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// The sidebar's Projects menu is expanded.
    pub menu_open: bool,
    /// The project the board last showed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<SavedDraft>,
    /// The status each card had when this device last read its board, by project: a card
    /// that finished while the app was closed is still news.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub seen: BTreeMap<String, BTreeMap<String, Status>>,
    /// Cards that reached Needs You or Done from Triage or In Progress and were not opened yet.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub unread: BTreeMap<String, BTreeSet<String>>,
    /// The project view's board pane: its share of the view, in thousandths, once the person
    /// dragged the divider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_permille: Option<u16>,
    /// The person hid the board pane (it is open by default).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pane_hidden: bool,
}

impl Memory {
    pub fn is_empty(&self) -> bool {
        !self.menu_open
            && self.project.is_none()
            && self.drafts.is_empty()
            && self.seen.is_empty()
            && self.unread.is_empty()
            && self.pane_permille.is_none()
            && !self.pane_hidden
    }
}

/// Whether a move from `before` to `now` is news the person has not seen: work the agent
/// was on (Triage, In Progress) reached Needs You or Done (an open PR is Done's lane).
pub fn arrives_unread(before: Option<Status>, now: Status) -> bool {
    matches!(before, Some(Status::Triage | Status::Running))
        && matches!(now, Status::NeedsYou | Status::Done | Status::PrOpen)
}

/// One To Do card's text and its save state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Draft {
    body: String,
    /// The text and revision the gateway last confirmed; `None` until it exists there.
    saved: Option<(String, i64)>,
    in_flight: Option<String>,
    failed: Option<String>,
}

impl Draft {
    fn dirty(&self) -> bool {
        match &self.saved {
            Some((body, _)) => *body != self.body,
            None => !self.body.trim().is_empty(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    /// Waits for the card's text to reach the gateway first.
    Queued(Action),
    Sent {
        action: Action,
        token: u64,
    },
}

impl Pending {
    fn action(self) -> Action {
        match self {
            Self::Queued(action) | Self::Sent { action, .. } => action,
        }
    }
}

/// One card as the board shows it right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardView {
    pub card: Card,
    /// The column it shows in (a pending move already there).
    pub status: Status,
    pub title: String,
    /// Not on the gateway yet.
    pub local: bool,
    pub saving: bool,
    pub save_error: Option<String>,
    pub pending: Option<Action>,
    pub note: Option<String>,
}

impl CardView {
    /// `Agent / Title`: the board it is on names the project.
    pub fn label(&self) -> String {
        crate::wire::thread_label(self.card.agent_name.as_deref(), &self.title)
    }

    /// What a card in Needs You waits on; nothing once it is acted on.
    pub fn waits_on(&self) -> Option<WaitKind> {
        self.card
            .waiting_on
            .filter(|_| self.status == Status::NeedsYou && self.pending.is_none())
    }

    /// Its status in words: in Needs You, what it waits on when the gateway says.
    pub fn status_label(&self) -> &'static str {
        self.waits_on()
            .and_then(WaitKind::label)
            .unwrap_or(self.status.label())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin {
    /// Send now, fenced on this revision.
    Send(i64),
    /// Goes once the card's text is on the gateway.
    Wait,
    /// Another request for this card is in flight, or there is nothing to act on.
    Busy,
}

/// What deleting a To Do card needs from the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delete {
    /// It never reached the gateway: it is gone already.
    Gone,
    /// Hidden now; send `projects.board.delete`.
    Send,
    /// Hidden now; its first save is out, and the delete follows that reply.
    AfterSave,
    /// Not a To Do card, or a move of it is on its way.
    Busy,
}

/// A save to send now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Save {
    pub id: String,
    pub body: String,
    pub revision: Option<i64>,
}

/// One project's board.
#[derive(Clone, Debug, Default)]
pub struct Board {
    cards: Vec<Card>,
    /// When each card last changed by a reply of ours (see `apply_list`).
    touched: BTreeMap<String, u64>,
    epoch: u64,
    drafts: BTreeMap<String, Draft>,
    /// Cards made here and not on the gateway yet, newest first.
    created: Vec<String>,
    pending: BTreeMap<String, Pending>,
    notes: BTreeMap<String, String>,
    /// Cards the person deleted, hidden while the gateway decides. `None`: a
    /// new item whose first save has not answered yet.
    deleting: BTreeMap<String, Option<Card>>,
    /// Each card's status as last read here (see `arrives_unread`).
    seen: BTreeMap<String, Status>,
    unread: BTreeSet<String>,
    pub loaded: bool,
    pub error: Option<String>,
}

impl Board {
    /// A status this device read for `id`. `own`: it answers the person's own action, which
    /// is never news to them.
    fn observe(&mut self, id: &str, status: Status, own: bool) {
        let before = self.seen.insert(id.to_owned(), status);
        if matches!(status, Status::Todo | Status::Triage | Status::Running) {
            self.unread.remove(id);
        } else if !own && arrives_unread(before, status) {
            self.unread.insert(id.to_owned());
        }
    }

    pub fn is_unread(&self, id: &str) -> bool {
        self.unread.contains(id)
    }

    pub fn unread_count(&self) -> usize {
        self.unread.len()
    }

    /// The person opened the card. True when it was unread.
    pub fn mark_read(&mut self, id: &str) -> bool {
        self.unread.remove(id)
    }

    /// The person opened `session`'s chat (from the sidebar, say): every card it runs is read.
    pub fn mark_session_read(&mut self, session: &str) -> bool {
        let ids: Vec<String> = self
            .cards
            .iter()
            .filter(|card| card.session_id.as_deref() == Some(session))
            .map(|card| card.id.clone())
            .collect();
        ids.iter()
            .fold(false, |any, id| self.unread.remove(id) || any)
    }

    /// Whether any card was last seen with the agent on it (worth a background read).
    pub fn in_flight(&self) -> bool {
        self.seen
            .values()
            .any(|status| matches!(status, Status::Triage | Status::Running))
    }

    pub fn seen_state(&self) -> (BTreeMap<String, Status>, BTreeSet<String>) {
        (self.seen.clone(), self.unread.clone())
    }

    /// Statuses and unread cards kept from before a restart. The next read compares against them.
    pub fn restore_seen(&mut self, seen: BTreeMap<String, Status>, unread: BTreeSet<String>) {
        self.seen = seen;
        self.unread = unread;
    }

    pub fn card(&self, id: &str) -> Option<&Card> {
        self.cards.iter().find(|card| card.id == id)
    }

    /// A fresh To Do item, at the top of To Do. Empty, it never reaches the gateway.
    pub fn create(&mut self, id: String) {
        self.created.retain(|other| *other != id);
        self.created.insert(0, id.clone());
        self.drafts.insert(id, Draft::default());
    }

    /// Forget an untouched new item (its panel closed empty).
    pub fn discard_if_empty(&mut self, id: &str) {
        let empty = self.drafts.get(id).is_some_and(|draft| {
            draft.saved.is_none() && draft.in_flight.is_none() && draft.body.trim().is_empty()
        });
        if empty && self.card(id).is_none() {
            self.drafts.remove(id);
            self.created.retain(|other| other != id);
        }
    }

    /// Drop a clean draft once nothing edits it; dirty text always stays.
    pub fn release(&mut self, id: &str) {
        self.discard_if_empty(id);
        if self.drafts.get(id).is_some_and(|draft| {
            !draft.dirty() && draft.in_flight.is_none() && draft.saved.is_some()
        }) {
            self.drafts.remove(id);
        }
    }

    /// The text a To Do card's editor starts from.
    pub fn body(&self, id: &str) -> Option<String> {
        self.drafts
            .get(id)
            .map(|draft| draft.body.clone())
            .or_else(|| self.card(id).map(|card| card.body.clone()))
    }

    /// Whether the person can edit this card's text: To Do only.
    pub fn editable(&self, id: &str) -> bool {
        match self.card(id) {
            Some(card) => {
                card.status == Status::Todo
                    && !matches!(self.pending.get(id), Some(Pending::Sent { .. }))
            }
            None => self.drafts.contains_key(id),
        }
    }

    /// The person typed. Refused outside To Do.
    pub fn edit(&mut self, id: &str, body: &str) -> bool {
        if !self.editable(id) {
            return false;
        }
        let body: String = truncate(body, BODY_LIMIT);
        let saved = self.card(id).map(|card| (card.body.clone(), card.revision));
        let draft = self.drafts.entry(id.to_owned()).or_insert_with(|| Draft {
            body: saved
                .as_ref()
                .map(|(body, _)| body.clone())
                .unwrap_or_default(),
            saved,
            in_flight: None,
            failed: None,
        });
        if draft.body != body {
            draft.body = body;
            draft.failed = None;
        }
        true
    }

    /// The next save for `id`, if its text changed and none is in flight.
    pub fn take_save(&mut self, id: &str) -> Option<Save> {
        if self.deleting.contains_key(id) {
            return None;
        }
        if !self.editable(id) && !matches!(self.pending.get(id), Some(Pending::Queued(_))) {
            return None;
        }
        let draft = self.drafts.get_mut(id)?;
        // A refused save waits for new words, a newer revision, or Retry.
        if draft.in_flight.is_some() || draft.failed.is_some() || !draft.dirty() {
            return None;
        }
        draft.in_flight = Some(draft.body.clone());
        Some(Save {
            id: id.to_owned(),
            body: draft.body.clone(),
            revision: draft.saved.as_ref().map(|(_, revision)| *revision),
        })
    }

    /// Every card with unsent text and no save in flight.
    pub fn dirty_ids(&self) -> Vec<String> {
        self.drafts
            .iter()
            .filter(|(id, draft)| {
                draft.dirty() && draft.in_flight.is_none() && !self.deleting.contains_key(*id)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The person deleted a To Do card. It leaves the board at once, its
    /// unsent text with it; a refusal puts it back.
    pub fn delete(&mut self, id: &str) -> Delete {
        if self.deleting.contains_key(id)
            || matches!(self.pending.get(id), Some(Pending::Sent { .. }))
        {
            return Delete::Busy;
        }
        let Some(card) = self.card(id).cloned() else {
            let Some(draft) = self.drafts.get(id) else {
                return Delete::Busy;
            };
            if draft.in_flight.is_some() {
                // The create may land after a delete sent now: wait for it.
                self.pending.remove(id);
                self.deleting.insert(id.to_owned(), None);
                return Delete::AfterSave;
            }
            self.forget(id);
            return Delete::Gone;
        };
        if card.status != Status::Todo {
            return Delete::Busy;
        }
        // An edit in flight doesn't hold the delete back: the delete isn't fenced
        // on text, and the edit's reply finds the card hidden (`save_done`).
        self.forget(id);
        self.cards.retain(|known| known.id != id);
        self.deleting.insert(id.to_owned(), Some(card));
        Delete::Send
    }

    fn forget(&mut self, id: &str) {
        self.drafts.remove(id);
        self.created.retain(|other| other != id);
        self.pending.remove(id);
        self.notes.remove(id);
    }

    /// A new item's first save answered while its delete waited: send it now.
    pub fn delete_after_save(&mut self, id: &str) -> bool {
        if !matches!(self.deleting.get(id), Some(None)) {
            return false;
        }
        let Some(card) = self.card(id).cloned() else {
            return false;
        };
        self.forget(id);
        self.cards.retain(|known| known.id != id);
        self.deleting.insert(id.to_owned(), Some(card));
        true
    }

    pub fn delete_done(&mut self, id: &str) {
        self.deleting.remove(id);
        self.cards.retain(|known| known.id != id);
    }

    /// The gateway kept the card: it comes back, with why.
    pub fn delete_refused(&mut self, id: &str, reason: &str) {
        if let Some(Some(card)) = self.deleting.remove(id) {
            self.upsert(card);
            self.notes
                .insert(id.to_owned(), format!("Not deleted · {}", short(reason)));
        }
    }

    /// The gateway kept the text. Returns the action that waited on it.
    pub fn save_done(&mut self, card: Card) -> Option<Action> {
        let id = card.id.clone();
        match self.deleting.get_mut(&id) {
            // A new item's create answered: `delete_after_save` takes it from here.
            Some(None) => {
                self.created.retain(|other| *other != id);
                self.upsert(card);
                return None;
            }
            // An edit's reply for a card being deleted: keep the newest revision only.
            Some(Some(known)) => {
                if card.revision > known.revision {
                    *known = card;
                }
                return None;
            }
            None => {}
        }
        if let Some(draft) = self.drafts.get_mut(&id) {
            // What was sent is the baseline: a gateway that tidies the text
            // must not make it look unsaved forever.
            let sent = draft.in_flight.take().unwrap_or_else(|| card.body.clone());
            draft.saved = Some((sent, card.revision));
            draft.failed = None;
        }
        self.created.retain(|other| *other != id);
        self.observe(&id, card.status, true);
        self.upsert(card);
        match self.pending.get(&id) {
            Some(Pending::Queued(action))
                if self.drafts.get(&id).is_none_or(|draft| !draft.dirty()) =>
            {
                Some(*action)
            }
            _ => None,
        }
    }

    /// The gateway refused the text; it stays here, marked unsaved.
    pub fn save_refused(&mut self, id: &str, reason: String) {
        if matches!(self.deleting.get(id), Some(None)) {
            // The item it would have created was deleted: there is nothing to keep.
            self.deleting.remove(id);
            self.forget(id);
            return;
        }
        if let Some(draft) = self.drafts.get_mut(id) {
            draft.in_flight = None;
            draft.failed = Some(reason);
        }
        if matches!(self.pending.get(id), Some(Pending::Queued(_))) {
            self.pending.remove(id);
        }
    }

    /// Ask for `action` on `id`: send now at a revision, wait for the card's
    /// text to reach the gateway first, or refuse (one request at a time).
    pub fn begin_act(&mut self, id: &str, action: Action, token: u64) -> Begin {
        if matches!(self.pending.get(id), Some(Pending::Sent { .. })) {
            return Begin::Busy;
        }
        self.notes.remove(id);
        let waits_for_text = action == Action::Triage
            && self
                .drafts
                .get(id)
                .is_some_and(|draft| draft.dirty() || draft.in_flight.is_some());
        let Some(card) = self.card(id) else {
            return if action == Action::Triage && self.drafts.get(id).is_some_and(Draft::dirty) {
                self.pending.insert(id.to_owned(), Pending::Queued(action));
                Begin::Wait
            } else {
                Begin::Busy
            };
        };
        if waits_for_text {
            self.pending.insert(id.to_owned(), Pending::Queued(action));
            return Begin::Wait;
        }
        let revision = card.revision;
        self.pending
            .insert(id.to_owned(), Pending::Sent { action, token });
        Begin::Send(revision)
    }

    /// The person asked to save again after a refusal.
    pub fn retry_save(&mut self, id: &str) {
        if let Some(draft) = self.drafts.get_mut(id) {
            draft.failed = None;
        }
    }

    /// A queued action is going out now with `token`. Returns its revision.
    pub fn send_queued(&mut self, id: &str, token: u64) -> Option<(Action, i64)> {
        let Some(Pending::Queued(action)) = self.pending.get(id).copied() else {
            return None;
        };
        let revision = self.card(id)?.revision;
        self.pending
            .insert(id.to_owned(), Pending::Sent { action, token });
        Some((action, revision))
    }

    pub fn act_done(&mut self, id: &str, token: u64, card: Card) {
        if matches!(self.pending.get(id), Some(Pending::Sent { token: sent, .. }) if *sent == token)
        {
            self.pending.remove(id);
        }
        if card.status != Status::Todo {
            // Out of To Do the text belongs to the card; nothing is left to save.
            self.drafts.remove(id);
        }
        // The person's own Mark done, Merge or Stop is not news to them.
        self.observe(id, card.status, true);
        self.upsert(card);
    }

    pub fn act_refused(&mut self, id: &str, token: u64, reason: &str) {
        let Some(Pending::Sent {
            action,
            token: sent,
        }) = self.pending.get(id).copied()
        else {
            return;
        };
        if sent != token {
            return;
        }
        self.pending.remove(id);
        self.notes.insert(
            id.to_owned(),
            format!("{} · {}", action.refused(), short(reason)),
        );
    }

    /// A file reached a card, or left it. Its revision moved; unsent text stays unsent.
    pub fn attached(&mut self, card: Card) {
        if self.deleting.contains_key(&card.id) {
            return;
        }
        if let Some(draft) = self.drafts.get_mut(&card.id)
            && let Some((body, revision)) = &mut draft.saved
            && *body == card.body
            && *revision < card.revision
        {
            *revision = card.revision;
        }
        self.upsert(card);
    }

    /// Hold `action` until the card's files are on the gateway (see `send_queued`).
    pub fn queue(&mut self, id: &str, action: Action) {
        if !matches!(self.pending.get(id), Some(Pending::Sent { .. })) {
            self.notes.remove(id);
            self.pending.insert(id.to_owned(), Pending::Queued(action));
        }
    }

    /// The action held for `id`, if any.
    pub fn queued(&self, id: &str) -> Option<Action> {
        match self.pending.get(id) {
            Some(Pending::Queued(action)) => Some(*action),
            _ => None,
        }
    }

    pub fn note(&mut self, id: &str, text: impl Into<String>) {
        self.notes.insert(id.to_owned(), text.into());
    }

    /// Mark the start of a `projects.board.list` read.
    pub fn begin_list(&self) -> u64 {
        self.epoch
    }

    /// A list read started at `sent` arrived. Newer replies of ours win over it.
    pub fn apply_list(&mut self, incoming: Vec<Card>, sent: u64) {
        let mut next: Vec<Card> = Vec::with_capacity(incoming.len());
        let ids: BTreeSet<String> = incoming.iter().map(|card| card.id.clone()).collect();
        // Created or changed by us after the read began: the read can't know yet.
        for card in &self.cards {
            if !ids.contains(&card.id) && self.touched.get(&card.id).is_some_and(|at| *at > sent) {
                next.push(card.clone());
            }
        }
        for card in incoming {
            if card.status == Status::Unknown {
                continue;
            }
            if let Some(slot) = self.deleting.get_mut(&card.id) {
                // Hidden until the delete answers; a refusal shows the latest.
                if let Some(known) = slot
                    && known.revision < card.revision
                {
                    *known = card;
                }
                continue;
            }
            match self.card(&card.id) {
                Some(known) if known.revision > card.revision => next.push(known.clone()),
                _ => next.push(card),
            }
        }
        self.cards = next;
        let observed: Vec<(String, Status)> = self
            .cards
            .iter()
            .map(|card| (card.id.clone(), card.status))
            .collect();
        for (id, status) in &observed {
            self.observe(id, *status, false);
        }
        // Cards gone from the board (dismissed, deleted elsewhere) stop counting.
        let present: BTreeSet<&String> = observed.iter().map(|(id, _)| id).collect();
        let deleting = &self.deleting;
        self.seen
            .retain(|id, _| present.contains(id) || deleting.contains_key(id));
        let seen = &self.seen;
        self.unread.retain(|id| seen.contains_key(id));
        let cards = &self.cards;
        self.created
            .retain(|id| !cards.iter().any(|card| card.id == *id));
        let mut gone = Vec::new();
        for (id, draft) in &mut self.drafts {
            let Some(card) = cards.iter().find(|card| card.id == *id) else {
                if draft.saved.is_some() && draft.in_flight.is_none() {
                    gone.push(id.clone());
                }
                continue;
            };
            if draft.in_flight.is_some() {
                continue;
            }
            // Clean text follows the gateway; edited text keeps the person's words
            // and is written over the gateway's latest revision.
            let clean = !draft.dirty();
            if draft.saved.as_ref().map(|(_, revision)| *revision) != Some(card.revision) {
                draft.failed = None;
            }
            draft.saved = Some((card.body.clone(), card.revision));
            if clean {
                draft.body = card.body.clone();
            }
        }
        for id in gone {
            // The card left the board: unsent words are kept as a new item.
            let dirty = self.drafts.get(&id).is_some_and(Draft::dirty);
            if dirty {
                if let Some(draft) = self.drafts.get_mut(&id) {
                    draft.saved = None;
                }
                if !self.created.contains(&id) {
                    self.created.insert(0, id);
                }
            } else {
                self.drafts.remove(&id);
            }
        }
        self.pending.retain(|id, pending| {
            matches!(pending, Pending::Sent { .. })
                || cards.iter().any(|card| card.id == *id)
                || self.created.contains(id)
        });
        self.loaded = true;
        self.error = None;
    }

    pub fn list_failed(&mut self, reason: String) {
        self.error = Some(reason);
    }

    /// The connection dropped: no reply will come for what was in flight.
    /// Unsent text stays dirty and goes again once a read rebases it.
    pub fn interrupted(&mut self) {
        for draft in self.drafts.values_mut() {
            draft.in_flight = None;
        }
        self.pending
            .retain(|_, pending| matches!(pending, Pending::Queued(_)));
        // No answer will come: shown again, and the next read settles whether
        // the gateway removed them.
        for (id, card) in std::mem::take(&mut self.deleting) {
            match card {
                Some(card) => self.upsert(card),
                None => self.forget(&id),
            }
        }
    }

    fn upsert(&mut self, card: Card) {
        self.epoch += 1;
        self.touched.insert(card.id.clone(), self.epoch);
        match self.cards.iter_mut().find(|known| known.id == card.id) {
            Some(known) if known.revision <= card.revision => *known = card,
            Some(_) => {}
            None => self.cards.insert(0, card),
        }
    }

    /// Every card, as shown: new local items first, then the gateway's order.
    pub fn cards(&self) -> &[Card] {
        &self.cards
    }

    pub fn views(&self, project_id: &str) -> Vec<CardView> {
        let local = self.created.iter().filter_map(|id| {
            let draft = self.drafts.get(id)?;
            Some(Card {
                id: id.clone(),
                project_id: project_id.to_owned(),
                session_id: None,
                title: title_from_body(&draft.body),
                agent_name: None,
                body: draft.body.clone(),
                status: Status::Todo,
                revision: 0,
                detail: None,
                model: None,
                activity: None,
                waiting_on: None,
                pr: None,
                created_at: None,
                moved_at: None,
                dismissed_at: None,
                attachments: Vec::new(),
            })
        });
        local
            .chain(self.cards.iter().cloned())
            .filter(|card| !self.deleting.contains_key(&card.id))
            .filter_map(|card| self.view_of(card))
            .collect()
    }

    pub fn view(&self, project_id: &str, id: &str) -> Option<CardView> {
        self.views(project_id)
            .into_iter()
            .find(|view| view.card.id == id)
    }

    fn view_of(&self, mut card: Card) -> Option<CardView> {
        card.status.column()?;
        // Kept (not dropped) so a list read that crossed the dismissal can't
        // bring an older revision back; the next read leaves it out.
        if card.dismissed_at.is_some() {
            return None;
        }
        let draft = self.drafts.get(&card.id);
        let local = self.card(&card.id).is_none();
        if let Some(draft) = draft
            && (draft.dirty() || draft.in_flight.is_some() || local)
        {
            card.body = draft.body.clone();
            card.title = title_from_body(&draft.body);
        }
        let pending = self.pending.get(&card.id).copied();
        let status = match pending {
            Some(Pending::Sent { action, .. }) => action.target(card.status),
            _ => card.status,
        };
        Some(CardView {
            title: if status == Status::Todo && card.status != Status::Todo {
                title_from_body(&card.body)
            } else {
                card.shown_title()
            },
            status,
            local,
            saving: draft.is_some_and(|draft| draft.in_flight.is_some()),
            save_error: draft.and_then(|draft| draft.failed.clone()),
            pending: pending.map(Pending::action),
            note: self.notes.get(&card.id).cloned(),
            card,
        })
    }

    /// Done cards the person can still dismiss (none already on their way).
    pub fn dismissable(&self) -> Vec<String> {
        self.cards
            .iter()
            .filter(|card| card.status == Status::Done && card.dismissed_at.is_none())
            .filter(|card| self.pending.get(&card.id).is_none())
            .map(|card| card.id.clone())
            .collect()
    }

    /// Chats parked in To Do: the sidebar never lists them.
    pub fn shelved_sessions(&self) -> impl Iterator<Item = &str> {
        self.cards
            .iter()
            .filter(|card| card.status == Status::Todo)
            .filter_map(|card| card.session_id.as_deref())
    }

    /// Text that must survive a restart.
    pub fn saved_drafts(&self, project_id: &str) -> Vec<SavedDraft> {
        self.drafts
            .iter()
            .filter(|(_, draft)| draft.dirty() || draft.in_flight.is_some())
            .map(|(id, draft)| SavedDraft {
                project_id: project_id.to_owned(),
                id: id.clone(),
                body: draft.body.clone(),
                revision: draft.saved.as_ref().map(|(_, revision)| *revision),
            })
            .collect()
    }

    /// Bring back text saved before a restart. The next list read rebases it.
    pub fn restore(&mut self, saved: SavedDraft) {
        if saved.body.len() > BODY_LIMIT {
            return;
        }
        let local = saved.revision.is_none();
        self.drafts.insert(
            saved.id.clone(),
            Draft {
                body: saved.body,
                saved: saved.revision.map(|revision| (String::new(), revision)),
                in_flight: None,
                failed: None,
            },
        );
        if local && !self.created.contains(&saved.id) {
            self.created.push(saved.id);
        }
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Seconds since the epoch, for the board's ages.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// A card's compact age: `now`, `5m`, `3h`, `2d`, `6w`, `4mo`, `1y`.
pub fn age(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    let (count, unit) = match minutes {
        0 => return "now".into(),
        1..=59 => (minutes, "m"),
        60..=1_439 => (minutes / 60, "h"),
        1_440..=20_159 => (minutes / 1_440, "d"),
        20_160..=86_399 => (minutes / 10_080, "w"),
        86_400..=525_599 => (minutes / 43_200, "mo"),
        _ => (minutes / 525_600, "y"),
    };
    format!("{count}{unit}")
}

fn long_age(seconds: i64) -> String {
    let short = age(seconds);
    if short == "now" {
        return "just now".into();
    }
    let split = short
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(short.len());
    let (count, unit) = short.split_at(split);
    let unit = match unit {
        "m" => "minute",
        "h" => "hour",
        "d" => "day",
        "w" => "week",
        "mo" => "month",
        _ => "year",
    };
    let plural = if count == "1" { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

/// How long the card has sat in its column (else since it was made).
pub fn card_age(card: &Card, now: i64) -> Option<String> {
    card.moved_at.or(card.created_at).map(|at| age(now - at))
}

/// The panel's dates: when the work was made and when it reached its column.
pub fn card_dates(card: &Card, status: Status, now: i64) -> Option<String> {
    let created = card
        .created_at
        .map(|at| format!("Created {}", long_age(now - at)));
    let moved = card
        .moved_at
        .filter(|at| Some(*at) != card.created_at)
        .map(|at| format!("{} {}", status.label(), long_age(now - at)));
    let parts: Vec<String> = [created, moved].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The first line of a refusal, short enough for a card.
pub fn short(reason: &str) -> String {
    let line = reason.lines().next().unwrap_or(reason).trim();
    let mut text: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        text.push('…');
    }
    if text.is_empty() {
        "refused".into()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(id: &str, status: Status, revision: i64, body: &str) -> Card {
        Card {
            id: id.into(),
            project_id: "p".into(),
            session_id: None,
            title: title_from_body(body),
            agent_name: None,
            body: body.into(),
            status,
            revision,
            detail: None,
            model: None,
            activity: None,
            waiting_on: None,
            pr: None,
            created_at: None,
            moved_at: None,
            dismissed_at: None,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn a_silence_marker_never_shows_under_a_title() {
        assert_eq!(shown_detail("[SILENT]"), None);
        assert_eq!(
            shown_detail("[Silent] nothing new this tick").as_deref(),
            Some("nothing new this tick")
        );
        assert_eq!(shown_detail("[SILENT]: quiet").as_deref(), Some("quiet"));
        assert_eq!(shown_detail("NO_REPLY"), None);
        assert_eq!(
            shown_detail("  Opened PR #4 ").as_deref(),
            Some("Opened PR #4")
        );
        assert_eq!(
            shown_detail("Ünïcode first").as_deref(),
            Some("Ünïcode first")
        );
    }

    #[test]
    fn work_the_agent_finished_is_unread_until_opened() {
        let mut board = Board::default();
        board.apply_list(
            vec![
                card("a", Status::Running, 1, "A"),
                card("b", Status::Todo, 1, "B"),
            ],
            0,
        );
        assert_eq!(board.unread_count(), 0, "a first read is not news");
        assert!(board.in_flight());
        board.apply_list(
            vec![
                card("a", Status::NeedsYou, 2, "A"),
                card("b", Status::Todo, 1, "B"),
            ],
            0,
        );
        assert!(board.is_unread("a"));
        // Opening it reads it; a later read does not bring it back.
        assert!(board.mark_read("a"));
        board.apply_list(vec![card("a", Status::NeedsYou, 2, "A")], 0);
        assert!(!board.is_unread("a"));
        assert!(!board.in_flight());
    }

    #[test]
    fn opening_a_cards_chat_reads_the_card() {
        let mut board = Board::default();
        let mut running = card("a", Status::Running, 1, "A");
        running.session_id = Some("s-a".into());
        let mut other = card("b", Status::Running, 1, "B");
        other.session_id = Some("s-b".into());
        board.apply_list(vec![running.clone(), other.clone()], 0);
        running.status = Status::Done;
        running.revision = 2;
        other.status = Status::NeedsYou;
        other.revision = 2;
        board.apply_list(vec![running, other], 0);
        assert_eq!(board.unread_count(), 2);
        assert!(!board.mark_session_read("s-unknown"));
        assert!(
            board.mark_session_read("s-a"),
            "the chat behind a card is the card"
        );
        assert!(!board.is_unread("a") && board.is_unread("b"));
        assert!(!board.mark_session_read("s-a"), "already read");
    }

    #[test]
    fn the_persons_own_move_is_not_news_and_restarts_keep_state() {
        let mut board = Board::default();
        board.apply_list(vec![card("a", Status::Triage, 1, "A")], 0);
        let token = 7;
        assert_eq!(board.begin_act("a", Action::Shelve, token), Begin::Send(1));
        board.act_done("a", token, card("a", Status::Todo, 2, "A"));
        assert_eq!(board.unread_count(), 0);
        // Running when the app closed, Done (an open PR) at the next launch.
        let mut before = Board::default();
        before.apply_list(vec![card("c", Status::Running, 1, "C")], 0);
        let (seen, unread) = before.seen_state();
        let mut after = Board::default();
        after.restore_seen(seen, unread);
        after.apply_list(vec![card("c", Status::PrOpen, 2, "C")], 0);
        assert!(after.is_unread("c"));
        // Taken back into play, then gone from the board: no longer counted.
        after.apply_list(vec![card("c", Status::Triage, 3, "C")], 0);
        assert!(!after.is_unread("c"));
        after.apply_list(vec![], 0);
        assert!(!after.in_flight());
        assert!(arrives_unread(Some(Status::Running), Status::Done));
        assert!(!arrives_unread(Some(Status::NeedsYou), Status::Done));
        assert!(!arrives_unread(None, Status::NeedsYou));
    }

    #[test]
    fn pr_open_shares_the_done_lane_and_keeps_its_merge() {
        assert_eq!(Status::COLUMNS.len(), LANES);
        assert!(!Status::COLUMNS.contains(&Status::PrOpen));
        assert_eq!(Status::PrOpen.lane(), Status::Done);
        assert_eq!(Status::PrOpen.column(), Status::Done.column());
        assert!(actions(Status::PrOpen).contains(&Action::Merge));
        // Dropping onto the shared lane never merges or completes anything.
        assert_eq!(drop_action(Status::NeedsYou, Status::Done), None);
        assert_eq!(drop_action(Status::PrOpen, Status::Done), None);
    }

    #[test]
    fn dismissed_done_work_leaves_the_board_and_a_crossed_read_cant_bring_it_back() {
        let mut board = Board::default();
        board.apply_list(
            vec![
                card("d", Status::Done, 4, "Ship"),
                card("t", Status::Todo, 1, "Later"),
            ],
            0,
        );
        assert_eq!(board.dismissable(), ["d"]);
        assert_eq!(actions(Status::Done), [Action::Reopen, Action::Dismiss]);
        let read = board.begin_list();
        assert!(matches!(
            board.begin_act("d", Action::Dismiss, 7),
            Begin::Send(4)
        ));
        assert!(board.dismissable().is_empty(), "one request at a time");
        // Still shown in Done while the gateway decides.
        assert_eq!(board.view("p", "d").unwrap().status, Status::Done);
        let mut gone = card("d", Status::Done, 5, "Ship");
        gone.dismissed_at = Some(100);
        board.act_done("d", 7, gone);
        assert!(board.view("p", "d").is_none());
        // A read sent before the dismissal still lists the old revision.
        board.apply_list(
            vec![
                card("d", Status::Done, 4, "Ship"),
                card("t", Status::Todo, 1, "Later"),
            ],
            read,
        );
        assert!(board.view("p", "d").is_none());
        // Reopened elsewhere: the gateway lists it again, newer and undismissed.
        board.apply_list(
            vec![card("d", Status::Triage, 6, "Ship")],
            board.begin_list(),
        );
        assert_eq!(board.view("p", "d").unwrap().status, Status::Triage);
    }

    #[test]
    fn needs_you_work_can_be_marked_done_and_a_refusal_puts_it_back() {
        let mut board = Board::default();
        board.apply_list(vec![card("n", Status::NeedsYou, 3, "Research")], 0);
        assert_eq!(
            actions(Status::NeedsYou),
            [Action::Retry, Action::Complete, Action::Shelve]
        );
        assert_eq!(Action::Complete.name(), "mark-done");
        assert_eq!(Action::Merge.name(), "merge");
        assert_eq!(
            serde_json::to_value(Action::Complete).unwrap(),
            serde_json::json!("complete")
        );
        assert!(matches!(
            board.begin_act("n", Action::Complete, 9),
            Begin::Send(3)
        ));
        assert_eq!(board.view("p", "n").unwrap().status, Status::Done);
        board.act_refused("n", 9, "session_busy");
        let view = board.view("p", "n").unwrap();
        assert_eq!(view.status, Status::NeedsYou);
        assert!(view.note.unwrap().starts_with("Not marked done"));
    }

    #[test]
    fn cards_show_compact_ages_and_the_panel_spells_out_dates() {
        for (seconds, expected) in [
            (-5, "now"),
            (59, "now"),
            (60, "1m"),
            (3_599, "59m"),
            (3_600, "1h"),
            (86_399, "23h"),
            (86_400, "1d"),
            (13 * 86_400, "13d"),
            (14 * 86_400, "2w"),
            (59 * 86_400, "8w"),
            (60 * 86_400, "2mo"),
            (400 * 86_400, "1y"),
        ] {
            assert_eq!(age(seconds), expected, "{seconds}");
        }
        let mut made = card("a", Status::Done, 1, "Ship");
        assert_eq!(card_age(&made, 1_000), None, "legacy cards show no age");
        assert_eq!(card_dates(&made, Status::Done, 1_000), None);
        made.created_at = Some(1_000);
        made.moved_at = Some(1_000);
        assert_eq!(card_age(&made, 1_000 + 7_200).as_deref(), Some("2h"));
        assert_eq!(
            card_dates(&made, Status::Todo, 1_030).as_deref(),
            Some("Created just now")
        );
        made.moved_at = Some(1_000 + 3 * 86_400);
        let now = 1_000 + 3 * 86_400 + 60;
        assert_eq!(card_age(&made, now).as_deref(), Some("1m"));
        assert_eq!(
            card_dates(&made, Status::Done, now).as_deref(),
            Some("Created 3 days ago · Done 1 minute ago")
        );
    }

    fn params<M: Method>(method: M) -> serde_json::Value {
        serde_json::to_value(method).unwrap()
    }

    #[test]
    fn cards_decode_the_exact_contract_and_skip_unknown_statuses() {
        let page: CardPage = serde_json::from_value(json!({"cards": [
            {"id": "a", "project_id": "p", "session_id": null, "title": "Fix login",
             "body": "Fix login\nThe button hangs.", "status": "todo", "revision": 3},
            {"id": "b", "project_id": "p", "session_id": "s-1", "title": "Ship", "body": "Ship",
             "status": "pr_open", "revision": 9, "detail": "2 checks passed", "model": "mock-model",
             "pr": {"number": 12, "url": "https://example.invalid/pr/12", "repo": "acme/app",
                    "base": "main", "head_sha": "abc123", "mergeable": true, "detail": "Checks passed"},
             "extra": "ignored"},
            {"id": "c", "project_id": "p", "title": "Later", "body": "Later",
             "status": "archived_someday", "revision": 1}
        ]})).unwrap();
        assert_eq!(page.cards[0].status, Status::Todo);
        assert_eq!(page.cards[1].pr.as_ref().unwrap().number, 12);
        assert_eq!(page.cards[2].status, Status::Unknown);
        let mut board = Board::default();
        board.apply_list(page.cards, 0);
        let shown: Vec<_> = board.views("p").into_iter().map(|v| v.card.id).collect();
        assert_eq!(shown, ["a", "b"]);
    }

    #[test]
    fn requests_serialize_exactly() {
        assert_eq!(
            params(SaveCard {
                project_id: "p".into(),
                id: "a".into(),
                body: "x".into(),
                revision: None
            }),
            json!({"project_id": "p", "id": "a", "body": "x"})
        );
        assert_eq!(
            params(SaveCard {
                project_id: "p".into(),
                id: "a".into(),
                body: "x".into(),
                revision: Some(4)
            }),
            json!({"project_id": "p", "id": "a", "body": "x", "revision": 4})
        );
        assert_eq!(
            params(ActOnCard {
                project_id: "p".into(),
                id: "a".into(),
                revision: 2,
                action: Action::Merge,
                expected_head_sha: Some("abc".into()),
                expected_base: Some("main".into()),
                model: None,
                provider: None,
            }),
            json!({"project_id": "p", "id": "a", "revision": 2, "action": "merge",
                   "expected_head_sha": "abc", "expected_base": "main"})
        );
        assert_eq!(
            params(ActOnCard {
                project_id: "p".into(),
                id: "a".into(),
                revision: 2,
                action: Action::Shelve,
                expected_head_sha: None,
                expected_base: None,
                model: None,
                provider: None,
            }),
            json!({"project_id": "p", "id": "a", "revision": 2, "action": "shelve"})
        );
        assert_eq!(
            params(ActOnCard {
                project_id: "p".into(),
                id: "a".into(),
                revision: 1,
                action: Action::Triage,
                expected_head_sha: None,
                expected_base: None,
                model: Some("claude-haiku-5-5".into()),
                provider: Some("claude-1".into()),
            }),
            json!({"project_id": "p", "id": "a", "revision": 1, "action": "triage",
                   "model": "claude-haiku-5-5", "provider": "claude-1"})
        );
        assert_eq!(params(ReadBoardSettings { project_id: None }), json!({}));
        assert_eq!(
            params(ConfigureBoard {
                project_id: Some("p".into()),
                repo: Some(String::new()),
                base_branch: None,
                pr_mode: Some(PrMode::Inherit),
                quick_check: None,
                open_prs: None,
            }),
            json!({"project_id": "p", "repo": "", "pr_mode": "inherit"})
        );
        assert_eq!(
            params(ConfigureBoard {
                project_id: None,
                repo: None,
                base_branch: None,
                pr_mode: None,
                quick_check: None,
                open_prs: Some(false),
            }),
            json!({"open_prs": false})
        );
        assert_eq!(
            params(ConfigureBoard {
                project_id: Some("p".into()),
                repo: None,
                base_branch: None,
                pr_mode: None,
                quick_check: Some("just lint".into()),
                open_prs: None,
            }),
            json!({"project_id": "p", "quick_check": "just lint"})
        );
        assert_eq!(ListBoard::NAME, "projects.board.list");
        let settings: BoardSettings = serde_json::from_value(
            json!({"open_prs": true, "repo": "", "base_branch": "", "pr_mode": "off"}),
        )
        .unwrap();
        assert_eq!(settings.pr_mode, PrMode::Off);
        // An older gateway has no quick check; a newer one round-trips it.
        assert_eq!(settings.quick_check, "");
        let settings: BoardSettings =
            serde_json::from_value(json!({"open_prs": true, "repo": "acme/app",
            "base_branch": "beta", "pr_mode": "on", "quick_check": "scripts/quick-check"}))
            .unwrap();
        assert_eq!(settings.quick_check, "scripts/quick-check");
        assert_eq!(
            params(DeleteCard {
                project_id: "p".into(),
                id: "a".into(),
            }),
            json!({"project_id": "p", "id": "a"})
        );
        assert_eq!(DeleteCard::NAME, "projects.board.delete");
    }

    fn shown(board: &Board) -> Vec<String> {
        board.views("p").into_iter().map(|v| v.card.id).collect()
    }

    #[test]
    fn deleting_hides_a_to_do_card_until_the_gateway_answers() {
        let mut board = Board::default();
        board.apply_list(
            vec![
                card("a", Status::Todo, 1, "A"),
                card("b", Status::Running, 1, "B"),
            ],
            0,
        );
        // Only To Do goes.
        assert_eq!(board.delete("b"), Delete::Busy);
        board.edit("a", "A, edited");
        assert_eq!(board.delete("a"), Delete::Send);
        assert_eq!(shown(&board), ["b"]);
        assert_eq!(board.delete("a"), Delete::Busy);
        // Unsent words went with it; a read that crossed the delete keeps it hidden.
        assert!(board.dirty_ids().is_empty());
        board.apply_list(
            vec![
                card("a", Status::Todo, 2, "A"),
                card("b", Status::Running, 1, "B"),
            ],
            0,
        );
        assert_eq!(shown(&board), ["b"]);
        board.delete_done("a");
        board.apply_list(vec![card("b", Status::Running, 1, "B")], 0);
        assert_eq!(shown(&board), ["b"]);
    }

    #[test]
    fn a_refused_delete_puts_the_card_back_with_why() {
        let mut board = Board::default();
        board.apply_list(vec![card("a", Status::Todo, 1, "A")], 0);
        assert_eq!(board.delete("a"), Delete::Send);
        // A newer read while the delete was out: the refusal shows that one.
        board.apply_list(vec![card("a", Status::Todo, 3, "A2")], 0);
        board.delete_refused("a", "Only To Do items can be deleted");
        let view = board.view("p", "a").unwrap();
        assert_eq!(view.card.revision, 3);
        assert!(view.note.unwrap().starts_with("Not deleted"));
        // A dropped connection shows it again; the next read settles it.
        assert_eq!(board.delete("a"), Delete::Send);
        board.interrupted();
        assert_eq!(shown(&board), ["a"]);
    }

    #[test]
    fn a_new_item_is_deleted_here_or_right_after_its_first_save() {
        let mut board = Board::default();
        board.create("n".into());
        board.edit("n", "Never sent");
        assert_eq!(board.delete("n"), Delete::Gone);
        assert!(shown(&board).is_empty());
        assert!(board.dirty_ids().is_empty());

        board.create("m".into());
        board.edit("m", "Sending");
        assert!(board.take_save("m").is_some());
        assert_eq!(board.delete("m"), Delete::AfterSave);
        assert!(shown(&board).is_empty());
        assert_eq!(board.save_done(card("m", Status::Todo, 1, "Sending")), None);
        assert!(shown(&board).is_empty());
        assert!(board.delete_after_save("m"));
        assert!(!board.delete_after_save("m"));
        board.delete_done("m");
        assert!(shown(&board).is_empty());
    }

    #[test]
    fn only_the_persons_moves_are_droppable() {
        use Status::*;
        assert_eq!(drop_action(Todo, Triage), Some(Action::Triage));
        for from in [Triage, Running, NeedsYou, PrOpen, Done] {
            assert_eq!(drop_action(from, Todo), Some(Action::Shelve), "{from:?}");
        }
        assert_eq!(drop_action(NeedsYou, Triage), Some(Action::Retry));
        assert_eq!(drop_action(Done, Triage), Some(Action::Reopen));
        for to in [Running, NeedsYou, PrOpen, Done] {
            for from in Status::COLUMNS {
                assert_eq!(drop_action(from, to), None, "{from:?} -> {to:?}");
            }
        }
        assert_eq!(drop_action(Todo, Todo), None);
        assert_eq!(drop_action(Running, Triage), None);
        assert_eq!(
            Action::Merge.target(PrOpen),
            PrOpen,
            "a merge is never shown early"
        );
    }

    #[test]
    fn an_empty_new_item_never_reaches_the_gateway() {
        let mut board = Board::default();
        board.create("n".into());
        assert_eq!(board.views("p").len(), 1);
        assert_eq!(board.take_save("n"), None);
        board.discard_if_empty("n");
        assert!(board.views("p").is_empty());
    }

    #[test]
    fn saves_are_serial_and_the_latest_text_follows_with_the_new_revision() {
        let mut board = Board::default();
        board.create("n".into());
        assert!(board.edit("n", "Plan the launch"));
        let first = board.take_save("n").unwrap();
        assert_eq!(
            first,
            Save {
                id: "n".into(),
                body: "Plan the launch".into(),
                revision: None
            }
        );
        // Typing on while the create is in flight: no second create.
        assert!(board.edit("n", "Plan the launch party"));
        assert_eq!(board.take_save("n"), None);
        let view = board.view("p", "n").unwrap();
        assert!(view.local && view.saving);
        assert_eq!(view.title, "Plan the launch party");
        assert_eq!(
            board.save_done(card("n", Status::Todo, 1, "Plan the launch")),
            None
        );
        let next = board.take_save("n").unwrap();
        assert_eq!(next.body, "Plan the launch party");
        assert_eq!(next.revision, Some(1));
        board.save_done(card("n", Status::Todo, 2, "Plan the launch party"));
        assert_eq!(board.take_save("n"), None);
        assert!(!board.view("p", "n").unwrap().local);
    }

    #[test]
    fn a_refused_save_keeps_the_words_and_retries_on_the_next_edit() {
        let mut board = Board::default();
        board.apply_list(vec![card("a", Status::Todo, 1, "Old")], 0);
        board.edit("a", "New words");
        let save = board.take_save("a").unwrap();
        assert_eq!(save.revision, Some(1));
        board.save_refused("a", "stale revision".into());
        let view = board.view("p", "a").unwrap();
        assert_eq!(view.card.body, "New words");
        assert_eq!(view.save_error.as_deref(), Some("stale revision"));
        assert_eq!(
            board.take_save("a"),
            None,
            "no retry loop on an unchanged revision"
        );
        // Someone else saved revision 2; the person's words are written over it.
        board.apply_list(
            vec![card("a", Status::Todo, 2, "Theirs")],
            board.begin_list(),
        );
        let retry = board.take_save("a").unwrap();
        assert_eq!(
            (retry.body.as_str(), retry.revision),
            ("New words", Some(2))
        );
    }

    #[test]
    fn clean_text_follows_the_gateway() {
        let mut board = Board::default();
        board.apply_list(vec![card("a", Status::Todo, 1, "Old")], 0);
        board.edit("a", "Old");
        board.apply_list(vec![card("a", Status::Todo, 2, "Edited elsewhere")], 0);
        assert_eq!(board.body("a").as_deref(), Some("Edited elsewhere"));
        assert_eq!(board.take_save("a"), None);
    }

    #[test]
    fn session_names_refresh_and_shelving_immediately_shows_the_task() {
        let mut board = Board::default();
        let mut named = card("a", Status::Running, 4, "Original task\nInstructions");
        named.session_id = Some("s-a".into());
        named.title = "Session name".into();
        board.apply_list(vec![named.clone()], 0);
        assert_eq!(board.view("p", "a").unwrap().title, "Session name");
        named.title = "Updated session name".into();
        board.apply_list(vec![named], board.begin_list());
        assert_eq!(board.view("p", "a").unwrap().title, "Updated session name");
        assert_eq!(board.begin_act("a", Action::Shelve, 1), Begin::Send(4));
        let todo = board.view("p", "a").unwrap();
        assert_eq!(todo.title, "Original task");
        assert_eq!(todo.card.body, "Original task\nInstructions");
        board.act_refused("a", 1, "busy".into());
        assert_eq!(board.view("p", "a").unwrap().title, "Updated session name");
    }

    #[test]
    fn a_stale_list_never_drops_or_rewinds_newer_replies() {
        let mut board = Board::default();
        let sent = board.begin_list();
        board.create("n".into());
        board.edit("n", "Draft");
        board.take_save("n");
        board.save_done(card("n", Status::Todo, 1, "Draft"));
        let token = 7;
        board.apply_list(vec![card("a", Status::Todo, 1, "A")], 0);
        assert_eq!(board.begin_act("a", Action::Triage, token), Begin::Send(1));
        board.act_done("a", token, card("a", Status::Triage, 2, "A"));
        // A read that began before both replies.
        board.apply_list(vec![card("a", Status::Todo, 1, "A")], sent);
        let views = board.views("p");
        assert!(views.iter().any(|v| v.card.id == "n"), "the new card stays");
        assert_eq!(
            views.iter().find(|v| v.card.id == "a").unwrap().status,
            Status::Triage
        );
    }

    #[test]
    fn pending_moves_show_at_once_and_a_refusal_puts_them_back_with_a_note() {
        let mut board = Board::default();
        board.apply_list(vec![card("a", Status::Running, 4, "A")], 0);
        assert!(!board.editable("a"));
        assert!(!board.edit("a", "changed"));
        assert_eq!(board.begin_act("a", Action::Shelve, 1), Begin::Send(4));
        assert_eq!(
            board.begin_act("a", Action::Shelve, 2),
            Begin::Busy,
            "one at a time"
        );
        assert_eq!(board.view("p", "a").unwrap().status, Status::Todo);
        board.act_refused("a", 1, "stale revision\nmore");
        let view = board.view("p", "a").unwrap();
        assert_eq!(view.status, Status::Running);
        assert_eq!(view.note.as_deref(), Some("Not stopped · stale revision"));
        // A late reply of an older request changes nothing.
        board.act_refused("a", 1, "again");
    }

    #[test]
    fn a_dropped_connection_frees_what_was_in_flight_and_keeps_the_text() {
        let mut board = Board::default();
        board.apply_list(
            vec![
                card("a", Status::Todo, 1, "A"),
                card("b", Status::Running, 1, "B"),
            ],
            0,
        );
        board.edit("a", "A2");
        assert!(board.take_save("a").is_some());
        assert_eq!(board.begin_act("b", Action::Shelve, 3), Begin::Send(1));
        board.interrupted();
        assert_eq!(board.view("p", "b").unwrap().status, Status::Running);
        assert_eq!(board.dirty_ids(), ["a"]);
        assert_eq!(board.take_save("a").unwrap().body, "A2");
    }

    #[test]
    fn start_waits_for_unsaved_text_then_goes_with_the_new_revision() {
        let mut board = Board::default();
        board.create("n".into());
        board.edit("n", "Write the report");
        assert_eq!(board.begin_act("n", Action::Triage, 1), Begin::Wait);
        let save = board.take_save("n").unwrap();
        assert_eq!(save.revision, None);
        assert_eq!(
            board.save_done(card("n", Status::Todo, 1, "Write the report")),
            Some(Action::Triage)
        );
        assert_eq!(board.send_queued("n", 2), Some((Action::Triage, 1)));
        assert_eq!(board.view("p", "n").unwrap().status, Status::Triage);
        board.act_done("n", 2, card("n", Status::Triage, 2, "Write the report"));
        assert_eq!(board.view("p", "n").unwrap().pending, None);
        assert!(board.saved_drafts("p").is_empty());
    }

    #[test]
    fn shelved_chats_are_known_and_unsent_text_survives_a_restart() {
        let mut board = Board::default();
        let mut shelved = card("a", Status::Todo, 3, "A");
        shelved.session_id = Some("s-a".into());
        let mut live = card("b", Status::Running, 1, "B");
        live.session_id = Some("s-b".into());
        board.apply_list(vec![shelved, live], 0);
        assert_eq!(board.shelved_sessions().collect::<Vec<_>>(), ["s-a"]);
        board.edit("a", "A, revised");
        board.create("n".into());
        board.edit("n", "New idea");
        let mut saved = board.saved_drafts("p");
        saved.sort_by(|x, y| x.id.cmp(&y.id));
        assert_eq!(saved.len(), 2);
        let memory = Memory {
            menu_open: true,
            project: Some("p".into()),
            drafts: saved.clone(),
            // Where the person left the project view's divider survives a restart.
            pane_permille: Some(312),
            ..Memory::default()
        };
        let again: Memory = serde_json::from_str(&serde_json::to_string(&memory).unwrap()).unwrap();
        assert_eq!(again, memory);
        let mut restored = Board::default();
        for draft in again.drafts {
            restored.restore(draft);
        }
        restored.apply_list(vec![card("a", Status::Todo, 3, "A")], 0);
        assert_eq!(restored.body("a").as_deref(), Some("A, revised"));
        assert_eq!(restored.take_save("a").unwrap().revision, Some(3));
        assert_eq!(restored.take_save("n").unwrap().revision, None);
    }

    #[test]
    fn repo_and_branch_fields_are_checked_and_empty_clears() {
        assert_eq!(clean_repo(" acme/app ").as_deref(), Some("acme/app"));
        assert_eq!(
            clean_repo("https://github.com/acme/app.git").as_deref(),
            Some("acme/app")
        );
        assert_eq!(clean_repo("").as_deref(), Some(""));
        assert_eq!(clean_repo("acme"), None);
        assert_eq!(clean_repo("a/b/c"), None);
        assert_eq!(clean_branch(" main ").as_deref(), Some("main"));
        assert_eq!(clean_branch("").as_deref(), Some(""));
        assert_eq!(clean_branch("has space"), None);
        assert_eq!(
            clean_quick_check(" scripts/quick-check ").as_deref(),
            Some("scripts/quick-check")
        );
        assert_eq!(
            clean_quick_check("cargo check && ruff check .").as_deref(),
            Some("cargo check && ruff check .")
        );
        assert_eq!(clean_quick_check("").as_deref(), Some(""));
        assert_eq!(clean_quick_check("just lint\nrm -rf ~"), None);
        assert_eq!(clean_quick_check("lint\ttab"), None);
        assert_eq!(clean_quick_check("a\u{2028}b"), None);
        assert_eq!(clean_quick_check("lint\u{202E}"), None);
        assert!(clean_quick_check(&"x".repeat(QUICK_CHECK_MAX)).is_some());
        assert_eq!(clean_quick_check(&"x".repeat(QUICK_CHECK_MAX + 1)), None);
        assert_eq!(
            title_from_body("\n# Plan the launch\nDetails"),
            "Plan the launch"
        );
    }
}
