//! What one chat tile does with its own state: installing a snapshot, streaming and revealing a
//! reply, and mapping list rows to messages. `Tile` itself is declared in `workspace.rs`.

use super::*;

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

    pub(super) fn transition_submission(&mut self, target: Submission) -> Submission {
        self.submission
            .transition(target)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    pub(super) fn take_recovery(&mut self) -> Option<Recovery> {
        self.submission.recovery()?;
        match self.transition_submission(Submission::Idle) {
            Submission::Recovery(recovery) => Some(recovery),
            _ => unreachable!("checked recovery submission"),
        }
    }

    /// The words of a sent message; the references that closed it become named chips again.
    pub(super) fn take_references(&mut self, text: &str, cx: &mut Context<Workspace>) -> String {
        let (body, references) = hermes_desktop_gpui::session_ref::detach(text, |last| {
            self.images
                .iter()
                .any(|image| image.reference.as_deref() == Some(last))
        });
        let chips =
            !references.is_empty() || self.images.iter().any(|image| image.reference.is_some());
        let body = if chips && body == ATTACHED_ONLY {
            ""
        } else {
            body
        };
        for reference in references {
            if self
                .images
                .iter()
                .any(|image| image.reference.as_deref() == Some(reference))
            {
                continue;
            }
            let name = session_links::SessionLinks::chip_name(reference, cx);
            self.push_reference(name, reference.to_owned());
        }
        body.to_owned()
    }

    /// Puts a message that was not delivered back on the composer, above what is there.
    pub(super) fn restore_message(&mut self, text: &str, cx: &mut Context<Workspace>) {
        let mut text = self.take_references(text, cx);
        self.draft.update(cx, |editor, cx| {
            if !text.is_empty() && !editor.text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&editor.text);
            editor.set_text(text, cx);
        });
    }

    pub(super) fn push_reference(&mut self, name: String, reference: String) {
        self.next_image += 1;
        self.images.push(PastedImage {
            id: self.next_image,
            name,
            ext: "",
            bytes: Vec::new(),
            staged: None,
            reference: Some(reference),
            error: None,
            uploading: false,
            source: None,
            preview: None,
            duration_s: None,
        });
    }

    /// A normal send is on its way to the gateway but not submitted yet.
    pub(super) fn is_preparing_send(&self) -> bool {
        self.optimistic.as_ref().is_some_and(|send| {
            send.phase == hermes_desktop_gpui::optimistic_send::Phase::Preparing
        })
    }

    pub fn has_thread(&self) -> bool {
        self.is_updates()
            || !self.messages.is_empty()
            || self.running
            || self.has_pending_submission()
            || !self.outbox.is_empty()
    }

    /// A message this window still has to get to the gateway without the person's help.
    pub(super) fn has_undelivered(&self) -> bool {
        self.outbox.iter().any(|entry| entry.kept.is_none())
            || self
                .optimistic
                .as_ref()
                .is_some_and(|send| send.in_flight() || send.waiting())
    }

    pub fn prevents_update_restart(&self) -> bool {
        self.running
            || self.submission.pending().is_some()
            || self.creating.is_some()
            || self
                .outbox
                .iter()
                .any(|entry| entry.kept.is_none() || !entry.files.is_empty())
    }

    pub(crate) fn is_updates(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|snapshot| snapshot.info.source.as_deref())
            == Some("updates")
    }

    pub(super) fn new(key: u64, cx: &mut Context<Workspace>) -> Self {
        let selection = cx.new(crate::transcript_selection::Selection::new);
        let subscription = cx.subscribe(
            &selection,
            move |app, _, request: &crate::transcript_selection::OpenArtifact, cx| {
                app.open_artifact(key, request.0.as_str(), cx)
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
            conclave: None,
            artifacts: Vec::new(),
            preview: false,
            key,
            images: Vec::new(),
            next_image: 0,
            staging: false,
            send_waits: None,
            picking_attachments: false,
            media_input: Default::default(),
            title: "New chat".into(),
            draft: cx.new(|cx| Editor::new(cx, "Ask Hermes", false)),
            child_session: None,
            selection,
            _selection_subscriptions: [subscription, media, copy, view, file],
            editing_message: None,
            older: Default::default(),
            main_chat: Default::default(),
            arrivals: Default::default(),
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
            held_session: None,
            held_running: false,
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
            subagent_bar: Rc::default(),
            activity_bottom: Rc::new(Cell::new(px(0.))),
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
            usage_hold: Default::default(),
            stored: None,
            generation: 0,
            sequence: 0,
            live_activity: Default::default(),
            steps: Default::default(),
            tool: None,
            interrupting: false,
            approvals: Default::default(),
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
            send_attempts: 0,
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

    /// Whose newest message `entry` is, if it is one: the only rows that can be arriving.
    pub(crate) fn newest_role(&self, entry: &ThreadItem) -> Option<&'static str> {
        let index = match entry {
            ThreadItem::PendingSubmission => return Some("user"),
            ThreadItem::Stream => return Some("assistant"),
            ThreadItem::Message(index) => *index,
            _ => return None,
        };
        let (role, still_coming) = match self.messages.get(index)?.role.as_str() {
            "user" => ("user", self.has_pending_submission()),
            "assistant" => ("assistant", self.has_stream_item()),
            _ => return None,
        };
        let newest = self
            .visible_messages
            .iter()
            .rev()
            .find(|&&other| self.messages[other].role == role);
        (!still_coming && newest == Some(&index)).then_some(role)
    }

    /// True when the rows on screen have to be read again (`follow_main_steer`).
    pub(super) fn install(&mut self, hydrated: HydratedSnapshot, home: bool) -> bool {
        let HydratedSnapshot {
            mut snapshot,
            mut messages,
            mut parsed_tail,
            mut artifacts,
            older,
        } = hydrated;
        let same_session = self.stored.as_ref() == Some(&snapshot.stored_session_id);
        let not_modified =
            same_session && snapshot.not_modified == Some(true) && self.transcript_etag.is_some();
        if same_session && home && !not_modified {
            self.take_back_turn(&snapshot.pending); // before its rows are split between the two chats
        }
        let is_delta = same_session
            && !home
            && snapshot.delta == Some(true)
            && snapshot
                .base_display_count
                .is_some_and(|base| base <= self.messages.len());
        let mut scroll_position =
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
        if !same_session {
            self.usage_hold = Default::default();
            self.main_chat = Default::default();
        }
        self.usage_hold.resumed(&snapshot.usage_hold);
        if !same_session {
            self.live_activity = Default::default();
        } else if home {
            self.live_activity.restart_home();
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
            let unstored = hermes_desktop_gpui::user_echo::keep_opening_prompts(
                &self.messages,
                &mut messages,
                &snapshot.pending,
                self.submission.pending().map(|sent| sent.text.as_str()),
                self.transcript_view(),
            );
            retain_elapsed(&live_tail, &mut messages);
            busy_input::retain_busy_inputs(&live_tail, &mut messages);
            hermes_desktop_gpui::chat_files::merge_artifacts(&mut self.artifacts, artifacts);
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
            self.stored_display_count = self.messages.len() - unstored;
        } else {
            let unstored = hermes_desktop_gpui::user_echo::keep_opening_prompts(
                &[],
                &mut messages,
                &snapshot.pending,
                self.submission.pending().map(|sent| sent.text.as_str()),
                self.transcript_view(),
            );
            if same_session {
                retain_elapsed(&self.messages, &mut messages);
                busy_input::retain_busy_inputs(&self.messages, &mut messages);
            }
            let mut page = None;
            if home {
                self.read_home_steps(&messages, snapshot.running, snapshot.execution_generation);
                page = self.project_home_messages(&mut messages);
                if same_session {
                    self.merge_steered_main_rows(&mut messages);
                }
                if self.transcript_view().is_some() {
                    artifacts = hermes_desktop_gpui::chat_files::collect_artifacts(&messages);
                }
                parsed_tail.clear(); // The projected row indices may have changed.
            }
            if same_session {
                super::older_messages::keep_thinking(&self.messages, &mut messages);
            }
            if page.is_some()
                && same_session
                && hermes_desktop_gpui::main_chat::brings_reply(&self.messages, &messages)
            {
                self.arrivals.reply(Instant::now());
            }
            // Only the newest page came: the older rows already read stay above it.
            let kept = if older.is_some() && same_session && !self.older.rewritten {
                hermes_desktop_gpui::transcript::loaded_above(&self.messages, &messages)
            } else {
                0
            };
            if kept > 0 {
                messages.splice(0..0, self.messages[..kept].iter().cloned());
                hermes_desktop_gpui::chat_files::merge_artifacts(&mut self.artifacts, artifacts);
            } else {
                let first = |rows: &[Message]| rows.iter().find_map(|row| row.row_id);
                if older.is_some() && first(&self.messages) != first(&messages) {
                    // Another stretch of the chat: a place counted in the old rows means nothing.
                    scroll_position = None;
                    if self.shows_submission()
                        && let Some(send) = &mut self.optimistic
                    {
                        send.rebase(messages.iter().map(|row| row.row_id));
                    }
                }
                self.artifacts = artifacts;
                self.older = super::older_messages::Older::from(older);
                if let Some(page) = page {
                    self.main_chat.starts_with(page);
                }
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
                    .zip(messages.iter_mut().zip(&parsed))
                {
                    if old.role != new.role || old.text_str() != new.text_str() {
                        continue;
                    }
                    // A row read before the gateway stored it has no time of its own yet.
                    new.timestamp = new.timestamp.or(old.timestamp);
                    if let Some(blocks) = cell.into_inner() {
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
            self.stored_display_count = self.messages.len() - unstored;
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
        if self.shows_submission()
            && let Some(send) = &mut self.optimistic
        {
            if send.reconcile(
                self.messages
                    .iter()
                    .enumerate()
                    .map(|(index, message)| (index, message.role.as_str(), message.text())),
            ) {
                if self.submission.recovery().is_some() {
                    self.take_recovery();
                }
                self.clear_sent_images();
            }
        }
        self.turn_clock = TurnClock::default();
        self.completing = None;
        self.resume_after_reveal = false;
        self.fence_home_stream(&mut snapshot, same_session);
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
        let reread = self.follow_main_steer();
        self.prompts = std::mem::take(&mut snapshot.prompts);
        self.approvals
            .answers
            .follow(&self.prompts, std::time::Instant::now());
        self.approvals.install(snapshot.missed_approval.take());
        if self.cwd != snapshot.info.cwd {
            self.live_activity.git = None;
            self.live_activity.files = None;
        }
        self.cwd = snapshot.info.cwd.take();
        self.canonical_bot_chat = snapshot.info.canonical_bot_chat == Some(true);
        self.session = Some(snapshot);
        self.held_session = None;
        self.held_running = false;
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
        reread
    }

    pub(super) fn hold_session(&mut self) {
        if let Some(session) = self.session.take() {
            self.held_session = Some(session);
            self.held_running = self.running;
        }
    }

    /// The session to draw. Anything that acts reads `session`, which is only ever a live one.
    pub(crate) fn shown_session(&self) -> Option<&Snapshot> {
        self.session.as_ref().or(self.held_session.as_ref())
    }

    /// Show a closed chat's last transcript while its resume runs (`ClosedTranscript`).
    pub(super) fn install_preview(&mut self, closed: ClosedTranscript) {
        self.artifacts = closed.artifacts;
        self.messages = closed.messages;
        self.older = super::older_messages::Older::from(closed.older);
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
    pub(super) fn drop_preview(&mut self) {
        if std::mem::take(&mut self.preview) {
            self.artifacts.clear();
            self.messages.clear();
            self.parsed_messages.clear();
            self.older = Default::default();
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
    pub(super) fn closed_transcript(self) -> Option<ClosedTranscript> {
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
            older: self.older.cursor,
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

    pub(super) fn has_pending_submission(&self) -> bool {
        self.shows_submission()
            && self.optimistic.as_ref().map_or(
                self.submission.pending().is_some() && !self.submission_completed(),
                |send| send.visible(),
            )
    }

    pub(crate) fn has_stream_item(&self) -> bool {
        self.shows_turn() && !self.shown_stream(&self.stream).is_empty()
    }

    pub(crate) fn has_working_item(&self) -> bool {
        // A lost connection leaves the row where it was until the chat is read again.
        let held = self.session.is_none() && self.held_running;
        self.shows_turn()
            && (self.running || held)
            && (self.shown_stream(&self.stream).is_empty()
                || self.tool.is_some()
                || !self.steps.of(self.generation).is_empty())
    }

    pub(super) fn current_thread_tail(&self) -> ThreadTail {
        ThreadTail {
            has_updates: self.is_updates(),
            visible_len: self.visible_messages.len(),
            has_pending: self.has_pending_submission(),
            pending_failed: self
                .optimistic
                .as_ref()
                .is_some_and(|send| send.needs_person()),
            has_stream: self.has_stream_item(),
            outbox: self
                .outbox
                .iter()
                .filter(|entry| {
                    self.transcript_view()
                        .is_none_or(|view| entry.audience == view)
                })
                .map(|entry| match entry.delivery {
                    _ if entry.kept.is_some() => 4,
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
    pub(crate) fn place_spoken(&mut self, lines: &[hermes_desktop_gpui::voice::SpokenLine]) {
        if self.showing_conclave() {
            return;
        }
        use hermes_desktop_gpui::voice::{ROLE, placements};
        let had = self.messages.iter().any(|message| message.role == ROLE);
        if lines.is_empty() && !had {
            return;
        }
        // Rows that already arrived must not replay their entrance because captions moved them.
        let settled = self.animated_from >= self.messages.len();
        let position = self.is_scrolled_up().then(|| {
            let top = self.list.logical_scroll_top();
            let row = self
                .visible_messages
                .get(top.item_ix)
                .and_then(|index| self.messages.get(*index)?.row_id);
            (row, top)
        });
        let (messages, parsed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.messages)
            .into_iter()
            .zip(std::mem::take(&mut self.parsed_messages))
            .filter(|(message, _)| message.role != ROLE)
            .unzip();
        let whole = self.older.cursor.is_none();
        let lines: Vec<_> = lines
            .iter()
            .filter(|line| whole || !line.above(&messages))
            .cloned()
            .collect();
        let placed = placements(&messages, &lines);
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
        self.reset_list();
        if let Some((row, mut position)) = position {
            // Captions placed above the reader push their row down.
            if let Some(index) = row.and_then(|row| {
                self.visible_messages
                    .iter()
                    .position(|index| self.messages[*index].row_id == Some(row))
            }) {
                position.item_ix = index;
            }
            self.list.scroll_to(position);
        }
    }

    pub(super) fn reset_list(&mut self) {
        self.visible_messages =
            hermes_desktop_gpui::activity_state::visible_indices(&self.messages, self.running);
        self.list_tail = self.current_thread_tail();
        self.list_stream_dirty = false;
        self.list.reset(self.list_tail.total());
    }

    pub(super) fn push_message(&mut self, mut message: Message) {
        message
            .timestamp
            .get_or_insert_with(hermes_desktop_gpui::clock::now);
        if !self.showing_conclave() && message.display_kind.as_deref() != Some("hidden") {
            match message.role.as_str() {
                "user" => self.arrivals.user_row(&message.text_str(), Instant::now()),
                // A streamed reply came in with its first words.
                "assistant" if self.stream.is_empty() => self.arrivals.reply(Instant::now()),
                _ => {}
            }
        }
        let msg_ix = self.messages.len();
        let visible = message.display_kind.as_deref() != Some("hidden")
            || transcript_live::has_reasoning(&message);
        hermes_desktop_gpui::chat_files::merge_live_artifacts(&mut self.artifacts, &message);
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
            Arc::new(if message.role == "assistant" {
                markdown::parse_assistant(&message.text_str())
            } else {
                hermes_desktop_gpui::user_images::blocks(message)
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
        let mut outbox = self.outbox.iter().enumerate().filter(|(_, entry)| {
            self.transcript_view()
                .is_none_or(|view| entry.audience == view)
        });
        if let Some((index, _)) = outbox.nth(ix) {
            return Some(ThreadItem::Outbox(index));
        }
        ix = ix.saturating_sub(self.list_tail.outbox.len());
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
            self.push_view_message(message.audience, message);
            self.clear_stream();
        }
    }

    pub(crate) fn skip_reveal(&mut self) {
        if self.reveal.done(&self.stream) && !self.reveal.fading() && self.completing.is_none() {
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
        let fading = self.reveal.fading();
        let more = self.reveal.tick(&self.stream, now);
        if fading || self.reveal.shown() != prev {
            self.mark_stream_changed();
        }
        if !more && self.completing.is_some() {
            self.flush_completing();
            return false;
        }
        // The next delta wakes the view. A tool may run for minutes after
        // the last character has faded in; don't redraw that same text at vsync.
        more
    }

    pub(super) fn clear_stream(&mut self) {
        self.stream.clear();
        self.stream_utf16 = 0;
        self.reveal.reset();
        self.completing = None;
        self.list_stream_dirty = true;
    }

    pub(super) fn set_stream(&mut self, text: String) {
        self.stream_utf16 = text.encode_utf16().count();
        self.stream = text;
        self.reveal.skip_to_end(&self.stream);
        self.list_stream_dirty = true;
    }
}
