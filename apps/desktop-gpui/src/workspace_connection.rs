//! The gateway connection: dialing, losing and retrying it, and sending a call whose reply comes
//! back as an `Operation`. The replies are handled in `workspace_replies.rs`.

use super::*;

/// `docs/delivery-contract.md` §6: a blip shorter than this shows nothing.
const NOTICE_AFTER: Duration = Duration::from_secs(2);
/// The redials are far enough apart by now that a person may want to press for one.
const OFFER_AFTER: Duration = Duration::from_secs(15);

impl Workspace {
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.reconnect_attempts = 0;
        self.dial(cx);
    }

    pub(super) fn dial(&mut self, cx: &mut Context<Self>) {
        self.end_voice(None);
        self.connection += 1;
        let generation = self.connection;
        self.routines.disconnect();
        self.job_chat.disconnect();
        self.notices.disconnect();
        self.results.disconnect();
        self.artifacts.disconnect();
        self.fleet.disconnect();
        self.avatars.disconnect();
        self.screen.disconnect(cx);
        self.system.disconnect();
        self.home_disconnected();
        self.gateway = None;
        self.hold_oracle();
        self.hold_runtime();
        self.active_chats.disconnect();
        self.disconnect_transcript_media(cx);
        self.requests.clear();
        for tile in &mut self.tabs {
            if let Some(offer) = &mut tile.turn_retry {
                offer.pending = false;
            }
            tile.usage_hold.disconnected();
        }
        self.pantheon.disconnect_projects();
        self.native.host.disconnect();
        self.cleanup.reset();
        self.prompt_cap.reset();
        self.approval_settings = Default::default();
        self.credentials = Default::default();
        self.stt = Default::default();
        self.stt_scope = None;
        self.voice_access = Default::default();
        self.clear_live_default();
        self.updates.busy = false;
        self.updates.opening = false;
        self.held.clear();
        self.refresh_after_snapshot.clear();
        self.closed_transcripts.clear();
        self.board_disconnected(cx);
        self.configured = false;
        self.pending_setup = None;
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
        self.inbox.loading = false;
        self.listing = false;
        self.history.loading = false;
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

    pub(super) fn disconnected(&mut self, reason: String, cx: &mut Context<Self>) {
        self.end_voice(Some(hermes_desktop_gpui::voice::failure_label(
            "disconnected",
        )));
        if !self.opened_chat {
            self.boot_recovery.open();
        }
        self.connection += 1;
        self.gateway = None;
        self.hold_oracle();
        self.hold_runtime();
        self.active_chats.disconnect();
        self.pending_setup = None;
        self.disconnect_transcript_media(cx);
        self.requests.clear();
        self.pantheon.disconnect_projects();
        self.file_viewer.disconnect();
        self.context_use.disconnect();
        self.next_prompts.disconnect();
        self.screen.disconnect(cx);
        self.system.disconnect();
        self.routines.disconnect();
        self.job_chat.disconnect();
        self.notices.disconnect();
        self.results.disconnect();
        self.artifacts.disconnect();
        self.fleet.disconnect();
        self.avatars.disconnect();
        self.home_disconnected();
        self.native.host.disconnect();
        self.cleanup.reset();
        self.prompt_cap.reset();
        self.approval_settings = Default::default();
        self.credentials = Default::default();
        self.stt = Default::default();
        self.stt_scope = None;
        self.voice_access = Default::default();
        self.clear_live_default();
        self.held.clear();
        self.refresh_after_snapshot.clear();
        self.closed_transcripts.clear();
        self.board_disconnected(cx);
        self.inbox.loading = false;
        self.listing = false;
        self.history.loading = false;
        self.transition_boot(Boot::Offline);
        self.report_error(reason);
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
                send.hold();
            }
            tile.send_attempts = 0;
            // An upload cut off here has no reply to wait for; the resend uploads it again.
            tile.staging = false;
            tile.send_waits = None;
            for image in &mut tile.images {
                image.uploading = false;
            }
            if let Some(entry) = tile.outbox.first_mut()
                && let Some(failed) = entry.delivery.transition(OutboxDelivery::Failed {
                    retry_on_attach: true,
                })
            {
                entry.delivery = failed;
            }
            if tile.submission.pending().is_some()
                && tile.optimistic.as_ref().is_some_and(|send| send.waiting())
            {
                tile.transition_submission(Submission::Idle);
            } else if let Some(sent) = tile.submission.pending() {
                tile.transition_submission(Submission::Recovery(Recovery {
                    text: sent.text.clone(),
                    uncertain: true,
                }));
            }
            if tile.busy_input
                && let Some(message) = tile
                    .messages
                    .iter()
                    .rev()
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
            tile.hold_session();
            tile.refreshing = false;
            tile.running = false;
            tile.turn_clock = TurnClock::default();
            tile.interrupting = false;
            tile.approvals.disconnected();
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
        }
        let held: BTreeSet<_> = self
            .tabs
            .iter()
            .filter_map(|tile| tile.shown_session())
            .map(|session| session.session_id.clone())
            .collect();
        self.activity.retain(|id, _| held.contains(id));
        // Only a drop that is being redialled counts as an outage; `transport_lost` restores it.
        self.outage_since = None;
    }

    /// The next connection may offer something else, so nothing is *called* on the strength of the
    /// old one, but until it answers the screen keeps drawing what the old one offered.
    fn hold_runtime(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            self.held_runtime = Some(runtime);
        }
    }

    /// Another machine or profile: nothing the last one offered may stay on screen.
    pub(super) fn forget_connection(&mut self) {
        self.runtime = None;
        self.held_runtime = None;
        self.gateway_features.clear();
        self.notices.forget();
        self.activity.clear();
        self.activity_rows.clear();
        self.waiting.clear();
        self.chrome.approval = None;
        self.chrome.default_effort = None;
        self.models.quotas.clear();
        self.outage_since = None;
    }

    /// An open chat whose gateway is not answering.
    pub(crate) fn link_lost(&self) -> bool {
        self.opened_chat && matches!(self.boot, Boot::Reconnecting | Boot::Offline)
    }

    /// What to say about the connection. Nothing for the first 2 seconds, so a blip is invisible, and
    /// then one steady word: redialling swings `boot` between two states several times a minute.
    pub(crate) fn connection_notice(&self) -> Option<&'static str> {
        if !self.link_lost() || self.update_explains_outage() {
            return None;
        }
        match self.outage_since {
            Some(since) => (since.elapsed() >= NOTICE_AFTER).then_some("Reconnecting"),
            None if self.boot == Boot::Offline => Some("Disconnected"),
            None => Some("Reconnecting"),
        }
    }

    pub(crate) fn outage_is_long(&self) -> bool {
        self.outage_since
            .is_some_and(|since| since.elapsed() >= OFFER_AFTER)
    }

    /// A turn that was running when the link dropped is drawn as running until the chat is read again.
    pub(crate) fn turn_shown(&self, tile: &Tile) -> bool {
        tile.running
            || tile.session.is_none() && tile.held_running && (self.link_lost() || tile.refreshing)
    }

    pub(super) fn transport_lost(&mut self, reason: String, cx: &mut Context<Self>) {
        // A reply can no longer arrive: park whatever a closed tile still held.
        self.finish_closing(true, cx);
        let outage = self.outage_since;
        self.disconnected(reason, cx);
        if !self.opened_chat {
            return;
        }
        self.outage_since = outage.or_else(|| {
            for after in [NOTICE_AFTER, OFFER_AFTER] {
                let timer = cx.background_executor().timer(after);
                cx.spawn(async move |app, cx| {
                    timer.await;
                    let _ = app.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            Some(Instant::now())
        });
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

    pub(super) fn read_transcript_media(&mut self, key: u64, path: &str, cx: &mut Context<Self>) {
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

    pub(super) fn finish_transcript_media(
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

    pub(super) fn disconnect_transcript_media(&self, cx: &mut Context<Self>) {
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

    pub(super) fn call<M: Method>(
        &mut self,
        operation: Operation,
        params: M,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(operation, Operation::Board(_)) && !self.board_supported() {
            return false;
        }
        self.call_with(operation, params, false, cx)
    }

    /// `call` for a reply the reader thread decodes and prepares itself (a session snapshot).
    pub(super) fn call_hydrated<M: Method>(
        &mut self,
        operation: Operation,
        params: M,
        cx: &mut Context<Self>,
    ) -> bool {
        self.call_with(operation, params, true, cx)
    }

    pub(super) fn call_with<M: Method>(
        &mut self,
        operation: Operation,
        params: M,
        hydrated: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        // Every road that admits a prompt (composer, outbox, voice, busy queue) names it here, so its
        // message.start echo is recognised as this window's own. A steer's queued attachments carry
        // an owner-made id: their echo paints the row with the images when that turn starts.
        if M::NAME == Submit::NAME || M::NAME == Steer::NAME {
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
                    | Operation::Files(_)
                    | Operation::TranscriptImage { .. }
                    | Operation::NativeInventory
                    | Operation::NativeToggle
                    | Operation::Capabilities
                    | Operation::DeclareDevice
                    | Operation::Manage(..)
                    | Operation::Workflow(..)
                    | Operation::Routines(_)
                    | Operation::Results
                    | Operation::Changes
                    | Operation::Fleet
                    | Operation::FleetControl(_)
                    | Operation::Artifacts(_)
                    | Operation::ArtifactPicture(_)
                    | Operation::Pets(_)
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
                    | Operation::ApprovalSettings(_)
                    | Operation::Credentials(_)
                    | Operation::VoiceAccess(_)
                    | Operation::ReadUiSettings
                    | Operation::WriteUiSettings
                    | Operation::ReadWritingStyle
                    | Operation::ReadUpstream
                    | Operation::OpenUpdates(_)
                    | Operation::BackendCheck
                    | Operation::BackendApply
                    | Operation::BackendRestart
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
                    | Operation::NewestMessages(_)
                    | Operation::Peek(_)
                    | Operation::ReadThinking(..)
                    | Operation::OlderMessages(..)
                    | Operation::Submit(_)
                    | Operation::VoiceSubmit(..)
                    | Operation::VoiceSteer(..)
                    | Operation::PromptHistoryAdd
                    | Operation::ReadStt
                    | Operation::VoiceDefault(_)
                    | Operation::RetryTurn(..)
                    | Operation::ReadUsageHold(..)
                    | Operation::ReadLogin { .. }
                    | Operation::ExpandWaiting { .. }
                    | Operation::ChooseUsageHold { .. }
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
                    | Operation::SettleMissed(..)
                    | Operation::Detach
                    | Operation::Shell(_)
                    | Operation::Pantheon(_)
                    | Operation::Board(_)
                    | Operation::Attention(_)
                    | Operation::Notices(_)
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
                                Reply::Refused(format!(
                                    "{} {}",
                                    hermes_desktop_gpui::delivery::UNANSWERED,
                                    M::NAME
                                )),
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
                        | Operation::BackendRestart
                        | Operation::BackendStage
                        | Operation::PluginCatalog
                        | Operation::PluginInstallCreate(_)
                        | Operation::PluginInstallSubmit(_)
                        | Operation::Workflow(..)
                        | Operation::Routines(..)
                        | Operation::Files(..)
                        | Operation::Results
                        | Operation::Changes
                        | Operation::Fleet
                        | Operation::FleetControl(_)
                        | Operation::Artifacts(_)
                        | Operation::ArtifactPicture(_)
                        | Operation::Pets(_)
                        | Operation::TranscriptImage { .. }
                        | Operation::Manage(..)
                        | Operation::Activity(_)
                        | Operation::ActiveList
                        | Operation::PollActivity
                        | Operation::Cleanup(..)
                        | Operation::PromptCap(..)
                        | Operation::ApprovalSettings(..)
                        | Operation::Credentials(..)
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
                        | Operation::ReadUsageHold(..)
                        | Operation::ReadLogin { .. }
                        | Operation::ExpandWaiting { .. }
                        | Operation::ChooseUsageHold { .. }
                        | Operation::PickStt(_)
                        | Operation::Pantheon(pantheon_state::PantheonOp::Projects)
                        // The board shows its own refusals on the card or field.
                        | Operation::Board(..)
                        // The attention panel shows its own refusals on the row.
                        | Operation::Attention(..)
                        // A notification says itself what became of an answer.
                        | Operation::Notices(..)
                        // The context view shows its own in place.
                        | Operation::ContextUse(..)
                        | Operation::ReadForkQuotas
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
}
