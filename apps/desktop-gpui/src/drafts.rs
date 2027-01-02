//! Private, profile-scoped native text drafts. The runtime owns session history.
use crate::{saves, tiling::Layout};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;

const MAX_FILE: u64 = 4 * 1024 * 1024;
/// How long a step that needs the drafts on disk waits for it.
const SETTLE: Duration = Duration::from_secs(10);

/// The text of a message that is only files.
pub const ATTACHED_ONLY: &str = "[User attached files]";

/// The shortest text worth saving, in visible characters. One or two are a stray key or a
/// started word, quicker to retype than to find again; three is the shortest real prompt ("fix").
pub const MIN_DRAFT_CHARS: usize = 3;

/// Whether unsent composer text is worth saving or listing: the one rule every path asks.
/// Files make any words worth keeping. Words alone need [`MIN_DRAFT_CHARS`].
pub fn text_worth_saving(text: &str, attachments: bool) -> bool {
    let needed = if attachments { 1 } else { MIN_DRAFT_CHARS };
    text.trim().graphemes(true).take(needed).count() == needed
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TileDraft {
    pub key: u64,
    pub create_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub create_pending: bool,
    pub stored: Option<String>,
    pub title: String,
    pub text: String,
    pub expanded: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conclave_text: String,
    #[serde(default)]
    pub reasoning: Option<crate::wire::Effort>,
    #[serde(default)]
    pub model: Option<crate::model_catalog::ModelChoice>,
    /// The user picked the subscription by hand; Auto (false) re-ranks seats at send.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subscription_pinned: bool,
    pub unsettled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimistic: Option<crate::optimistic_send::OptimisticSend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outbox: Vec<OutboxPrompt>,
    /// Parked by a project board's panel: kept for that chat, never listed in the sidebar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub board: bool,
    /// The composer held files when this was saved, so its text is kept however short.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attachments: bool,
}

impl TileDraft {
    /// Text worth saving, or a send that has not settled.
    pub fn worth_saving(&self) -> bool {
        text_worth_saving(&self.text, self.attachments)
            || text_worth_saving(&self.conclave_text, false)
            || self.unsettled.is_some()
            || self.optimistic.is_some()
            || !self.outbox.is_empty()
    }

    /// Whether a chat past the restore limit is kept as a draft: any text, or anything unsent.
    pub fn kept_past_limit(&self) -> bool {
        !self.text.is_empty() || self.worth_saving()
    }

    /// Files that were still uploading died with the window: their messages go back to the composer
    /// instead of being sent without them, and so does everything written after them in that view,
    /// which would otherwise overtake. `None` when nothing was lost.
    pub fn reclaim_unuploaded(&mut self) -> Option<Reclaimed> {
        use crate::conclave::View;
        if self.outbox.iter().all(|entry| entry.files.is_empty()) {
            return None;
        }
        let mut reclaimed = Reclaimed::default();
        for (view, draft, attachments) in [
            (View::Main, &mut self.text, &mut reclaimed.main),
            (
                View::Conclave,
                &mut self.conclave_text,
                &mut reclaimed.conclave,
            ),
        ] {
            let mut lost = false;
            let mut texts = Vec::new();
            self.outbox.retain_mut(|entry| {
                // A message only the person sends overtakes nothing, so it stays with its own files.
                let stays = entry.kept.is_some() && entry.files.is_empty();
                if entry.audience != view || stays {
                    return true;
                }
                lost |= !entry.files.is_empty();
                if lost {
                    attachments.append(&mut entry.attachments);
                    if entry.text != ATTACHED_ONLY {
                        texts.push(std::mem::take(&mut entry.text));
                    }
                }
                !lost
            });
            if !draft.is_empty() {
                texts.push(std::mem::take(draft));
            }
            *draft = texts.join("\n\n");
        }
        Some(reclaimed)
    }

    /// Shown under Drafts in the sidebar.
    pub fn listed(&self) -> bool {
        !self.board && self.worth_saving()
    }
}

/// Uploaded files of the messages that went back to each composer.
#[derive(Debug, Default, PartialEq)]
pub struct Reclaimed {
    pub main: Vec<crate::wire::Attachment>,
    pub conclave: Vec<crate::wire::Attachment>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutboxPrompt {
    pub id: String,
    pub text: String,
    pub typed: bool,
    #[serde(default)]
    pub attachments: Vec<crate::wire::Attachment>,
    // A recovered entry retries its original input ID, even if the prior
    // process exited after admission was committed.
    #[serde(skip)]
    pub delivery: OutboxDelivery,
    /// Sent while a turn ran, so it does not wait for that turn to end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<BusySend>,
    #[serde(default, skip_serializing_if = "crate::conclave::View::is_main")]
    pub audience: crate::conclave::View,
    /// Composer files (`PastedImage::id`) this message waits for; it goes once they are uploaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<u64>,
    /// Waits for a usage hold to end; how it ends decides what becomes of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// Its hold ended and it goes out by itself, on a subscription only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settled: bool,
    /// The gateway may already have it, so only this chat may send it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tried: bool,
    /// Only the person sends it. These stay behind the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Kept>,
    /// A `/skill` when it was sent: expanded on delivery, whatever the slash list knows by then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skill: bool,
}

/// Add `entry` to what still sends by itself.
pub fn queue_outbox(outbox: &mut Vec<OutboxPrompt>, entry: OutboxPrompt) {
    let end = outbox
        .iter()
        .position(|entry| entry.kept.is_some())
        .unwrap_or(outbox.len());
    outbox.insert(end, entry);
}

/// Whether anything here still sends by itself. A kept message waits for the person, so the chat is
/// not busy with it.
pub fn sends_by_itself(outbox: &[OutboxPrompt]) -> bool {
    outbox.iter().any(|entry| entry.kept.is_none())
}

/// Why a message that waited for usage was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kept {
    Spent,
    Paid,
    Tried,
    Moved,
    Unknown,
}

impl Kept {
    pub fn status(self) -> &'static str {
        match self {
            Self::Spent => "Not sent. This chat is still out of usage.",
            Self::Paid => "Not sent. This chat isn't running on a subscription now.",
            Self::Tried => "Not sent to the new chat. This chat may already have it.",
            Self::Moved => "Not sent. This work moved to a new chat.",
            Self::Unknown => "Not sent. Couldn't tell whether this chat can run again.",
        }
    }
}

/// What the end of a usage hold means for the messages that waited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settled {
    Send,
    Move(String),
    Keep(Kept),
}

impl OutboxPrompt {
    fn keep(self, why: Kept) -> Self {
        Self {
            held: false,
            settled: false,
            kept: Some(why),
            delivery: OutboxDelivery::Queued,
            ..self
        }
    }
}

/// Decide once for every message that waited. Returns the ones that go to the new chat.
pub fn settle_held(outbox: &mut Vec<OutboxPrompt>, end: &Settled) -> Vec<OutboxPrompt> {
    let (mut going, mut moving, mut staying) = (Vec::new(), Vec::new(), Vec::new());
    for entry in std::mem::take(outbox) {
        let why = match end {
            _ if !entry.held => None,
            Settled::Keep(why) => Some(*why),
            Settled::Move(_) if entry.tried => Some(Kept::Tried),
            Settled::Move(_) if !entry.audience.is_main() => Some(Kept::Moved),
            Settled::Send | Settled::Move(_) => None,
        };
        if let Some(why) = why {
            staying.push(entry.keep(why));
        } else if !entry.held {
            going.push(entry);
        } else {
            let entry = OutboxPrompt {
                held: false,
                settled: true,
                ..entry
            };
            match end {
                Settled::Move(_) => moving.push(entry),
                _ => going.push(entry),
            }
        }
    }
    *outbox = going;
    outbox.extend(staying);
    // Stable: what still sends goes first, each part in the order typed.
    outbox.sort_by_key(|entry| entry.kept.is_some());
    moving
}

/// The first message stays for the person after all.
pub fn keep_first(outbox: &mut Vec<OutboxPrompt>, why: Kept) {
    if !outbox.is_empty() {
        let entry = outbox.remove(0).keep(why);
        outbox.push(entry);
    }
}

/// The person sends a kept message after all. `held`: the chat is out of usage again.
pub fn send_kept(outbox: &mut Vec<OutboxPrompt>, index: usize, held: bool) -> bool {
    if !outbox.get(index).is_some_and(|entry| entry.kept.is_some()) {
        return false;
    }
    let entry = OutboxPrompt {
        kept: None,
        held,
        delivery: OutboxDelivery::Queued,
        ..outbox.remove(index)
    };
    queue_outbox(outbox, entry);
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BusySend {
    Steer,
    Queue,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutboxDelivery {
    #[default]
    Queued,
    Sending,
    Sent,
    Failed {
        retry_on_attach: bool,
    },
}

/// Held text shares the drafts file (`MAX_FILE`) with every draft, and JSON escapes can double it.
const MAX_OUTBOX_TEXT: usize = 1024 * 1024;

/// Whether a message of `more` bytes fits beside the `held` bytes already waiting.
pub fn outbox_has_room(held: usize, more: usize) -> bool {
    held.saturating_add(more) <= MAX_OUTBOX_TEXT
}

/// What a message that has not left yet waits for.
pub fn held_status(online: bool, uploading: bool, behind_failed: bool) -> &'static str {
    match (online, uploading, behind_failed) {
        (false, ..) => "Waiting for connection",
        (_, _, true) => "Waiting for the message above",
        (_, true, _) => "Uploading attachments…",
        _ => "Queued",
    }
}

impl OutboxDelivery {
    pub fn transition(self, next: Self) -> Option<Self> {
        use OutboxDelivery::*;
        matches!(
            (self, next),
            (Queued | Failed { .. }, Sending) | (Sending, Sent | Failed { .. })
        )
        .then_some(next)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub name: String,
    pub sessions: Vec<String>,
    pub layout: Layout,
    pub flipped: bool,
    pub master_ratio: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageOffer {
    #[default]
    Card,
    Tray,
    Cleared,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TilingPreferences {
    pub layouts: Vec<Layout>,
    pub follow_orientation: bool,
}

impl Default for TilingPreferences {
    fn default() -> Self {
        Self {
            layouts: Layout::ALL.to_vec(),
            follow_orientation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HomeThread {
    pub key: u64,
    pub session: Option<String>,
}

impl HomeThread {
    pub fn matches(&self, key: u64, session: Option<&str>) -> bool {
        match self.session.as_deref() {
            Some(id) => session == Some(id),
            None => self.key == key && session.is_none(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Home {
    pub enabled: bool,
    pub key: Option<u64>,
    // Cache/migration candidate only: session.resume(home=true) owns Home identity.
    pub session: Option<String>,
    // Retained for reading old workspace files; Home no longer creates chapters or threads.
    pub previous: Option<String>,
    pub threads: Vec<HomeThread>,
    pub seen: Vec<String>,
    /// Oracle's overview pane (`home-overview-v1`): its share once the divider was dragged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_permille: Option<u16>,
    /// The person hid Oracle's overview pane.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pane_hidden: bool,
    /// The main agent's name as the gateway last gave it, shown until it answers again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
}

impl Home {
    /// Home is the tab holding its key. `session` is only a cache of the
    /// server's answer, so a tab still resolving Home is already Home.
    pub fn owns(&self, key: u64) -> bool {
        self.enabled && self.key == Some(key)
    }
}

impl Default for Home {
    fn default() -> Self {
        Self {
            enabled: true,
            key: None,
            session: None,
            previous: None,
            threads: Vec::new(),
            seen: Vec::new(),
            pane_permille: None,
            pane_hidden: false,
            agent_name: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub active: u64,
    #[serde(default)]
    pub home: Home,
    pub tiles: Vec<TileDraft>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_choices: std::collections::BTreeMap<String, crate::model_catalog::ModelChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_catalog: Option<crate::model_catalog::ModelCatalog>,
    /// Starred models for this profile, by `model_routing::favorite_key`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorite_models: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub pinned_subscriptions: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub parked: Vec<TileDraft>,
    pub layout: Layout,
    pub flipped: bool,
    pub sidebar_width: f32,
    /// The left sidebar is open. Files written before it existed open it.
    #[serde(default = "open")]
    pub sidebar_open: bool,
    #[serde(default = "ratio")]
    pub master_ratio: f32,
    #[serde(default)]
    pub tiling_preferences: TilingPreferences,
    #[serde(default)]
    pub workspaces: Vec<SavedWorkspace>,
    #[serde(default)]
    pub welcome_seen: bool,
    #[serde(default)]
    pub usage_offer: UsageOffer,
    /// Project boards: the sidebar menu, the last project, unsent To Do text.
    #[serde(
        default,
        skip_serializing_if = "crate::project_board::Memory::is_empty"
    )]
    pub board: crate::project_board::Memory,
}

impl State {
    /// What reaches the disk and what comes back from it. An open tile keeps its place in the
    /// layout and any send; only its trivial text is left out.
    fn without_trivial_drafts(mut self) -> Self {
        self.parked.retain(TileDraft::worth_saving);
        for tile in &mut self.tiles {
            if !text_worth_saving(&tile.text, tile.attachments) {
                tile.text.clear();
            }
        }
        self
    }
}

fn ratio() -> f32 {
    0.55
}

fn open() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u8,
    profile: String,
    state: State,
}

pub struct Store {
    path: PathBuf,
    profile: String,
    last: Option<State>,
}

impl Store {
    pub fn new(directory: &Path, profile: &str) -> Self {
        // Deterministic file name. The full authority identity is independently checked before restore.
        let key = profile.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
        Self {
            path: directory.join(format!("workspace-{key:016x}.json")),
            profile: profile.to_owned(),
            last: None,
        }
    }

    /// Where this profile's `saved_pages` live.
    pub fn pages_directory(&self) -> PathBuf {
        self.path.with_extension("pages")
    }

    pub fn load(&mut self) -> io::Result<Option<State>> {
        // Another window of this profile may have just been left.
        let _ = saves::settle(&self.path, SETTLE);
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut data = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_FILE {
            return Err(io::Error::other("native workspace exceeds the size limit"));
        }
        let document: Document = serde_json::from_slice(&data).map_err(io::Error::other)?;
        if document.version != 1 || document.profile != self.profile {
            return Err(io::Error::other("native workspace scope mismatch"));
        }
        self.last = Some(document.state.clone());
        // `last` stays as read, so the next save rewrites a file that still held trivial drafts.
        Ok(Some(document.state.without_trivial_drafts()))
    }

    /// Hands the state to the writer (`saves`). An error is this state's, or the last write's.
    pub fn save(&mut self, state: State) -> io::Result<()> {
        let failed = saves::failure(&self.path);
        if failed.is_some() {
            self.last = None;
        }
        self.queue(state)?;
        failed.map_or(Ok(()), Err)
    }

    /// Waits until the last saved state is on disk.
    pub fn settle(&mut self) -> io::Result<()> {
        saves::settle(&self.path, SETTLE).inspect_err(|_| self.last = None)
    }

    fn queue(&mut self, state: State) -> io::Result<()> {
        let state = state.without_trivial_drafts();
        if self.last.as_ref() == Some(&state) {
            return Ok(());
        }
        let document = Document {
            version: 1,
            profile: self.profile.clone(),
            state,
        };
        let bytes = serde_json::to_vec(&document).map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(io::Error::other("native workspace exceeds the size limit"));
        }
        saves::later(self.path.clone(), bytes);
        self.last = Some(document.state);
        Ok(())
    }
}

pub fn app_directory() -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
    }
    .filter(|path| path.is_absolute())
    .map(|path| path.join("hermes-desktop-gpui"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn home_tab_is_identified_by_key_before_the_server_resolves_it() {
        let home = Home {
            key: Some(7),
            session: Some("cached-home".into()),
            ..Home::default()
        };
        // A freshly opened Home tab has no stored id until session.resume(home) answers.
        assert!(home.owns(7));
        assert!(!home.owns(8));
        assert!(
            !Home {
                enabled: false,
                ..home.clone()
            }
            .owns(7)
        );
        assert!(!Home::default().owns(7));
    }

    #[test]
    fn sidebar_open_round_trips_and_old_files_open_it() {
        let old = serde_json::json!({
            "active": 1, "tiles": [], "layout": "grid", "flipped": false, "sidebar_width": 300.0,
        });
        let restored: State = serde_json::from_value(old).unwrap();
        assert!(restored.home.enabled);
        assert_eq!(restored.home.session, None);
        assert!(
            restored.sidebar_open,
            "a file from before the toggle persisted opens it"
        );
        let closed = State {
            sidebar_open: false,
            ..restored
        };
        let again: State = serde_json::from_str(&serde_json::to_string(&closed).unwrap()).unwrap();
        assert!(!again.sidebar_open);
    }

    #[test]
    fn a_message_whose_files_never_uploaded_returns_to_the_composer() {
        let entry = |id: &str, files: Vec<u64>| OutboxPrompt {
            id: id.into(),
            text: id.into(),
            typed: false,
            attachments: Vec::new(),
            busy: Some(BusySend::Steer),
            audience: Default::default(),
            files,
            held: false,
            settled: false,
            tried: false,
            kept: None,
            skill: false,
            delivery: OutboxDelivery::Queued,
        };
        let image = crate::wire::Attachment {
            path: "/uploads/later.png".into(),
            mime: "image/png".into(),
        };
        let mut draft = TileDraft {
            text: "next".into(),
            outbox: vec![
                entry("before", Vec::new()),
                entry(ATTACHED_ONLY, vec![1]),
                entry("with file", vec![2]),
                OutboxPrompt {
                    attachments: vec![image.clone()],
                    ..entry("after", Vec::new())
                },
                OutboxPrompt {
                    audience: crate::conclave::View::Conclave,
                    ..entry("other view", Vec::new())
                },
                OutboxPrompt {
                    kept: Some(Kept::Spent),
                    ..entry("not sent", Vec::new())
                },
            ],
            ..TileDraft::default()
        };
        let reclaimed = draft.reclaim_unuploaded().expect("files were lost");
        assert_eq!(reclaimed.main, [image]);
        assert!(reclaimed.conclave.is_empty());
        // Nothing written after the lost file goes ahead of it; what was before it still leaves.
        assert_eq!(draft.text, "with file\n\nafter\n\nnext");
        let left: Vec<_> = draft.outbox.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(left, ["before", "other view", "not sent"]);
        assert_eq!(draft.reclaim_unuploaded(), None);
        assert_eq!(draft.text, "with file\n\nafter\n\nnext");
    }

    #[test]
    fn many_messages_can_wait_until_the_drafts_file_would_not_hold_them() {
        assert!(outbox_has_room(17 * 1024, 100));
        assert!(outbox_has_room(0, 65 * 1024));
        assert!(!outbox_has_room(MAX_OUTBOX_TEXT, 1));
        assert!(2 * MAX_OUTBOX_TEXT as u64 <= MAX_FILE / 2);
    }

    #[test]
    fn a_dismissed_hold_keeps_its_messages_behind_everything_that_still_sends() {
        let entry = |id: &str, held: bool| OutboxPrompt {
            id: id.into(),
            text: id.into(),
            typed: true,
            attachments: Vec::new(),
            busy: None,
            audience: Default::default(),
            files: Vec::new(),
            held,
            settled: false,
            tried: false,
            kept: None,
            skill: false,
            delivery: OutboxDelivery::Queued,
        };
        let ids = |outbox: &[OutboxPrompt]| -> Vec<(String, bool)> {
            outbox
                .iter()
                .map(|entry| (entry.id.clone(), entry.kept.is_some()))
                .collect()
        };
        let mut outbox = vec![entry("one", true), entry("two", true)];
        assert!(settle_held(&mut outbox, &Settled::Keep(Kept::Spent)).is_empty());
        // Still kept after the app restarts.
        let mut outbox: Vec<OutboxPrompt> =
            serde_json::from_str(&serde_json::to_string(&outbox).unwrap()).unwrap();
        queue_outbox(&mut outbox, entry("new", false));
        assert_eq!(
            ids(&outbox),
            [
                ("new".into(), false),
                ("one".into(), true),
                ("two".into(), true)
            ]
        );
        assert!(!send_kept(&mut outbox, 0, false));
        assert!(send_kept(&mut outbox, 2, false));
        assert_eq!(
            ids(&outbox),
            [
                ("new".into(), false),
                ("two".into(), false),
                ("one".into(), true)
            ]
        );
    }

    #[test]
    fn a_hold_that_ends_decides_once_for_each_waiting_message() {
        let entry = |id: &str| OutboxPrompt {
            id: id.into(),
            text: id.into(),
            typed: true,
            attachments: Vec::new(),
            busy: None,
            audience: Default::default(),
            files: Vec::new(),
            held: true,
            settled: false,
            tried: false,
            kept: None,
            skill: false,
            delivery: OutboxDelivery::Queued,
        };
        let waiting = vec![
            entry("one"),
            OutboxPrompt {
                tried: true,
                ..entry("tried")
            },
            entry("two"),
        ];
        let mut outbox = waiting.clone();
        assert!(settle_held(&mut outbox, &Settled::Send).is_empty());
        assert!(outbox.iter().all(|entry| entry.settled && !entry.held));
        // Decided: a second look at the same end changes nothing.
        let decided = outbox.clone();
        settle_held(&mut outbox, &Settled::Keep(Kept::Unknown));
        assert_eq!(outbox, decided);
        assert!(sends_by_itself(&outbox));
        keep_first(&mut outbox, Kept::Paid);
        assert_eq!(outbox[2].id, "one");
        assert_eq!(outbox[2].kept, Some(Kept::Paid));

        let mut outbox = waiting;
        let moving = settle_held(&mut outbox, &Settled::Move("new".into()));
        let ids: Vec<_> = moving.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, ["one", "two"]);
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].kept, Some(Kept::Tried));
        assert!(!sends_by_itself(&outbox));

        // The new chat can be one more than a restart reopens: what moved there is still kept.
        let moved = TileDraft {
            outbox: moving,
            ..TileDraft::default()
        };
        assert!(moved.kept_past_limit());
        assert!(!TileDraft::default().kept_past_limit());
    }

    #[test]
    fn a_held_message_says_what_it_waits_for() {
        assert_eq!(held_status(true, false, false), "Queued");
        assert_eq!(held_status(true, true, false), "Uploading attachments…");
        assert_eq!(
            held_status(true, true, true),
            "Waiting for the message above"
        );
        assert_eq!(held_status(false, true, true), "Waiting for connection");
    }

    #[test]
    fn offline_outbox_reloads_the_in_flight_prompt_with_its_original_input_id() {
        let prompt = OutboxPrompt {
            id: "reliable-input".into(),
            text: "queued while disconnected".into(),
            typed: true,
            attachments: Vec::new(),
            busy: None,
            audience: Default::default(),
            files: Vec::new(),
            held: true,
            settled: false,
            tried: false,
            kept: None,
            skill: true,
            delivery: OutboxDelivery::Queued
                .transition(OutboxDelivery::Sending)
                .unwrap(),
        };
        let saved = serde_json::to_string(&TileDraft {
            outbox: vec![prompt.clone()],
            ..TileDraft::default()
        })
        .unwrap();
        let restored: TileDraft = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.outbox[0].id, prompt.id);
        assert!(restored.outbox[0].held);
        assert_eq!(restored.outbox[0].delivery, OutboxDelivery::Queued);
        assert_eq!(
            prompt.delivery.transition(OutboxDelivery::Sent),
            Some(OutboxDelivery::Sent)
        );
        assert_eq!(
            OutboxDelivery::Sent.transition(OutboxDelivery::Sending),
            None
        );
    }

    fn scratch_store() -> Store {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "hermes-gpui-short-drafts-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        Store::new(&dir, "short-drafts")
    }

    fn draft(key: u64, text: &str, attachments: bool) -> serde_json::Value {
        serde_json::json!({
            "key": key, "create_id": "", "title": "New chat", "text": text, "expanded": false,
            "attachments": attachments,
        })
    }

    fn state_with(tiles: Vec<serde_json::Value>, parked: Vec<serde_json::Value>) -> State {
        serde_json::from_value(serde_json::json!({
            "active": 1, "tiles": tiles, "parked": parked,
            "layout": "grid", "flipped": false, "sidebar_width": 300.0,
        }))
        .unwrap()
    }

    /// The file itself, past any filtering `load` does.
    fn on_disk(store: &Store) -> State {
        saves::settle(&store.path, SETTLE).unwrap();
        let document: Document = serde_json::from_slice(&fs::read(&store.path).unwrap()).unwrap();
        document.state
    }

    fn texts(drafts: &[TileDraft]) -> Vec<&str> {
        drafts.iter().map(|draft| draft.text.as_str()).collect()
    }

    #[test]
    fn text_under_the_threshold_is_not_saved() {
        let mut store = scratch_store();
        // Trimmed, and counted as seen: each flag is one character but eight bytes.
        let short = ["h", " hi \n", "   ", "🇺🇸🇫🇷"];
        let parked = (2..).zip(short).map(|(key, text)| draft(key, text, false));
        store
            .save(state_with(vec![draft(1, "h", false)], parked.collect()))
            .unwrap();
        let saved = on_disk(&store);
        assert_eq!(texts(&saved.parked), Vec::<&str>::new());
        assert_eq!(
            texts(&saved.tiles),
            [""],
            "the open tile stays, without its text"
        );
        fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn text_at_the_threshold_is_saved() {
        let mut store = scratch_store();
        store
            .save(state_with(
                vec![draft(1, "why", false)],
                vec![
                    draft(2, "hi", false),
                    draft(3, " fix ", false),
                    draft(4, "🇺🇸🇫🇷🇯🇵", false),
                ],
            ))
            .unwrap();
        let saved = on_disk(&store);
        assert_eq!(texts(&saved.parked), [" fix ", "🇺🇸🇫🇷🇯🇵"]);
        assert_eq!(texts(&saved.tiles), ["why"]);
        fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_short_draft_with_an_attachment_is_kept() {
        let mut store = scratch_store();
        store
            .save(state_with(
                vec![draft(1, "h", true)],
                vec![draft(2, "x", false), draft(3, "x", true)],
            ))
            .unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.parked.iter().map(|d| d.key).collect::<Vec<_>>(), [3]);
        assert_eq!(texts(&loaded.tiles), ["h"]);
        fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_short_draft_already_on_disk_is_not_listed_and_the_next_save_removes_it() {
        let mut store = scratch_store();
        let mut unsent = draft(4, "", false);
        unsent["unsettled"] = "ok".into();
        let old = Document {
            version: 1,
            profile: store.profile.clone(),
            state: state_with(
                vec![draft(1, "", false)],
                vec![
                    draft(2, "h", false),
                    draft(3, "a real draft", false),
                    unsent,
                ],
            ),
        };
        fs::create_dir_all(store.path.parent().unwrap()).unwrap();
        fs::write(&store.path, serde_json::to_vec(&old).unwrap()).unwrap();
        let loaded = store.load().unwrap().unwrap();
        let keys = |state: &State| state.parked.iter().map(|d| d.key).collect::<Vec<_>>();
        assert_eq!(
            keys(&loaded),
            [3, 4],
            "a short send that never settled is not a draft"
        );
        store.save(loaded).unwrap();
        assert_eq!(keys(&on_disk(&store)), [3, 4]);
        fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn saved_draft_is_reopened_only_in_its_scope() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "hermes-gpui-drafts-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        let mut store = Store::new(&dir, "profile-test-a");
        let state = State {
            active: 2,
            home: Home {
                enabled: false,
                session: Some("home-only-a".into()),
                threads: vec![HomeThread { key: 3, session: None }],
                ..Home::default()
            },
            model_catalog: Some(serde_json::from_value(serde_json::json!({
                "providers": [{"slug": "fixture", "name": "Fixture", "models": ["cached-model"]}]
            })).unwrap()),
            pinned_subscriptions:std::collections::BTreeSet::from(["chat".into()]),
            favorite_models: vec!["claude-opus-5-5".into(), "fork-openai:gpt-6.2-sol".into()],
            parked: vec![TileDraft {
                key: 3,
                board: true,
                text: "closed draft".into(),
                reasoning: Some(crate::wire::Effort::High),
                model: Some(crate::model_catalog::ModelChoice {
                    model: "claude-opus-5-5".into(),
                    provider: "claude-1".into(),
                }),
                subscription_pinned: true,
                ..TileDraft::default()
            }],
            model_choices: std::collections::BTreeMap::from([(
                "closed-session".into(),
                crate::model_catalog::ModelChoice {
                    model: "second-model".into(),
                    provider: "mock".into(),
                },
            )]),
            tiles: vec![TileDraft {
                key: 2,
                stored: Some("session-test".into()),
                text: "draft α\nsecond line".into(),
                ..TileDraft::default()
            }],
            layout: Layout::Master,
            flipped: true,
            sidebar_width: 340.,
            sidebar_open: false,
            master_ratio: 0.55,
            tiling_preferences: TilingPreferences::default(),
            workspaces: vec![],
            welcome_seen: true,
            usage_offer: UsageOffer::Tray,
            board: crate::project_board::Memory {
                menu_open: true,
                project: Some("project-a".into()),
                drafts: vec![crate::project_board::SavedDraft {
                    project_id: "project-a".into(),
                    id: "todo-a".into(),
                    body: "unsent task".into(),
                    revision: Some(2),
                }],
                ..Default::default()
            },
        };
        store.save(state.clone()).unwrap();
        assert_eq!(
            Store::new(&dir, "profile-test-a").load().unwrap(),
            Some(state)
        );
        // Favorites and the subscription pin belong to profile A only.
        assert_eq!(Store::new(&dir, "profile-test-b").load().unwrap(), None);
        assert_eq!(
            Store::new(&dir, "https://other.invalid\nprofile-test-a")
                .load()
                .unwrap(),
            None
        );
        let mut wrong_identity = Store::new(&dir, "profile-test-b");
        wrong_identity.path = store.path.clone();
        assert!(wrong_identity.load().is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
