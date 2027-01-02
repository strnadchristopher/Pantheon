//! Conclave keeps a second presentation on the Home tile, never a second attachment.
use super::{Editor, PastedImage, Tile, Workspace, older_messages::Older};
use crate::ui::ThreadView;
use gpui::{
    AppContext, Context, Entity, FocusHandle, ListAlignment, ListState, SharedString, Window, px,
};
use hermes_desktop_gpui::{
    chat_files::Artifact,
    conclave::{self, Header, Role, Turn, View},
    markdown::MdBlock,
    oracle_steps::{self, Steps},
    wire::{Event, Message, PendingAdmission, Snapshot},
};
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    sync::Arc,
};

pub(super) struct HomeViews {
    pub enabled: bool,
    pub view: View,
    pub turn: Turn,
    pub turn_generation: Option<u64>,
    steered: HashMap<u64, (String, String)>,
    links: RefCell<HashMap<SharedString, FocusHandle>>,
    other: Transcript,
    pub draft: Entity<Editor>,
    images: Vec<PastedImage>,
}

struct Transcript {
    messages: Vec<Message>,
    parsed: Vec<OnceCell<Arc<Vec<MdBlock>>>>,
    visible: Vec<usize>,
    artifacts: Vec<Artifact>,
    older: Older,
    list: ListState,
    tail: super::ThreadTail,
    animated_from: usize,
    thread: OnceCell<Entity<ThreadView>>,
    steps: Steps,
}

impl Transcript {
    fn new() -> Self {
        Self {
            list: ListState::new(0, ListAlignment::Bottom, px(800.)),
            messages: Vec::new(),
            parsed: Vec::new(),
            visible: Vec::new(),
            artifacts: Vec::new(),
            older: Older::default(),
            tail: Default::default(),
            animated_from: 0,
            thread: OnceCell::new(),
            steps: Steps::default(),
        }
    }
}

impl Tile {
    pub(super) fn home_views(&mut self, cx: &mut Context<Workspace>) -> &mut HomeViews {
        self.conclave.get_or_insert_with(|| {
            Box::new(HomeViews {
                enabled: false,
                view: View::Main,
                turn: Turn::default(),
                turn_generation: None,
                steered: HashMap::new(),
                links: RefCell::default(),
                other: Transcript::new(),
                draft: cx.new(|cx| Editor::new(cx, "Ask Hermes", false)),
                images: Vec::new(),
            })
        })
    }

    pub(crate) fn transcript_view(&self) -> Option<View> {
        self.conclave
            .as_ref()
            .filter(|views| views.enabled)
            .map(|views| views.view)
    }

    pub(crate) fn conclave_link_focus(
        &self,
        id: SharedString,
        cx: &mut Context<Workspace>,
    ) -> Option<FocusHandle> {
        let views = self.conclave.as_ref()?;
        Some(
            views
                .links
                .borrow_mut()
                .entry(id)
                .or_insert_with(|| cx.focus_handle())
                .clone(),
        )
    }

    pub(crate) fn showing_conclave(&self) -> bool {
        self.transcript_view() == Some(View::Conclave)
    }

    fn swap_home_transcript(&mut self) {
        let state = self.conclave.as_mut().expect("split Home");
        let other = &mut state.other;
        use std::mem::swap;
        swap(&mut self.messages, &mut other.messages);
        swap(&mut self.parsed_messages, &mut other.parsed);
        swap(&mut self.visible_messages, &mut other.visible);
        swap(&mut self.artifacts, &mut other.artifacts);
        swap(&mut self.older, &mut other.older);
        swap(&mut self.list, &mut other.list);
        swap(&mut self.list_tail, &mut other.tail);
        swap(&mut self.animated_from, &mut other.animated_from);
        swap(&mut self.thread, &mut other.thread);
        swap(&mut self.steps, &mut other.steps);
        state.view = if state.view == View::Main {
            View::Conclave
        } else {
            View::Main
        };
        self.list_stream_dirty = true;
    }

    pub(super) fn in_transcript<R>(
        &mut self,
        view: View,
        update: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let swap = self
            .transcript_view()
            .is_some_and(|current| current != view);
        if swap {
            self.swap_home_transcript();
        }
        let result = update(self);
        if swap {
            self.swap_home_transcript();
        }
        result
    }

    pub(super) fn reset_home_transcripts(&mut self) {
        let Some(view) = self.transcript_view() else {
            return;
        };
        for scope in [View::Main, View::Conclave] {
            self.in_transcript(scope, |tile| {
                tile.messages.clear();
                tile.parsed_messages.clear();
                tile.artifacts.clear();
                tile.steps = Steps::default();
                tile.older = Older::default();
                tile.reset_list();
            });
        }
        debug_assert_eq!(self.transcript_view(), Some(view));
        self.conclave.as_mut().expect("split Home").steered.clear();
    }

    pub(super) fn in_home_view<R>(&mut self, view: View, update: impl FnOnce(&mut Self) -> R) -> R {
        let swap = self
            .transcript_view()
            .is_some_and(|current| current != view);
        if swap {
            self.swap_home_draft();
        }
        let value = self.in_transcript(view, update);
        if swap {
            self.swap_home_draft();
        }
        value
    }

    fn swap_home_draft(&mut self) {
        let held: Vec<_> = self.held_files().collect();
        let (mut transfer, own): (Vec<_>, Vec<_>) = std::mem::take(&mut self.images)
            .into_iter()
            .partition(|image| held.contains(&image.id));
        let state = self.conclave.as_mut().expect("split Home");
        std::mem::swap(&mut self.draft, &mut state.draft);
        transfer.append(&mut state.images);
        self.images = transfer;
        state.images = own;
    }

    fn select_home_view(&mut self, view: View, cx: &mut Context<Workspace>) {
        if self.transcript_view() != Some(view) && self.transcript_view().is_some() {
            self.swap_home_transcript();
            self.swap_home_draft();
            self.selection.update(cx, |selection, _| {
                selection.clear();
                selection.texts.clear();
            });
            self.slash = Default::default();
            self.editing_message = None;
            self.sync_list_tail();
        }
    }

    pub(super) fn turn_view(&self) -> View {
        self.conclave
            .as_ref()
            .filter(|state| state.enabled)
            .map_or(View::Main, |state| state.turn.view)
    }

    pub(super) fn shows_turn(&self) -> bool {
        self.knows_turn_view()
            && self
                .transcript_view()
                .is_none_or(|view| view == self.turn_view())
    }

    pub(super) fn knows_turn_view(&self) -> bool {
        self.conclave
            .as_ref()
            .filter(|s| s.enabled)
            .is_none_or(|state| state.turn_generation == Some(self.generation))
    }

    pub(crate) fn shown_stream<'a>(&self, text: &'a str) -> &'a str {
        self.conclave
            .as_ref()
            .filter(|state| state.enabled)
            .map_or(text, |state| state.turn.after_steer(text))
    }

    pub(crate) fn turn_header(&self) -> Option<&Header> {
        self.conclave.as_ref()?.turn.sender.as_ref()
    }

    pub(super) fn home_turn_started(&mut self, event: &Event) {
        let generation = self.generation;
        if let Some(state) = self.conclave.as_mut().filter(|s| s.enabled) {
            state.turn.start(&event.payload);
            // A turn nobody announced waits for its stored rows, which say whether it shows here.
            state.turn_generation =
                (!hermes_desktop_gpui::main_chat::unannounced(event)).then_some(generation);
        }
    }

    pub(super) fn remember_main_steer(&mut self, id: u64, text: &str) {
        if let Some(state) = self
            .conclave
            .as_mut()
            .filter(|s| s.enabled && s.turn.steered)
        {
            state.turn.split_row = Some(id);
            state
                .steered
                .insert(id, (state.turn.before_steer.clone(), text.to_owned()));
        }
    }

    /// Leaves in `rows` what the shown view holds; the main chat's answer says what the page left out.
    pub(super) fn project_home_messages(
        &mut self,
        rows: &mut Vec<Message>,
    ) -> Option<hermes_desktop_gpui::main_chat::Page> {
        if let Some(state) = self.conclave.as_ref().filter(|s| s.enabled) {
            for row in rows.iter_mut() {
                if row.role == "assistant"
                    && let Some((prefix, after)) = row.row_id.and_then(|id| state.steered.get(&id))
                {
                    if state.view == View::Main {
                        row.audience = View::Main;
                        row.header = None;
                        row.text = Some(after.clone());
                        row.content = None;
                    } else {
                        row.audience = View::Conclave;
                        row.text = Some(prefix.clone());
                        row.content = None;
                    }
                }
            }
        }
        match self.transcript_view() {
            Some(View::Conclave) => {
                rows.retain_mut(|row| {
                    row.audience = View::of(row);
                    View::of(row) == View::Conclave
                        && (row.role != "tool"
                            || conclave::has_sent(&row.display_metadata)
                            || !row.recipients.is_empty())
                });
                None
            }
            view => {
                if let Some(view) = view {
                    rows.retain(|row| View::of(row) == view);
                }
                Some(self.main_chat.filter(rows))
            }
        }
    }

    pub(super) fn merge_steered_main_rows(&self, rows: &mut Vec<Message>) {
        let Some(state) = self
            .conclave
            .as_ref()
            .filter(|s| s.enabled && s.view == View::Main)
        else {
            return;
        };
        let first = rows.iter().find_map(|row| row.row_id).unwrap_or_default();
        let mut steered: Vec<_> = state.steered.iter().collect();
        steered.sort_unstable_by_key(|(id, _)| **id);
        for (&id, (_, text)) in steered {
            if id < first || text.is_empty() || rows.iter().any(|row| row.row_id == Some(id)) {
                continue;
            }
            let at = rows
                .iter()
                .position(|row| row.row_id.is_some_and(|other| other > id))
                .unwrap_or(rows.len());
            let mut message = Message::plain("assistant", text.clone());
            message.row_id = Some(id);
            rows.insert(at, message);
        }
    }

    pub(super) fn read_home_steps(&mut self, messages: &[Message], running: bool, generation: u64) {
        if let Some(view) = self.transcript_view() {
            if self.shows_turn() {
                let matching: Vec<_> = messages
                    .iter()
                    .filter(|row| {
                        View::of(row) == view
                            && !conclave::has_sent(&row.display_metadata)
                            && row.recipients.is_empty()
                    })
                    .cloned()
                    .collect();
                self.steps.read(&matching, running, generation);
            }
        } else {
            self.steps.read(messages, running, generation);
        }
    }

    pub(super) fn fence_home_stream(&mut self, snapshot: &mut Snapshot, same_session: bool) {
        if let Some(state) = self.conclave.as_mut().filter(|s| s.enabled)
            && (!same_session || state.turn_generation != Some(snapshot.execution_generation))
        {
            // A resume knows that the session is busy, but does not say which view owns the
            // partial reply. Do not paint an unscoped stream; its stored page will catch up.
            state.turn = Turn::default();
            state.turn_generation = None;
            if !same_session {
                state.steered.clear();
            }
            snapshot.stream_text = None;
            self.clear_stream();
        }
    }

    pub(super) fn composer_draft(&self, view: View) -> &Entity<Editor> {
        match view {
            View::Main => self.main_draft(),
            View::Conclave => self.conclave_draft().unwrap_or(&self.draft),
        }
    }

    /// Without the files of held messages, which are not part of the one being sent.
    pub(super) fn composer_images(&self, view: View) -> Vec<&PastedImage> {
        if self.sending_held_skill() {
            return Vec::new();
        }
        let images = match &self.conclave {
            Some(state) if state.enabled && state.view != view => &state.images,
            _ => &self.images,
        };
        images
            .iter()
            .filter(|image| !self.held_files().any(|id| id == image.id))
            .collect()
    }

    /// The files just restored belong to the Conclave composer, which is not the one on screen.
    pub(super) fn park_conclave_images(&mut self, cx: &mut Context<Workspace>) {
        let images = std::mem::take(&mut self.images);
        self.home_views(cx).images = images;
    }

    /// The message being sent waited in the outbox, so nothing on the composer is part of it.
    pub(super) fn sending_held_skill(&self) -> bool {
        self.optimistic
            .as_ref()
            .is_some_and(|send| send.held_skill && send.visible())
    }

    pub(super) fn submit_view(&self) -> View {
        if self
            .submission
            .pending()
            .is_some_and(|sent| sent.voice_input.is_some())
        {
            return View::Main;
        }
        self.optimistic
            .as_ref()
            .filter(|send| send.visible() || self.submission.pending().is_some())
            .map_or_else(
                || self.transcript_view().unwrap_or_default(),
                |send| send.audience,
            )
    }

    pub(super) fn push_view_message(&mut self, view: View, mut row: Message) {
        row.audience = view;
        self.in_transcript(view, |tile| tile.push_message(row));
    }

    pub(super) fn push_turn_message(&mut self, mut row: Message) {
        self.tag_turn_row(&mut row);
        self.push_view_message(row.audience, row);
    }

    /// The notice that started this turn, unless it is one the main agent's chat leaves out.
    pub(super) fn push_turn_notice(&mut self, event: &Event, home: bool) {
        let Some(kind) = event.text("display_kind").filter(|kind| *kind != "hidden") else {
            return;
        };
        let mut notice = Message::plain(
            "system",
            event
                .text("text")
                .or_else(|| event.text("display_text"))
                .unwrap_or("")
                .to_owned(),
        );
        notice.display_kind = Some(kind.into());
        notice.display_metadata = serde_json::json!({"display_text": event.text("display_text")});
        if hermes_desktop_gpui::transcript::is_machine_notice(&notice)
            && !(home
                && self.turn_view().is_main()
                && hermes_desktop_gpui::main_chat::is_notice(&notice))
        {
            self.push_turn_message(notice);
        }
    }

    pub(super) fn shows_submission(&self) -> bool {
        self.transcript_view()
            .is_none_or(|view| view == self.submit_view())
    }

    pub(super) fn main_draft(&self) -> &Entity<Editor> {
        if self.showing_conclave() {
            &self.conclave.as_ref().expect("split Home").draft
        } else {
            &self.draft
        }
    }

    pub(super) fn conclave_draft(&self) -> Option<&Entity<Editor>> {
        self.conclave.as_ref().map(|state| {
            if self.showing_conclave() {
                &self.draft
            } else {
                &state.draft
            }
        })
    }

    pub(super) fn tag_turn_row(&self, row: &mut Message) {
        row.audience = self.turn_view();
        if row.role == "user" {
            row.header = self.turn_header().cloned();
        }
    }

    pub(super) fn main_steer(&mut self, view: View) {
        if view != View::Main || !self.running {
            return;
        }
        let Some(state) = self.conclave.as_mut().filter(|s| s.enabled) else {
            return;
        };
        let sender = state.turn.sender.clone();
        if state.turn.steer_from_main(&self.stream) && !self.stream.is_empty() {
            let mut row = Message::plain("assistant", self.stream.clone());
            row.header = sender;
            self.push_view_message(View::Conclave, row);
            self.sync_list_tail();
        }
    }

    /// A main-chat message, from any device, joined the running turn. True when the turn ended without reading
    /// it: the reply already split between the two chats has to be read again.
    pub(super) fn follow_main_steer(&mut self) -> bool {
        if self.pending.iter().any(|row| row.steers_main()) {
            self.main_steer(View::Main);
        }
        let pending = std::mem::take(&mut self.pending);
        let back = self.take_back_turn(&pending);
        self.pending = pending;
        back
    }

    /// Forgets a turn's split once `pending` shows that it read no joined message.
    pub(super) fn take_back_turn(&mut self, pending: &[PendingAdmission]) -> bool {
        let Some(state) = self.conclave.as_mut().filter(|s| s.enabled) else {
            return false;
        };
        if !state.turn.handed_back(pending) {
            return false;
        }
        if let Some(id) = state.turn.split_row.take() {
            state.steered.remove(&id);
        }
        self.transcript_etag = None;
        true
    }

    pub(super) fn record_home_tool(
        &mut self,
        event: &Event,
        generation: u64,
        main: Option<Header>,
    ) -> bool {
        let Some(state) = self.conclave.as_ref().filter(|s| s.enabled) else {
            return self.steps.record(generation, &event.kind, &event.payload);
        };
        let delivered = event.kind == "tool.complete" && conclave::has_sent(&event.payload);
        if !delivered && !self.knows_turn_view() {
            return false;
        }
        let view = state.turn.tool_view(&event.kind, &event.payload);
        let turn_view = state.turn.view;
        let Some(id) = event.text("tool_id") else {
            return false;
        };
        if delivered {
            let prior = self.in_transcript(turn_view, |tile| tile.steps.remove(generation, id));
            let mut row = oracle_steps::tool_row(prior, id, &event.kind, &event.payload);
            row.header = serde_json::from_value(event.payload["header"].clone())
                .ok()
                .or(main);
            row.recipients =
                serde_json::from_value(event.payload["recipients"].clone()).unwrap_or_default();
            self.push_view_message(view, row);
            true
        } else {
            self.in_transcript(view, |tile| {
                tile.steps.record(generation, &event.kind, &event.payload)
            })
        }
    }
}

impl Workspace {
    /// Alert and sidebar feeds are server-authored. Never turn a Home Conclave signal into
    /// a desktop alert or a main-chat preview, even if an owner emits a tagged item.
    pub(super) fn quiet_conclave_event(&self, event: &Event) -> bool {
        if !self.conclave_supported()
            || event
                .session_id
                .as_deref()
                .is_some_and(|id| !self.home_session(id))
        {
            return false;
        }
        let tagged = event.payload["audience"] == "conclave";
        match event.kind.as_str() {
            "session.latest" => {
                tagged
                    || event.session_id.as_deref().is_some_and(|id| {
                        self.home_session(id)
                            && self
                                .home
                                .saved
                                .key
                                .and_then(|key| self.tile_ref(key))
                                .is_some_and(|tile| {
                                    tile.running
                                        && tile.knows_turn_view()
                                        && tile.turn_view() == View::Conclave
                                        && event
                                            .generation()
                                            .is_none_or(|generation| generation == tile.generation)
                                })
                    })
            }
            "home.attention.changed" => tagged,
            _ => false,
        }
    }

    pub(super) fn conclave_supported(&self) -> bool {
        self.home_enabled() && self.home.offered.conclave
    }

    pub(super) fn offer_conclave(&mut self, supported: bool, cx: &mut Context<Self>) {
        self.home.offered.conclave = supported;
        if let Some(key) = self.home.saved.key {
            self.configure_home_views(key, cx);
        }
    }

    pub(super) fn configure_home_views(&mut self, key: u64, cx: &mut Context<Self>) {
        let supported = self.conclave_supported();
        if let Some(tile) = self.tile_mut(key) {
            if supported {
                let existing = tile.conclave.is_some();
                let state = tile.home_views(cx);
                state.enabled = true;
                if !existing {
                    Self::watch_draft(&state.draft, cx);
                }
            } else if tile.conclave.is_some() {
                tile.select_home_view(View::Main, cx);
                if let Some(state) = &mut tile.conclave {
                    state.enabled = false;
                }
            }
        }
    }

    pub(super) fn select_home_transcript(
        &mut self,
        key: u64,
        view: View,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.configure_home_views(key, cx);
        if let Some(tile) = self.tile_mut(key) {
            tile.select_home_view(view, cx);
            tile.draft.read(cx).focus.focus(window);
        }
    }

    pub(crate) fn home_header(&self, session_id: &str) -> Header {
        Header {
            role: Role::Main,
            agent_name: self.home_name().into(),
            project: None,
            thread_title: None,
            session_id: self
                .home
                .saved
                .session
                .clone()
                .unwrap_or_else(|| session_id.to_owned()),
        }
    }
}
