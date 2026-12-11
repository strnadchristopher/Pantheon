#[path = "transcript_live.rs"]
mod transcript_live;

#[path = "workspace_attachments.rs"]
mod attachments;
#[path = "workspace_busy_input.rs"]
mod busy_input;
#[path = "chrome_controls.rs"]
mod chrome;
#[path = "cleanup_settings.rs"]
mod cleanup;
#[path = "composer_effort.rs"]
mod composer_effort;
#[path = "workspace_dictation.rs"]
mod dictation;
#[path = "machines_ui.rs"]
mod machines;
#[path = "management_ui.rs"]
mod management;
#[path = "message_actions.rs"]
mod message_actions;
#[path = "model_picker.rs"]
mod model_picker;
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
#[path = "right_sidebar_ui.rs"]
pub(crate) mod right_sidebar;
#[path = "shell_state.rs"]
pub(crate) mod shell_state;
#[path = "workspace_state.rs"]
mod state;
#[path = "status_stack_state.rs"]
mod status_stack_state;
#[path = "update_panel.rs"]
mod update_panel;
#[path = "updates_ui.rs"]
mod updates;
#[path = "workflow_pages.rs"]
mod workflow;

use crate::editor::Editor;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::drafts::{OutboxDelivery, OutboxPrompt};
use hermes_desktop_gpui::wire::List;
pub use hermes_desktop_gpui::workspace_lifecycle::Boot;
use hermes_desktop_gpui::workspace_lifecycle::{
    OverlayAction, OverlaySurface, Recovery, Sent, Submission,
};
use hermes_desktop_gpui::{
    gateway::{Gateway, HydratedSnapshot, HydratedTranscript, Incoming, Launch, Mode, Reply},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Palette,
    NativePlugin,
    History,
    Appearance,
    Cleanup,
    Updates,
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

const SESSION_CACHE_CAP: usize = 16;
const MAX_PREFETCH_INFLIGHT: usize = 3;

struct CachedSession {
    stored_id: String,
    title: String,
    cwd: Option<String>,
    messages: Vec<Message>,
    parsed_messages: Vec<OnceCell<Arc<Vec<MdBlock>>>>,
    artifacts: Vec<hermes_desktop_gpui::right_sidebar::Artifact>,
    partial_tail: bool,
}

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
    pub(crate) thread_version: u64,
    pub(crate) stream_cache: markdown::StreamingCache,
    pub images: Vec<PastedImage>,
    pub next_image: u64,
    /// Images are uploading ahead of a submit; further sends wait.
    pub staging: bool,
    pub title: String,
    pub draft: Entity<Editor>,
    pub pane_focus: FocusHandle,
    pub pane_focused: bool,
    pub effort_focus: FocusHandle,
    pub stop_focus: FocusHandle,
    pub send_focus: FocusHandle,
    pub clarify: Entity<Editor>,
    pub list: ListState,
    pub(crate) selection: Entity<crate::transcript_selection::Selection>,
    _selection_subscription: Subscription,
    pub(crate) editing_message: Option<u64>,
    visible_messages: Vec<usize>,
    list_tail: ThreadTail,
    list_stream_dirty: bool,
    pub(crate) thread: std::cell::OnceCell<Entity<crate::ui::ThreadView>>,
    pub session: Option<Snapshot>,
    // The workspace label stays visible while the transport reattaches.
    pub cwd: Option<String>,
    pub messages: Vec<Message>,
    parsed_messages: Vec<OnceCell<Arc<Vec<MdBlock>>>>,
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
    pub(crate) composer_width: Rc<Cell<Pixels>>,
    turn_clock: TurnClock,
    pub refreshing: bool,
    pub pending: Vec<PendingAdmission>,
    pub prompts: Vec<PendingPrompt>,
    pub submission: Submission,
    pub(crate) optimistic: Option<hermes_desktop_gpui::optimistic_send::OptimisticSend>,
    pub outbox: Vec<OutboxPrompt>,
    pub notice: Option<String>,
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
    /// The effort popover is open above the composer's effort pill.
    pub(super) effort_open: bool,
    pub(super) effort_pill_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) model_rollback: Option<Option<hermes_desktop_gpui::model_catalog::ModelChoice>>,
    create_id: String,
    creating: Option<(String, bool)>,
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
            move |app, _, _: &crate::transcript_selection::OpenArtifacts, cx| {
                if app.tile_mut(key).is_some() {
                    app.activate_tile(key, cx);
                    app.open_right_sidebar(right_sidebar::RightTab::Artifacts, cx);
                }
            },
        );
        Self {
            artifacts: Vec::new(),
            key,
            thread_version: 0,
            stream_cache: markdown::StreamingCache::default(),
            images: Vec::new(),
            next_image: 0,
            staging: false,
            title: "New chat".into(),
            draft: cx.new(|cx| Editor::new(cx, "Ask Hermes", false)),
            selection,
            _selection_subscription: subscription,
            editing_message: None,
            pane_focus: cx.focus_handle(),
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
            cwd: None,
            messages: Vec::new(),
            parsed_messages: Vec::new(),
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
            composer_width: Rc::new(Cell::new(px(1000.))),
            turn_clock: TurnClock::default(),
            refreshing: false,
            pending: Vec::new(),
            prompts: Vec::new(),
            submission: Submission::Idle,
            optimistic: None,
            outbox: Vec::new(),
            notice: None,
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
            effort_open: false,
            effort_pill_bounds: Rc::new(Cell::new(Bounds::default())),
            model_rollback: None,
            create_id: Uuid::new_v4().to_string(),
            creating: None,
        }
    }

    #[inline]
    pub(crate) fn bump_thread(&mut self) {
        self.thread_version = self.thread_version.wrapping_add(1);
    }

    fn install_hydrated(&mut self, hydrated: HydratedSnapshot) {
        let HydratedSnapshot {
            mut snapshot,
            mut messages,
            parsed_tail,
            artifacts,
        } = hydrated;
        let same_session = self.stored.as_ref() == Some(&snapshot.stored_session_id);
        let scroll_position =
            (same_session && self.is_scrolled_up()).then(|| self.list.logical_scroll_top());
        if !same_session {
            self.live_activity = Default::default();
        }
        self.live_activity.todos_event(&snapshot.todo_state);
        self.stored = Some(snapshot.stored_session_id.clone());
        self.title = snapshot
            .info
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| self.title.clone());
        if same_session {
            retain_elapsed(&self.messages, &mut messages);
            busy_input::retain_busy_inputs(&self.messages, &mut messages);
        }
        if let Some(send) = &mut self.optimistic {
            if send.reconcile(
                messages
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
        // Preserve already-parsed Markdown blocks for unchanged messages (avoiding
        // full re-parse on reconnect, turn settlement, or cache revalidation!).
        let old_messages = std::mem::take(&mut self.messages);
        let old_parsed = std::mem::take(&mut self.parsed_messages);
        let mut unchanged_list = same_session
            && old_messages.len() == messages.len()
            && !messages.is_empty()
            && old_messages
                .first()
                .zip(messages.first())
                .is_some_and(|(a, b)| a.role == b.role && a.text_str() == b.text_str())
            && old_messages
                .last()
                .zip(messages.last())
                .is_some_and(|(a, b)| a.role == b.role && a.text_str() == b.text_str());
        let mut next_parsed: Vec<OnceCell<Arc<Vec<MdBlock>>>> =
            (0..messages.len()).map(|_| OnceCell::new()).collect();
        if same_session && !old_messages.is_empty() && old_messages.len() <= messages.len() {
            // Fast prefix match (common for revalidation or appended turn) AND tail match
            // (common when ColdTail cached the newest N rows and full Resume arrives!).
            let tail_shift = messages.len() - old_messages.len();
            for (old_idx, (old_msg, cell)) in
                old_messages.into_iter().zip(old_parsed).enumerate()
            {
                if cell.get().is_none() {
                    continue;
                }
                if let Some(new_msg) = messages.get(old_idx)
                    && new_msg.role == old_msg.role
                    && new_msg.text_str() == old_msg.text_str()
                {
                    next_parsed[old_idx] = cell;
                } else if tail_shift > 0
                    && let Some(new_msg) = messages.get(old_idx + tail_shift)
                    && new_msg.role == old_msg.role
                    && new_msg.text_str() == old_msg.text_str()
                {
                    next_parsed[old_idx + tail_shift] = cell;
                }
            }
        }
        for (idx, blocks) in parsed_tail {
            if let Some(cell) = next_parsed.get(idx) {
                let _ = cell.set(blocks);
            }
        }
        self.artifacts = artifacts;
        self.messages = messages;
        self.parsed_messages = next_parsed;
        self.animated_from = self.messages.len();
        self.turn_clock = TurnClock::default();
        self.completing = None;
        self.resume_after_reveal = false;
        if let Some(text) = snapshot.stream_text.take() {
            self.set_stream(text);
            unchanged_list = false;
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
        let running_changed = self.running != snapshot.running;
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
        let was_updates = self.is_updates();
        self.session = Some(snapshot);
        if !self.editing_effort {
            self.draft_effort = None;
        }
        self.refreshing = false;
        if unchanged_list && !running_changed && was_updates == self.is_updates() {
            self.sync_list_tail();
        } else {
            self.reset_list();
            // Settling a streamed turn hydrates durable row IDs. Keep the reader's
            // position rather than letting ListState::reset silently resume follow.
            if let Some(position) = scroll_position {
                self.list.scroll_to(position);
            }
        }
        self.bump_thread();
    }

    fn install_cached(&mut self, cached: CachedSession) {
        self.stored = Some(cached.stored_id);
        if !cached.title.trim().is_empty() {
            self.title = cached.title;
        }
        if cached.cwd.is_some() {
            self.cwd = cached.cwd;
        }
        self.artifacts = cached.artifacts;
        self.messages = cached.messages;
        self.parsed_messages = cached.parsed_messages;
        self.animated_from = self.messages.len();
        self.reset_list();
        self.bump_thread();
    }

    fn install_cold_tail(&mut self, hydrated: HydratedTranscript) {
        // Only apply a fast cold-tail preview if the authoritative snapshot hasn't already landed.
        if self.session.is_some() || !self.messages.is_empty() {
            return;
        }
        let parsed: Vec<OnceCell<Arc<Vec<MdBlock>>>> =
            (0..hydrated.messages.len()).map(|_| OnceCell::new()).collect();
        for (idx, blocks) in hydrated.parsed_tail {
            if let Some(cell) = parsed.get(idx) {
                let _ = cell.set(blocks);
            }
        }
        self.artifacts = hydrated.artifacts;
        self.messages = hydrated.messages;
        self.parsed_messages = parsed;
        self.animated_from = self.messages.len();
        self.reset_list();
        self.bump_thread();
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

    fn reset_list(&mut self) {
        self.visible_messages =
            hermes_desktop_gpui::activity_state::visible_indices(&self.messages, self.running);
        self.list_tail = self.current_thread_tail();
        self.list_stream_dirty = false;
        self.list.reset(self.list_tail.total());
        self.bump_thread();
    }

    fn push_message(&mut self, message: Message) {
        let msg_ix = self.messages.len();
        let visible = message.display_kind.as_deref() != Some("hidden")
            || transcript_live::has_reasoning(&message);
        for mut artifact in
            hermes_desktop_gpui::right_sidebar::collect_artifacts(std::slice::from_ref(&message))
        {
            if artifact.id.starts_with("code:") {
                artifact.id = format!("live:{msg_ix}:{}", artifact.id);
            }
            if let Some(existing) = self.artifacts.iter_mut().find(|a| a.id == artifact.id) {
                *existing = artifact;
            } else if self.artifacts.len() < 200 {
                self.artifacts.push(artifact);
            }
        }
        self.messages.push(message);
        self.parsed_messages.push(OnceCell::new());
        if visible {
            let insert_at = self.list_tail.prefix_len();
            self.visible_messages.push(msg_ix);
            self.list.splice(insert_at..insert_at, 1);
            self.list_tail.visible_len = self.visible_messages.len();
        }
        self.bump_thread();
    }

    pub(crate) fn parsed_blocks(&self, msg_ix: usize) -> Arc<Vec<MdBlock>> {
        let parse = || Arc::new(markdown::parse(&self.messages[msg_ix].text_str()));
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
        self.bump_thread();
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

    pub(crate) fn parse_revealed_stream(&mut self) -> Arc<Vec<MdBlock>> {
        let mut end = self.reveal.shown().min(self.stream.len());
        while end > 0 && !self.stream.is_char_boundary(end) {
            end -= 1;
        }
        self.stream_cache.parse_streaming(&self.stream[..end])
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
        more || self.running
    }

    fn clear_stream(&mut self) {
        self.stream.clear();
        self.stream_utf16 = 0;
        self.reveal.reset();
        self.stream_cache.clear();
        self.completing = None;
        self.list_stream_dirty = true;
        self.bump_thread();
    }

    fn set_stream(&mut self, text: String) {
        self.stream_utf16 = text.encode_utf16().count();
        self.stream = text;
        self.reveal.skip_to_end(&self.stream);
        self.stream_cache.clear();
        self.list_stream_dirty = true;
        self.bump_thread();
    }
}

enum Operation {
    StatusStack(status_stack_state::Request),
    RightSidebar(right_sidebar::Pending),
    NativeInventory,
    NativeToggle,
    Native(plugin_ui::Pending),
    Capabilities,
    Manage(u64, management::Request),
    Workflow(u64, WorkflowRead),
    Describe,
    Setup,
    LandingProfile,
    ReadApproval,
    WriteApproval,
    ReadEffort,
    WriteEffort {
        tile: u64,
        session: String,
    },
    Cleanup(cleanup::Action),
    ReadUiSettings,
    WriteUiSettings,
    ReadWritingStyle,
    ReadUpstream,
    DecideUpstream,
    OpenUpdates(u64),
    BackendCheck,
    BackendApply,
    BackendStatus,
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
    ReadForkQuotas,
    List(bool),
    Activity(String),
    ActiveList,
    History {
        append: bool,
        revision: u64,
    },
    Inbox,
    Read,
    Create(u64),
    Resume(u64),
    ColdTail(u64, String),
    PrefetchTranscript(String),
    Submit(u64),
    Transcribe(u64),
    BusyInput {
        tile: u64,
        session: String,
        text: String,
        queued: bool,
    },
    StageImage(u64, u64, Option<(String, bool)>),
    StageFile(u64, u64, Option<(String, bool)>),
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
}

pub struct Workspace {
    pub right_sidebar: right_sidebar::State,
    pub(super) native: plugin_ui::Native,
    pub launch: Launch,
    pub machines: machines::Machines,
    pub chrome: chrome::Controls,
    cleanup: cleanup::Settings,
    pub models: model_picker::Picker,
    pub(super) updates: updates::Updates,
    pub(super) backend_update: update_panel::State,
    pub(super) installs: plugin_install::Installs,
    pub library: crate::library_ui::Library,
    pub management: management::Management,
    pub boot: Boot,
    pub boot_recovery: crate::boot_recovery::BootRecovery,
    pub opened_chat: bool,
    reconnect_attempts: u8,
    pub outage_since: Option<Instant>,
    pub banner: Option<String>,
    pub tabs: Vec<Tile>,
    pub parked_drafts: Vec<hermes_desktop_gpui::drafts::TileDraft>,
    pub active: u64,
    pub sidebar: bool,
    overlay_surface: OverlaySurface<Overlay>,
    pub theme: Theme,
    pub archie: Option<crate::theme::ArchieColors>,
    pub classic: bool,
    pub focus: FocusHandle,
    pub overlay_focus: FocusHandle,
    footer_approval_focus: FocusHandle,
    composer_approval_focus: FocusHandle,
    chrome_choice_focus: [FocusHandle; 7],
    chrome_menu_anchor: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub new_chat_focus: FocusHandle,
    pub notifications_focus: FocusHandle,
    pub tiling_menu_focus: FocusHandle,
    pub close_focus: FocusHandle,
    pub page_nav_focus: [FocusHandle; crate::pages::Page::ALL.len()],
    pub rows: Vec<SessionRow>,
    pub activity: BTreeMap<String, (SessionActivity, Instant)>,
    pub activity_rows: BTreeMap<String, ActivitySummary>,
    pub activity_open: Option<u64>,
    pub cursor: Option<String>,
    pub search: Entity<Editor>,
    pub palette_input: Entity<Editor>,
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
    pub stage_height: Pixels,
    pub status_open: bool,
    pub status_menu: Option<Point<Pixels>>,
    pub ui_settings: UiSettings,
    pub(crate) shell: shell_state::Shell,
    pub(crate) pantheon: pantheon_state::Pantheon,
    ui_settings_revision: Option<u64>,
    ui_settings_save: Option<Task<()>>,
    pub(crate) sidebar_width_dirty: bool,
    pub release_available: Option<String>,
    pub native_update: crate::release_status::NativeUpdate,
    pub landing_focus: bool,
    pub tight_composer: bool,
    pub history_rows: Vec<SessionRow>,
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
    pub identity: Option<Identity>,
    gateway: Option<Gateway>,
    runtime: Option<Runtime>,
    connection: u64,
    next_tile: u64,
    requests: BTreeMap<u64, Operation>,
    held: VecDeque<Event>,
    refresh_after_snapshot: BTreeSet<u64>,
    pub route_back: Vec<u64>,
    pub route_forward: Vec<u64>,
    session_cache: VecDeque<CachedSession>,
    prefetch_inflight: BTreeSet<String>,
    transcript_supported: bool,
    pending_setup: Option<Readiness>,
    pub(crate) palette_version: u64,
}

impl Workspace {
    pub fn new(
        launch: Launch,
        state_dir: Option<std::path::PathBuf>,
        probe: Option<crate::probe::Probe>,
        portal_art: bool,
        highlight_worker: Option<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let highlighting = Some({
            let model = cx.new(|cx| crate::highlighting::Highlighting::new(highlight_worker, cx));
            cx.observe(&model, |app: &mut Workspace, _, cx| {
                app.palette_version = app.palette_version.wrapping_add(1);
                cx.notify();
            })
            .detach();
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
            models: model_picker::Picker::new(cx),
            updates: updates::Updates::new(cx),
            backend_update: Default::default(),
            installs: Default::default(),
            library: crate::library_ui::Library::new(cx),
            management: management::Management::new(cx),
            boot: Boot::Connecting,
            boot_recovery: crate::boot_recovery::BootRecovery::new(cx),
            opened_chat: false,
            reconnect_attempts: 0,
            outage_since: None,
            banner: None,
            tabs: vec![Tile::new(1, cx)],
            parked_drafts: Vec::new(),
            active: 1,
            sidebar: true,
            right_sidebar: right_sidebar::State::default(),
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
            footer_approval_focus: cx.focus_handle(),
            composer_approval_focus: cx.focus_handle(),
            chrome_choice_focus: std::array::from_fn(|_| cx.focus_handle()),
            chrome_menu_anchor: Rc::default(),
            new_chat_focus: cx.focus_handle(),
            notifications_focus: cx.focus_handle(),
            tiling_menu_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            page_nav_focus: std::array::from_fn(|_| cx.focus_handle()),
            rows: Vec::new(),
            activity: BTreeMap::new(),
            activity_rows: BTreeMap::new(),
            activity_open: None,
            cursor: None,
            search: cx.new(|cx| Editor::new(cx, "Search chats", true)),
            palette_input: cx.new(|cx| {
                let mut editor = Editor::new(cx, "Search chats, views, and actions", true);
                editor.min_height = px(40.);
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
            stage_height: px(0.),
            status_open: true,
            status_menu: None,
            ui_settings: UiSettings::default(),
            shell: Default::default(),
            pantheon: Default::default(),
            ui_settings_revision: None,
            ui_settings_save: None,
            sidebar_width_dirty: false,
            release_available: None,
            native_update: crate::release_status::NativeUpdate::default(),
            landing_focus: false,
            tight_composer: false,
            history_rows: Vec::new(),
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
            identity: None,
            native: plugin_ui::Native::default(),
            gateway: None,
            runtime: None,
            connection: 0,
            next_tile: 1,
            requests: BTreeMap::new(),
            held: VecDeque::new(),
            refresh_after_snapshot: BTreeSet::new(),
            route_back: Vec::new(),
            route_forward: Vec::new(),
            session_cache: VecDeque::new(),
            prefetch_inflight: BTreeSet::new(),
            transcript_supported: true,
            pending_setup: None,
            palette_version: 0,
        };
        app.adopt_cached_look();
        let draft = app.tabs[0].draft.clone();
        Self::watch_draft(&draft, cx);
        let palette = app.palette_input.clone();
        cx.observe(&palette, |_, _, cx| cx.notify()).detach();
        if app.machines.error.is_none() {
            app.connect(cx);
        } else {
            app.disconnected("Machines configuration could not be loaded".into());
        }
        app.watch_release_status(cx);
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
        self.connection += 1;
        let generation = self.connection;
        self.gateway = None;
        self.requests.clear();
        self.native.host.disconnect();
        self.cleanup.reset();
        self.updates.busy = false;
        self.updates.opening = false;
        self.held.clear();
        self.refresh_after_snapshot.clear();
        self.session_cache.clear();
        self.prefetch_inflight.clear();
        self.transcript_supported = !matches!(self.launch.mode, Mode::Fixture { .. });
        self.pending_setup = None;
        self.configured = false;
        self.activity.clear();
        self.activity_rows.clear();
        self.activity_open = None;
        for tile in &mut self.tabs {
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
                self.disconnected(error);
                return;
            }
        };
        match Gateway::launch(&self.launch) {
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
                            let mut non_stream_dirty = false;
                            let mut stream_threads: Vec<Entity<crate::ui::ThreadView>> = Vec::new();
                            let mut apply =
                                |app: &mut Workspace, frame: Incoming, cx: &mut Context<Workspace>| {
                                    if app.probe.is_none()
                                        && let Incoming::Event(event, received_at) = frame
                                    {
                                        if let Some(thread) = app.try_fast_stream_delta(&event) {
                                            if !stream_threads.iter().any(|existing| existing == &thread) {
                                                stream_threads.push(thread);
                                            }
                                            return;
                                        }
                                        app.event(event, Some(received_at), cx);
                                        non_stream_dirty = true;
                                        return;
                                    }
                                    if app.frame(frame, cx) {
                                        non_stream_dirty = true;
                                    }
                                };
                            apply(app, frame, cx);
                            for _ in 0..255 {
                                if app.connection != generation {
                                    break;
                                }
                                let Ok(frame) = frames.try_recv() else {
                                    break;
                                };
                                apply(app, frame, cx);
                            }
                            if non_stream_dirty {
                                app.scan_native(cx);
                                cx.notify();
                            } else {
                                for thread in stream_threads {
                                    thread.update(cx, |_, cx| cx.notify());
                                }
                            }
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

    fn disconnected(&mut self, reason: String) {
        if !self.opened_chat {
            self.boot_recovery.open();
        }
        self.connection += 1;
        self.gateway = None;
        self.runtime = None;
        self.requests.clear();
        self.right_sidebar.disconnect();
        self.native.host.disconnect();
        self.cleanup.reset();
        self.held.clear();
        self.refresh_after_snapshot.clear();
        self.session_cache.clear();
        self.prefetch_inflight.clear();
        self.pending_setup = None;
        self.inbox_loading = false;
        self.listing = false;
        self.history_loading = false;
        self.transition_boot(Boot::Offline);
        self.banner = Some(reason);
        self.activity.clear();
        self.activity_rows.clear();
        self.activity_open = None;
        self.chrome.reset_connection();
        self.models.reset();
        for tile in &mut self.tabs {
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
            if let Some(previous) = tile.model_rollback.take() {
                tile.draft_model = previous;
            }
            tile.prompts.clear();
        }
    }

    fn transport_lost(&mut self, reason: String, cx: &mut Context<Self>) {
        self.disconnected(reason);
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
        let delay = Duration::from_millis(350 << self.reconnect_attempts.min(5));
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

    fn call<M: Method>(&mut self, operation: Operation, params: M, cx: &mut Context<Self>) -> bool {
        self.call_inner(operation, params, false, cx)
    }

    fn call_hydrated<M: Method>(
        &mut self,
        operation: Operation,
        params: M,
        cx: &mut Context<Self>,
    ) -> bool {
        self.call_inner(operation, params, true, cx)
    }

    fn call_inner<M: Method>(
        &mut self,
        operation: Operation,
        params: M,
        hydrate: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let result = self
            .gateway
            .as_mut()
            .ok_or_else(|| "Gateway disconnected".to_string())
            .and_then(|gateway| {
                if hydrate {
                    gateway.request_hydrated(params)
                } else {
                    gateway.request(params)
                }
            });
        match result {
            Ok(id) => {
                let timeout_secs = match &operation {
                    Operation::DecideUpstream => 1200,
                    Operation::Transcribe(_) => 120,
                    Operation::Native(pending) => u64::from(pending.request.timeout_secs()) + 5,
                    _ => 35,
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
                            Some(Operation::Activity(_) | Operation::ActiveList) => {}
                            Some(Operation::PrefetchTranscript(sid)) => {
                                this.prefetch_inflight.remove(&sid);
                            }
                            Some(Operation::ColdTail(..)) => {}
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
                                this.banner = Some("Opening Updates timed out".into());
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
                            Some(operation) => {
                                let _ = this.response(
                                    operation,
                                    Reply::Refused(format!("Gateway did not answer {}", M::NAME)),
                                    cx,
                                );
                            }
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
                        | Operation::BackendCheck
                        | Operation::BackendApply
                        | Operation::BackendStatus
                        | Operation::PluginCatalog
                        | Operation::PluginInstallCreate(_)
                        | Operation::PluginInstallSubmit(_)
                        | Operation::Workflow(..)
                        | Operation::RightSidebar(..)
                        | Operation::Manage(..)
                        | Operation::Activity(_)
                        | Operation::ActiveList
                        | Operation::PrefetchTranscript(_)
                        | Operation::ColdTail(..)
                        | Operation::Cleanup(..)
                        | Operation::ReadUiSettings
                        | Operation::WriteUiSettings
                        | Operation::ReadUpstream
                ) {
                    self.banner = Some(reason);
                }
                false
            }
        }
    }

    fn frame(&mut self, frame: Incoming, cx: &mut Context<Self>) -> bool {
        match frame {
            Incoming::Connected(identity) => {
                if self
                    .identity
                    .as_ref()
                    .is_some_and(|old| old.profile_id != identity.profile_id)
                {
                    self.disconnected("The selected profile changed. Open a new native window to switch profiles.".into());
                    return true;
                }
                self.identity = Some(identity);
                self.bind_native(cx);
                // Pipeline startup handshake over the ordered stream instead of waiting
                // 3 sequential RPC round-trips (Capabilities -> Describe -> Setup).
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
                true
            }
            Incoming::Reply { id, reply } => {
                if let Some(operation) = self.requests.remove(&id) {
                    return self.response(operation, reply, cx);
                }
                false
            }
            Incoming::Event(event, received_at) => {
                self.event(event, Some(received_at), cx);
                true
            }
            Incoming::ServerRequest { id, method } => {
                if let Some(gateway) = &self.gateway {
                    let _ = gateway.unsupported_request(&id);
                }
                if matches!(method.as_str(), "sudo" | "secret" | "clarify") {
                    self.banner = Some(
                        "This request needs a supported Hermes client for the same session.".into(),
                    );
                    return true;
                }
                false
            }
            Incoming::Disconnected(reason) => {
                self.transport_lost(reason, cx);
                true
            }
            Incoming::SignInRequired => {
                self.disconnected("Sign-in required. Open Machines to sign in.".into());
                self.machines.sign_in_required = true;
                self.boot_recovery.reset();
                true
            }
        }
    }

    fn response(&mut self, operation: Operation, reply: Reply, cx: &mut Context<Self>) -> bool {
        match operation {
            Operation::StatusStack(request) => self.finish_status_stack(request, reply, cx),
            Operation::RightSidebar(pending) => self.right_sidebar_response(pending, reply, cx),
            Operation::NativeInventory => self.native_inventory(reply, cx),
            Operation::NativeToggle => {
                match reply.decode::<hermes_desktop_gpui::native_plugins::SetEnabled>() {
                    Ok(_) => {
                        self.call(
                            Operation::NativeInventory,
                            hermes_desktop_gpui::native_plugins::ReadInventory::default(),
                            cx,
                        );
                    }
                    Err(e) => self.banner = Some(e),
                }
            }
            Operation::Native(pending) => self.finish_native(pending, reply, cx),
            Operation::Shell(op) => self.finish_shell(op, reply, cx),
            Operation::Pantheon(op) => self.finish_pantheon(op, reply, cx),
            Operation::Capabilities => {
                if let Err(reason) = reply.decode::<Capabilities>() {
                    self.disconnected(reason);
                    return true;
                }
                return false;
            }
            Operation::ReadUiSettings | Operation::WriteUiSettings => {
                if let Ok(doc) = reply.decode::<ReadUiSettings>() {
                    self.ui_settings = UiSettings::from_value(doc.settings);
                    self.ui_settings_revision = Some(doc.revision);
                    self.status_open = self.ui_settings.status_open;
                    self.adopt_saved_look();
                    self.palette_version = self.palette_version.wrapping_add(1);
                    if let Some(width) = self.ui_settings.sidebar_width.filter(|w| w.is_finite()) {
                        self.sidebar_width =
                            width.clamp(crate::theme::SIDEBAR_MIN, crate::theme::SIDEBAR_MAX);
                    }
                    cx.notify();
                }
            }
            Operation::Manage(revision, request) => {
                self.finish_management(revision, request, reply, cx)
            }
            Operation::Workflow(revision, read) => self.finish_workflow(revision, read, reply, cx),
            Operation::Describe => self.describe(reply, cx),
            Operation::ReadUpstream => self.finish_upstream_read(reply),
            Operation::DecideUpstream => self.finish_upstream_decision(reply, cx),
            Operation::OpenUpdates(origin) => self.finish_updates_open(origin, reply, cx),
            Operation::BackendCheck => self.finish_backend_check(reply, cx),
            Operation::BackendApply => self.finish_backend_apply(reply, cx),
            Operation::BackendStatus => self.finish_backend_status(reply, cx),
            Operation::PluginCatalog => self.finish_plugin_catalog(reply, cx),
            Operation::PluginInstallCreate(name) => {
                self.finish_plugin_install_create(name, reply, cx)
            }
            Operation::PluginInstallSubmit(name) => {
                self.finish_plugin_install_submit(name, reply, cx)
            }
            Operation::Setup => match reply.decode::<SetupStatus>() {
                Ok(status) => {
                    if self.runtime.is_none() {
                        self.pending_setup = Some(status);
                        return false;
                    }
                    self.apply_setup_status(status, cx);
                }
                Err(reason) => self.disconnected(reason),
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
                    Err(reason) => self.banner = Some(reason),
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
            Operation::ReadWritingStyle => {
                self.chrome.writing_style = Some(reply.decode::<ReadWritingStyle>());
                self.chrome.writing_style_request = chrome::WritingStyleRequest::Idle;
            }
            Operation::WriteWritingStyle => {
                self.chrome.writing_style_request = chrome::WritingStyleRequest::Idle;
                match reply.decode::<SetWritingStyle>() {
                    Ok(setting) => self.chrome.writing_style = Some(Ok(setting)),
                    Err(reason) => self.banner = Some(reason),
                }
            }
            Operation::WriteModel {
                tile,
                session,
                choice,
            } => self.model_written(tile, &session, choice, reply, cx),
            Operation::ReadModelCatalog => self.catalog_received(reply, cx),
            Operation::ReadForkQuotas => {
                self.models.quotas = reply
                    .decode::<hermes_desktop_gpui::model_catalog::ReadForkQuotas>()
                    .ok()
                    .filter(|quota| quota.enabled)
                    .map(|quota| quota.accounts)
                    .unwrap_or_default();
            }
            Operation::Activity(session_id) => {
                if let Ok(activity) = reply.decode::<ReadActivity>() {
                    let prev_state = self
                        .activity
                        .get(&session_id)
                        .map(|(old, _)| (old.summary.state, old.summary.name.clone(), old.summary.reason.clone()));
                    let next_state = (
                        activity.summary.state,
                        activity.summary.name.clone(),
                        activity.summary.reason.clone(),
                    );
                    self.activity.insert(session_id, (activity, Instant::now()));
                    return prev_state.as_ref() != Some(&next_state) || self.activity_open.is_some();
                } else {
                    return self.activity.remove(&session_id).is_some();
                }
            }
            Operation::ActiveList => {
                if let Ok(page) = reply.decode::<ReadActiveList>() {
                    let next: BTreeMap<String, ActivitySummary> = page
                        .sessions
                        .into_iter()
                        .filter_map(|row| row.activity.map(|activity| (row.session_key, activity)))
                        .collect();
                    let changed = pantheon_state::turns_changed(&self.activity_rows, &next);
                    let map_changed = self.activity_rows.len() != next.len()
                        || self.activity_rows.iter().any(|(k, v)| {
                            next.get(k)
                                .is_none_or(|nv| nv.state != v.state || nv.name != v.name)
                        });
                    self.activity_rows = next;
                    if changed {
                        self.refresh_list(false, cx);
                    }
                    return changed || map_changed;
                }
                return false;
            }
            Operation::List(append) => {
                self.listing = false;
                let result = reply.decode::<List>();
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
                            !self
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
                            self.prefetch_top_sessions(cx);
                        }
                    }
                    Err(reason) => self.banner = Some(reason),
                }
            }
            Operation::History { append, revision } => {
                if self.history_revision != revision {
                    return false;
                }
                self.history_loading = false;
                match reply.decode::<List>() {
                    Ok(mut page) => {
                        if !append {
                            self.history_rows.clear();
                        }
                        page.sessions.retain(|row| {
                            !self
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
            Operation::ColdTail(key, sid) => {
                match reply.into_hydrated_transcript() {
                    Ok(hydrated) => {
                        if let Some(tile) = self.tile_mut(key)
                            && tile.stored.as_deref() == Some(sid.as_str())
                            && tile.session.is_none()
                            && tile.messages.is_empty()
                            && !hydrated.messages.is_empty()
                        {
                            tile.install_cold_tail(hydrated);
                            return true;
                        }
                        return false;
                    }
                    Err(reason) => {
                        if reason.contains("unknown") {
                            self.transcript_supported = false;
                        }
                        return false;
                    }
                }
            }
            Operation::PrefetchTranscript(sid) => {
                self.prefetch_inflight.remove(&sid);
                match reply.into_hydrated_transcript() {
                    Ok(hydrated) => {
                        if !hydrated.messages.is_empty() {
                            let title = self
                                .rows
                                .iter()
                                .find(|r| {
                                    r.session_id == sid || r.resolved_id.as_deref() == Some(&sid)
                                })
                                .map(SessionRow::display_title)
                                .unwrap_or_default();
                            let parsed: Vec<OnceCell<Arc<Vec<MdBlock>>>> =
                                (0..hydrated.messages.len()).map(|_| OnceCell::new()).collect();
                            for (idx, blocks) in hydrated.parsed_tail {
                                if let Some(cell) = parsed.get(idx) {
                                    let _ = cell.set(blocks);
                                }
                            }
                            self.store_session_cache(CachedSession {
                                stored_id: sid,
                                title,
                                cwd: None,
                                messages: hydrated.messages,
                                parsed_messages: parsed,
                                artifacts: hydrated.artifacts,
                                partial_tail: hydrated.next_cursor.is_some(),
                            });
                        }
                    }
                    Err(reason) => {
                        if reason.contains("unknown") {
                            self.transcript_supported = false;
                        }
                    }
                }
                // Background prefetch is completely invisible until the user clicks.
                return false;
            }
            Operation::DeliverOutbox(key, id) => self.outbox_reply(key, &id, reply, cx),
            Operation::BusyInput {
                tile,
                session,
                text,
                queued,
            } => self.busy_input_written(tile, &session, text, queued, reply, cx),
            Operation::Transcribe(key) => self.transcribed(key, reply, cx),
            Operation::MessageAction(pending) => self.message_action_reply(pending, reply, cx),
            Operation::MessageRewound(key, text, typed) => {
                self.message_rewound(key, text, typed, reply, cx)
            }
            Operation::Submit(key) => self.submitted(key, reply, cx),
            Operation::StageImage(key, id, continuation) => {
                self.attachment_staged(key, id, continuation, false, reply, cx)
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
            Operation::Detach => return false,
        }
        true
    }

    fn apply_setup_status(&mut self, status: Readiness, cx: &mut Context<Self>) {
        self.configured = status.provider_configured;
        if !self.configured {
            self.transition_boot(Boot::Setup);
        }
        self.call(
            Operation::LandingProfile,
            Profiles {
                include_sessions: false,
            },
            cx,
        );
        self.refresh_list(false, cx);
        self.refresh_inbox(cx);
        self.check_backend_update(false, cx);
        if self.configured {
            self.load_chrome_controls(cx);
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
                self.pantheon_connected(cx);
                self.refresh_upstream(cx);
                if let Some(status) = self.pending_setup.take() {
                    self.apply_setup_status(status, cx);
                } else if !self
                    .requests
                    .values()
                    .any(|op| matches!(op, Operation::Setup))
                {
                    self.call(Operation::Setup, SetupStatus {}, cx);
                }
            }
            Ok(_) => self.disconnected("Gateway identity changed during attachment".into()),
            Err(reason) => self.disconnected(reason),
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
                if let Some(tile) = self.tile_mut(key) {
                    tile.refreshing = false;
                    tile.creating = None;
                    if let Some(send) = &mut tile.optimistic {
                        send.fail(false);
                    }
                    tile.notice = Some(reason);
                    tile.bump_thread();
                }
                if !self.tabs.iter().any(|tile| tile.refreshing) {
                    self.held.clear();
                }
                return;
            }
        };
        if let Some(profile) = &hydrated.snapshot.info.profile_id
            && self
                .identity
                .as_ref()
                .is_none_or(|identity| &identity.profile_id != profile)
        {
            self.disconnected("Gateway returned a session outside the attached profile".into());
            return;
        }
        let sid = hydrated.snapshot.session_id.clone();
        if let Some(tile) = self.tabs.iter().find(|tile| tile.key == key)
            && let Some(choice) = &tile.draft_model
        {
            self.models
                .selections
                .insert(hydrated.snapshot.stored_session_id.clone(), choice.clone());
        }
        if let Some(tile) = self.tile_mut(key) {
            let first =
                tile.messages.is_empty() && tile.stream.is_empty() && tile.session.is_none();
            if tile.stored.as_deref() != Some(&hydrated.snapshot.stored_session_id) {
                tile.editing_message = None;
                tile.selection.update(cx, |s, _| {
                    s.anchor = None;
                    s.end = None;
                    s.menu = None;
                    s.texts.clear();
                });
            }
            tile.install_hydrated(hydrated);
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
                    subscription_id: hydrated.snapshot.subscription_id,
                },
                cx,
            );
            return;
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
        if replay_overflowed {
            self.resume(key, cx);
        }
        self.drain_outbox(key, false, cx);
        if let Some((text, typed)) = self.tile_mut(key).and_then(|tile| tile.creating.take())
            && created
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
                tile.images.clear();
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
                if completed {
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

    /// Fast path for steady-state `message.delta` frames on an already-streaming tile:
    /// updates only the tile's stream buffer and returns its `ThreadView` entity so
    /// the caller can notify just the transcript instead of rebuilding the entire `Workspace`.
    fn try_fast_stream_delta(&mut self, event: &Event) -> Option<Entity<crate::ui::ThreadView>> {
        if event.kind != "message.delta" {
            return None;
        }
        let sid = event.session_id.as_deref()?;
        let text = event.text("text")?;
        let key = self
            .tabs
            .iter()
            .find(|tile| {
                tile.session
                    .as_ref()
                    .is_some_and(|session| session.session_id == sid)
            })?
            .key;
        let tile_hidden = self.fullscreen.is_some_and(|fs| fs != key);
        let tile = self.tile_mut(key)?;
        if tile.refreshing
            || !tile.running
            || tile.stream.is_empty()
            || !tile.live_activity.deferred_tools.is_empty()
            || tile
                .messages
                .last()
                .is_some_and(|m| m.thinking_started_at.is_some())
        {
            return None;
        }
        let thread = tile.thread.get()?.clone();
        let session = tile.session.as_ref()?;
        if event
            .replay_epoch
            .as_ref()
            .is_some_and(|epoch| epoch != &session.replay_epoch)
            || event
                .authority_epoch
                .is_some_and(|epoch| epoch != session.authority_epoch)
        {
            return None;
        }
        if let Some(seq) = event.seq.filter(|_| event.replay_epoch.is_some()) {
            if seq <= tile.sequence {
                return Some(thread);
            }
            if seq != tile.sequence + 1 {
                return None;
            }
        }
        if let Some(generation) = event.generation()
            && generation != tile.generation
        {
            return None;
        }
        if let Some(seq) = event.seq.filter(|_| event.replay_epoch.is_some()) {
            tile.sequence = seq;
        }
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
        Some(thread)
    }

    fn event(&mut self, event: Event, observed_at: Option<Instant>, cx: &mut Context<Self>) {
        if event.kind == "upstream.changed" {
            self.refresh_upstream(cx);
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
        if matches!(event.kind.as_str(), "session.updated" | "prompt.enhanced") {
            self.pantheon_event(key, &event.kind, event.payload.clone(), cx);
            return;
        }
        // Children and processes outlive parent turns. Ownership/replay fences above still apply,
        // but a parent starting another execution must not drop a child's terminal event.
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
                tile.flush_completing();
                tile.reveal.reset();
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
                    if hermes_desktop_gpui::activity_state::machine_notice(&notice) {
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
                if let Submission::AwaitingReceipt(sent) = &tile.submission {
                    let sent = sent.clone();
                    tile.push_message(Message::plain("user", sent.text.clone()));
                    tile.transition_submission(Submission::CompletedBeforeReceipt(sent));
                    if let Some(send) = &mut tile.optimistic {
                        send.acknowledge();
                    }
                    tile.images.clear();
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
                let final_message = (!text.is_empty()).then(|| {
                    let mut message = Message::plain("assistant", text.clone());
                    message.row_id = event.payload["persisted_turn"]["final_assistant_row_id"]
                        .as_u64()
                        .filter(|&id| id > 0);
                    message.duration_s = duration;
                    message.thinking_duration_s =
                        (thinking_duration_s > 0).then_some(thinking_duration_s);
                    message
                });
                let should_drain = !tile_hidden
                    && !tile.is_scrolled_up()
                    && !tile.stream.is_empty()
                    && !tile.reveal.done(&tile.stream)
                    && final_message.is_some();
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
                if event.text("status") == Some("error") {
                    tile.notice = Some(event.text("error").unwrap_or("The turn failed").to_owned());
                }
                // The owner may emit the final text before the submission response.
                // Process its already-committed display snapshot after that reply.
                if !should_drain && tile.submission.pending().is_none() {
                    self.resume(key, cx);
                }
                self.refresh_list(false, cx);
            }
            "session.info" => {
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
            "session.title" => {
                if let Some(title) = event.text("title") {
                    tile.title = title.to_owned();
                }
            }
            "tool.generating" | "tool.start" => {
                tile.tool = event
                    .text("tool")
                    .or_else(|| event.text("name"))
                    .map(str::to_owned);
                tile.bump_thread();
            }
            "tool.complete" => {
                tile.tool = None;
                tile.bump_thread();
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
            "agent.terminal.output" | "terminal.close" | "subagent.roster" | "subagent.complete"
        ) {
            self.refresh_status_stack(key, cx);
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
        self.tabs.iter_mut().find(|tile| tile.key == key)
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
            let keys = self
                .tabs
                .iter()
                .map(|tile| (tile.key, tile.stored.is_some()))
                .collect::<Vec<_>>();
            for (key, stored) in keys {
                if stored {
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
        self.resume_active(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    fn poll_activity(&self, generation: u64, cx: &mut Context<Self>) {
        let executor = cx.background_executor().clone();
        cx.spawn(async move |app, cx| {
            loop {
                executor.timer(Duration::from_secs(3)).await;
                let result = app.update(cx, |app, cx| {
                    if app.connection != generation {
                        return false;
                    }
                    if app.boot == Boot::Ready {
                        app.refresh_activity(cx);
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
        let visible_keys: Vec<_> = self
            .tabs
            .iter()
            .filter(|tile| self.fullscreen.is_none_or(|key| key == tile.key))
            .map(|tile| tile.key)
            .collect();
        for key in visible_keys {
            self.refresh_status_stack(key, cx);
        }
        self.activity.retain(|id, _| session_ids.contains(id));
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
            self.call(Operation::ActiveList, ReadActiveList {}, cx);
        }
    }

    pub fn refresh_list(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.listing {
            return;
        }
        let cursor = if append { self.cursor.clone() } else { None };
        self.listing = self.call(
            Operation::List(append),
            List {
                scope: "stored",
                picker: true,
                chats_only: true,
                limit: 80,
                cursor,
                query: None,
            },
            cx,
        );
    }

    pub fn search_history(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.runtime.is_none() {
            return;
        }
        let query = if append {
            self.history_query.clone()
        } else {
            let editor = self.search.read(cx);
            if editor.is_composing() {
                return;
            }
            editor.text.trim().chars().take(200).collect()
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

    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready || self.tabs.len() >= 8 {
            return;
        }
        self.next_tile += 1;
        let key = self.next_tile;
        let tile = Tile::new(key, cx);
        Self::watch_draft(&tile.draft, cx);
        self.tabs.push(tile);
        self.schedule_save(cx);
        self.select(key, window, cx);
        self.focus_draft(window, cx);
    }

    pub fn select(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        self.select_key(key, cx);
    }

    fn select_key(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.active != key && self.tabs.iter().any(|tile| tile.key == key) {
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
        let (from, to) = if forward {
            (&mut self.route_forward, &mut self.route_back)
        } else {
            (&mut self.route_back, &mut self.route_forward)
        };
        if let Some(key) = from.pop() {
            to.push(self.active);
            self.active = key;
            self.schedule_save(cx);
            self.focus.focus(window);
            self.resume_active(cx);
            cx.notify();
        }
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
        let key = self.stored_tile(id, title, cx);
        self.select(key, window, cx);
    }

    fn store_session_cache(&mut self, entry: CachedSession) {
        if let Some(pos) = self
            .session_cache
            .iter()
            .position(|existing| existing.stored_id == entry.stored_id)
        {
            // Never overwrite a full closed-session cache entry with a partial tail prefetch.
            if entry.partial_tail && !self.session_cache[pos].partial_tail {
                return;
            }
            self.session_cache.remove(pos);
        }
        self.session_cache.push_front(entry);
        while self.session_cache.len() > SESSION_CACHE_CAP {
            self.session_cache.pop_back();
        }
    }

    fn take_session_cache(&mut self, id: &str) -> Option<CachedSession> {
        let pos = self
            .session_cache
            .iter()
            .position(|existing| existing.stored_id == id)?;
        self.session_cache.remove(pos)
    }

    pub(crate) fn prefetch_session(&mut self, sid: &str, cx: &mut Context<Self>) {
        if !self.transcript_supported
            || self.boot != Boot::Ready
            || self.prefetch_inflight.len() >= MAX_PREFETCH_INFLIGHT
            || self.prefetch_inflight.contains(sid)
            || self
                .tabs
                .iter()
                .any(|tile| tile.stored.as_deref() == Some(sid))
            || self
                .session_cache
                .iter()
                .any(|entry| entry.stored_id == sid)
        {
            return;
        }
        let sid_owned = sid.to_owned();
        if self.call_hydrated(
            Operation::PrefetchTranscript(sid_owned.clone()),
            Transcript {
                session_id: sid_owned.clone(),
                order: "latest",
                limit: 60,
                cursor: None,
                inline_images: false,
            },
            cx,
        ) {
            self.prefetch_inflight.insert(sid_owned);
        }
    }

    fn prefetch_top_sessions(&mut self, cx: &mut Context<Self>) {
        if !self.transcript_supported || self.boot != Boot::Ready {
            return;
        }
        let candidates: Vec<String> = self
            .rows
            .iter()
            .filter(|row| !shell_state::is_blank(row))
            .map(shell_state::session_id)
            .filter(|sid| {
                !self
                    .tabs
                    .iter()
                    .any(|tile| tile.stored.as_deref() == Some(sid.as_str()))
                    && !self
                        .session_cache
                        .iter()
                        .any(|entry| entry.stored_id == *sid)
            })
            .take(MAX_PREFETCH_INFLIGHT)
            .collect();
        for sid in candidates {
            self.prefetch_session(&sid, cx);
        }
    }

    fn stored_tile(&mut self, id: String, title: String, cx: &mut Context<Self>) -> u64 {
        if let Some(key) = self
            .tabs
            .iter()
            .find(|tile| tile.stored.as_deref() == Some(id.as_str()))
            .map(|tile| tile.key)
        {
            return key;
        }
        self.next_tile += 1;
        if let Some(index) = self
            .parked_drafts
            .iter()
            .position(|draft| draft.stored.as_deref() == Some(&id))
        {
            let saved = self.parked_drafts.remove(index);
            let key = saved.key;
            let mut tile = Self::restore_tile(saved, cx);
            if let Some(cached) = self.take_session_cache(&id) {
                tile.install_cached(cached);
            }
            self.tabs.push(tile);
            return key;
        }
        let mut tile = Tile::new(self.next_tile, cx);
        tile.title = title;
        tile.draft_model = self.models.selections.get(&id).cloned();
        tile.stored = Some(id.clone());
        if let Some(cached) = self.take_session_cache(&id) {
            tile.install_cached(cached);
        }
        Self::watch_draft(&tile.draft, cx);
        self.tabs.push(tile);
        self.next_tile
    }

    pub fn open_parked(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready || self.tabs.len() >= 8 {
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
        let Some(index) = self.tabs.iter().position(|tile| tile.key == key) else {
            return;
        };
        let tile = &mut self.tabs[index];
        if tile.submission.pending().is_some()
            || tile.refreshing
            || tile
                .outbox
                .first()
                .is_some_and(|entry| entry.delivery == OutboxDelivery::Sending)
        {
            tile.notice = Some("Wait for the chat request before closing this tile".into());
            cx.notify();
            return;
        }
        let tile = self.tabs.remove(index);
        if tile.submission.recovery().is_some()
            || tile.optimistic.as_ref().is_some_and(|send| send.visible())
            || !tile.draft.read(cx).text.is_empty()
            || !tile.outbox.is_empty()
        {
            let saved = Self::draft_values(&tile, cx);
            if self.parked_drafts.len() >= 32 {
                self.tabs.insert(index, tile);
                self.tabs[index].notice =
                    Some("Open or clear a saved draft before closing this tile".into());
                cx.notify();
                return;
            }
            self.parked_drafts.push(saved);
        }
        if let Some(stored_id) = tile.stored.clone()
            && !tile.messages.is_empty()
        {
            self.store_session_cache(CachedSession {
                stored_id,
                title: tile.title.clone(),
                cwd: tile.cwd.clone(),
                messages: tile.messages,
                parsed_messages: tile.parsed_messages,
                artifacts: tile.artifacts,
                partial_tail: false,
            });
        }
        if let Some(snapshot) = tile.session {
            self.call(
                Operation::Detach,
                Detach {
                    session_id: snapshot.session_id,
                    subscription_id: snapshot.subscription_id,
                },
                cx,
            );
        }
        if self.fullscreen == Some(key) {
            self.fullscreen = None;
        }
        self.schedule_save(cx);
        self.route_back.retain(|id| *id != key);
        self.route_forward.retain(|id| *id != key);
        if key == self.active {
            if self.tabs.is_empty() {
                self.next_tile += 1;
                let tile = Tile::new(self.next_tile, cx);
                Self::watch_draft(&tile.draft, cx);
                self.tabs.push(tile);
            }
            self.active = self.tabs[index.saturating_sub(1).min(self.tabs.len() - 1)].key;
            self.resume_active(cx);
            self.focus.focus(window);
        }
        cx.notify();
    }

    fn resume_active(&mut self, cx: &mut Context<Self>) {
        if self.boot == Boot::Ready && self.tile().session.is_none() {
            self.resume(self.active, cx);
        }
    }

    pub(crate) fn resume(&mut self, key: u64, cx: &mut Context<Self>) {
        let transcript_supported = self.transcript_supported;
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.refreshing {
            return;
        }
        let Some(session_id) = tile.stored.clone() else {
            return;
        };
        let needs_cold_tail =
            tile.messages.is_empty() && tile.session.is_none() && transcript_supported;
        tile.turn_clock = TurnClock::default();
        if needs_cold_tail {
            // Fire a tiny ~5ms tail page in parallel with full `session.resume` so huge cold
            // sessions paint their visible viewport almost immediately while the full resume attaches!
            self.call_hydrated(
                Operation::ColdTail(key, session_id.clone()),
                Transcript {
                    session_id: session_id.clone(),
                    order: "latest",
                    limit: 80,
                    cursor: None,
                    inline_images: false,
                },
                cx,
            );
        }
        hermes_desktop_gpui::kpi::mark("resume_sent", &session_id);
        let accepted = self.call_hydrated(
            Operation::Resume(key),
            Resume {
                session_id,
                display_projection: true,
                omit_messages: false,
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
            self.send_tile(self.active, cx);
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
        if self.current_overlay().is_some() {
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
        } else if self.can_send() {
            self.send_tile(self.active, cx);
        }
        cx.notify();
    }

    fn send_tile(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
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
        if tile.running {
            self.send_busy(key, false, cx);
            return;
        }
        if tile.editing_message.is_none() {
            self.begin_optimistic_send(key, text.clone(), typed, cx);
        }
        let tile = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .expect("sending tile");
        // Publish the local row now; a fenced settings receipt releases its admission.
        if tile.editing_effort {
            return;
        }
        if let Some(row) = tile.editing_message {
            self.rewind_message(key, row, text, typed, cx);
        } else if tile.session.is_some() {
            self.submit_text(key, text, typed, cx);
        } else if tile.stored.is_none() {
            self.create_tile(key, Some((text, typed)), cx);
        }
    }

    fn submit_text(&mut self, key: u64, text: String, typed: bool, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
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
        let submitted_text = std::iter::once(text.as_str())
            .chain(
                tile.images
                    .iter()
                    .filter_map(|image| image.reference.as_deref()),
            )
            .collect::<Vec<_>>()
            .join("\n\n");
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
            send.text = submitted_text.clone();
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
                text: submitted_text,
                sequence,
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
        }
        cx.notify();
    }

    pub fn focus_draft(&self, window: &mut Window, cx: &App) {
        let draft = &self.tile().draft;
        draft.read(cx).focus.focus(window);
    }

    pub fn toggle_expanded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready || self.current_overlay().is_some() {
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

    pub fn new_tile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_chat(window, cx);
    }

    fn create_tile(&mut self, key: u64, text: Option<(String, bool)>, cx: &mut Context<Self>) {
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
            return;
        };
        if text.is_none() && tile.outbox.is_empty() {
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
        } else {
            self.fail_optimistic_send(key, true, cx);
        }
    }

    pub fn activate_tile(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.active != key {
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
            Overlay::Updates => self.check_backend_update(true, cx),
            Overlay::Palette => self.palette_input.read(cx).focus.focus(window),
            Overlay::Page(page) => {
                self.load_page(page, cx);
                if page == crate::pages::Page::Capabilities {
                    self.load_plugin_catalog(cx);
                }
            }
            Overlay::Workspaces => self.load_workspace_names(cx),
            Overlay::Appearance => {
                self.load_writing_style(cx);
                self.read_auto_archive(cx);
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
            cx.notify();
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
