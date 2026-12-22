#[path = "transcript_live.rs"]
mod transcript_live;

#[path = "workspace_active_chats.rs"]
pub(crate) mod active_chats;
#[path = "workspace_attachments.rs"]
mod attachments;
#[path = "oracle_attention_state.rs"]
pub(crate) mod attention;
#[path = "oracle_attention_ui.rs"]
mod attention_ui;
#[path = "project_board_state.rs"]
pub(crate) mod board;
#[path = "project_board_files.rs"]
mod board_files;
#[path = "project_board_motion.rs"]
mod board_motion;
#[path = "project_board_ui.rs"]
mod board_ui;
#[path = "workspace_busy_input.rs"]
mod busy_input;
#[path = "child_session.rs"]
pub(crate) mod child_session;
#[path = "chrome_controls.rs"]
mod chrome;
#[path = "cleanup_settings.rs"]
mod cleanup;
#[path = "composer_effort.rs"]
mod composer_effort;
#[path = "context_ui.rs"]
pub(crate) mod context_ui;
#[path = "workspace_dictation.rs"]
mod dictation;
#[path = "home.rs"]
mod home;
#[path = "home_ui.rs"]
mod home_ui;
#[path = "image_viewer.rs"]
mod image_viewer;
#[path = "machines_ui.rs"]
mod machines;
#[path = "management_ui.rs"]
mod management;
#[path = "project_manager_state.rs"]
pub(crate) mod manager;
#[path = "project_manager_ui.rs"]
mod manager_ui;
#[path = "message_actions.rs"]
mod message_actions;
#[path = "model_picker.rs"]
mod model_picker;
#[path = "model_switch_confirm.rs"]
mod model_switch_confirm;
#[path = "workspace_next_prompt.rs"]
mod next_prompt;
#[path = "oracle_overview_state.rs"]
pub(crate) mod oracle;
#[path = "oracle_overview_ui.rs"]
mod oracle_ui;
#[path = "workspace_outbox.rs"]
mod outbox;
#[path = "pantheon_state.rs"]
pub(crate) mod pantheon_state;
#[path = "plugin_install.rs"]
mod plugin_install;
#[path = "plugin_render.rs"]
pub(crate) mod plugin_render;
#[path = "plugin_ui.rs"]
mod plugin_ui;
#[path = "praxis_ui.rs"]
pub(crate) mod praxis_ui;
#[path = "board_project_picker.rs"]
mod project_picker;
#[path = "prompt_cap_settings.rs"]
mod prompt_cap;
#[path = "recovery_ui.rs"]
pub(crate) mod recovery_ui;
#[path = "results_ui.rs"]
mod results_ui;
#[path = "right_sidebar_ui.rs"]
pub(crate) mod right_sidebar;
#[path = "routine_ask_ui.rs"]
mod routine_ask_ui;
#[path = "routine_detail_ui.rs"]
mod routine_detail_ui;
#[path = "routine_hub.rs"]
mod routine_hub;
#[path = "routines_ui.rs"]
mod routines_ui;
#[path = "screen_ui.rs"]
pub(crate) mod screen;
#[path = "session_links.rs"]
pub(crate) mod session_links;
#[path = "shell_state.rs"]
pub(crate) mod shell_state;
#[path = "sidebar_search.rs"]
mod sidebar_search;
#[path = "slash_ui.rs"]
mod slash;
#[path = "workspace_state.rs"]
mod state;
#[path = "status_stack_state.rs"]
mod status_stack_state;
#[path = "workspace_voice_settings.rs"]
mod stt_settings;
#[path = "subscriptions.rs"]
mod subscriptions;
#[path = "workspace_suggest.rs"]
mod suggest;
#[path = "system_ui.rs"]
pub(crate) mod system;
#[path = "workspace_turn_retry.rs"]
mod turn_retry;
#[path = "update_panel.rs"]
mod update_panel;
#[path = "updates_ui.rs"]
mod updates;
#[path = "updates_page.rs"]
mod updates_page;
#[path = "workspace_voice.rs"]
mod voice;
#[path = "voice_settings.rs"]
pub(crate) mod voice_settings;
#[path = "workflow_pages.rs"]
mod workflow;

use crate::{
    editor::Editor,
    transcript_selection::{CopySelection, FetchMedia, Media, ViewImage},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::drafts::{OutboxDelivery, OutboxPrompt};
use hermes_desktop_gpui::right_sidebar::ReadImage;
use hermes_desktop_gpui::wire::List;
pub use hermes_desktop_gpui::workspace_lifecycle::Boot;
use hermes_desktop_gpui::workspace_lifecycle::{
    OverlayAction, OverlaySurface, Recovery, Sent, Submission, reconnect_delay,
};
use hermes_desktop_gpui::{
    gateway::{Gateway, HydratedSnapshot, Incoming, Launch, Mode, Reply},
    markdown::{self, MdBlock},
    reveal::Reveal,
    transcript::{TurnClock, retain_elapsed},
    ui_settings::UiSettings,
    wire::*,
};
use std::{
    cell::{Cell, OnceCell},
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;
use workflow::WorkflowRead;

/// The palette field's placeholder and its accessible name: one string, so they cannot drift.
pub(crate) const PALETTE_SEARCH_LABEL: &str = "Search chats, views, and actions";
pub(crate) use manager::MANAGER_HINT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Palette,
    NativePlugin,
    History,
    Appearance,
    Cleanup,
    Tray,
    Approval,
    FooterApproval,
    Reasoning,
    Workspaces,
    TilingMenu,
    ModelPicker,
    Page(crate::pages::Page),
}

impl Overlay {
    pub fn is_chrome_menu(self) -> bool {
        matches!(
            self,
            Self::Approval
                | Self::FooterApproval
                | Self::Reasoning
                | Self::TilingMenu
                | Self::ModelPicker
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

/// A clipboard image attached to the composer; uploaded with the prompt.
pub struct PastedImage {
    pub id: u64,
    pub ext: &'static str,
    pub bytes: Vec<u8>,
    pub staged: Option<Attachment>,
    pub name: String,
    pub reference: Option<String>,
    pub error: Option<String>,
    pub uploading: bool,
    pub source: Option<std::path::PathBuf>,
    /// The draft thumbnail, from the same local bytes that will be uploaded.
    pub preview: Option<Arc<gpui::Image>>,
    pub duration_s: Option<u64>,
}

impl PastedImage {
    pub(crate) fn preview_of(ext: &str, bytes: &[u8]) -> Option<Arc<gpui::Image>> {
        let format = match ext {
            "png" => gpui::ImageFormat::Png,
            "jpg" => gpui::ImageFormat::Jpeg,
            "webp" => gpui::ImageFormat::Webp,
            "gif" => gpui::ImageFormat::Gif,
            _ => return None,
        };
        (!bytes.is_empty()).then(|| Arc::new(gpui::Image::from_bytes(format, bytes.to_vec())))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ThreadTail {
    has_updates: bool,
    visible_len: usize,
    has_pending: bool,
    pending_failed: bool,
    has_stream: bool,
    outbox: Vec<u8>,
    has_working: bool,
    tool: Option<String>,
}

impl ThreadTail {
    fn prefix_len(&self) -> usize {
        self.has_updates as usize + self.visible_len
    }

    fn tail_len(&self) -> usize {
        self.has_pending as usize
            + self.has_stream as usize
            + self.outbox.len()
            + self.has_working as usize
    }

    fn total(&self) -> usize {
        self.prefix_len() + self.tail_len()
    }

    fn stream_index(&self) -> usize {
        self.prefix_len() + self.has_pending as usize
    }
}

/// The transcript a closed chat last showed. Reopening it shows this at once, as a preview, while
/// its `session.resume` runs; the reply replaces it like any re-install, and a refused resume clears
/// it (`Tile::drop_preview`), so the tile ends exactly where it would have without the preview.
struct ClosedTranscript {
    stored: String,
    messages: Vec<Message>,
    parsed: Vec<OnceCell<Arc<Vec<MdBlock>>>>,
    artifacts: Vec<hermes_desktop_gpui::right_sidebar::Artifact>,
    transcript_etag: Option<String>,
    prefix_etag: Option<String>,
    stored_message_count: usize,
    stored_display_count: usize,
    todo_state: serde_json::Value,
}

const CLOSED_TRANSCRIPTS: usize = 8;
/// Shown when the eight-tile layout is full instead of silently ignoring the request.
pub(crate) const TILE_LIMIT_NOTICE: &str = "8 chats open. Close one to start another.";

pub(crate) enum ThreadItem {
    Updates,
    Message(usize),
    PendingSubmission,
    Stream,
    Outbox(usize),
    Working,
}

pub struct Tile {
    pub artifacts: Vec<hermes_desktop_gpui::right_sidebar::Artifact>,
    pub key: u64,
    /// `messages` are a closed chat's last transcript shown while its resume runs.
    pub(crate) preview: bool,
    pub images: Vec<PastedImage>,
    pub next_image: u64,
    /// Images are uploading ahead of a submit; further sends wait.
    pub staging: bool,
    picking_attachments: bool,
    media_input: attachments::MediaInput,
    pub title: String,
    pub draft: Entity<Editor>,
    pub(crate) child_session: Option<child_session::View>,
    pub pane_focus: FocusHandle,
    /// The header's close button, so it can be named and focused.
    pub close_focus: FocusHandle,
    pub pane_focused: bool,
    pub effort_focus: FocusHandle,
    pub stop_focus: FocusHandle,
    pub send_focus: FocusHandle,
    pub clarify: Entity<Editor>,
    pub list: ListState,
    pub(crate) selection: Entity<crate::transcript_selection::Selection>,
    _selection_subscriptions: [Subscription; 5],
    pub(crate) editing_message: Option<u64>,
    visible_messages: Vec<usize>,
    list_tail: ThreadTail,
    list_stream_dirty: bool,
    pub(crate) thread: std::cell::OnceCell<Entity<crate::ui::ThreadView>>,
    pub session: Option<Snapshot>,
    pub(crate) canonical_bot_chat: bool,
    // The workspace label stays visible while the transport reattaches.
    pub cwd: Option<String>,
    pub messages: Vec<Message>,
    parsed_messages: Vec<OnceCell<Arc<Vec<MdBlock>>>>,
    transcript_etag: Option<String>,
    prefix_etag: Option<String>,
    stored_message_count: usize,
    stored_display_count: usize,
    cached_todo_state: serde_json::Value,
    pub animated_from: usize,
    pub stream: String,
    pub stream_utf16: usize,
    pub reveal: Reveal,
    completing: Option<Message>,
    resume_after_reveal: bool,
    pub running: bool,
    pub(super) busy_input: bool,
    pub(crate) recorder: Option<hermes_desktop_gpui::dictation::Recorder>,
    pub(crate) transcribing: bool,
    /// Dictation's live words while the microphone is on (local gateway only).
    pub(crate) live_words: Option<dictation::LiveWords>,
    /// Talk was pressed while dictating: the call starts once the words land.
    pub(crate) talk_after_dictation: bool,
    pub(crate) composer_width: Rc<Cell<Pixels>>,
    pub(crate) composer_top: Rc<Cell<Pixels>>,
    /// Top edge of the activity pill above the composer; the Thralls roster
    /// stacks up from just above it.
    pub(crate) activity_top: Rc<Cell<Pixels>>,
    turn_clock: TurnClock,
    pub refreshing: bool,
    pub pending: Vec<PendingAdmission>,
    pub prompts: Vec<PendingPrompt>,
    pub submission: Submission,
    pub(crate) optimistic: Option<hermes_desktop_gpui::optimistic_send::OptimisticSend>,
    pub outbox: Vec<OutboxPrompt>,
    pub notice: Option<String>,
    /// A notice that only informs (the gateway moved the chat to a seat that runs its model): painted
    /// muted while it is still the notice shown, so any later notice keeps the error colour.
    pub(crate) quiet_notice: Option<String>,
    turn_retry: Option<turn_retry::Offer>,
    pub stored: Option<String>,
    pub generation: u64,
    pub sequence: u64,
    pub live_activity: hermes_desktop_gpui::activity_state::Activity,
    pub tool: Option<String>,
    pub interrupting: bool,
    pub answering: Option<String>,
    pub draft_effort: Option<Effort>,
    pub draft_model: Option<hermes_desktop_gpui::model_catalog::ModelChoice>,
    pub editing_effort: bool,
    pub(super) effort_requested: Option<Effort>,
    pub(super) effort_drag: Option<f32>,
    pub(super) effort_pressed: Option<f32>,
    pub(super) effort_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// `/` skill completion above the composer.
    pub(super) slash: slash::Slash,
    /// The subscription menu is open above its composer trigger.
    pub(super) subscription_open: bool,
    pub(super) subscription_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The user chose the subscription; Auto (false) re-ranks seats before each send.
    pub subscription_pinned: bool,
    /// A send is waiting on a fresh quota read to pick its subscription.
    pub(super) routing: bool,
    pub(super) routing_outbox: Option<String>,
    /// Send's release cue: when the gateway accepted this tile's last send.
    pub(crate) send_accepted: Option<Instant>,
    pub(crate) send_count: u64,
    pub(crate) strike: Entity<crate::composer_ui::Strike>,
    pub(super) model_rollback: Option<(
        Option<hermes_desktop_gpui::model_catalog::ModelChoice>,
        bool,
    )>,
    pub(super) subscription_focus: FocusHandle,
    pub(super) subscription_index: usize,
    /// A guarded model pick the composer is asking about.
    model_confirm: Option<model_switch_confirm::ModelConfirm>,
    create_id: String,
    create_pending: bool,
    pub(super) creating: Option<(String, bool)>,
    /// A recovery offer this window saw raised live (an interrupted turn). Stalled and
    /// unanswered offers are read from the activity feed and the transcript instead.
    pub(crate) checkpoint: Option<hermes_desktop_gpui::recovery::Checkpoint>,
    /// Stop came from a stalled turn's checkpoint, which asks to recover the turn it ends.
    pub(crate) checkpoint_stop: bool,
}

// Re-measure the live row without changing a detached reader's anchor.
fn invalidate_stream_row(list: &ListState, index: usize) {
    let position = list.logical_scroll_top();
    let detached = position.item_ix < list.item_count();
    list.splice(index..index + 1, 1);
    if detached {
        list.scroll_to(position);
    }
}

impl Tile {
    /// The text size changed, so every measured row height is stale. A reader
    /// scrolled up keeps their place; one at the bottom keeps following.
    pub(crate) fn remeasure(&self) {
        let position = self.list.logical_scroll_top();
        let count = self.list.item_count();
        self.list.splice(0..count, count);
        if position.item_ix < count {
            self.list.scroll_to(position);
        }
    }

    fn transition_submission(&mut self, target: Submission) -> Submission {
        self.submission
            .transition(target)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    fn take_recovery(&mut self) -> Option<Recovery> {
        self.submission.recovery()?;
        match self.transition_submission(Submission::Idle) {
            Submission::Recovery(recovery) => Some(recovery),
            _ => unreachable!("checked recovery submission"),
        }
    }

    pub fn has_thread(&self) -> bool {
        self.is_updates()
            || !self.messages.is_empty()
            || self.running
            || self.has_pending_submission()
            || !self.outbox.is_empty()
    }

    pub fn prevents_update_restart(&self) -> bool {
        self.running
            || self.submission.pending().is_some()
            || self.creating.is_some()
            || !self.outbox.is_empty()
    }

    pub(super) fn is_updates(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|snapshot| snapshot.info.source.as_deref())
            == Some("updates")
    }

    fn new(key: u64, cx: &mut Context<Workspace>) -> Self {
        let selection = cx.new(crate::transcript_selection::Selection::new);
        let subscription = cx.subscribe(
            &selection,
            move |app, _, request: &crate::transcript_selection::OpenArtifacts, cx| match &request.0
            {
                Some(id) => app.open_artifact(key, id.as_str(), cx),
                None if app.tile_mut(key).is_some() => {
                    app.activate_tile(key, cx);
                    app.open_right_sidebar(right_sidebar::RightTab::Artifacts, cx);
                }
                None => {}
            },
        );
        let media = cx.subscribe(&selection, move |app, _, request: &FetchMedia, cx| {
            app.read_transcript_media(key, &request.0, cx);
        });
        let view = cx.subscribe(&selection, move |app, _, request: &ViewImage, cx| {
            let ViewImage(name, image, frames) = request;
            app.open_image_viewer(name.clone(), image.clone(), Some(frames.clone()), cx);
        });
        let copy = cx.subscribe(&selection, move |app, _, _: &CopySelection, cx| {
            if let Some(tile) = app.tabs.iter().find(|tile| tile.key == key) {
                let text = app.selected_transcript_text(tile, cx);
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
        });
        let file = cx.subscribe(
            &selection,
            move |app, _, request: &crate::transcript_selection::FileRequest, cx| {
                let crate::transcript_selection::FileRequest(path, verb) = request;
                app.file_verb(key, path.clone(), *verb, cx);
            },
        );
        Self {
            artifacts: Vec::new(),
            preview: false,
            key,
            images: Vec::new(),
            next_image: 0,
            staging: false,
            picking_attachments: false,
            media_input: Default::default(),
            title: "New chat".into(),
            draft: cx.new(|cx| Editor::new(cx, "Ask Hermes", false)),
            child_session: None,
            selection,
            _selection_subscriptions: [subscription, media, copy, view, file],
            editing_message: None,
            pane_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            pane_focused: false,
            effort_focus: cx.focus_handle(),
            stop_focus: cx.focus_handle(),
            send_focus: cx.focus_handle(),
            clarify: cx.new(|cx| Editor::new(cx, "Your answer", true)),
            list: ListState::new(0, ListAlignment::Bottom, px(800.)),
            visible_messages: Vec::new(),
            list_tail: ThreadTail::default(),
            list_stream_dirty: false,
            thread: std::cell::OnceCell::new(),
            session: None,
            canonical_bot_chat: false,
            cwd: None,
            messages: Vec::new(),
            parsed_messages: Vec::new(),
            transcript_etag: None,
            prefix_etag: None,
            stored_message_count: 0,
            stored_display_count: 0,
            cached_todo_state: serde_json::Value::Null,
            animated_from: 0,
            stream: String::new(),
            stream_utf16: 0,
            reveal: Reveal::default(),
            completing: None,
            resume_after_reveal: false,
            running: false,
            busy_input: false,
            recorder: None,
            transcribing: false,
            live_words: None,
            talk_after_dictation: false,
            composer_width: Rc::new(Cell::new(px(1000.))),
            composer_top: Rc::new(Cell::new(px(0.))),
            activity_top: Rc::new(Cell::new(px(0.))),
            turn_clock: TurnClock::default(),
            refreshing: false,
            pending: Vec::new(),
            prompts: Vec::new(),
            submission: Submission::Idle,
            optimistic: None,
            outbox: Vec::new(),
            notice: None,
            quiet_notice: None,
            turn_retry: None,
            stored: None,
            generation: 0,
            sequence: 0,
            live_activity: Default::default(),
            tool: None,
            interrupting: false,
            answering: None,
            draft_effort: None,
            draft_model: None,
            editing_effort: false,
            effort_requested: None,
            effort_drag: None,
            effort_pressed: None,
            effort_bounds: Rc::new(Cell::new(Bounds::default())),
            slash: slash::Slash::default(),
            subscription_open: false,
            subscription_bounds: Rc::new(Cell::new(Bounds::default())),
            subscription_pinned: false,
            routing: false,
            routing_outbox: None,
            send_accepted: None,
            send_count: 0,
            strike: cx.new(|_| Default::default()),
            model_rollback: None,
            subscription_focus: cx.focus_handle(),
            subscription_index: 0,
            model_confirm: None,
            create_id: Uuid::new_v4().to_string(),
            create_pending: false,
            creating: None,
            checkpoint: None,
            checkpoint_stop: false,
        }
    }

    fn install(&mut self, hydrated: HydratedSnapshot, home: bool) {
        let HydratedSnapshot {
            mut snapshot,
            mut messages,
            mut parsed_tail,
            artifacts,
        } = hydrated;
        let same_session = self.stored.as_ref() == Some(&snapshot.stored_session_id);
        let not_modified =
            same_session && snapshot.not_modified == Some(true) && self.transcript_etag.is_some();
        let is_delta = same_session
            && !home
            && snapshot.delta == Some(true)
            && snapshot
                .base_display_count
                .is_some_and(|base| base <= self.messages.len());
        let scroll_position =
            (same_session && self.is_scrolled_up()).then(|| self.list.logical_scroll_top());
        let live_failure =
            (same_session && !snapshot.running && self.generation == snapshot.execution_generation)
                .then(|| self.messages.last())
                .flatten()
                .filter(|row| row.display_metadata["live_failure"].as_bool() == Some(true))
                .cloned();
        if !same_session || snapshot.running || self.generation != snapshot.execution_generation {
            self.turn_retry = None;
        }
        if !same_session || home {
            self.live_activity = Default::default();
        }
        if not_modified {
            if !home && self.preview {
                self.live_activity.todos_event(&self.cached_todo_state);
            }
        } else if !home {
            self.cached_todo_state = snapshot.todo_state.clone();
            self.live_activity.todos_event(&snapshot.todo_state);
        }
        self.stored = Some(snapshot.stored_session_id.clone());
        self.title = snapshot
            .info
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| self.title.clone());
        let was_preview = self.preview;
        self.preview = false;
        if not_modified {
            self.transcript_etag = snapshot
                .transcript_etag
                .clone()
                .or(self.transcript_etag.take());
            self.prefix_etag = snapshot.prefix_etag.clone().or(self.prefix_etag.take());
            if let Some(count) = snapshot.message_count {
                self.stored_message_count = count;
            }
        } else if is_delta {
            let base = snapshot.base_display_count.unwrap_or(self.messages.len());
            let live_tail = self.messages.split_off(base);
            self.parsed_messages.truncate(base);
            retain_elapsed(&live_tail, &mut messages);
            busy_input::retain_busy_inputs(&live_tail, &mut messages);
            hermes_desktop_gpui::right_sidebar::merge_artifacts(&mut self.artifacts, artifacts);
            let new_start = self.messages.len();
            let added = messages.len();
            self.messages.extend(messages);
            self.parsed_messages
                .extend((0..added).map(|_| OnceCell::new()));
            for (index, blocks) in parsed_tail {
                if let Some(slot) = self.parsed_messages.get(new_start + index) {
                    let _ = slot.set(blocks);
                }
            }
            self.animated_from = self.messages.len();
            self.transcript_etag = snapshot.transcript_etag.clone();
            self.prefix_etag = snapshot.prefix_etag.clone();
            self.stored_message_count = snapshot.message_count.unwrap_or(self.stored_message_count);
            self.stored_display_count = self.messages.len();
        } else {
            self.artifacts = artifacts;
            if same_session {
                retain_elapsed(&self.messages, &mut messages);
                busy_input::retain_busy_inputs(&self.messages, &mut messages);
            }
            if home {
                hermes_desktop_gpui::transcript::quiet_home(&mut messages);
                parsed_tail.clear(); // The projected row indices may have changed.
            }
            // Markdown is a pure function of a message's text: a re-install of the same chat (a settled
            // turn, a reconnect) keeps the blocks already parsed for every unchanged message, and the
            // newest messages arrive parsed from the reader thread.
            let old_messages = std::mem::take(&mut self.messages);
            let old_parsed = std::mem::take(&mut self.parsed_messages);
            let parsed: Vec<OnceCell<Arc<Vec<MdBlock>>>> =
                (0..messages.len()).map(|_| OnceCell::new()).collect();
            if same_session {
                for ((old, cell), (new, slot)) in old_messages
                    .iter()
                    .zip(old_parsed)
                    .zip(messages.iter().zip(&parsed))
                {
                    if let Some(blocks) = cell.into_inner()
                        && old.role == new.role
                        && old.text_str() == new.text_str()
                    {
                        let _ = slot.set(blocks);
                    }
                }
            }
            for (index, blocks) in parsed_tail {
                if let Some(slot) = parsed.get(index) {
                    let _ = slot.set(blocks);
                }
            }
            self.messages = messages;
            self.parsed_messages = parsed;
            self.animated_from = self.messages.len();
            self.transcript_etag = snapshot.transcript_etag.clone();
            self.prefix_etag = snapshot.prefix_etag.clone();
            self.stored_message_count = snapshot.message_count.unwrap_or(0);
            self.stored_display_count = self.messages.len();
        }
        if !not_modified
            && let Some(message) = live_failure
            && self
                .messages
                .iter()
                .rev()
                .take_while(|row| row.role != "user")
                .all(|row| row.display_kind.as_deref() != Some("failed_turn"))
        {
            self.push_message(message);
        }
        if let Some(send) = &mut self.optimistic {
            if send.reconcile(
                self.messages
                    .iter()
                    .enumerate()
                    .map(|(index, message)| (index, message.role.as_str(), message.text())),
            ) {
                if self.submission.recovery().is_some() {
                    self.take_recovery();
                }
                self.images.clear();
            }
        }
        self.turn_clock = TurnClock::default();
        self.completing = None;
        self.resume_after_reveal = false;
        if let Some(text) = snapshot.stream_text.take() {
            self.set_stream(text);
        } else if !same_session
            || !snapshot.running
            || self.generation != snapshot.execution_generation
        {
            self.clear_stream();
        }
        self.tool = None;
        if !same_session || !snapshot.running || self.generation != snapshot.execution_generation {
            self.interrupting = false;
        }
        self.running = snapshot.running;
        self.generation = snapshot.execution_generation;
        self.sequence = snapshot.last_sequence;
        self.pending = std::mem::take(&mut snapshot.pending);
        self.prompts = std::mem::take(&mut snapshot.prompts);
        if self.cwd != snapshot.info.cwd {
            self.live_activity.git = None;
            self.live_activity.files = None;
        }
        self.cwd = snapshot.info.cwd.take();
        self.canonical_bot_chat = snapshot.info.canonical_bot_chat == Some(true);
        self.session = Some(snapshot);
        if !self.editing_effort {
            self.draft_effort = None;
        }
        self.refreshing = false;
        if !not_modified || was_preview {
            self.reset_list();
            // Settling a streamed turn hydrates durable row IDs. Keep the reader's
            // position rather than letting ListState::reset silently resume follow.
            if let Some(position) = scroll_position {
                self.list.scroll_to(position);
            }
        }
    }

    /// Show a closed chat's last transcript while its resume runs (`ClosedTranscript`).
    fn install_preview(&mut self, closed: ClosedTranscript) {
        self.artifacts = closed.artifacts;
        self.messages = closed.messages;
        self.parsed_messages = closed.parsed;
        self.transcript_etag = closed.transcript_etag;
        self.prefix_etag = closed.prefix_etag;
        self.stored_message_count = closed.stored_message_count;
        self.stored_display_count = closed.stored_display_count;
        self.cached_todo_state = closed.todo_state;
        self.animated_from = self.messages.len();
        self.preview = true;
        self.reset_list();
    }

    /// The resume a preview stood in for was refused: back to the empty tile it would have been.
    fn drop_preview(&mut self) {
        if std::mem::take(&mut self.preview) {
            self.artifacts.clear();
            self.messages.clear();
            self.parsed_messages.clear();
            self.transcript_etag = None;
            self.prefix_etag = None;
            self.stored_message_count = 0;
            self.stored_display_count = 0;
            self.cached_todo_state = serde_json::Value::Null;
            self.animated_from = 0;
            self.reset_list();
        }
    }

    /// What reopening this chat may show at once: an attached, settled transcript.
    fn closed_transcript(self) -> Option<ClosedTranscript> {
        let stored = self.stored.clone()?;
        (self.session.is_some()
            && !self.preview
            && !self.running
            && self.stream.is_empty()
            && !self.messages.is_empty()
            && !self.is_updates())
        .then(|| ClosedTranscript {
            stored,
            messages: self.messages,
            parsed: self.parsed_messages,
            artifacts: self.artifacts,
            transcript_etag: self.transcript_etag,
            prefix_etag: self.prefix_etag,
            stored_message_count: self.stored_message_count,
            stored_display_count: self.stored_display_count,
            todo_state: self.cached_todo_state,
        })
    }

    pub fn submission_completed(&self) -> bool {
        matches!(self.submission, Submission::CompletedBeforeReceipt(_))
    }

    fn has_pending_submission(&self) -> bool {
        self.optimistic.as_ref().map_or(
            self.submission.pending().is_some() && !self.submission_completed(),
            |send| send.visible(),
        )
    }

    fn has_stream_item(&self) -> bool {
        !self.stream.is_empty()
    }

    fn has_working_item(&self) -> bool {
        self.running && (self.stream.is_empty() || self.tool.is_some())
    }

    fn current_thread_tail(&self) -> ThreadTail {
        ThreadTail {
            has_updates: self.is_updates(),
            visible_len: self.visible_messages.len(),
            has_pending: self.has_pending_submission(),
            pending_failed: self.optimistic.as_ref().is_some_and(|send| {
                matches!(
                    send.phase,
                    hermes_desktop_gpui::optimistic_send::Phase::Failed { .. }
                )
            }),
            has_stream: self.has_stream_item(),
            outbox: self
                .outbox
                .iter()
                .map(|entry| match entry.delivery {
                    OutboxDelivery::Queued => 0,
                    OutboxDelivery::Sending => 1,
                    OutboxDelivery::Sent => 2,
                    OutboxDelivery::Failed { .. } => 3,
                })
                .collect(),
            has_working: self.has_working_item(),
            tool: self.tool.clone(),
        }
    }

    /// Lay a live call's display-only spoken lines into the transcript: earlier caption rows go,
    /// each line lands at its anchor. The reader's scroll position is kept.
    pub(super) fn place_spoken(&mut self, lines: &[hermes_desktop_gpui::voice::SpokenLine]) {
        use hermes_desktop_gpui::voice::{ROLE, placements};
        let had = self.messages.iter().any(|message| message.role == ROLE);
        if lines.is_empty() && !had {
            return;
        }
        // Rows that already arrived must not replay their entrance because captions moved them.
        let settled = self.animated_from >= self.messages.len();
        let (messages, parsed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.messages)
            .into_iter()
            .zip(std::mem::take(&mut self.parsed_messages))
            .filter(|(message, _)| message.role != ROLE)
            .unzip();
        let placed = placements(&messages, lines);
        let mut placed = placed.into_iter().peekable();
        for (index, (message, cell)) in messages.into_iter().zip(parsed).enumerate() {
            while let Some((_, line)) = placed.next_if(|(at, _)| *at == index) {
                self.messages.push(line.message());
                self.parsed_messages.push(OnceCell::new());
            }
            self.messages.push(message);
            self.parsed_messages.push(cell);
        }
        for (_, line) in placed {
            self.messages.push(line.message());
            self.parsed_messages.push(OnceCell::new());
        }
        if settled {
            self.animated_from = self.messages.len();
        }
        let position = self
            .is_scrolled_up()
            .then(|| self.list.logical_scroll_top());
        self.reset_list();
        if let Some(position) = position {
            self.list.scroll_to(position);
        }
    }

    fn reset_list(&mut self) {
        self.visible_messages =
            hermes_desktop_gpui::activity_state::visible_indices(&self.messages, self.running);
        self.list_tail = self.current_thread_tail();
        self.list_stream_dirty = false;
        self.list.reset(self.list_tail.total());
    }

    fn push_message(&mut self, message: Message) {
        let msg_ix = self.messages.len();
        let visible = message.display_kind.as_deref() != Some("hidden")
            || transcript_live::has_reasoning(&message);
        hermes_desktop_gpui::right_sidebar::merge_live_artifacts(&mut self.artifacts, &message);
        self.messages.push(message);
        self.parsed_messages.push(OnceCell::new());
        if visible {
            let insert_at = self.list_tail.prefix_len();
            self.visible_messages.push(msg_ix);
            self.list.splice(insert_at..insert_at, 1);
            self.list_tail.visible_len = self.visible_messages.len();
        }
    }

    pub(crate) fn visible_message(&self, msg_ix: usize) -> Option<&Message> {
        self.visible_messages.binary_search(&msg_ix).ok()?;
        self.messages.get(msg_ix)
    }

    pub(crate) fn parsed_blocks(&self, msg_ix: usize) -> Arc<Vec<MdBlock>> {
        let parse = || {
            let message = &self.messages[msg_ix];
            let text = message.text_str();
            Arc::new(if message.role == "assistant" {
                markdown::parse_assistant(&text)
            } else {
                markdown::parse(&text)
            })
        };
        match self.parsed_messages.get(msg_ix) {
            Some(cell) => cell.get_or_init(parse).clone(),
            None => parse(),
        }
    }

    pub(crate) fn mark_stream_changed(&mut self) {
        if self.list_tail.has_stream && self.has_stream_item() {
            let stream_ix = self.list_tail.stream_index();
            invalidate_stream_row(&self.list, stream_ix);
            self.list_stream_dirty = false;
        } else {
            self.list_stream_dirty = true;
        }
    }

    pub(crate) fn sync_list_tail(&mut self) {
        let has_updates = self.is_updates();
        if has_updates != self.list_tail.has_updates
            || self.list.item_count() != self.list_tail.total()
        {
            self.reset_list();
            return;
        }
        let next = self.current_thread_tail();
        if next != self.list_tail {
            let prefix = self.list_tail.prefix_len();
            let old_total = self.list_tail.total();
            self.list.splice(prefix..old_total, next.tail_len());
            self.list_tail = next;
            self.list_stream_dirty = false;
        } else if self.list_stream_dirty {
            if self.list_tail.has_stream {
                let stream_ix = self.list_tail.stream_index();
                invalidate_stream_row(&self.list, stream_ix);
            }
            self.list_stream_dirty = false;
        }
    }

    pub(crate) fn thread_item_at(&self, mut ix: usize) -> Option<ThreadItem> {
        if self.is_updates() {
            if ix == 0 {
                return Some(ThreadItem::Updates);
            }
            ix -= 1;
        }
        if ix < self.visible_messages.len() {
            return Some(ThreadItem::Message(self.visible_messages[ix]));
        }
        ix -= self.visible_messages.len();
        if self.has_pending_submission() {
            if ix == 0 {
                return Some(ThreadItem::PendingSubmission);
            }
            ix -= 1;
        }
        if self.has_stream_item() {
            if ix == 0 {
                return Some(ThreadItem::Stream);
            }
            ix -= 1;
        }
        if ix < self.outbox.len() {
            return Some(ThreadItem::Outbox(ix));
        }
        ix -= self.outbox.len();
        if self.has_working_item() && ix == 0 {
            return Some(ThreadItem::Working);
        }
        None
    }

    pub(crate) fn scroll_to_bottom(&self) {
        self.list.scroll_to(ListOffset {
            item_ix: self.list.item_count(),
            offset_in_item: px(0.),
        });
    }

    pub(crate) fn is_scrolled_up(&self) -> bool {
        let count = self.list.item_count();
        count > 0 && self.list.logical_scroll_top().item_ix < count
    }

    pub(crate) fn revealed_stream(&self) -> &str {
        let mut end = self.reveal.shown().min(self.stream.len());
        while end > 0 && !self.stream.is_char_boundary(end) {
            end -= 1;
        }
        &self.stream[..end]
    }

    pub(crate) fn flush_completing(&mut self) {
        if let Some(message) = self.completing.take() {
            self.push_message(message);
            self.clear_stream();
        }
    }

    pub(crate) fn skip_reveal(&mut self) {
        if self.reveal.done(&self.stream) && self.completing.is_none() {
            return;
        }
        if !self.stream.is_empty() {
            self.reveal.skip_to_end(&self.stream);
            if self.completing.is_some() {
                self.flush_completing();
            } else {
                self.mark_stream_changed();
            }
        }
    }

    pub(crate) fn take_deferred_resume(&mut self) -> bool {
        if self.completing.is_none() {
            std::mem::take(&mut self.resume_after_reveal)
        } else {
            false
        }
    }

    pub(crate) fn advance_reveal(&mut self, now: Instant) -> bool {
        if self.stream.is_empty() {
            return false;
        }
        if self.is_scrolled_up() {
            self.skip_reveal();
            return false;
        }
        let prev = self.reveal.shown();
        let more = self.reveal.tick(&self.stream, now);
        if self.reveal.shown() != prev {
            self.mark_stream_changed();
        }
        if !more && self.completing.is_some() {
            self.flush_completing();
            return false;
        }
        // The next delta wakes the view. A tool may run for minutes after
        // the last visible character; don't redraw that same text at vsync.
        more
    }

    fn clear_stream(&mut self) {
        self.stream.clear();
        self.stream_utf16 = 0;
        self.reveal.reset();
        self.completing = None;
        self.list_stream_dirty = true;
    }

    fn set_stream(&mut self, text: String) {
        self.stream_utf16 = text.encode_utf16().count();
        self.stream = text;
        self.reveal.skip_to_end(&self.stream);
        self.list_stream_dirty = true;
    }
}

enum Operation {
    StatusStack(status_stack_state::Request),
    /// Resolves one session id behind `@session:` transcript references to a title.
    SessionLink(String),
    ChildSession(child_session::Request),
    RightSidebar(right_sidebar::Pending),
    TranscriptImage {
        key: u64,
        session: String,
        path: String,
    },
    NativeInventory,
    NativeToggle,
    Native(plugin_ui::Pending),
    Capabilities,
    Manage(u64, management::Request),
    Workflow(u64, WorkflowRead),
    Routines(routine_hub::Request),
    Results,
    Describe,
    Setup,
    LandingProfile,
    ReadApproval,
    WriteApproval,
    ReadEffort,
    Slash(u64, String),
    /// `commands.catalog` for the `/` list's desktop gate.
    SlashCatalog,
    RestartHermes,
    SkillDispatch {
        tile: u64,
        text: String,
        typed: bool,
    },
    /// A built-in `/command` typed in `tile` (`command.dispatch`); `text` is what was typed.
    Command {
        tile: u64,
        text: String,
    },
    WriteEffort {
        tile: u64,
        session: String,
    },
    Cleanup(cleanup::Action),
    PromptCap(prompt_cap::Action),
    VoiceAccess(voice_settings::Action),
    ReadUiSettings,
    WriteUiSettings,
    ReadWritingStyle,
    ReadUpstream,
    DecideUpstream,
    OpenUpdates(u64),
    BackendCheck,
    BackendApply,
    BackendStage,
    PluginCatalog,
    PluginInstallCreate(String),
    PluginInstallSubmit(String),
    WriteWritingStyle,
    ReadModelCatalog,
    WriteModel {
        tile: u64,
        session: String,
        choice: Option<hermes_desktop_gpui::model_catalog::ModelChoice>,
    },
    CompressForModel(u64),
    ResumeAfterModelCompaction(u64, CompressionReceipt),
    ReadForkQuotas,
    /// A fresh quota read that a held send waits on to pick its subscription.
    RouteQuotas(u64),
    List(bool),
    Activity(String),
    ActiveList,
    /// `session.active_chats` and its add/remove: the Active list every client shares.
    ActiveChats(active_chats::Call),
    PollActivity,
    History {
        append: bool,
        revision: u64,
    },
    Inbox,
    Read,
    Create(u64),
    Resume(u64),
    Submit(u64),
    VoiceSubmit(u64, u64),
    VoiceSteer(u64, u64),
    Transcribe(u64),
    /// `prompt.history.add`: a sent prompt appended to the profile's shared history.
    PromptHistoryAdd,
    /// Settings → Voice: the profile's speech-to-text rows, and a pick of one by name.
    ReadStt,
    VoiceDefault(bool),
    RetryTurn(u64, String),
    PickStt(String),
    BusyInput {
        tile: u64,
        session: String,
        text: String,
        queued: bool,
        attachments: Vec<Attachment>,
    },
    StageImage(u64, u64, Option<(String, bool)>),
    StageFile(u64, u64, Option<(String, bool)>),
    MediaModes(u64, String),
    MessageAction(message_actions::Pending),
    MessageRewound(u64, String, bool),
    DeliverOutbox(u64, String),
    Interrupt {
        tile: u64,
        generation: u64,
    },
    Answer(u64, PromptKind),
    Detach,
    Shell(shell_state::ShellOp),
    Pantheon(pantheon_state::PantheonOp),
    Board(board::BoardOp),
    /// Oracle's attention panel (`home_attention`).
    Attention(attention::Op),
    /// `projects.decisions.*` for the right sidebar's ledger.
    Decisions(right_sidebar::DecisionOp),
    /// `session.context_breakdown` for this tile's session id.
    ContextUse(String),
    /// `session.suggest_next` for the reply `after` in `session`.
    SuggestNext {
        session: String,
        after: String,
    },
    /// `display.*`: the agent's screen and its takeover lease.
    Screen(screen::ScreenOp),
}

pub struct Workspace {
    /// Computer use: the agent's screen view and its lease state.
    pub(crate) screen: screen::Screen,
    /// Settings → System: the restart confirmation and its note.
    pub(crate) system: system::System,
    /// The composer's predicted next prompt, per chat.
    next_prompts: hermes_desktop_gpui::next_prompt::NextPrompts,
    voice: voice::Voice,
    stt: hermes_desktop_gpui::stt_settings::SttSettings,
    /// The machine and profile `stt` was read for.
    stt_scope: Option<String>,
    pub right_sidebar: right_sidebar::State,
    /// Lowercase skill names `complete.slash` has offered; `/name` sends expand through them.
    pub(super) known_skills: BTreeSet<String>,
    /// Built-in and plugin slash commands `complete.slash` has named (not skills).
    pub(super) known_commands: BTreeSet<String>,
    /// Which registry commands the `/` list offers on desktop.
    pub(super) slash_gate: slash::Gate,
    pub(super) native: plugin_ui::Native,
    pub launch: Launch,
    pub machines: machines::Machines,
    pub chrome: chrome::Controls,
    cleanup: cleanup::Settings,
    prompt_cap: prompt_cap::Settings,
    voice_access: voice_settings::State,
    pub(crate) gateway_features: BTreeSet<String>,
    pub models: model_picker::Picker,
    pub(super) updates: updates::Updates,
    pub(super) backend_update: update_panel::State,
    pub(super) patch_notes: updates_page::Notes,
    pub(super) installs: plugin_install::Installs,
    pub library: crate::library_ui::Library,
    pub management: management::Management,
    pub boot: Boot,
    pub boot_recovery: crate::boot_recovery::BootRecovery,
    /// Resume/Leave offers the person chose to leave, per profile.
    pub(crate) recovery: recovery_ui::Recovery,
    /// The optional status-bar context-use chip and its readings.
    pub(crate) context_use: context_ui::ContextUse,
    pub opened_chat: bool,
    reconnect_attempts: u8,
    pub outage_since: Option<Instant>,
    /// The current status line (boot recovery shows it as the reason). It is
    /// never painted on the stage: every value lands in `errors`.
    pub banner: Option<String>,
    /// The tile whose header says the layout is full, after a refused open.
    pub(crate) layout_full_notice: Option<u64>,
    pub errors: hermes_desktop_gpui::error_log::ErrorLog,
    pub tabs: Vec<Tile>,
    pub parked_drafts: Vec<hermes_desktop_gpui::drafts::TileDraft>,
    /// Chats closed this run, for Ctrl+Shift+T.
    pub(crate) closed_chats: hermes_desktop_gpui::closed_chats::ClosedChats,
    /// Tiles the person closed while a send was still in flight. They are off
    /// the layout already; replies still reach them here, and the close
    /// finishes (detach, park on failure) once nothing is in flight.
    pub closing: Vec<Tile>,
    pub active: u64,
    pub sidebar: bool,
    overlay_surface: OverlaySurface<Overlay>,
    pub theme: Theme,
    pub archie: Option<crate::theme::ArchieColors>,
    pub classic: bool,
    pub focus: FocusHandle,
    pub overlay_focus: FocusHandle,
    pub(crate) settings_tab: usize,
    pub(crate) settings_focus: [FocusHandle; 8],
    footer_approval_focus: FocusHandle,
    composer_approval_focus: FocusHandle,
    chrome_choice_focus: [FocusHandle; 8],
    chrome_menu_anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub new_chat_focus: FocusHandle,
    pub notifications_focus: FocusHandle,
    pub tiling_menu_focus: FocusHandle,
    pub close_focus: FocusHandle,
    /// The chat header's Show sidebar and right-sidebar buttons.
    pub(crate) show_sidebar_focus: FocusHandle,
    pub(crate) rightbar_toggle_focus: FocusHandle,
    pub page_nav_focus: [FocusHandle; crate::pages::Page::ALL.len()],
    pub rows: Vec<SessionRow>,
    /// The last full page-1 `session.list` reply and its etag.
    rows_etag: Option<ListedPage>,
    pub activity: BTreeMap<String, (SessionActivity, Instant)>,
    pub activity_rows: BTreeMap<String, ActivitySummary>,
    active_list_etag: Option<String>,
    poll_activity_etag: Option<String>,
    pub activity_open: Option<crate::activity_ui::ActivityPanel>,
    pub cursor: Option<String>,
    pub search: Entity<Editor>,
    /// The sidebar's own search field: typing searches every stored chat on the gateway and
    /// the list shows the results in place (see `sidebar_search.rs`).
    pub sidebar_search: Entity<Editor>,
    /// The query the sidebar's results answer ("" shows the ordinary list).
    pub(crate) sidebar_query: String,
    sidebar_search_token: u64,
    pub palette_input: Entity<Editor>,
    /// The palette's highlighted row for the query it was moved under; a new query starts at 0.
    pub(crate) palette_cursor: (String, usize),
    pub(crate) palette_scroll: ScrollHandle,
    pub(crate) error_scroll: ScrollHandle,
    /// Set by a keyboard move; the next render scrolls the highlighted row into view once.
    pub(crate) palette_reveal: Cell<bool>,
    return_focus: Option<FocusHandle>,
    state_dir: Option<std::path::PathBuf>,
    state_store: Option<hermes_desktop_gpui::drafts::Store>,
    save_task: Option<Task<()>>,
    pub layout: hermes_desktop_gpui::tiling::Layout,
    pub flipped: bool,
    pub fullscreen: Option<u64>,
    pub portrait: bool,
    pub master_ratio: f32,
    pub sidebar_width: f32,
    pub sash: Option<crate::tiling_ui::SidebarDrag>,
    pub master_drag: Option<(hermes_desktop_gpui::tiling::Axis, Pixels, f32, f32)>,
    pub workspaces: Vec<hermes_desktop_gpui::drafts::SavedWorkspace>,
    pub workspace_names: Vec<Entity<Editor>>,
    pub tiling_preferences: hermes_desktop_gpui::drafts::TilingPreferences,
    pub page_data: crate::pages::PageData,
    workflow_revision: u64,
    routines: routine_hub::Hub,
    results: results_ui::ResultsPage,
    home: home::Home,
    pub probe: Option<crate::probe::Probe>,
    /// Bundled SVG icons are always available; kept for callers that still
    /// accept a text fallback (e.g. a stripped asset source).
    pub portal_icons: bool,
    /// Fixture-only raster Portal art (`--portal-assets`): the default orb.
    pub portal_art: bool,
    pub highlighting: Option<Entity<crate::highlighting::Highlighting>>,
    pub discovery_step: crate::discovery::Step,
    pub discovery_focus: FocusHandle,
    pub welcome_place: Option<hermes_desktop_gpui::landing::Place>,
    pub(super) welcome_seen: bool,
    pub newcomer: bool,
    pub focus_on_landing: bool,
    pub landing_model: Option<String>,
    pub agent_name: Option<SharedString>,
    /// The attached profile's name, for `@session:<profile>/<id>` references.
    pub profile_name: Option<String>,
    pub stage_height: Pixels,
    pub status_open: bool,
    pub status_menu: Option<Point<Pixels>>,
    pub ui_settings: UiSettings,
    pub(crate) shell: shell_state::Shell,
    pub(crate) pantheon: pantheon_state::Pantheon,
    pub(crate) boards: board::Boards,
    ui_settings_revision: Option<u64>,
    ui_settings_save: Option<Task<()>>,
    pub(crate) sidebar_width_dirty: bool,
    pub release_available: Option<String>,
    /// Generation of the native release watch loop.
    pub(crate) release_watch: u64,
    pub native_update: crate::release_status::NativeUpdate,
    pub landing_focus: bool,
    pub tight_composer: bool,
    pub history_rows: Vec<SessionRow>,
    /// The shared Active list and the pushed row lines (`workspace_active_chats`).
    pub(crate) active_chats: active_chats::Shared,
    pub history_cursor: Option<String>,
    pub history_loading: bool,
    pub history_error: Option<String>,
    history_query: String,
    history_revision: u64,
    pub inbox: Vec<InboxItem>,
    pub unread: usize,
    pub inbox_error: Option<String>,
    pub inbox_loading: bool,
    pub listing: bool,
    pub configured: bool,
    /// `setup.status` answered before `runtime.describe` was accepted (the pipelined handshake).
    pending_setup: Option<Readiness>,
    pub identity: Option<Identity>,
    preconnect: Option<Result<(Gateway, async_channel::Receiver<Incoming>), String>>,
    gateway: Option<Gateway>,
    runtime: Option<Runtime>,
    connection: u64,
    next_tile: u64,
    requests: BTreeMap<u64, Operation>,
    /// Every `input_id` this window submitted: a `message.start` echo of one adds no row (user-echo-v1).
    own_inputs: hermes_desktop_gpui::user_echo::OwnInputs,
    held: VecDeque<Event>,
    refresh_after_snapshot: BTreeSet<u64>,
    pub route_back: Vec<u64>,
    pub route_forward: Vec<u64>,
    closed_transcripts: VecDeque<ClosedTranscript>,
    image_viewer: image_viewer::Viewer,
}

impl Workspace {
    pub fn new(
        launch: Launch,
        state_dir: Option<std::path::PathBuf>,
        probe: Option<crate::probe::Probe>,
        portal_art: bool,
        highlight_worker: Option<std::path::PathBuf>,
        preconnect: Option<Result<(Gateway, async_channel::Receiver<Incoming>), String>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let highlighting = Some({
            let model = cx.new(|cx| crate::highlighting::Highlighting::new(highlight_worker, cx));
            cx.observe(&model, |_, _, cx| cx.notify()).detach();
            model
        });
        let machines = machines::Machines::new(
            state_dir.clone(),
            matches!(launch.mode, Mode::Attach { .. }),
            cx,
        );
        let mut app = Self {
            launch,
            machines,
            chrome: Default::default(),
            cleanup: cleanup::Settings::new(cx),
            prompt_cap: prompt_cap::Settings::new(cx),
            voice_access: Default::default(),
            gateway_features: BTreeSet::new(),
            models: model_picker::Picker::new(cx),
            updates: updates::Updates::new(cx),
            backend_update: Default::default(),
            patch_notes: Default::default(),
            installs: Default::default(),
            library: crate::library_ui::Library::new(cx),
            management: management::Management::new(cx),
            boot: Boot::Connecting,
            boot_recovery: crate::boot_recovery::BootRecovery::new(cx),
            recovery: Default::default(),
            context_use: Default::default(),
            next_prompts: Default::default(),
            screen: Default::default(),
            system: Default::default(),
            opened_chat: false,
            reconnect_attempts: 0,
            outage_since: None,
            banner: None,
            layout_full_notice: None,
            errors: Default::default(),
            tabs: vec![Tile::new(1, cx)],
            parked_drafts: Vec::new(),
            closed_chats: Default::default(),
            closing: Vec::new(),
            active: 1,
            sidebar: true,
            right_sidebar: right_sidebar::State::default(),
            known_skills: BTreeSet::new(),
            known_commands: BTreeSet::new(),
            slash_gate: slash::Gate::default(),
            overlay_surface: OverlaySurface::Hidden,
            theme: if probe.is_some() {
                Theme::Dark
            } else {
                Theme::System
            },
            archie: None,
            classic: false,
            focus: cx.focus_handle(),
            overlay_focus: cx.focus_handle(),
            settings_tab: 0,
            settings_focus: std::array::from_fn(|_| cx.focus_handle()),
            footer_approval_focus: cx.focus_handle(),
            composer_approval_focus: cx.focus_handle(),
            chrome_choice_focus: std::array::from_fn(|_| cx.focus_handle()),
            chrome_menu_anchor: Rc::default(),
            // A tracked handle replaces the button's own, so it must be a Tab stop itself.
            new_chat_focus: cx.focus_handle().tab_stop(true),
            notifications_focus: cx.focus_handle(),
            tiling_menu_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            show_sidebar_focus: cx.focus_handle(),
            rightbar_toggle_focus: cx.focus_handle(),
            page_nav_focus: std::array::from_fn(|_| cx.focus_handle()),
            rows: Vec::new(),
            rows_etag: None,
            activity: BTreeMap::new(),
            activity_rows: BTreeMap::new(),
            active_list_etag: None,
            poll_activity_etag: None,
            activity_open: None,
            cursor: None,
            search: cx.new(|cx| Editor::new(cx, "Search chats", true)),
            sidebar_search: cx.new(|cx| Editor::new(cx, "Search chats", true)),
            sidebar_query: String::new(),
            sidebar_search_token: 0,
            palette_cursor: (String::new(), 0),
            palette_scroll: ScrollHandle::new(),
            error_scroll: ScrollHandle::new(),
            palette_reveal: Cell::new(false),
            palette_input: cx.new(|cx| {
                let mut editor = Editor::new(cx, PALETTE_SEARCH_LABEL, true);
                editor.list_navigation = true;
                editor
            }),
            return_focus: None,
            state_dir,
            state_store: None,
            save_task: None,
            layout: Default::default(),
            flipped: false,
            fullscreen: None,
            portrait: false,
            master_ratio: 0.55,
            sidebar_width: crate::theme::SIDEBAR,
            sash: None,
            master_drag: None,
            workspaces: Vec::new(),
            workspace_names: Vec::new(),
            tiling_preferences: Default::default(),
            page_data: Default::default(),
            workflow_revision: 0,
            routines: routine_hub::Hub::new(cx),
            results: Default::default(),
            home: home::Home::default(),
            probe,
            portal_icons: true,
            portal_art,
            highlighting,
            discovery_step: Default::default(),
            discovery_focus: cx.focus_handle(),
            welcome_place: None,
            welcome_seen: false,
            newcomer: false,
            focus_on_landing: false,
            landing_model: None,
            agent_name: None,
            profile_name: None,
            voice: Default::default(),
            stt: Default::default(),
            stt_scope: None,
            stage_height: px(0.),
            status_open: true,
            status_menu: None,
            ui_settings: UiSettings::default(),
            shell: Default::default(),
            pantheon: Default::default(),
            boards: board::Boards::new(),
            ui_settings_revision: None,
            ui_settings_save: None,
            sidebar_width_dirty: false,
            release_available: None,
            release_watch: 0,
            native_update: crate::release_status::NativeUpdate::default(),
            landing_focus: false,
            tight_composer: false,
            history_rows: Vec::new(),
            active_chats: Default::default(),
            history_cursor: None,
            history_loading: false,
            history_error: None,
            history_query: String::new(),
            history_revision: 0,
            inbox: Vec::new(),
            unread: 0,
            inbox_error: None,
            inbox_loading: false,
            listing: false,
            configured: false,
            pending_setup: None,
            identity: None,
            native: plugin_ui::Native::default(),
            preconnect,
            gateway: None,
            runtime: None,
            connection: 0,
            next_tile: 1,
            requests: BTreeMap::new(),
            own_inputs: Default::default(),
            held: VecDeque::new(),
            refresh_after_snapshot: BTreeSet::new(),
            route_back: Vec::new(),
            route_forward: Vec::new(),
            closed_transcripts: VecDeque::new(),
            image_viewer: image_viewer::Viewer::new(cx),
        };
        app.adopt_cached_look();
        let draft = app.tabs[0].draft.clone();
        Self::watch_draft(&draft, cx);
        if cfg!(windows) && app.probe.is_some() && std::env::var_os("PARITY_TYPE_FACE").is_some() {
            draft.update(cx, |editor, cx| {
                editor.set_text(
                    "Bright letters on glass. Il1 O0 Wm 0123456789
The quick brown fox jumps over the lazy dog.
**Bold weight** and `monospace 0123` beside regular text."
                        .into(),
                    cx,
                )
            });
        }
        let sidebar_search = app.sidebar_search.clone();
        cx.observe(&sidebar_search, |app, _, cx| app.sidebar_search_changed(cx))
            .detach();
        let palette = app.palette_input.clone();
        cx.observe(&palette, |app, editor, cx| {
            let query = editor.read(cx).text.trim().to_lowercase();
            if app.palette_cursor.0 != query {
                app.palette_cursor = (query, 0);
                app.palette_reveal.set(true);
            }
            cx.notify()
        })
        .detach();
        if app.machines.error.is_none() {
            app.connect(cx);
        } else {
            app.disconnected("Machines configuration could not be loaded".into(), cx);
        }
        app.watch_release_status(cx);
        cx.default_global::<session_links::SessionLinks>();
        cx.observe_global::<session_links::SessionLinks>(|app, cx| app.resolve_session_links(cx))
            .detach();
        app
    }

    fn transition_boot(&mut self, target: Boot) {
        self.boot = self
            .boot
            .transition(target)
            .unwrap_or_else(|error| panic!("{error}"));
        if target == Boot::Ready {
            self.outage_since = None;
        }
    }

    pub fn current_overlay(&self) -> Option<Overlay> {
        self.overlay_surface.overlay()
    }

    pub fn sidebar_sheet_open(&self) -> bool {
        self.overlay_surface == OverlaySurface::SidebarSheet
    }

    pub fn transition_overlay(&mut self, action: OverlayAction<Overlay>) {
        self.overlay_surface = self
            .overlay_surface
            .transition(action)
            .unwrap_or_else(|error| panic!("{error}"));
    }

    pub fn close_overlay(&mut self) {
        if self.current_overlay().is_some() {
            self.transition_overlay(OverlayAction::DismissOverlay);
        }
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.reconnect_attempts = 0;
        self.dial(cx);
    }

    fn dial(&mut self, cx: &mut Context<Self>) {
        self.end_voice(None);
        self.connection += 1;
        let generation = self.connection;
        self.routines.disconnect();
        self.results.disconnect();
        self.screen.disconnect(cx);
        self.system.disconnect();
        self.home_disconnected();
        self.gateway = None;
        self.runtime = None;
        self.gateway_features.clear();
        self.active_chats = Default::default();
        self.disconnect_transcript_media(cx);
        self.requests.clear();
        for tile in &mut self.tabs {
            if let Some(offer) = &mut tile.turn_retry {
                offer.pending = false;
            }
        }
        self.pantheon.disconnect_projects();
        self.native.host.disconnect();
        self.cleanup.reset();
        self.prompt_cap.reset();
        self.stt = Default::default();
        self.stt_scope = None;
        self.voice_access = Default::default();
        self.clear_live_default();
        self.updates.busy = false;
        self.updates.opening = false;
        self.held.clear();
        self.refresh_after_snapshot.clear();
        self.closed_transcripts.clear();
        self.board_disconnected();
        self.configured = false;
        self.pending_setup = None;
        self.activity.clear();
        self.activity_rows.clear();
        self.active_list_etag = None;
        self.poll_activity_etag = None;
        self.activity_open = None;
        for tile in &mut self.tabs {
            if let Some(child) = &mut tile.child_session {
                child.disconnected();
            }
            tile.live_activity.unsupported.clear();
        }
        self.chrome.reset_connection();
        self.models.reset();
        self.inbox_loading = false;
        self.listing = false;
        self.history_loading = false;
        self.transition_boot(if self.opened_chat {
            Boot::Reconnecting
        } else {
            Boot::Connecting
        });
        self.boot_recovery.reset();
        self.banner = None;
        self.launch.remote = match self.machines.remote() {
            Ok(remote) => remote,
            Err(error) => {
                self.disconnected(error, cx);
                return;
            }
        };
        let launched = if self.launch.remote.is_none() {
            self.preconnect
                .take()
                .unwrap_or_else(|| Gateway::launch(&self.launch))
        } else {
            self.preconnect = None;
            Gateway::launch(&self.launch)
        };
        match launched {
            Ok((gateway, frames)) => {
                self.gateway = Some(gateway);
                self.poll_activity(generation, cx);
                let executor = cx.background_executor().clone();
                cx.spawn(async move |app, cx| {
                    while let Ok(frame) = frames.recv().await {
                        // Give adjacent stream fragments a single render budget.
                        if matches!(frame, Incoming::Event(..)) {
                            executor.timer(Duration::from_millis(8)).await;
                        }
                        let result = app.update(cx, |app, cx| {
                            if app.connection != generation {
                                return false;
                            }
                            app.frame(frame, cx);
                            for _ in 0..255 {
                                if app.connection != generation {
                                    break;
                                }
                                let Ok(frame) = frames.try_recv() else {
                                    break;
                                };
                                app.frame(frame, cx);
                            }
                            app.scan_native(cx);
                            cx.notify();
                            app.connection == generation
                        });
                        if !matches!(result, Ok(true)) {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(reason) => self.transport_lost(reason, cx),
        }
        cx.notify();
    }

    /// Logs an error for the Settings tray. It also becomes the status line
    /// the boot-recovery screen shows as its reason; the chat stage never
    /// paints it, so an error cannot push the composer out of the window.
    pub fn report_error(&mut self, message: String) {
        self.errors.push(message.as_str(), Instant::now());
        self.banner = Some(message);
    }

    fn disconnected(&mut self, reason: String, cx: &mut Context<Self>) {
        self.end_voice(Some(hermes_desktop_gpui::voice::failure_label(
            "disconnected",
        )));
        if !self.opened_chat {
            self.boot_recovery.open();
        }
        self.connection += 1;
        self.gateway = None;
        self.runtime = None;
        self.gateway_features.clear();
        self.active_chats = Default::default();
        self.pending_setup = None;
        self.disconnect_transcript_media(cx);
        self.requests.clear();
        self.pantheon.disconnect_projects();
        self.right_sidebar.disconnect();
        self.context_use.disconnect();
        self.next_prompts.disconnect();
        self.screen.disconnect(cx);
        self.system.disconnect();
        self.routines.disconnect();
        self.results.disconnect();
        self.home_disconnected();
        self.native.host.disconnect();
        self.cleanup.reset();
        self.prompt_cap.reset();
        self.stt = Default::default();
        self.stt_scope = None;
        self.voice_access = Default::default();
        self.clear_live_default();
        self.held.clear();
        self.refresh_after_snapshot.clear();
        self.closed_transcripts.clear();
        self.board_disconnected();
        self.inbox_loading = false;
        self.listing = false;
        self.history_loading = false;
        self.transition_boot(Boot::Offline);
        self.report_error(reason);
        self.activity.clear();
        self.activity_rows.clear();
        self.active_list_etag = None;
        self.poll_activity_etag = None;
        self.activity_open = None;
        self.chrome.reset_connection();
        self.models.reset();
        for tile in &mut self.tabs {
            if let Some(child) = &mut tile.child_session {
                child.disconnected();
            }
            if let Some(send) = &mut tile.optimistic {
                send.fail(true);
            }
            if let Some(entry) = tile.outbox.first_mut()
                && let Some(failed) = entry.delivery.transition(OutboxDelivery::Failed {
                    retry_on_attach: true,
                })
            {
                entry.delivery = failed;
            }
            if let Some(sent) = tile.submission.pending() {
                tile.transition_submission(Submission::Recovery(Recovery {
                    text: sent.text.clone(),
                    uncertain: true,
                }));
            }
            if tile.busy_input
                && let Some(message) = tile
                    .messages
                    .iter()
                    .find(|message| message.display_kind.as_deref() == Some("composer_sending"))
            {
                tile.transition_submission(Submission::Recovery(Recovery {
                    text: message.text(),
                    uncertain: true,
                }));
            }
            tile.creating = None;
            tile.busy_input = false;
            tile.recorder = None;
            tile.transcribing = false;
            // The bridge that carried live words is gone with the connection.
            tile.live_words = None;
            tile.talk_after_dictation = false;
            dictation::paint_live_words(tile, cx);
            tile.session = None;
            tile.refreshing = false;
            tile.running = false;
            tile.turn_clock = TurnClock::default();
            tile.interrupting = false;
            tile.answering = None;
            tile.editing_effort = false;
            if tile.effort_requested.take().is_some() {
                tile.draft_effort = None;
            }
            tile.effort_drag = None;
            tile.effort_pressed = None;
            tile.routing = false;
            tile.routing_outbox = None;
            tile.subscription_open = false;
            if let Some((previous, pin)) = tile.model_rollback.take() {
                tile.subscription_pinned = pin;
                tile.draft_model = previous;
            }
            if tile.model_confirm.take().is_some() {
                tile.notice = Some("Model change interrupted by a gateway disconnect".into());
            }
            tile.prompts.clear();
        }
    }

    fn transport_lost(&mut self, reason: String, cx: &mut Context<Self>) {
        // A reply can no longer arrive: park whatever a closed tile still held.
        self.finish_closing(true, cx);
        self.disconnected(reason, cx);
        if !self.opened_chat {
            return;
        }
        if self.outage_since.is_none() {
            self.outage_since = Some(Instant::now());
            let timer = cx.background_executor().timer(Duration::from_secs(15));
            cx.spawn(async move |app, cx| {
                timer.await;
                let _ = app.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        let delay = reconnect_delay(self.reconnect_attempts, rand::random());
        self.reconnect_attempts = self.reconnect_attempts.saturating_add(1);
        self.banner = None;
        let connection = self.connection;
        let timer = cx.background_executor().timer(delay);
        cx.spawn(async move |app, cx| {
            timer.await;
            let _ = app.update(cx, |app, cx| {
                if app.connection == connection {
                    app.dial(cx);
                }
            });
        })
        .detach();
    }

    fn read_transcript_media(&mut self, key: u64, path: &str, cx: &mut Context<Self>) {
        let Some(session) = self.tile_mut(key).and_then(|tile| tile.stored.clone()) else {
            return;
        };
        let accepted = self.call(
            Operation::TranscriptImage {
                key,
                session: session.clone(),
                path: path.to_owned(),
            },
            ReadImage {
                path: path.to_owned(),
                session_id: session.clone(),
            },
            cx,
        );
        if !accepted {
            self.finish_transcript_media(
                key,
                &session,
                path,
                Media::Failed("Reconnect to load this image".into()),
                cx,
            );
        }
    }

    fn finish_transcript_media(
        &mut self,
        key: u64,
        session: &str,
        path: &str,
        result: Media,
        cx: &mut Context<Self>,
    ) {
        if let Some(tile) = self.tile_mut(key)
            && tile.stored.as_deref() == Some(session)
        {
            tile.selection.update(cx, |state, cx| {
                if state.media_scope.as_deref() == Some(session)
                    && let Some(media @ Media::Loading) = state.media.get_mut(path)
                {
                    *media = result;
                    cx.notify();
                }
            });
        }
    }

    fn disconnect_transcript_media(&self, cx: &mut Context<Self>) {
        for tile in &self.tabs {
            tile.selection.update(cx, |state, cx| {
                let mut changed = false;
                for media in state.media.values_mut() {
                    if matches!(media, Media::Loading) {
                        *media = Media::Failed("Reconnect to load this image".into());
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        }
    }

    fn call<M: Method>(&mut self, operation: Operation, params: M, cx: &mut Context<Self>) -> bool {
        if matches!(operation, Operation::Board(_)) && !self.board_supported() {
            return false;
        }
        self.call_with(operation, params, false, cx)
    }

    /// `call` for a reply the reader thread decodes and prepares itself (a session snapshot).
    fn call_hydrated<M: Method>(
        &mut self,
        operation: Operation,
        params: M,
        cx: &mut Context<Self>,
    ) -> bool {
        self.call_with(operation, params, true, cx)
    }

    fn call_with<M: Method>(
        &mut self,
        operation: Operation,
        params: M,
        hydrated: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        // Every road that admits a prompt (composer, outbox, voice, busy queue) names it here, so its
        // message.start echo is recognised as this window's own. A steer's queued attachments carry
        // an owner-made id: their echo paints the row with the images when that turn starts.
        if M::NAME == Submit::NAME {
            let sent = serde_json::to_value(&params).unwrap_or_default();
            for key in ["input_id", "submission_id"] {
                if let Some(id) = sent.get(key).and_then(serde_json::Value::as_str) {
                    self.own_inputs.note(id);
                }
            }
        }
        let result = self
            .gateway
            .as_mut()
            .ok_or_else(|| "Gateway disconnected".to_string())
            .and_then(|gateway| {
                if hydrated {
                    gateway.request_hydrated(params)
                } else {
                    gateway.request(params)
                }
            });
        match result {
            Ok(id) => {
                let timeout_secs = match &operation {
                    Operation::DecideUpstream => 1200,
                    Operation::CompressForModel(_) => 1200,
                    Operation::Transcribe(_) => 120,
                    Operation::Native(pending) => u64::from(pending.request.timeout_secs()) + 5,
                    Operation::StatusStack(_)
                    | Operation::SessionLink(_)
                    | Operation::ChildSession(_)
                    | Operation::RightSidebar(_)
                    | Operation::TranscriptImage { .. }
                    | Operation::NativeInventory
                    | Operation::NativeToggle
                    | Operation::Capabilities
                    | Operation::Manage(..)
                    | Operation::Workflow(..)
                    | Operation::Routines(_)
                    | Operation::Results
                    | Operation::Describe
                    | Operation::Setup
                    | Operation::LandingProfile
                    | Operation::ReadApproval
                    | Operation::WriteApproval
                    | Operation::ReadEffort
                    | Operation::Slash(..)
                    | Operation::SlashCatalog
                    | Operation::RestartHermes
                    | Operation::SkillDispatch { .. }
                    | Operation::Command { .. }
                    | Operation::WriteEffort { .. }
                    | Operation::Cleanup(_)
                    | Operation::PromptCap(_)
                    | Operation::VoiceAccess(_)
                    | Operation::ReadUiSettings
                    | Operation::WriteUiSettings
                    | Operation::ReadWritingStyle
                    | Operation::ReadUpstream
                    | Operation::OpenUpdates(_)
                    | Operation::BackendCheck
                    | Operation::BackendApply
                    | Operation::BackendStage
                    | Operation::PluginCatalog
                    | Operation::PluginInstallCreate(_)
                    | Operation::PluginInstallSubmit(_)
                    | Operation::WriteWritingStyle
                    | Operation::ReadModelCatalog
                    | Operation::WriteModel { .. }
                    | Operation::ResumeAfterModelCompaction(..)
                    | Operation::ReadForkQuotas
                    | Operation::RouteQuotas(_)
                    | Operation::List(_)
                    | Operation::Activity(_)
                    | Operation::ActiveList
                    | Operation::PollActivity
                    | Operation::History { .. }
                    | Operation::Inbox
                    | Operation::Read
                    | Operation::Create(_)
                    | Operation::Resume(_)
                    | Operation::Submit(_)
                    | Operation::VoiceSubmit(..)
                    | Operation::VoiceSteer(..)
                    | Operation::PromptHistoryAdd
                    | Operation::ReadStt
                    | Operation::VoiceDefault(_)
                    | Operation::RetryTurn(..)
                    | Operation::PickStt(_)
                    | Operation::BusyInput { .. }
                    | Operation::StageImage(..)
                    | Operation::StageFile(..)
                    | Operation::MediaModes(..)
                    | Operation::MessageAction(_)
                    | Operation::MessageRewound(..)
                    | Operation::DeliverOutbox(..)
                    | Operation::Interrupt { .. }
                    | Operation::Answer(..)
                    | Operation::Detach
                    | Operation::Shell(_)
                    | Operation::Pantheon(_)
                    | Operation::Board(_)
                    | Operation::Attention(_)
                    | Operation::Decisions(_)
                    | Operation::ContextUse(_)
                    | Operation::SuggestNext { .. }
                    | Operation::ActiveChats(_)
                    | Operation::Screen(_) => 35,
                };
                self.requests.insert(id, operation);
                let generation = self.connection;
                let timeout = cx
                    .background_executor()
                    .timer(Duration::from_secs(timeout_secs));
                cx.spawn(async move |app, cx| {
                    timeout.await;
                    let _ = app.update(cx, |this, cx| {
                        if this.connection != generation {
                            return;
                        }
                        match this.requests.remove(&id) {
                            // The socket independently detects loss. Retry read-only handshake steps
                            // on the same transport, and settle other operations by their own rules.
                            Some(Operation::Capabilities) => {
                                this.call(
                                    Operation::Capabilities,
                                    Capabilities {
                                        desktop_local: this.launch.remote.is_none(),
                                    },
                                    cx,
                                );
                            }
                            Some(Operation::Describe) => {
                                this.call(Operation::Describe, Describe {}, cx);
                            }
                            Some(Operation::Setup) => {
                                this.call(Operation::Setup, SetupStatus {}, cx);
                            }
                            Some(
                                Operation::Activity(_)
                                | Operation::ActiveList
                                | Operation::PollActivity,
                            ) => {}
                            Some(Operation::Pantheon(pantheon_state::PantheonOp::Projects)) => {
                                this.fail_projects(
                                    "Gateway did not answer projects.list".into(),
                                    true,
                                    cx,
                                );
                            }
                            Some(Operation::ReadUpstream) => {
                                this.updates.error =
                                    Some("Upstream briefing request timed out".into());
                            }
                            Some(Operation::DecideUpstream) => {
                                this.updates.busy = false;
                                this.updates.error =
                                    Some("Upstream decision request timed out".into());
                            }
                            Some(Operation::OpenUpdates(_)) => {
                                this.updates.opening = false;
                                this.report_error("Opening Updates timed out".into());
                            }
                            Some(Operation::ReadWritingStyle) => {
                                this.chrome.writing_style_request =
                                    chrome::WritingStyleRequest::Idle;
                                this.chrome.writing_style =
                                    Some(Err("Writing style request timed out".into()));
                            }
                            Some(Operation::Resume(key)) => {
                                if let Some(tile) = this.tile_mut(key) {
                                    tile.refreshing = false;
                                }
                                this.resume(key, cx);
                            }
                            Some(operation) => this.response(
                                operation,
                                Reply::Refused(format!("Gateway did not answer {}", M::NAME)),
                                cx,
                            ),
                            None => return,
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            Err(reason) => {
                if !matches!(
                    operation,
                    Operation::StatusStack(_)
                        | Operation::SessionLink(_)
                        | Operation::ChildSession(_)
                        | Operation::BackendCheck
                        | Operation::BackendApply
                        | Operation::BackendStage
                        | Operation::PluginCatalog
                        | Operation::PluginInstallCreate(_)
                        | Operation::PluginInstallSubmit(_)
                        | Operation::Workflow(..)
                        | Operation::Routines(..)
                        | Operation::Results
                        | Operation::RightSidebar(..)
                        | Operation::TranscriptImage { .. }
                        | Operation::Manage(..)
                        | Operation::Activity(_)
                        | Operation::ActiveList
                        | Operation::PollActivity
                        | Operation::Cleanup(..)
                        | Operation::PromptCap(..)
                        | Operation::VoiceAccess(..)
                        | Operation::ReadUiSettings
                        | Operation::WriteUiSettings
                        | Operation::ReadUpstream
                        | Operation::Slash(..)
                        | Operation::SlashCatalog
                        | Operation::PromptHistoryAdd
                        // Settings → Voice shows its own reasons beside the list.
                        | Operation::ReadStt
                        | Operation::VoiceDefault(_)
                        | Operation::RetryTurn(..)
                        | Operation::PickStt(_)
                        | Operation::Pantheon(pantheon_state::PantheonOp::Projects)
                        // The board shows its own refusals on the card or field.
                        | Operation::Board(..)
                        // The attention panel shows its own refusals on the row.
                        | Operation::Attention(..)
                        // The ledger and the context view show theirs in place.
                        | Operation::Decisions(..)
                        | Operation::ContextUse(..)
                        | Operation::SuggestNext { .. }
                        | Operation::Command { .. }
                        | Operation::RestartHermes
                        | Operation::Screen(..)
                        | Operation::NativeInventory
                ) {
                    self.report_error(reason);
                }
                false
            }
        }
    }

    fn frame(&mut self, frame: Incoming, cx: &mut Context<Self>) {
        match frame {
            Incoming::Connected(identity) => {
                if self
                    .identity
                    .as_ref()
                    .is_some_and(|old| old.profile_id != identity.profile_id)
                {
                    self.disconnected("The selected profile changed. Open a new native window to switch profiles.".into(), cx);
                    return;
                }
                self.identity = Some(identity);
                // The handshake goes out first so the sidebar paints immediately; native plugin
                // inventory (`plugins.manage`) starts in `setup_ready` after `session.list` so it
                // never head-of-line blocks cold start on the gateway's serial RPC lane.
                self.call(
                    Operation::Capabilities,
                    Capabilities {
                        desktop_local: self.launch.remote.is_none(),
                    },
                    cx,
                );
                self.call(Operation::Describe, Describe {}, cx);
                self.call(Operation::Setup, SetupStatus {}, cx);
                self.call(Operation::ReadUiSettings, ReadUiSettings {}, cx);
            }
            Incoming::Reply { id, reply } => {
                if let Some(operation) = self.requests.remove(&id) {
                    self.response(operation, reply, cx);
                }
            }
            Incoming::Event(event, received_at) => self.event(event, Some(received_at), cx),
            Incoming::Audio(frame) => {
                if let Some(frame) = self.live_words_frame(frame, cx) {
                    self.voice_frame(frame, cx)
                }
            }
            Incoming::ServerRequest { id, method } => {
                if let Some(gateway) = &self.gateway {
                    let _ = gateway.unsupported_request(&id);
                }
                if matches!(method.as_str(), "sudo" | "secret" | "clarify") {
                    self.report_error(
                        "This request needs a supported Hermes client for the same session.".into(),
                    );
                }
            }
            Incoming::Disconnected(reason) => self.transport_lost(reason, cx),
            Incoming::SignInRequired => {
                self.disconnected("Sign-in required. Open Machines to sign in.".into(), cx);
                self.machines.sign_in_required = true;
                self.boot_recovery.reset();
            }
        }
    }

    fn response(&mut self, operation: Operation, reply: Reply, cx: &mut Context<Self>) {
        self.route_response(operation, reply, cx);
        if !self.closing.is_empty() {
            self.finish_closing(false, cx);
        }
    }

    fn route_response(&mut self, operation: Operation, reply: Reply, cx: &mut Context<Self>) {
        match operation {
            Operation::StatusStack(request) => self.finish_status_stack(request, reply, cx),
            Operation::ChildSession(request) => self.finish_child_session(request, reply, cx),
            Operation::SessionLink(id) => self.finish_session_link(id, reply, cx),
            Operation::RightSidebar(pending) => self.right_sidebar_response(pending, reply, cx),
            Operation::TranscriptImage { key, session, path } => {
                if matches!(&reply, Reply::Refused(reason) if reason == "http 403") {
                    self.finish_transcript_media(
                        key,
                        &session,
                        &path,
                        Media::Failed("The gateway denied access to this image".into()),
                        cx,
                    );
                    return;
                }
                let renderer = cx.svg_renderer();
                let task = cx.background_spawn(async move {
                    let preview = reply.decode::<ReadImage>().ok()?;
                    let image = crate::transcript_media::data_image(&preview.data_url)?;
                    let frames = image
                        .to_image_data(renderer)
                        .ok()
                        .filter(|frames| frames.frame_count() > 0)?;
                    Some((frames, image))
                });
                let generation = self.connection;
                cx.spawn(async move |app, cx| {
                    let image = task.await;
                    let _ = app.update(cx, |app, cx| {
                        if generation == app.connection {
                            app.finish_transcript_media(
                                key,
                                &session,
                                &path,
                                image.map_or_else(
                                    || Media::Failed("Image unavailable".into()),
                                    |(frames, image)| Media::Ready(frames, image),
                                ),
                                cx,
                            );
                        }
                    });
                })
                .detach();
            }
            Operation::NativeInventory => self.native_inventory(reply, cx),
            Operation::NativeToggle => {
                match reply.decode::<hermes_desktop_gpui::native_plugins::SetEnabled>() {
                    Ok(_) => self.reload_native_inventory(cx),
                    Err(e) => self.report_error(e),
                }
            }
            Operation::Native(pending) => self.finish_native(pending, reply, cx),
            Operation::Shell(op) => self.finish_shell(op, reply, cx),
            Operation::Pantheon(op) => self.finish_pantheon(op, reply, cx),
            Operation::Board(op) => self.finish_board(op, reply, cx),
            Operation::Attention(op) => self.finish_attention(op, reply, cx),
            Operation::Decisions(op) => self.finish_decisions(op, reply, cx),
            Operation::ContextUse(session) => self.finish_context_use(session, reply, cx),
            Operation::SuggestNext { session, after } => {
                self.finish_next_prompt(session, after, reply, cx)
            }
            Operation::Screen(op) => self.finish_screen(op, reply, cx),
            Operation::RestartHermes => self.finish_restart_hermes(reply, cx),
            Operation::Capabilities => {
                if let Err(reason) = reply.decode::<Capabilities>() {
                    self.disconnected(reason, cx);
                }
            }
            Operation::ReadUiSettings | Operation::WriteUiSettings => {
                if let Ok(doc) = reply.decode::<ReadUiSettings>() {
                    let channel = self.update_channel();
                    let backend_channel = self.backend_update_channel();
                    self.ui_settings = UiSettings::from_value(doc.settings);
                    if self.update_channel() != channel {
                        self.native_release_channel_changed(cx);
                    }
                    if self.backend_update_channel() != backend_channel {
                        self.backend_update_channel_changed(cx);
                    }
                    self.ui_settings_revision = Some(doc.revision);
                    self.status_open = self.ui_settings.status_open;
                    self.adopt_saved_look();
                    if let Some(width) = self.ui_settings.sidebar_width.filter(|w| w.is_finite()) {
                        self.sidebar_width =
                            width.clamp(crate::theme::SIDEBAR_MIN, crate::theme::SIDEBAR_MAX);
                    }
                    cx.notify();
                }
                self.check_backend_update(false, cx);
            }
            Operation::Manage(revision, request) => {
                self.finish_management(revision, request, reply, cx)
            }
            Operation::Routines(request) => self.routine_response(request, reply, cx),
            Operation::Results => self.results_response(reply, cx),
            Operation::Workflow(revision, read) => self.finish_workflow(revision, read, reply, cx),
            Operation::Describe => self.describe(reply, cx),
            Operation::ReadUpstream => self.finish_upstream_read(reply),
            Operation::DecideUpstream => self.finish_upstream_decision(reply, cx),
            Operation::OpenUpdates(origin) => self.finish_updates_open(origin, reply, cx),
            Operation::BackendCheck => self.finish_backend_check(reply, cx),
            Operation::BackendApply => self.finish_backend_apply(reply, cx),
            Operation::BackendStage => self.finish_backend_stage(reply, cx),
            Operation::PluginCatalog => self.finish_plugin_catalog(reply, cx),
            Operation::PluginInstallCreate(name) => {
                self.finish_plugin_install_create(name, reply, cx)
            }
            Operation::PluginInstallSubmit(name) => {
                self.finish_plugin_install_submit(name, reply, cx)
            }
            Operation::Setup => match reply.decode::<SetupStatus>() {
                // Answered before `runtime.describe` was accepted: applied once it is.
                Ok(status) if self.runtime.is_none() => self.pending_setup = Some(status),
                Ok(status) => self.setup_ready(status, cx),
                Err(reason) => self.disconnected(reason, cx),
            },
            Operation::LandingProfile => {
                if let Ok(profiles) = reply.decode::<Profiles>() {
                    let profile = self
                        .identity
                        .as_ref()
                        .map(|identity| identity.profile_id.as_str());
                    let matched = profiles
                        .profiles
                        .into_iter()
                        .find(|row| profile.is_some() && row.path.as_deref() == profile);
                    self.landing_model = matched.as_ref().and_then(|row| row.model.clone());
                    self.agent_name = matched.as_ref().and_then(profile_agent_name);
                    self.profile_name = matched.map(|row| row.name);
                }
            }
            Operation::ReadApproval => {
                self.chrome.approval = reply
                    .decode::<ReadApprovalMode>()
                    .ok()
                    .map(|setting| setting.value)
            }
            Operation::WriteApproval => {
                self.chrome.saving_approval = false;
                match reply.decode::<SetApprovalMode>() {
                    Ok(setting) => self.chrome.approval = Some(setting.value),
                    Err(reason) => self.report_error(reason),
                }
            }
            Operation::ReadEffort => {
                self.chrome.default_effort = reply
                    .decode::<ReadReasoning>()
                    .ok()
                    .map(|setting| setting.value)
            }
            Operation::WriteEffort { tile, session } => {
                self.effort_written(tile, &session, reply, cx)
            }
            Operation::Cleanup(action) => {
                self.finish_cleanup(action, action.decode(reply), cx);
            }
            Operation::PromptCap(action) => self.finish_prompt_cap(action, reply, cx),
            Operation::VoiceAccess(action) => self.finish_voice_access(action, reply, cx),
            Operation::ReadWritingStyle => {
                self.chrome.writing_style = Some(reply.decode::<ReadWritingStyle>());
                self.chrome.writing_style_request = chrome::WritingStyleRequest::Idle;
            }
            Operation::WriteWritingStyle => {
                self.chrome.writing_style_request = chrome::WritingStyleRequest::Idle;
                match reply.decode::<SetWritingStyle>() {
                    Ok(setting) => self.chrome.writing_style = Some(Ok(setting)),
                    Err(reason) => self.report_error(reason),
                }
            }
            Operation::WriteModel {
                tile,
                session,
                choice,
            } => self.model_written(tile, &session, choice, reply, cx),
            Operation::CompressForModel(key) => self.model_compressed(key, reply, cx),
            Operation::ResumeAfterModelCompaction(key, receipt) => {
                self.model_compaction_resumed(key, receipt, reply, cx)
            }
            Operation::ReadModelCatalog => self.catalog_received(reply, cx),
            Operation::ReadForkQuotas => {
                self.models.quotas = reply
                    .decode::<hermes_desktop_gpui::model_catalog::ReadForkQuotas>()
                    .ok()
                    .filter(|quota| quota.enabled)
                    .map(|quota| quota.accounts)
                    .unwrap_or_default();
            }
            Operation::RouteQuotas(key) => self.routed(key, reply, cx),
            Operation::Activity(session_id) => {
                if let Ok(activity) = reply.decode::<ReadActivity>() {
                    self.activity.insert(session_id, (activity, Instant::now()));
                } else {
                    self.activity.remove(&session_id);
                }
            }
            Operation::ActiveChats(call) => self.active_chats_reply(call, reply, cx),
            Operation::ActiveList => {
                if let Ok(page) = reply.decode::<ReadActiveList>() {
                    if page.etag.is_some() {
                        self.active_list_etag = page.etag;
                    }
                    if page.not_modified == Some(true) {
                        return;
                    }
                    let next: BTreeMap<String, ActivitySummary> = page
                        .sessions
                        .into_iter()
                        .filter_map(|row| row.activity.map(|activity| (row.session_key, activity)))
                        .collect();
                    let changed = pantheon_state::turns_changed(&self.activity_rows, &next);
                    self.activity_rows = next;
                    if changed {
                        self.refresh_list(false, cx);
                    }
                }
            }
            Operation::PollActivity => {
                if let Ok(poll) = reply.decode::<PollActivity>() {
                    if poll.etag.is_some() {
                        self.poll_activity_etag = poll.etag;
                    }
                    if poll.not_modified == Some(true) {
                        return;
                    }
                    let now = Instant::now();
                    for (sid, entry) in poll.sessions {
                        if let Some(activity) = entry.activity {
                            self.activity.insert(sid.clone(), (activity, now));
                        }
                        for tile in &mut self.tabs {
                            if tile
                                .session
                                .as_ref()
                                .is_none_or(|snap| snap.session_id != sid)
                            {
                                continue;
                            }
                            if let Some(subagents) = &entry.subagents {
                                let ids: Vec<_> = subagents
                                    .iter()
                                    .filter_map(|item| item["subagent_id"].as_str())
                                    .map(str::to_owned)
                                    .collect();
                                for (id, item) in &mut tile.live_activity.subagents {
                                    if !ids.contains(id) && !item.terminal() {
                                        item.status = "completed".into();
                                        item.stopping = false;
                                    }
                                }
                                for item in subagents {
                                    tile.live_activity.subagent_event("snapshot", item);
                                }
                            }
                            if let Some(procs) = &entry.processes {
                                let mut processes = procs.clone();
                                for item in &mut processes {
                                    if let Some(previous) = tile
                                        .live_activity
                                        .processes
                                        .iter()
                                        .find(|old| old.session_id == item.session_id)
                                    {
                                        item.stopping = previous.stopping && item.running();
                                        item.feedback.clone_from(&previous.feedback);
                                    }
                                }
                                tile.live_activity.processes = processes;
                            }
                        }
                    }
                    for (path, status) in poll.git {
                        let target = Some(path);
                        for tile in &mut self.tabs {
                            if tile.cwd == target {
                                tile.live_activity.git = status.clone();
                            }
                        }
                    }
                    let next: BTreeMap<String, ActivitySummary> = poll
                        .active_sessions
                        .into_iter()
                        .filter_map(|row| row.activity.map(|activity| (row.session_key, activity)))
                        .collect();
                    let changed = pantheon_state::turns_changed(&self.activity_rows, &next);
                    self.activity_rows = next;
                    if changed {
                        self.refresh_list(false, cx);
                    }
                }
            }
            Operation::List(append) => {
                self.listing = false;
                let mut result = reply.decode::<List>();
                // `not_modified` stands for the cached first page it matched, so everything below runs
                // exactly as for a full reply carrying those rows.
                if !append
                    && let Ok(page) = result.as_mut()
                    && !expand_listed_page(&mut self.rows_etag, page)
                {
                    self.refresh_list(false, cx);
                    return;
                }
                if matches!(self.boot, Boot::Connecting | Boot::Reconnecting)
                    && self.configured
                    && !append
                {
                    let fresh = result.as_ref().is_ok_and(|page| page.sessions.is_empty());
                    self.finish_startup(fresh, cx);
                }
                match result {
                    Ok(mut page) => {
                        if !append {
                            self.rows.clear();
                        }
                        page.sessions.retain(|row| {
                            self.listed_chat(row)
                                && !self
                                    .rows
                                    .iter()
                                    .any(|existing| existing.session_id == row.session_id)
                        });
                        self.rows.extend(page.sessions);
                        self.pantheon_listed(cx);
                        self.cursor = page.next_cursor;
                        if !append {
                            self.probe_archived(cx);
                            self.read_auto_archive(cx);
                        }
                    }
                    Err(reason) => self.report_error(reason),
                }
            }
            Operation::History { append, revision } => {
                if self.history_revision != revision {
                    return;
                }
                self.history_loading = false;
                match reply.decode::<List>() {
                    Ok(mut page) => {
                        if !append {
                            self.history_rows.clear();
                        }
                        page.sessions.retain(|row| {
                            self.listed_chat(row)
                                && !self
                                    .history_rows
                                    .iter()
                                    .any(|existing| existing.session_id == row.session_id)
                        });
                        self.history_rows.extend(page.sessions);
                        self.history_cursor = page.next_cursor;
                    }
                    Err(reason) => self.history_error = Some(reason),
                }
            }
            Operation::Create(key) => {
                self.snapshot(key, reply.into_hydrated_snapshot(Create::NAME), true, cx)
            }
            Operation::Resume(key) => {
                hermes_desktop_gpui::kpi::mark("resume_reply", key);
                self.snapshot(key, reply.into_hydrated_snapshot(Resume::NAME), false, cx)
            }
            Operation::DeliverOutbox(key, id) => self.outbox_reply(key, &id, reply, cx),
            Operation::BusyInput {
                tile,
                session,
                text,
                queued,
                attachments,
            } => self.busy_input_written(tile, &session, text, queued, attachments, reply, cx),
            Operation::Transcribe(key) => self.transcribed(key, reply, cx),
            // Best effort, as in the CLI: the local cache already holds the prompt.
            Operation::PromptHistoryAdd => {}
            Operation::ReadStt => self.stt_read(reply),
            Operation::RetryTurn(key, request_id) => {
                self.retry_turn_reply(key, request_id, reply, cx)
            }
            Operation::VoiceDefault(writing) => self.live_default_reply(writing, reply, cx),
            Operation::PickStt(name) => self.stt_picked(name, reply, cx),
            Operation::MessageAction(pending) => self.message_action_reply(pending, reply, cx),
            Operation::MessageRewound(key, text, typed) => {
                self.message_rewound(key, text, typed, reply, cx)
            }
            Operation::Submit(key) => self.submitted(key, reply, cx),
            Operation::Slash(key, query) => self.slash_completed(key, query, reply, cx),
            Operation::SlashCatalog => self.slash_catalog_loaded(reply, cx),
            Operation::SkillDispatch { tile, text, typed } => {
                self.skill_dispatched(tile, text, typed, reply, cx)
            }
            Operation::Command { tile, text } => self.command_dispatched(tile, text, reply, cx),
            Operation::VoiceSubmit(key, call_id) => {
                self.voice_submitted(key, call_id, &reply);
                self.submitted(key, reply, cx);
            }
            Operation::VoiceSteer(key, call_id) => self.voice_steered(key, call_id, reply, cx),
            Operation::StageImage(key, id, continuation) => {
                self.attachment_staged(key, id, continuation, false, reply, cx)
            }
            Operation::MediaModes(key, model_key) => {
                self.media_modes_reply(key, model_key, reply, cx)
            }
            Operation::StageFile(key, id, continuation) => {
                self.attachment_staged(key, id, continuation, true, reply, cx)
            }
            Operation::Interrupt { tile, generation } => {
                // The receipt can arrive before the turn's terminal event. Keep the
                // pending control visible until the turn settles, or allow retry on refusal.
                if let Err(reason) = reply.decode::<Interrupt>()
                    && let Some(tile) = self
                        .tile_mut(tile)
                        .filter(|tile| tile.running && tile.generation == generation)
                {
                    tile.interrupting = false;
                    tile.notice = Some(if reason == "request failed" {
                        "Could not stop this turn. Try again.".into()
                    } else {
                        format!("Stop failed · {reason}")
                    });
                }
            }
            Operation::Answer(key, kind) => {
                if let Some(tile) = self.tile_mut(key) {
                    tile.answering = None;
                    let answer = match kind {
                        PromptKind::Approval => reply.decode::<Approve>(),
                        PromptKind::Clarify => reply.decode::<Clarify>(),
                    };
                    match answer {
                        Ok(answer) => {
                            tile.prompts
                                .retain(|prompt| prompt.prompt_id != answer.prompt_id);
                            tile.clarify
                                .update(cx, |editor, cx| editor.set_text(String::new(), cx));
                        }
                        Err(reason) => tile.notice = Some(reason),
                    }
                }
            }
            Operation::Inbox => {
                self.inbox_loading = false;
                match reply.decode::<Inbox>() {
                    Ok(page) => {
                        self.inbox = page.items;
                        self.unread = page.unread_count;
                        self.inbox_error = None;
                    }
                    Err(reason) => self.inbox_error = Some(reason),
                }
            }
            Operation::Read => match reply.decode::<ReadInbox>() {
                Ok(ack) => {
                    if let Some(item) = self
                        .inbox
                        .iter_mut()
                        .find(|item| item.session_id == ack.session_id)
                    {
                        if item.unread && !ack.unread {
                            self.unread = self.unread.saturating_sub(1);
                        }
                        item.unread = ack.unread;
                    }
                }
                Err(reason) => self.inbox_error = Some(reason),
            },
            Operation::Detach => {}
        }
    }

    fn describe(&mut self, reply: Reply, cx: &mut Context<Self>) {
        match reply.decode::<Describe>() {
            Ok(runtime)
                if self.identity.as_ref().is_some_and(|id| {
                    id.instance_id == runtime.instance_id && id.profile_id == runtime.profile_id
                }) =>
            {
                if !runtime.session_create.gui()
                    || !runtime
                        .capabilities
                        .iter()
                        .any(|cap| cap == "durable-admission-v1")
                {
                    self.disconnected(
                        "This gateway does not advertise the canonical GUI session policy.".into(),
                        cx,
                    );
                    return;
                }
                let catalog_owner = format!(
                    "{}\n{}",
                    self.launch
                        .remote
                        .as_ref()
                        .map(|remote| remote.base.as_str())
                        .unwrap_or("local"),
                    runtime.profile_id
                );
                self.models.bind_scope(catalog_owner);
                self.restore_workspace_state(cx);
                self.runtime = Some(runtime);
                self.mark_pantheon_supported();
                if let Some(status) = self.pending_setup.take() {
                    self.setup_ready(status, cx);
                } else if !self
                    .requests
                    .values()
                    .any(|operation| matches!(operation, Operation::Setup))
                {
                    self.call(Operation::Setup, SetupStatus {}, cx);
                }
            }
            Ok(_) => self.disconnected("Gateway identity changed during attachment".into(), cx),
            Err(reason) => self.disconnected(reason, cx),
        }
    }

    fn setup_ready(&mut self, status: Readiness, cx: &mut Context<Self>) {
        self.configured = status.provider_configured;
        if !self.configured {
            self.transition_boot(Boot::Setup);
        }
        // Sidebar rows go out first on the serial RPC lane so cold start reaches interactive
        // before slower background inventory calls (`projects.*`, `upstream.status`,
        // `profiles.list`, `plugins.manage`).
        self.refresh_list(false, cx);
        self.reconnect_routines(cx);
        if self.visible_page() == Some(crate::pages::Page::Results) {
            self.open_results(cx);
        }
        self.pantheon_connected(cx);
        self.refresh_upstream(cx);
        self.call(
            Operation::LandingProfile,
            Profiles {
                include_sessions: false,
            },
            cx,
        );
        self.bind_native(cx);
        self.refresh_inbox(cx);
        self.check_backend_update(false, cx);
        if self.configured {
            self.load_chrome_controls(cx);
        }
    }

    fn snapshot(
        &mut self,
        key: u64,
        result: Result<HydratedSnapshot, String>,
        created: bool,
        cx: &mut Context<Self>,
    ) {
        let replay_overflowed = self.refresh_after_snapshot.remove(&key);
        let hydrated = match result {
            Ok(hydrated) => hydrated,
            Err(reason) => {
                if self.voice.creating(key) {
                    self.end_voice(Some("Could not open this chat for voice."));
                }
                if let Some(tile) = self.tile_mut(key) {
                    tile.drop_preview();
                    tile.refreshing = false;
                    tile.creating = None;
                    if let Some(send) = &mut tile.optimistic {
                        send.fail(false);
                    }
                    tile.notice = Some(reason);
                }
                if !self.tabs.iter().any(|tile| tile.refreshing) {
                    self.held.clear();
                }
                return;
            }
        };
        let snapshot = &hydrated.snapshot;
        if let Some(profile) = &snapshot.info.profile_id
            && self
                .identity
                .as_ref()
                .is_none_or(|identity| &identity.profile_id != profile)
        {
            self.disconnected(
                "Gateway returned a session outside the attached profile".into(),
                cx,
            );
            return;
        }
        let sid = snapshot.session_id.clone();
        let subscription_id = snapshot.subscription_id.clone();
        let stored_session_id = snapshot.stored_session_id.clone();
        let destination = self.reuse_open_home(key, &stored_session_id, &sid);
        let created = created && destination == key;
        let key = destination;
        self.protect_home_outbox(key, &stored_session_id, cx);
        if created && let Some(tile) = self.tile_mut(key) {
            tile.create_pending = false;
        }
        let wrong_route = created
            && !(self.home_enabled() && self.home.saved.key == Some(key))
            && self
                .tabs
                .iter()
                .find(|t| t.key == key)
                .and_then(|t| t.draft_model.as_ref())
                .is_some_and(|c| {
                    !hermes_desktop_gpui::model_routing::seat_matches(
                        c,
                        snapshot.info.model.as_deref(),
                        snapshot.info.provider.as_deref(),
                    )
                });
        if wrong_route {
            // Never send the held input into a different route. Detach this
            // unused session and give the next create a new idempotency key.
            if let Some(tile) = self.tile_mut(key) {
                tile.creating = None;
                tile.refreshing = false;
                tile.create_id = Uuid::new_v4().to_string();
                tile.notice =
                    Some("The gateway opened a different route. Check the model and retry.".into());
                if let Some(send) = &mut tile.optimistic {
                    send.fail(false);
                }
                if let Some(entry) = tile.outbox.first_mut() {
                    entry.delivery = OutboxDelivery::Failed {
                        retry_on_attach: false,
                    };
                }
                tile.sync_list_tail();
            }
            self.call(
                Operation::Detach,
                Detach {
                    session_id: sid,
                    subscription_id,
                },
                cx,
            );
            if !self.tabs.iter().any(|tile| tile.refreshing) {
                self.held.clear();
            }
            self.schedule_save(cx);
            cx.notify();
            return;
        }
        // Reconcile an explicit picker choice if the chat changed while detached.
        if let Some(tile) = self.tile_mut(key).filter(|t| t.model_rollback.is_none()) {
            model_picker::reconcile_model_choice(
                &mut tile.draft_model,
                &mut tile.subscription_pinned,
                &snapshot.info,
            );
        }
        if let Some(tile) = self
            .tabs
            .iter()
            .find(|tile| tile.key == key && tile.model_rollback.is_none())
            && let Some(choice) = &tile.draft_model
        {
            if tile.subscription_pinned {
                self.models.pins.insert(stored_session_id.clone());
            } else {
                self.models.pins.remove(&stored_session_id);
            }
            self.models
                .selections
                .insert(stored_session_id.clone(), choice.clone());
        }
        let spoken = self.voice.spoken_lines(&stored_session_id).to_vec();
        let home = self.home.saved.owns(key);
        if let Some(tile) = self.tile_mut(key) {
            let first = (tile.messages.is_empty() || tile.preview)
                && tile.stream.is_empty()
                && tile.session.is_none();
            if tile.stored.as_deref() != Some(&stored_session_id) {
                tile.editing_message = None;
            }
            tile.selection.update(cx, |s, _| {
                if s.media_scope.as_deref() != Some(&stored_session_id) {
                    s.clear();
                    s.texts.clear();
                    s.media.clear();
                    s.media_scope = Some(stored_session_id.clone());
                }
            });
            tile.install(hydrated, home);
            tile.place_spoken(&spoken);
            if let Some(text) = tile
                .messages
                .iter()
                .rev()
                .find(|message| {
                    message.role == "user"
                        && !message
                            .display_kind
                            .as_deref()
                            .is_some_and(|kind| kind.starts_with("async_"))
                })
                .map(Message::text)
            {
                tile.draft.update(cx, |editor, _| {
                    if editor.last_sent.is_empty() {
                        editor.last_sent = text;
                    }
                });
            }
            if first && tile.is_updates() {
                tile.list.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.),
                });
            }
        } else {
            self.call(
                Operation::Detach,
                Detach {
                    session_id: sid,
                    subscription_id,
                },
                cx,
            );
            return;
        }
        self.home_snapshot(key, &stored_session_id);
        self.voice_attached(key, cx);
        self.read_media_modes(key, cx);
        if created
            && self
                .tile_ref(key)
                .is_some_and(|tile| tile.creating.is_none())
        {
            self.stage_attachment(key, None, cx);
        }
        self.refresh_status_stack(key, cx);
        self.schedule_save(cx);
        let held = std::mem::take(&mut self.held);
        let other_refresh_pending = self.tabs.iter().any(|tile| tile.refreshing);
        for event in held {
            if event.session_id.as_deref() == Some(&sid) {
                if !replay_overflowed {
                    self.event(event, None, cx);
                }
            } else if other_refresh_pending {
                self.held.push_back(event);
            }
        }
        self.finish_voice_task(key, true);
        if replay_overflowed {
            self.resume(key, cx);
        }
        self.drain_outbox(key, false, cx);
        if created
            && let Some((text, typed)) = self.tile_mut(key).and_then(|tile| tile.creating.take())
            && self.boot == Boot::Ready
        {
            self.submit_text(key, text, typed, cx);
        }
        if !self.tabs.iter().any(|tile| tile.refreshing) {
            self.held.clear();
        }
    }

    fn submitted(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        self.schedule_save(cx);
        let refused = reply.declined_before_admission();
        let owner = self
            .identity
            .as_ref()
            .map(|identity| identity.profile_id.clone());
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.submission.pending().is_none() {
            return;
        }
        let (sent, completed) = match tile.transition_submission(Submission::Idle) {
            Submission::AwaitingReceipt(sent) => (sent, false),
            Submission::CompletedBeforeReceipt(sent) => (sent, true),
            _ => unreachable!("checked pending submission"),
        };
        let result = reply.decode::<Submit>();
        match result {
            Ok(SubmitReply::Admission(ack))
                if tile.session.as_ref().is_some_and(|snapshot| {
                    ack.target.profile_id == owner.as_deref().unwrap_or_default()
                        && ack.target.session_id == snapshot.session_id
                        && ack.authority_epoch == snapshot.authority_epoch
                        && matches!(
                            ack.status.as_str(),
                            "started" | "queued" | "terminal" | "unknown"
                        )
                }) =>
            {
                // The terminal event can beat its admission receipt.
                let already_reconciled =
                    tile.optimistic.as_ref().is_some_and(|send| !send.visible());
                if let Some(send) = &mut tile.optimistic {
                    send.acknowledge();
                }
                let spoken = sent.voice_input.is_some();
                if !spoken {
                    // Only an admitted typed send earns the Send key's release cue.
                    if ack.status != "unknown" {
                        tile.send_count += 1;
                        tile.send_accepted = Some(Instant::now());
                    }
                    tile.images.clear();
                }
                if !completed && !already_reconciled {
                    tile.push_message(Message::plain("user", sent.text));
                    tile.animated_from = tile.messages.len();
                    tile.flush_transcript_activity();
                }
                if tile.sequence <= sent.sequence {
                    tile.running = ack.status == "started";
                    if let Some(generation) = ack.execution_generation {
                        tile.generation = generation;
                    }
                }
                if (completed || spoken && ack.status == "terminal")
                    && !self.closing.iter().any(|tile| tile.key == key)
                {
                    self.resume(key, cx);
                }
            }
            Ok(SubmitReply::VoiceStopped {
                voice_stopped: true,
            }) => {
                if let Some(send) = &mut tile.optimistic {
                    send.acknowledge();
                }
                tile.notice = Some("The voice turn stopped".into());
            }
            other => {
                tile.notice = Some(if refused {
                    other.err().unwrap_or_else(|| "Request refused".into())
                } else if tile.optimistic.is_some() {
                    "Delivery could not be confirmed. You can retry safely.".into()
                } else {
                    "Submission outcome is unknown. Check the conversation before sending again."
                        .into()
                });
                tile.transition_submission(Submission::Recovery(Recovery {
                    text: sent.text,
                    uncertain: !refused,
                }));
                if let Some(send) = &mut tile.optimistic {
                    send.fail(!refused);
                }
            }
        }
    }

    fn event(&mut self, event: Event, observed_at: Option<Instant>, cx: &mut Context<Self>) {
        if event.kind == "gateway.ready" {
            self.gateway_features =
                serde_json::from_value(event.payload["features"].clone()).unwrap_or_default();
            if self.boot == Boot::Ready {
                self.read_active_chats(cx);
                self.reconnect_routines(cx);
                self.attention_connected(cx);
            }
            cx.notify();
            return;
        }
        if event.kind == "routines.needs_you" {
            self.routine_attention(event, cx);
            return;
        }
        if event.kind == "display.lease" {
            if let Ok(event) = serde_json::from_value(event.payload) {
                self.screen_lease_event(event, cx);
            }
            return;
        }
        if event.kind == "upstream.changed" {
            self.refresh_upstream(cx);
            return;
        }
        if self.attention_event(&event, cx) || self.shared_row_event(&event, cx) {
            return;
        }
        let Some(sid) = event.session_id.as_deref() else {
            return;
        };
        let Some(key) = self
            .tabs
            .iter()
            .find(|tile| {
                tile.session
                    .as_ref()
                    .is_some_and(|session| session.session_id == sid)
            })
            .map(|tile| tile.key)
        else {
            if self.tabs.iter().any(|tile| tile.refreshing) {
                self.hold(event);
            }
            return;
        };
        let tile_hidden = self.fullscreen.is_some_and(|fs| fs != key);
        let voice_active = self.voice.has_call(key);
        let home = self.home.saved.owns(key);
        let manager = self.boards.open && self.is_manager_tile(key);
        let tile = self.tile_mut(key).expect("located tile");
        if tile.refreshing {
            self.hold(event);
            return;
        }
        let session = tile.session.as_ref().expect("attached session");
        if event.kind == "session.replay_gap"
            || event.kind == "session.reclaimed"
            || event
                .replay_epoch
                .as_ref()
                .is_some_and(|epoch| epoch != &session.replay_epoch)
            || event
                .authority_epoch
                .is_some_and(|epoch| epoch != session.authority_epoch)
        {
            self.resume(key, cx);
            return;
        }
        if let Some(seq) = event.seq.filter(|_| event.replay_epoch.is_some()) {
            if seq <= tile.sequence {
                return;
            }
            if seq != tile.sequence + 1 {
                self.resume(key, cx);
                return;
            }
            tile.sequence = seq;
        }
        if home && hermes_desktop_gpui::transcript::home_activity_noise(&event.kind) {
            return;
        }
        // The open project's board changed (`project-manager-v1`): read it now.
        if event.kind == "session.updated"
            && event.payload["threads_changed"].as_bool() == Some(true)
            && manager
        {
            self.manager_threads_changed(key, cx);
            return;
        }
        // What Oracle's overview shows changed (`home-overview-v1`).
        if event.kind == "session.updated"
            && event.payload["overview_changed"].as_bool() == Some(true)
            && home
        {
            self.overview_changed(cx);
            // Announced together with a transcript change: read the conversation too.
            if event.payload["transcript_changed"].as_bool() == Some(true) {
                self.resume(key, cx);
            }
            return;
        }
        if event.kind == "message.reaction" {
            self.apply_reaction(key, &event.payload);
            cx.notify();
            return;
        }
        if event.kind == "session.updated"
            && event
                .payload
                .get("transcript_changed")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        {
            self.resume(key, cx);
            return;
        }
        // A Thrall stalled or recovered: no transcript row changed, so only
        // the roster (`subagent.list` `thralls`) needs a fresh read.
        if event.kind == "session.updated"
            && event
                .payload
                .get("thralls_changed")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        {
            self.refresh_status_stack(key, cx);
            return;
        }
        if matches!(event.kind.as_str(), "session.updated" | "prompt.enhanced") {
            self.pantheon_event(key, &event.kind, event.payload.clone(), cx);
            return;
        }
        // Children, processes and the session's goal outlive parent turns. Ownership/replay fences
        // above still apply, but a parent starting another execution must not drop their events.
        if matches!(
            event.kind.as_str(),
            "subagent.spawn_requested"
                | "subagent.start"
                | "subagent.progress"
                | "subagent.thinking"
                | "subagent.tool"
                | "subagent.complete"
                | "agent.terminal.output"
                | "terminal.close"
                | "session.control.update"
        ) {
            tile.activity_event(&event.kind, &event.payload);
            if matches!(event.kind.as_str(), "subagent.complete" | "terminal.close") {
                self.refresh_status_stack(key, cx);
            }
            return;
        }
        let event_generation = event.generation();
        if let Some(generation) = event_generation {
            if generation < tile.generation {
                return;
            }
            if generation > tile.generation {
                tile.finish_reasoning();
                tile.generation = generation;
                tile.interrupting = false;
                tile.turn_clock = TurnClock::default();
                tile.flush_completing();
                tile.clear_stream();
                tile.prompts.clear();
                tile.tool = None;
            }
        }
        // The canonical gateway publishes both the instant and refined title via
        // session.info. Apply only after the replay and generation fences above.
        if matches!(event.kind.as_str(), "session.info" | "session.title")
            && let Some(title) = event.text("title").map(str::trim).filter(|s| !s.is_empty())
            && let Some(stored) = tile.stored.clone()
            && tile.session.as_ref().and_then(|s| s.info.title.as_deref()) != Some(title)
        {
            tile.title = title.to_owned();
            if let Some(session) = &mut tile.session {
                session.info.title = Some(title.to_owned());
            }
            for row in self.rows.iter_mut().chain(self.history_rows.iter_mut()) {
                if row.session_id == stored || row.resolved_id.as_deref() == Some(&stored) {
                    row.title = title.to_owned();
                }
            }
            self.rows_etag = None;
            self.refresh_list(false, cx);
            self.schedule_save(cx);
        }
        let tile = self.tile_mut(key).expect("located tile");
        let voice_text =
            (event.kind == "message.complete" && voice_active).then(|| tile.stream.clone());
        self.voice_event(key, &event, voice_text);
        // Another client's prompt started this turn: its bubble goes in before the reply (user-echo-v1).
        let echoed = if event.kind == "message.start" {
            let awaiting_own = self.tile_ref(key).is_some_and(|tile| {
                tile.submission.pending().is_some()
                    || tile.optimistic.as_ref().is_some_and(|send| send.visible())
            });
            hermes_desktop_gpui::user_echo::echoed_message(
                &event.payload,
                &self.own_inputs,
                awaiting_own,
            )
        } else {
            None
        };
        if matches!(event.kind.as_str(), "message.start" | "message.complete") {
            self.observe_turn_edge(key, &event);
            self.next_prompt_turn_edge(key, &event, cx);
        }
        let can_retry_turn = self.gateway_features.contains("retry_with");
        let tile = self.tile_mut(key).expect("located tile");
        // Only events fenced to an execution can contribute a live elapsed time.
        let observation = event_generation.zip(observed_at);
        if matches!(event.kind.as_str(), "tool.start" | "tool.generating") {
            tile.finish_reasoning();
        }
        tile.activity_event(&event.kind, &event.payload);
        if matches!(
            event.kind.as_str(),
            "tool.progress" | "tool.output" | "tool.delta"
        ) {
            if tile.submission.pending().is_some() {
                tile.live_activity
                    .deferred_tools
                    .push((event.kind.clone(), event.payload.clone()));
            } else {
                tile.tool_output(&event.payload);
            }
        }
        match event.kind.as_str() {
            "message.start" => {
                tile.turn_retry = None;
                if let Submission::AwaitingReceipt(sent) = &mut tile.submission
                    && sent
                        .voice_input
                        .as_deref()
                        .is_some_and(|id| event.text("submission_id") == Some(id))
                {
                    sent.voice_generation = event_generation;
                }
                tile.flush_completing();
                tile.reveal.reset();
                if let Some(message) = echoed {
                    tile.push_message(message);
                }
                if let Some(kind) = event.text("display_kind").filter(|kind| *kind != "hidden") {
                    let mut notice = Message::plain(
                        "system",
                        event
                            .text("text")
                            .or_else(|| event.text("display_text"))
                            .unwrap_or("")
                            .to_owned(),
                    );
                    notice.display_kind = Some(kind.into());
                    notice.display_metadata =
                        serde_json::json!({"display_text": event.text("display_text")});
                    if hermes_desktop_gpui::activity_state::machine_notice(&notice)
                        && !(home
                            && (kind == "auto_continue"
                                || event.text("notification_category") == Some("diagnostic")))
                    {
                        tile.push_message(notice);
                    }
                }
                tile.running = true;
                tile.sync_activity_projection();
                tile.turn_clock.start(observation);
            }
            "reasoning.delta" | "reasoning.available" => {
                if let Some(text) = event
                    .text("text")
                    .or_else(|| event.text("thinking"))
                    .or_else(|| event.text("reasoning"))
                {
                    if tile.submission.pending().is_some() {
                        tile.live_activity
                            .deferred_tools
                            .push((event.kind.clone(), event.payload.clone()));
                    } else {
                        tile.reasoning_delta(text, event.kind == "reasoning.available");
                    }
                }
            }
            "message.delta" => {
                tile.finish_reasoning();
                if let Some(text) = event.text("text") {
                    if push_stream_delta(
                        &mut tile.stream,
                        &mut tile.stream_utf16,
                        event.payload["offset"].as_u64(),
                        text,
                    ) {
                        if tile_hidden || tile.is_scrolled_up() {
                            tile.reveal.skip_to_end(&tile.stream);
                        }
                        tile.mark_stream_changed();
                    }
                } else if event
                    .payload
                    .get("text")
                    .is_some_and(serde_json::Value::is_null)
                {
                    tile.clear_stream();
                }
            }
            "message.interim" => {
                tile.finish_reasoning();
                tile.flush_completing();
                if let Some(text) = event.text("text") {
                    tile.push_message(Message::plain("assistant", text.to_owned()));
                }
                tile.clear_stream();
            }
            "message.complete" => {
                tile.finish_reasoning();
                let completed = event.text("status") == Some("complete")
                    && event.payload["paused"].as_bool() != Some(true)
                    && !tile.interrupting;
                let duration = tile.turn_clock.finish(observation, completed);
                tile.running = false;
                tile.sync_activity_projection();
                tile.tool = None;
                tile.prompts.clear();
                tile.interrupting = false;
                // Keep the user row ahead of a completion that arrived before admission receipt.
                if let Submission::AwaitingReceipt(sent) = &tile.submission
                    && sent.voice_input.as_deref().is_none_or(|id| {
                        sent.voice_generation
                            .zip(event_generation)
                            .is_some_and(|(expected, actual)| expected == actual)
                            || event.payload["persisted_turn"]["submission_id"].as_str() == Some(id)
                    })
                {
                    let sent = sent.clone();
                    tile.push_message(Message::plain("user", sent.text.clone()));
                    let spoken = sent.voice_input.is_some();
                    tile.transition_submission(Submission::CompletedBeforeReceipt(sent));
                    if let Some(send) = &mut tile.optimistic {
                        send.acknowledge();
                    }
                    if !spoken {
                        tile.images.clear();
                    }
                    tile.animated_from = tile.messages.len();
                    tile.flush_transcript_activity();
                }
                let detached_stream = tile
                    .is_scrolled_up()
                    .then(|| tile.list.logical_scroll_top())
                    .filter(|position| {
                        matches!(
                            tile.thread_item_at(position.item_ix),
                            Some(ThreadItem::Stream)
                        )
                    });
                let text = event
                    .text("text")
                    .filter(|text| !text.is_empty())
                    .unwrap_or(&tile.stream)
                    .to_owned();
                let thinking_duration_s = tile
                    .messages
                    .iter()
                    .rev()
                    .take_while(|message| message.role != "user")
                    .filter_map(|message| message.thinking_duration_s)
                    .sum::<u64>();
                let failure = tile.turn_failure(&event, can_retry_turn);
                let final_message = (failure.is_none() && !text.is_empty())
                    .then(|| {
                        let mut message = Message::plain("assistant", text.clone());
                        message.row_id = event.payload["persisted_turn"]["final_assistant_row_id"]
                            .as_u64()
                            .filter(|&id| id > 0);
                        message.duration_s = duration;
                        message.thinking_duration_s =
                            (thinking_duration_s > 0).then_some(thinking_duration_s);
                        message
                    })
                    .or(failure);
                let should_drain = !tile_hidden
                    && !tile.is_scrolled_up()
                    && !tile.stream.is_empty()
                    && !tile.reveal.done(&tile.stream)
                    && final_message
                        .as_ref()
                        .is_some_and(|message| message.display_kind.is_none());
                if should_drain {
                    if tile.stream != text {
                        tile.stream_utf16 = text.encode_utf16().count();
                        tile.stream = text;
                        tile.mark_stream_changed();
                    }
                    tile.completing = final_message;
                    tile.resume_after_reveal = tile.submission.pending().is_none();
                } else {
                    let settled_index = final_message.as_ref().map(|_| tile.list_tail.prefix_len());
                    if let Some(message) = final_message {
                        tile.push_message(message);
                    }
                    tile.clear_stream();
                    // The durable row replaces the stream at the same reading offset.
                    // Inserting it first moves ListState's old stream anchor past it.
                    if let Some((mut position, index)) = detached_stream.zip(settled_index) {
                        tile.sync_list_tail();
                        position.item_ix = index;
                        tile.list.scroll_to(position);
                    }
                }
                // The owner may emit the final text before the submission response.
                // Process its already-committed display snapshot after that reply.
                if !should_drain && tile.submission.pending().is_none() {
                    self.resume(key, cx);
                }
                self.refresh_list(false, cx);
            }
            "session.info" => {
                tile.apply_model_info(&event);
                if let Some(value) = event.payload["canonical_bot_chat"].as_bool() {
                    tile.canonical_bot_chat = value;
                }
                if let Some(running) = event.payload["running"].as_bool() {
                    tile.running = running;
                    if !running {
                        tile.interrupting = false;
                    }
                }
                if let Ok(pending) = serde_json::from_value(event.payload["pending"].clone()) {
                    tile.pending = pending;
                }
            }
            "tool.generating" | "tool.start" => {
                tile.tool = event
                    .text("tool")
                    .or_else(|| event.text("name"))
                    .map(str::to_owned);
            }
            "tool.complete" => {
                tile.tool = None;
                if key == self.active {
                    self.refresh_right_sidebar(cx);
                }
            }
            "approval.request" | "clarify.request" => {
                if let Ok(prompt) = serde_json::from_value::<PendingPrompt>(event.payload) {
                    tile.prompts
                        .retain(|other| other.prompt_id != prompt.prompt_id);
                    tile.prompts.push(prompt);
                }
            }
            "approval.settled" | "clarify.settled" => {
                if let Some(prompt_id) = event.text("prompt_id") {
                    tile.prompts.retain(|prompt| prompt.prompt_id != prompt_id);
                }
            }
            _ => {}
        }
        if matches!(
            event.kind.as_str(),
            "agent.terminal.output"
                | "terminal.close"
                | "subagent.roster"
                | "subagent.start"
                | "subagent.complete"
        ) {
            self.refresh_status_stack(key, cx);
        }
        if event.kind == "subagent.start" {
            self.poll_child_session(key, cx);
        }
        if event.kind == "session.info" {
            self.read_media_modes(key, cx);
        }
    }

    fn hold(&mut self, event: Event) {
        if self.held.len() < 256 {
            self.held.push_back(event);
        } else {
            // A fresh snapshot from the owner repairs the gap without cycling the socket.
            self.refresh_after_snapshot.extend(
                self.tabs
                    .iter()
                    .filter(|tile| {
                        tile.refreshing
                            && tile.session.as_ref().is_none_or(|session| {
                                event.session_id.as_deref() == Some(&session.session_id)
                            })
                    })
                    .map(|tile| tile.key),
            );
        }
    }

    pub fn tile(&self) -> &Tile {
        self.tabs
            .iter()
            .find(|tile| tile.key == self.active)
            .expect("active tile")
    }

    pub(crate) fn tile_mut(&mut self, key: u64) -> Option<&mut Tile> {
        self.tabs
            .iter_mut()
            .chain(self.closing.iter_mut())
            .find(|tile| tile.key == key)
    }

    pub(crate) fn tile_ref(&self, key: u64) -> Option<&Tile> {
        self.tabs
            .iter()
            .chain(self.closing.iter())
            .find(|tile| tile.key == key)
    }

    fn finish_startup(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let discovery_fixture = !matches!(self.launch.mode, Mode::Fixture { first_run: false });
        if fresh && discovery_fixture && !self.welcome_seen && !self.opened_chat {
            self.transition_boot(Boot::Welcome);
            self.newcomer = true;
            self.discovery_step = Default::default();
        } else {
            self.transition_boot(Boot::Ready);
            self.opened_chat = true;
            self.reconnect_attempts = 0;
            self.read_active_chats(cx);
            self.default_home(cx);
            let keys = self
                .tabs
                .iter()
                .map(|tile| (tile.key, tile.stored.is_some()))
                .collect::<Vec<_>>();
            for (key, stored) in keys {
                if stored || self.home.saved.key == Some(key) {
                    self.resume(key, cx);
                } else {
                    self.drain_outbox(key, false, cx);
                }
            }
        }
    }

    pub fn close_welcome(&mut self, cx: &mut Context<Self>) {
        self.transition_boot(Boot::Ready);
        self.opened_chat = true;
        self.welcome_seen = true;
        self.welcome_place = None;
        self.focus_on_landing = self.current_overlay().is_none();
        self.read_active_chats(cx);
        self.default_home(cx);
        self.resume_active(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    fn poll_activity(&self, generation: u64, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |app, cx| {
            let mut ticks: u32 = 0;
            loop {
                executor.timer(Duration::from_secs(3)).await;
                ticks = ticks.wrapping_add(1);
                let result = app.update(cx, |app, cx| {
                    if app.connection != generation {
                        return false;
                    }
                    if app.boot == Boot::Ready {
                        app.refresh_activity(cx);
                        if ticks % 10 == 0 {
                            app.refresh_home_roster(cx);
                        }
                        app.routine_poll(cx);
                        app.results_poll(cx);
                        app.board_poll(cx);
                        if !matches!(app.launch.mode, Mode::Fixture { .. }) {
                            app.check_backend_update(false, cx);
                        }
                        cx.notify();
                    }
                    true
                });
                if !matches!(result, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn compact_wire_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|cap| cap == COMPACT_WIRE_CAPABILITY)
        })
    }

    pub(crate) fn compact_wire_v2_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|cap| cap == COMPACT_WIRE_V2_CAPABILITY)
        })
    }

    fn refresh_activity(&mut self, cx: &mut Context<Self>) {
        let session_ids: Vec<_> = self
            .tabs
            .iter()
            .filter_map(|tile| {
                tile.session
                    .as_ref()
                    .map(|session| session.session_id.clone())
            })
            .collect();
        self.activity.retain(|id, _| session_ids.contains(id));
        if self.compact_wire_v2_supported() {
            if !self
                .requests
                .values()
                .any(|operation| matches!(operation, Operation::PollActivity))
            {
                let mut git_paths = Vec::new();
                for tile in &self.tabs {
                    if self.fullscreen.is_some_and(|key| key != tile.key) {
                        continue;
                    }
                    if tile.session.is_some()
                        && !tile.refreshing
                        && let Some(cwd) = &tile.cwd
                        && !git_paths.contains(cwd)
                    {
                        git_paths.push(cwd.clone());
                    }
                }
                let current_session_id = self
                    .tile_ref(self.active)
                    .and_then(|tile| tile.session.as_ref())
                    .map(|snap| snap.session_id.clone());
                self.call(
                    Operation::PollActivity,
                    PollActivity {
                        session_ids,
                        git_paths,
                        include_active_list: true,
                        current_session_id,
                        if_none_match: Some(self.poll_activity_etag.clone().unwrap_or_default()),
                    },
                    cx,
                );
            }
            return;
        }
        let visible_keys: Vec<_> = self
            .tabs
            .iter()
            .filter(|tile| self.fullscreen.is_none_or(|key| key == tile.key))
            .map(|tile| tile.key)
            .collect();
        for key in visible_keys {
            self.refresh_status_stack(key, cx);
            self.poll_child_session(key, cx);
        }
        for session_id in session_ids {
            if !self
                .requests
                .values()
                .any(|operation| matches!(operation, Operation::Activity(id) if id == &session_id))
            {
                self.call(
                    Operation::Activity(session_id.clone()),
                    ReadActivity { session_id },
                    cx,
                );
            }
        }
        if !self
            .requests
            .values()
            .any(|operation| matches!(operation, Operation::ActiveList))
        {
            // Every tick, as before: an unchanged list answers `not_modified` in a few bytes.
            let if_none_match = self
                .compact_wire_supported()
                .then(|| self.active_list_etag.clone().unwrap_or_default());
            self.call(Operation::ActiveList, ReadActiveList { if_none_match }, cx);
        }
    }

    pub fn refresh_list(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.listing {
            return;
        }
        let cursor = if append { self.cursor.clone() } else { None };
        let compact = self.compact_wire_supported();
        let if_none_match = (!append && compact)
            .then(|| self.rows_etag.as_ref().map(|(etag, ..)| etag.clone()))
            .flatten();
        self.listing = self.call(
            Operation::List(append),
            List {
                scope: "stored",
                picker: true,
                chats_only: true,
                limit: 80,
                cursor,
                query: None,
                compact,
                if_none_match,
            },
            cx,
        );
    }

    pub fn search_history(&mut self, append: bool, cx: &mut Context<Self>) {
        let query = if append {
            None
        } else {
            let editor = self.search.read(cx);
            if editor.is_composing() {
                return;
            }
            Some(editor.text.trim().chars().take(200).collect())
        };
        self.run_history_search(query, append, cx);
    }

    /// One stored-chat search on the gateway: History's and the sidebar's share it (and its
    /// rows), so a result is the same row wherever it shows. `None` with `append` loads more.
    pub(crate) fn run_history_search(
        &mut self,
        query: Option<String>,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        self.search_history_inner(query, append, cx)
    }

    fn search_history_inner(
        &mut self,
        query: Option<String>,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        if self.runtime.is_none() {
            return;
        }
        let query = match query {
            Some(query) if !append => query,
            _ => self.history_query.clone(),
        };
        if self.history_loading && query == self.history_query {
            return;
        }
        self.history_error = None;
        self.history_query = query.clone();
        self.history_revision += 1;
        if !append {
            self.history_cursor = None;
            self.history_rows.clear();
        }
        self.history_loading = self.call(
            Operation::History {
                append,
                revision: self.history_revision,
            },
            List {
                scope: "stored",
                picker: true,
                chats_only: true,
                limit: 80,
                cursor: self.history_cursor.clone(),
                query: (!query.is_empty()).then_some(query),
                compact: self.compact_wire_supported(),
                if_none_match: None,
            },
            cx,
        );
        cx.notify();
    }

    pub fn refresh_inbox(&mut self, cx: &mut Context<Self>) {
        if self.inbox_loading || self.runtime.is_none() {
            return;
        }
        self.inbox_error = None;
        self.inbox_loading = self.call(Operation::Inbox, Inbox { limit: 30 }, cx);
    }

    pub fn read_inbox(&mut self, session_id: String, cx: &mut Context<Self>) {
        self.call(
            Operation::Read,
            ReadInbox {
                session_id,
                read: true,
            },
            cx,
        );
    }

    /// The layout already holds eight chats: say so in the active chat's header
    /// (not the error log, and not the composer, which a full layout squeezes
    /// out of view) instead of doing nothing.
    pub(crate) fn layout_full(&mut self, cx: &mut Context<Self>) -> bool {
        if self.layout_count() < 8 {
            return false;
        }
        self.layout_full_notice = Some(self.active);
        cx.notify();
        true
    }

    /// New chat reuses a blank, never-saved tile already in the layout rather
    /// than stacking empty panes; Ctrl+Alt+Enter (`new_tile`) always splits.
    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let blank = self
            .tabs
            .iter()
            .filter(|tile| tile.stored.is_none() && tile.session.is_none())
            .filter(|tile| !self.is_board_tile(tile.key))
            .filter(|tile| self.is_blank_tile(tile, cx))
            // Prefer the tile the user is already looking at.
            .max_by_key(|tile| tile.key == self.active)
            .map(|tile| tile.key);
        if let Some(key) = blank {
            self.select(key, window, cx);
            self.focus_draft(window, cx);
            return;
        }
        self.new_tile(window, cx);
    }

    pub fn new_tile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        if self.layout_full(cx) {
            return;
        }
        let key = self.blank_tile(cx);
        self.schedule_save(cx);
        self.select(key, window, cx);
        self.focus_draft(window, cx);
    }

    fn blank_tile(&mut self, cx: &mut Context<Self>) -> u64 {
        self.next_tile += 1;
        let tile = Tile::new(self.next_tile, cx);
        Self::watch_draft(&tile.draft, cx);
        self.tabs.push(tile);
        self.next_tile
    }

    pub fn select(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        // Going to a chat of the workspace puts the board away first.
        if self.board_open() && !self.is_board_tile(key) && self.boards.shown != Some(key) {
            self.close_board(window, cx);
        }
        // Going anywhere but Oracle puts the thread in Oracle's pane away.
        if !self.board_open() && self.home.saved.key != Some(key) {
            self.release_oracle_thread(cx);
        }
        self.focus.focus(window);
        self.select_key(key, cx);
    }

    fn select_key(&mut self, key: u64, cx: &mut Context<Self>) {
        if !self.board_open() {
            self.claim_retired_tile(key);
        }
        if self.active != key && self.tabs.iter().any(|tile| tile.key == key) {
            self.activity_open = None;
            self.end_voice(None);
            let mut to_resume = Vec::new();
            for tile in &mut self.tabs {
                if tile.key != key && self.fullscreen.is_some() {
                    tile.skip_reveal();
                    if tile.take_deferred_resume() {
                        to_resume.push(tile.key);
                    }
                }
            }
            for tile_key in to_resume {
                self.resume(tile_key, cx);
            }
            self.route_back.push(self.active);
            self.route_forward.clear();
            self.active = key;
            if self.fullscreen.is_some() && !self.is_board_tile(key) {
                self.fullscreen = Some(key);
            }
        }
        self.transition_overlay(OverlayAction::Reset);
        self.return_focus = None;
        self.schedule_save(cx);
        self.resume_active(cx);
        self.refresh_right_sidebar(cx);
        cx.notify();
    }

    pub fn navigate(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_overlay().is_some() {
            self.dismiss(window, cx);
            return;
        }
        self.activity_open = None;
        if !forward && self.tile().child_session.is_some() {
            self.close_child_session(self.active, window, cx);
            return;
        }
        let (from, to) = if forward {
            (&mut self.route_forward, &mut self.route_back)
        } else {
            (&mut self.route_back, &mut self.route_forward)
        };
        if let Some(key) = from.pop() {
            to.push(self.active);
            self.end_voice(None);
            self.active = key;
            self.schedule_save(cx);
            self.focus.focus(window);
            self.resume_active(cx);
            cx.notify();
        }
    }

    /// Only discard a sole, fully known empty layout session. A stored id without
    /// a hydrated snapshot is unknown history, even when its current view is empty.
    pub(super) fn navigation_replacement(&self, cx: &App) -> Option<u64> {
        let tile = self
            .tabs
            .iter()
            .find(|tile| !self.is_board_tile(tile.key))?;
        (self.layout_count() == 1 && self.is_blank_tile(tile, cx)).then_some(tile.key)
    }

    /// A layout tile holding no user work at all: nothing typed, attached,
    /// sent, running, loading or known in its history.
    fn is_blank_tile(&self, tile: &Tile, cx: &App) -> bool {
        let state = hermes_desktop_gpui::workspace_lifecycle::EmptyNavigationTab {
            draft: &tile.draft.read(cx).text,
            messages: tile.messages.len(),
            history_empty: tile
                .session
                .as_ref()
                .map_or(tile.stored.is_none(), |snapshot| {
                    snapshot.messages.is_empty()
                        && snapshot.display_messages.as_ref().is_none_or(Vec::is_empty)
                        && snapshot.message_count.is_none_or(|count| count == 0)
                        && !snapshot.running
                        && snapshot.stream_text.as_ref().is_none_or(String::is_empty)
                        && snapshot.pending.is_empty()
                        && snapshot.prompts.is_empty()
                }),
            attachments: !tile.images.is_empty() || tile.staging || tile.picking_attachments,
            submission: &tile.submission,
            outbox: !tile.outbox.is_empty(),
            running: tile.running,
            loading: tile.refreshing || tile.preview,
            other_work: tile.create_pending
                || tile.creating.is_some()
                || tile.routing
                || tile.routing_outbox.is_some()
                || tile.optimistic.is_some()
                || !tile.pending.is_empty()
                || !tile.prompts.is_empty()
                || !tile.stream.is_empty()
                || tile.completing.is_some()
                || tile.resume_after_reveal
                || tile.busy_input
                || tile.recorder.is_some()
                || tile.transcribing
                || tile.interrupting
                || tile.answering.is_some()
                || !tile.clarify.read(cx).text.is_empty()
                || self.voice.has_call(tile.key)
                || self.is_home(tile)
                || tile.canonical_bot_chat
                || tile.is_updates(),
        };
        state.replaceable(1)
    }

    pub(super) fn select_navigation(
        &mut self,
        key: u64,
        replacement: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Build/restore the destination before closing the placeholder: close's
        // normal detach, Home bookkeeping and route cleanup then stay authoritative.
        if let Some(old) = replacement.filter(|old| *old != key) {
            // A panel can be showing the workspace placeholder. Close that view
            // before close_tile, otherwise it closes only the panel, not the tab.
            self.close_board(window, cx);
            let fullscreen = self.fullscreen == Some(old);
            self.close_tile(old, window, cx);
            if fullscreen {
                self.fullscreen = Some(key);
            }
        }
        self.select(key, window, cx);
    }

    pub fn open_stored(
        &mut self,
        id: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.boot != Boot::Ready {
            return;
        }
        // A chat opened from the sidebar opens in the workspace, not the board's panel.
        self.close_board(window, cx);
        // Never open a new session beyond the workspace restoration limit.
        if self.layout_count() >= 16
            && !self
                .tabs
                .iter()
                .any(|tile| !self.is_board_tile(tile.key) && tile.stored.as_deref() == Some(&id))
        {
            self.report_error("Close a tile to open another session.".into());
            cx.notify();
            return;
        }
        // Opening a board card's chat reads the card, as opening the card does.
        if self.boards.mark_session_read(&id) {
            self.schedule_save(cx);
        }
        self.active_chat_opened(&id, cx);
        let replacement = self.navigation_replacement(cx);
        let key = self.stored_tile(id, title, cx);
        self.select_navigation(key, replacement, window, cx);
    }

    fn stored_tile(&mut self, id: String, title: String, cx: &mut Context<Self>) -> u64 {
        self.tabs
            .iter()
            .find(|tile| tile.stored.as_deref() == Some(id.as_str()))
            .map(|tile| tile.key)
            .unwrap_or_else(|| {
                self.next_tile += 1;
                if let Some(index) = self
                    .parked_drafts
                    .iter()
                    .position(|draft| draft.stored.as_deref() == Some(&id))
                {
                    let saved = self.parked_drafts.remove(index);
                    let key = saved.key;
                    self.tabs.push(Self::restore_tile(saved, cx));
                    return key;
                }
                let mut tile = Tile::new(self.next_tile, cx);
                tile.title = title;
                tile.draft_model = self.models.selections.get(&id).cloned();
                tile.subscription_pinned = self.models.pins.contains(&id);
                if let Some(index) = self.closed_transcripts.iter().position(|c| c.stored == id) {
                    let closed = self.closed_transcripts.remove(index).expect("located");
                    tile.install_preview(closed);
                }
                tile.stored = Some(id);
                Self::watch_draft(&tile.draft, cx);
                self.tabs.push(tile);
                self.next_tile
            })
    }

    pub fn open_parked(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        if self.layout_full(cx) {
            return;
        }
        if let Some(index) = self.parked_drafts.iter().position(|draft| draft.key == key) {
            let saved = self.parked_drafts.remove(index);
            self.tabs.push(Self::restore_tile(saved, cx));
            self.select(key, window, cx);
            self.focus_draft(window, cx);
        }
    }

    pub fn close_tile(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.board_open() && (self.is_board_tile(key) || self.boards.shown == Some(key)) {
            // The board's panel shows this chat: closing it closes the panel.
            self.close_board_panel(window, cx);
            return;
        }
        if !self.board_open()
            && self.home.overview.thread.is_some()
            && self.boards.shown == Some(key)
        {
            // Oracle's pane shows this chat: closing it goes back to the overview.
            self.close_oracle_thread(window, cx);
            return;
        }
        let Some(index) = self.tabs.iter().position(|tile| tile.key == key) else {
            return;
        };
        if self.activity_open.is_some_and(|panel| panel.tile == key) {
            self.activity_open = None;
        }
        let tile = &self.tabs[index];
        // A send still on its way does not hold the tile open: the tile leaves
        // the layout now and finishes closing once the request settles.
        let in_flight = Self::in_flight(tile);
        if !in_flight && Self::needs_parking(tile, cx) && self.parked_drafts.len() >= 32 {
            self.tabs[index].notice =
                Some("Open or clear a saved draft before closing this tile".into());
            cx.notify();
            return;
        }
        if self.voice.has_call(key) {
            self.end_voice(None);
        }
        let tile = self.tabs.remove(index);
        self.remember_closed(&tile, in_flight, cx);
        // Closed here is closed on every client (the shared Active list).
        if let Some(id) = tile
            .session
            .as_ref()
            .map(|session| session.session_id.clone())
            .or_else(|| tile.stored.clone())
        {
            self.active_chat_closed(&id, cx);
        }
        // There is room again, so "8 chats open" is no longer true.
        self.layout_full_notice = None;
        if in_flight {
            self.closing.push(tile);
        } else {
            self.retire_tile(tile, cx);
        }
        if self.fullscreen == Some(key) {
            self.fullscreen = None;
        }
        self.schedule_save(cx);
        self.route_back.retain(|id| *id != key);
        self.route_forward.retain(|id| *id != key);
        if key == self.active {
            self.active = self.tabs[..index]
                .iter()
                .rev()
                .chain(&self.tabs[index..])
                .find(|tile| !self.is_board_tile(tile.key))
                .map(|tile| tile.key)
                .unwrap_or_else(|| self.blank_tile(cx));
            self.resume_active(cx);
            self.focus.focus(window);
        }
        cx.notify();
    }

    fn remember_closed(&mut self, tile: &Tile, in_flight: bool, cx: &gpui::App) {
        use hermes_desktop_gpui::closed_chats::ClosedChat;
        if tile.is_updates() {
            return;
        }
        let closed = match &tile.stored {
            Some(id) => ClosedChat::Stored {
                id: id.clone(),
                title: tile.title.clone(),
            },
            // An unsent new chat is reopenable only once it is parked.
            None if in_flight || Self::needs_parking(tile, cx) => ClosedChat::Draft(tile.key),
            None => return,
        };
        self.closed_chats.push(closed);
    }

    /// Ctrl+Shift+T: reopens the most recently closed chat that is not open.
    pub fn reopen_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use hermes_desktop_gpui::closed_chats::ClosedChat;
        if self.boot != Boot::Ready {
            return;
        }
        let tabs = &self.tabs;
        let parked = &self.parked_drafts;
        let Some(closed) = self.closed_chats.pop(|closed| match closed {
            ClosedChat::Stored { id, .. } => !tabs
                .iter()
                .any(|tile| tile.stored.as_deref() == Some(id.as_str())),
            ClosedChat::Draft(key) => parked.iter().any(|draft| draft.key == *key),
        }) else {
            return;
        };
        let opened = match &closed {
            ClosedChat::Stored { id, title } => {
                self.open_stored(id.clone(), title.clone(), window, cx);
                self.tabs
                    .iter()
                    .any(|tile| tile.stored.as_deref() == Some(id.as_str()))
            }
            ClosedChat::Draft(key) => {
                self.open_parked(*key, window, cx);
                self.tabs.iter().any(|tile| tile.key == *key)
            }
        };
        // A full layout refused it: keep it for the next try.
        if !opened {
            self.closed_chats.push(closed);
        }
    }

    fn in_flight(tile: &Tile) -> bool {
        tile.submission.pending().is_some()
            || tile.refreshing
            || tile
                .outbox
                .first()
                .is_some_and(|entry| entry.delivery == OutboxDelivery::Sending)
    }

    fn needs_parking(tile: &Tile, cx: &gpui::App) -> bool {
        tile.submission.recovery().is_some()
            || tile.optimistic.as_ref().is_some_and(|send| send.visible())
            || !tile.draft.read(cx).text.is_empty()
            || !tile.outbox.is_empty()
    }

    /// The rest of closing a tile once it is off the layout: unsent words are
    /// parked, the transcript is kept for a quick reopen, the stream detaches.
    fn retire_tile(&mut self, tile: Tile, cx: &mut Context<Self>) {
        if Self::needs_parking(&tile, cx) {
            self.parked_drafts.push(Self::draft_values(&tile, cx));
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
            self.closed_transcripts.truncate(CLOSED_TRANSCRIPTS);
        }
        if let Some((session_id, subscription_id)) = detach {
            self.call(
                Operation::Detach,
                Detach {
                    session_id,
                    subscription_id,
                },
                cx,
            );
        }
    }

    /// Finishes closing tiles whose send has settled. `all` retires every one
    /// (the connection is gone, so no reply is coming); a send whose outcome
    /// is unknown is parked as a draft that says so.
    fn finish_closing(&mut self, all: bool, cx: &mut Context<Self>) {
        let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.closing)
            .into_iter()
            .partition(|tile| all || !Self::in_flight(tile));
        self.closing = waiting;
        if done.is_empty() {
            return;
        }
        for tile in done {
            self.retire_tile(tile, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn resume_active(&mut self, cx: &mut Context<Self>) {
        if self.boot == Boot::Ready && self.tile().session.is_none() {
            self.resume(self.active, cx);
        }
    }

    pub(crate) fn resume(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.home_enabled() && self.home.saved.key == Some(key) {
            self.resolve_home(key, false, cx);
            return;
        }
        let compact = self.compact_wire_supported();
        let compact_v2 = self.compact_wire_v2_supported();
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.refreshing {
            return;
        }
        let Some(session_id) = tile.stored.clone() else {
            return;
        };
        tile.turn_clock = TurnClock::default();
        hermes_desktop_gpui::kpi::mark("resume_sent", &session_id);
        let (if_none_match, after_message_count, after_display_count, prefix_etag) =
            if compact_v2 && tile.transcript_etag.is_some() {
                (
                    tile.transcript_etag.clone(),
                    Some(tile.stored_message_count),
                    Some(tile.stored_display_count),
                    tile.prefix_etag.clone(),
                )
            } else {
                (None, None, None, None)
            };
        let accepted = self.call_hydrated(
            Operation::Resume(key),
            Resume {
                session_id,
                display_projection: true,
                omit_messages: false,
                display_only: compact,
                include_inventory: compact.then_some(false),
                if_none_match,
                after_message_count,
                after_display_count,
                prefix_etag,
                compact_artifacts: compact_v2,
            },
            cx,
        );
        if let Some(tile) = self.tile_mut(key) {
            tile.refreshing = accepted;
        }
    }

    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        self.resume_active(cx);
        cx.notify();
    }

    pub fn click_send(&mut self, cx: &mut Context<Self>) {
        if self.can_send() {
            self.send_tile(self.active, false, cx);
        }
        cx.notify();
    }

    pub fn send_clarification(&mut self, prompt_id: String, cx: &mut Context<Self>) {
        let editor = self.tile().clarify.read(cx);
        if !editor.is_composing() && !editor.text.trim().is_empty() {
            self.answer(prompt_id, editor.text.clone(), cx);
        }
    }

    pub fn can_send(&self) -> bool {
        self.can_send_tile(self.tile())
    }

    fn can_queue_offline(&self, tile: &Tile) -> bool {
        self.opened_chat
            && matches!(self.boot, Boot::Offline | Boot::Reconnecting)
            && self.current_overlay().is_none()
            && tile.creating.is_none()
    }

    pub fn can_send_tile(&self, tile: &Tile) -> bool {
        if tile.model_confirm.is_some()
            || tile.model_rollback.is_some()
            || tile.turn_retry.as_ref().is_some_and(|offer| offer.pending)
            || Self::media_check_pending(tile)
        {
            return false;
        }
        if self.home_enabled()
            && self.home.saved.key == Some(tile.key)
            && !self.home.resolved
            && !(self.can_queue_offline(tile) && tile.stored.is_some())
        {
            return false;
        }
        self.can_queue_offline(tile)
            || self.boot == Boot::Ready
                && self.current_overlay().is_none()
                && !tile.refreshing
                && (tile.editing_message.is_none() || !tile.editing_effort)
                && !self.chrome.saving_approval
                && (tile.session.is_some()
                    || tile.draft_model.is_none()
                    || self.model_choice_supported())
                && (tile.draft_effort.is_none()
                    || self
                        .runtime
                        .as_ref()
                        .is_some_and(|owner| owner.session_create.allows("reasoning")))
                && !tile.busy_input
                && tile.outbox.is_empty()
                && tile.submission.pending().is_none()
                && tile.submission.recovery().is_none()
                && !tile.optimistic.as_ref().is_some_and(|send| send.visible())
                && (tile.session.is_some() || tile.stored.is_none())
    }

    pub fn send_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_overlay() == Some(Overlay::History)
            && self.search.read(cx).focus.is_focused(window)
        {
            self.search_history(false, cx);
            return;
        }
        if self.current_overlay().is_some() || self.activity_open.is_some() {
            return;
        }
        if let Some(key) = self.tabs.iter().find_map(|tile| {
            let child = tile.child_session.as_ref()?;
            child
                .draft
                .read(cx)
                .focus
                .is_focused(window)
                .then_some(tile.key)
        }) {
            self.activate_tile(key, cx);
            self.steer_child_session(key, cx);
            return;
        }
        if self.tile().child_session.is_some() {
            return;
        }
        if let Some(focused) = self
            .tabs
            .iter()
            .find(|tile| {
                tile.draft.read(cx).focus.is_focused(window)
                    || tile.clarify.read(cx).focus.is_focused(window)
            })
            .map(|tile| tile.key)
        {
            self.activate_tile(focused, cx);
        }
        if self.tile().clarify.read(cx).focus.is_focused(window) {
            let tile = self.tile();
            let answer = tile.clarify.read(cx);
            if !answer.is_composing()
                && !answer.text.trim().is_empty()
                && let Some(prompt) = tile
                    .prompts
                    .iter()
                    .find(|p| p.kind == PromptKind::Clarify && p.choices.is_empty())
            {
                self.answer(prompt.prompt_id.clone(), answer.text.clone(), cx);
            }
        } else if self.run_builtin_command(self.active, window, cx) {
            // `/new`, `/model` and the gateway's own commands never become a message.
        } else if self.can_send() {
            self.send_tile(self.active, false, cx);
        }
        cx.notify();
    }

    fn send_tile(&mut self, key: u64, use_selected_model: bool, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if self.can_queue_offline(tile) && tile.editing_message.is_none() {
            self.enqueue_offline(key, cx);
            return;
        }
        let draft = tile.draft.read(cx);
        if draft.is_composing()
            || (draft.text.trim().is_empty() && tile.images.is_empty())
            || tile.staging
            || tile
                .images
                .iter()
                .any(|image| image.uploading || image.error.is_some())
            || tile.submission.pending().is_some()
            || tile.submission.recovery().is_some()
            || tile.refreshing
        {
            return;
        }
        let text = if draft.text.trim().is_empty() {
            "[User attached files]".to_owned()
        } else {
            draft.text.clone()
        };
        let typed = draft.has_typed_provenance();
        let prompt = draft.text.clone();
        let (running, editing) = (tile.running, tile.editing_message);
        self.remember_prompt(&prompt, cx);
        if running {
            self.send_busy(key, false, cx);
            return;
        }
        if let Some(row) = editing {
            self.rewind_message(key, row, text, typed, cx);
        } else {
            // Publish immediately. All admission paths share the same
            // settings and subscription fences, including retry.
            self.begin_optimistic_send(key, text, typed, cx);
            if use_selected_model && let Some(tile) = self.tile_mut(key) {
                // This send already has an explicit, confirmed route.
                tile.routing = true;
            }
            self.settle_composer_settings(key, true, cx);
        }
    }

    fn submit_text(&mut self, key: u64, text: String, typed: bool, cx: &mut Context<Self>) -> bool {
        self.submit_prompt(key, text, None, typed, cx)
    }

    /// `expanded` is a dispatched skill body: the model receives it while the
    /// bubble, recovery and retry keep the typed `/skill` invocation.
    fn submit_prompt(
        &mut self,
        key: u64,
        text: String,
        expanded: Option<String>,
        typed: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.tile_ref(key) else {
            return false;
        };
        let Some(session) = &tile.session else {
            return false;
        };
        let sequence = tile.sequence;
        let session_id = session.session_id.clone();
        if tile
            .images
            .iter()
            .any(|image| image.staged.is_none() && image.reference.is_none())
        {
            let staged = self.stage_attachment(key, Some((text, typed)), cx);
            if !staged {
                self.fail_optimistic_send(key, false, cx);
            }
            return staged;
        }
        if expanded.is_none()
            && let Some(sent) = self.dispatch_skill(key, &text, typed, cx)
        {
            return sent;
        }
        let tile = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .expect("submitting tile");
        let references = tile
            .images
            .iter()
            .filter_map(|image| image.reference.as_deref());
        let shown_text = std::iter::once(text.as_str())
            .chain(references.clone())
            .collect::<Vec<_>>()
            .join("\n\n");
        let submitted_text = std::iter::once(expanded.as_deref().unwrap_or(&text))
            .chain(references)
            .collect::<Vec<_>>()
            .join("\n\n");
        let typed = typed && expanded.is_none();
        let mut attachments: Vec<Attachment> = tile
            .images
            .iter()
            .filter_map(|image| image.staged.clone())
            .collect();
        if attachments.is_empty() {
            attachments = tile
                .optimistic
                .as_ref()
                .map(|send| send.attachments.clone())
                .unwrap_or_default();
        }
        let typed = typed && tile.images.is_empty() && attachments.is_empty();
        let input_id = tile
            .optimistic
            .as_ref()
            .filter(|send| send.visible())
            .map(|send| send.id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        if let Some(send) = self.tile_mut(key).and_then(|tile| tile.optimistic.as_mut()) {
            send.phase = hermes_desktop_gpui::optimistic_send::Phase::Sending;
            send.text = shown_text.clone();
            send.attachments = attachments.clone();
        }
        if self.call(
            Operation::Submit(key),
            Submit {
                session_id,
                input_id,
                text: submitted_text.clone(),
                typed_style: (typed
                    && self.runtime.as_ref().is_some_and(|runtime| {
                        runtime
                            .capabilities
                            .iter()
                            .any(|capability| capability == WRITING_STYLE_CAPABILITY)
                    }))
                .then_some(true),
                attachments,
                queued: None,
                enhance: self.enhance_flag(),
                voice: None,
            },
            cx,
        ) && let Some(tile) = self.tile_mut(key)
        {
            tile.images.clear();
            tile.draft.update(cx, |editor, cx| {
                if editor.text == text && !editor.is_composing() {
                    editor.last_sent = editor.text.clone();
                    editor.set_text(String::new(), cx);
                }
            });
            tile.transition_submission(Submission::AwaitingReceipt(Sent {
                text: shown_text,
                sequence,
                voice_input: None,
                voice_generation: None,
            }));
            tile.notice = None;
            tile.scroll_to_bottom();
            true
        } else {
            self.fail_optimistic_send(key, true, cx);
            false
        }
    }

    pub fn restore_text(&mut self, cx: &mut Context<Self>) {
        let key = self.active;
        let tile = self.tile_mut(key).expect("active tile");
        tile.optimistic = None;
        if let Some(recovery) = tile.take_recovery() {
            tile.draft.update(cx, |editor, cx| {
                let mut text = recovery.text;
                if !editor.text.is_empty() {
                    text.push_str("\n\n");
                    text.push_str(&editor.text);
                }
                editor.set_text(text, cx);
            });
        }
        cx.notify();
    }

    pub fn copy_uncertain(&mut self, cx: &mut Context<Self>) {
        let key = self.active;
        let tile = self.tile_mut(key).expect("active tile");
        if let Some(recovery) = tile.take_recovery() {
            cx.write_to_clipboard(ClipboardItem::new_string(recovery.text));
        }
        cx.notify();
    }

    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        let key = self.active;
        let tile = self.tile();
        if !tile.running || tile.refreshing || tile.interrupting {
            return;
        }
        let Some(session) = &tile.session else {
            return;
        };
        let control = Interrupt {
            session_id: session.session_id.clone(),
            execution_generation: tile.generation,
        };
        let accepted = self.call(
            Operation::Interrupt {
                tile: key,
                generation: control.execution_generation,
            },
            control,
            cx,
        );
        if let Some(tile) = self.tile_mut(key) {
            tile.interrupting = accepted;
            if accepted {
                tile.notice = None;
            }
        }
        cx.notify();
    }

    pub fn answer(&mut self, prompt_id: String, value: String, cx: &mut Context<Self>) {
        let key = self.active;
        let tile = self.tile();
        if tile.refreshing || tile.answering.is_some() {
            return;
        }
        let Some(session_id) = tile
            .session
            .as_ref()
            .map(|session| session.session_id.clone())
        else {
            return;
        };
        let Some(prompt) = tile.prompts.iter().find(|prompt| {
            prompt.prompt_id == prompt_id
                && prompt.execution_generation == tile.generation
                && prompt.multi_select != Some(true)
                && prompt.edit.is_none()
                && (prompt.choices.contains(&value)
                    || (prompt.choices.is_empty() && prompt.kind == PromptKind::Clarify))
        }) else {
            return;
        };
        let execution_generation = prompt.execution_generation;
        let operation = Operation::Answer(key, prompt.kind);
        let accepted = match prompt.kind {
            PromptKind::Approval => self.call(
                operation,
                Approve {
                    session_id,
                    execution_generation,
                    prompt_id: prompt_id.clone(),
                    choice: value,
                },
                cx,
            ),
            PromptKind::Clarify => self.call(
                operation,
                Clarify {
                    session_id,
                    execution_generation,
                    prompt_id: prompt_id.clone(),
                    answer: value,
                },
                cx,
            ),
        };
        if accepted && let Some(tile) = self.tile_mut(key) {
            tile.answering = Some(prompt_id);
            // The answer button disappears. Keep keyboard navigation inside the panel.
            if self.board_open() && self.boards.panel.is_some() {
                self.focus_board_panel();
            }
        }
        cx.notify();
    }

    pub fn focus_draft(&self, window: &mut Window, cx: &App) {
        let tile = self.tile();
        let draft = tile
            .child_session
            .as_ref()
            .map_or(&tile.draft, |child| &child.draft);
        draft.read(cx).focus.focus(window);
    }

    pub fn toggle_expanded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready
            || self.current_overlay().is_some()
            || self.tile().child_session.is_some()
        {
            return;
        }
        self.tile().draft.update(cx, |editor, cx| {
            editor.expanded = !editor.expanded;
            cx.notify();
        });
        self.focus_draft(window, cx);
        cx.notify();
    }

    pub(crate) fn load_page(&mut self, page: crate::pages::Page, cx: &mut Context<Self>) {
        use crate::pages::Page;
        self.page_data.0.remove(&page);
        if page == Page::Machines {
            return;
        }
        if page != Page::Library {
            self.open_management(page, cx);
        } else if !self.start_workflow(page, cx) {
            self.page_data
                .0
                .insert(page, Err("Gateway unavailable".into()));
        }
    }

    fn create_tile(&mut self, key: u64, text: Option<(String, bool)>, cx: &mut Context<Self>) {
        if self.home_enabled() && self.home.saved.key == Some(key) {
            // Home never takes the ordinary client session.create path.
            if let Some(tile) = self.tile_mut(key) {
                tile.creating = text;
            }
            self.resolve_home(key, true, cx);
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if text.is_none()
            && tile.outbox.is_empty()
            && !self.voice.creating(key)
            && !tile
                .images
                .iter()
                .any(|image| attachments::is_media_extension(image.ext))
        {
            return;
        }
        let request_id = tile.create_id.clone();
        let client = self
            .runtime
            .as_ref()
            .filter(|runtime| runtime.session_create.allows("client"))
            .map(|_| ClientIdentity {
                name: "hermes-desktop-gpui",
                version: env!("CARGO_PKG_VERSION"),
            });
        let reasoning = tile.draft_effort.filter(|_| {
            self.runtime
                .as_ref()
                .is_some_and(|runtime| runtime.session_create.allows("reasoning"))
        });
        let model = tile
            .draft_model
            .clone()
            .filter(|_| self.model_choice_supported());
        let accepted = self.call_hydrated(
            Operation::Create(key),
            Create {
                source: "gui",
                request_id,
                client,
                reasoning,
                model,
            },
            cx,
        );
        if accepted && let Some(tile) = self.tile_mut(key) {
            tile.refreshing = true;
            tile.creating = text;
            tile.create_pending = true;
            self.schedule_save(cx);
        } else {
            if self.voice.creating(key) {
                self.end_voice(Some("Could not open this chat for voice."));
            }
            self.fail_optimistic_send(key, true, cx);
        }
    }

    pub fn activate_tile(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.active != key {
            self.activity_open = None;
            self.end_voice(None);
            self.route_back.push(self.active);
            self.route_forward.clear();
            self.active = key;
            self.resume_active(cx);
            self.schedule_save(cx);
            cx.notify();
        }
    }

    pub fn visible_page(&self) -> Option<crate::pages::Page> {
        match self.overlay_surface.background().or(self.current_overlay()) {
            Some(Overlay::Page(page)) => Some(page),
            _ => None,
        }
    }

    pub fn show(&mut self, overlay: Overlay, window: &mut Window, cx: &mut Context<Self>) {
        self.close_composer_menu(window, cx);
        if self.boot == Boot::Welcome {
            self.close_welcome(cx);
        }
        self.focus_on_landing = false;
        if self.current_overlay() == Some(overlay) {
            self.dismiss(window, cx);
            return;
        }
        if self.current_overlay().is_none() {
            self.return_focus = window.focused(cx);
        }
        let action = match (overlay, self.current_overlay()) {
            (Overlay::FooterApproval, Some(page @ Overlay::Page(_))) => OverlayAction::ShowOver {
                overlay,
                background: page,
            },
            _ => OverlayAction::Show(overlay),
        };
        self.transition_overlay(action);
        self.overlay_focus.focus(window);
        match overlay {
            Overlay::Tray => self.refresh_inbox(cx),
            Overlay::Cleanup => self.request_cleanup(cleanup::Action::Read, cx),
            Overlay::Palette => {
                self.reset_palette(cx);
                self.palette_input.read(cx).focus.focus(window);
            }
            Overlay::Page(page) => {
                self.load_page(page, cx);
                if page == crate::pages::Page::Capabilities {
                    self.load_plugin_catalog(cx);
                }
            }
            Overlay::Workspaces => self.load_workspace_names(cx),
            Overlay::Appearance => {
                self.settings_tab = if self.errors.has_unread() {
                    crate::ui::ERRORS_TAB
                } else {
                    0
                };
                self.errors.mark_read();
                self.settings_focus[self.settings_tab].focus(window);
                self.load_writing_style(cx);
                self.read_auto_archive(cx);
                self.request_prompt_cap(prompt_cap::Action::Read, cx);
                self.read_board_settings(None, cx);
            }
            Overlay::History => {
                self.search_history(false, cx);
                self.search.read(cx).focus.focus(window);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn save_ui_settings(&mut self, cx: &mut Context<Self>) {
        self.ui_settings.status_open = self.status_open;
        self.ui_settings.sidebar_width = Some(self.sidebar_width);
        let timer = cx.background_executor().timer(Duration::from_millis(400));
        self.ui_settings_save = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |app, cx| {
                let settings = serde_json::to_value(&app.ui_settings).unwrap_or_default();
                let base_revision = app.ui_settings_revision;
                app.call(
                    Operation::WriteUiSettings,
                    WriteUiSettings {
                        settings,
                        base_revision,
                    },
                    cx,
                );
            });
        }));
    }

    pub fn set_notification_return_focus(&mut self) {
        self.return_focus = Some(self.notifications_focus.clone());
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pantheon.menu.is_some() {
            self.close_row_menu(window, cx);
            return;
        }
        if self.cancel_rename(cx) {
            self.focus_draft(window, cx);
            return;
        }
        if self.status_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.activity_open.take().is_some() {
            self.focus_draft(window, cx);
            cx.notify();
            return;
        }
        if self.current_overlay().is_none() && self.tile().child_session.is_some() {
            self.close_child_session(self.active, window, cx);
            return;
        }
        if self.boot == Boot::Welcome && self.current_overlay().is_none() {
            self.close_welcome(cx);
            return;
        }
        if let Some(overlay) = self.current_overlay() {
            self.transition_overlay(OverlayAction::DismissOverlay);
            if overlay == Overlay::FooterApproval && self.visible_page().is_some() {
                self.footer_approval_focus.focus(window);
                cx.notify();
                return;
            }
            let local_focus = self.overlay_focus.is_focused(window)
                || self.overlay_focus.contains_focused(window, cx)
                || window.focused(cx).is_none();
            let opener = self.return_focus.take();
            match overlay {
                Overlay::FooterApproval => self.footer_approval_focus.focus(window),
                Overlay::ModelPicker => self.models.trigger.focus(window),
                Overlay::Approval | Overlay::Reasoning if self.boot == Boot::Ready => {
                    self.focus_draft(window, cx);
                }
                _ if local_focus => opener.as_ref().unwrap_or(&self.focus).focus(window),
                _ => {}
            }
        } else if self.sidebar_sheet_open() {
            self.transition_overlay(OverlayAction::DismissSidebarSheet);
            self.focus.focus(window);
        } else {
            window.blur();
        }
        cx.notify();
    }
}

fn profile_agent_name(row: &ProfileRow) -> Option<SharedString> {
    if let Some(display) = row
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return Some(SharedString::from(display.to_owned()));
    }
    let name = row.name.trim();
    (!name.is_empty() && !name.eq_ignore_ascii_case("default"))
        .then(|| SharedString::from(name.to_owned()))
}

#[cfg(test)]
mod agent_name_tests {
    use super::profile_agent_name;
    use hermes_desktop_gpui::wire::ProfileRow;

    fn row(name: &str, display_name: Option<&str>) -> ProfileRow {
        ProfileRow {
            name: name.into(),
            path: None,
            display_name: display_name.map(Into::into),
            model: None,
        }
    }

    #[test]
    fn prefers_display_name_then_non_default_profile_name() {
        assert_eq!(
            profile_agent_name(&row("default", Some("Noah")))
                .as_ref()
                .map(AsRef::as_ref),
            Some("Noah")
        );
        assert_eq!(
            profile_agent_name(&row("archie", None))
                .as_ref()
                .map(AsRef::as_ref),
            Some("archie")
        );
        assert_eq!(profile_agent_name(&row("default", None)), None);
        assert_eq!(profile_agent_name(&row("default", Some("   "))), None);
    }
}

fn push_stream_delta(
    stream: &mut String,
    stream_utf16: &mut usize,
    offset: Option<u64>,
    text: &str,
) -> bool {
    if offset.is_none_or(|offset| offset == *stream_utf16 as u64) {
        stream.push_str(text);
        *stream_utf16 += text.encode_utf16().count();
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{invalidate_stream_row, push_stream_delta};
    use gpui::{ListAlignment, ListOffset, ListState, px};

    #[test]
    fn stream_invalidation_preserves_detached_offsets_and_tail_follow() {
        for (item_ix, offset) in [(2, 180.), (1, 15.), (3, 0.)] {
            let list = ListState::new(3, ListAlignment::Bottom, px(0.));
            list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(offset),
            });
            for _ in 0..3 {
                invalidate_stream_row(&list, 2);
                let position = list.logical_scroll_top();
                assert_eq!(position.item_ix, item_ix);
                assert_eq!(position.offset_in_item, px(offset));
            }
        }
    }

    #[test]
    fn stream_delta_tracks_utf16_length() {
        let mut stream = String::new();
        let mut stream_utf16 = 0;
        assert!(push_stream_delta(
            &mut stream,
            &mut stream_utf16,
            Some(0),
            "héllo"
        ));
        assert_eq!(stream_utf16, 5);
        // Stale offset is ignored.
        assert!(!push_stream_delta(
            &mut stream,
            &mut stream_utf16,
            Some(0),
            "ignored"
        ));
        assert_eq!(stream_utf16, 5);
        // Surrogate-pair emoji counts as 2 UTF-16 code units: 5 + 2 = 7.
        assert!(push_stream_delta(
            &mut stream,
            &mut stream_utf16,
            Some(5),
            "🎉"
        ));
        assert_eq!(stream_utf16, 7);
        assert_eq!(stream, "héllo🎉");
    }
}
