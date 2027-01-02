//! Gateway replies: `route_response` sends each one to the state it changes, and `snapshot` and
//! `submitted` apply the two largest. Pushed events are handled by `event` in `workspace.rs`.

use super::*;
use hermes_desktop_gpui::approvals::WaitKind;

/// What each listed chat waits on the person for.
fn waiting(rows: &[ActiveSession]) -> BTreeMap<String, WaitKind> {
    rows.iter()
        .filter_map(|row| Some((row.session_key.clone(), row.waiting_on?)))
        .collect()
}

impl Workspace {
    /// Take the gateway's running sessions, reading the list again when a turn changed.
    fn apply_active_sessions(&mut self, sessions: Vec<ActiveSession>, cx: &mut Context<Self>) {
        self.waiting = waiting(&sessions);
        let next: BTreeMap<String, ActivitySummary> = sessions
            .into_iter()
            .filter_map(|row| row.activity.map(|activity| (row.session_key, activity)))
            .collect();
        let changed = pantheon_state::turns_changed(&self.activity_rows, &next);
        self.activity_rows = next;
        if changed {
            self.refresh_list(false, cx);
        }
    }

    pub(super) fn response(&mut self, operation: Operation, reply: Reply, cx: &mut Context<Self>) {
        self.route_response(operation, reply, cx);
        if !self.closing.is_empty() {
            self.finish_closing(false, cx);
        }
    }

    pub(super) fn route_response(
        &mut self,
        operation: Operation,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        match operation {
            Operation::StatusStack(request) => self.finish_status_stack(request, reply, cx),
            Operation::ChildSession(request) => self.finish_child_session(request, reply, cx),
            Operation::SessionLink(id) => self.finish_session_link(id, reply, cx),
            Operation::Files(read) => self.file_response(read, reply, cx),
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
            Operation::Notices(op) => self.finish_notices(op, reply, cx),
            Operation::Attention(op) => self.finish_attention(op, reply, cx),
            Operation::ContextUse(session) => self.finish_context_use(session, reply, cx),
            Operation::SuggestNext { session, after } => {
                self.finish_next_prompt(session, after, reply, cx)
            }
            Operation::Screen(op) => self.finish_screen(op, reply, cx),
            Operation::RestartHermes => self.finish_restart_hermes(reply, cx),
            Operation::Capabilities => match reply.decode::<Capabilities>() {
                Ok(gateway) => self.user_device_connected(&gateway, cx),
                Err(reason) => self.disconnected(reason, cx),
            },
            Operation::DeclareDevice => {
                if let Err(reason) = reply.decode::<DeclareDevice>() {
                    self.user_device_refused(reason, cx);
                }
            }
            Operation::WriteUiSettings if self.ui_settings_unsaved => {
                if let Ok(doc) = reply.decode::<ReadUiSettings>() {
                    self.ui_settings_revision = Some(doc.revision);
                }
                self.save_ui_settings(cx);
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
            Operation::Changes => self.changes_response(reply, cx),
            Operation::Fleet => self.fleet_response(reply, cx),
            Operation::FleetControl(host) => self.fleet_control_response(host, reply, cx),
            Operation::Artifacts(token) => self.artifacts_response(token, reply, cx),
            Operation::ArtifactPicture(id) => self.artifact_picture(id, reply, cx),
            Operation::Pets(op) => self.pets_response(op, reply, cx),
            Operation::Workflow(revision, read) => self.finish_workflow(revision, read, reply, cx),
            Operation::Describe => self.describe(reply, cx),
            Operation::ReadUpstream => self.finish_upstream_read(reply),
            Operation::DecideUpstream => self.finish_upstream_decision(reply, cx),
            Operation::OpenUpdates(origin) => self.finish_updates_open(origin, reply, cx),
            Operation::BackendCheck => self.finish_backend_check(reply, cx),
            Operation::BackendApply => self.finish_backend_apply(reply, cx),
            Operation::BackendRestart => self.finish_backend_restart(reply, cx),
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
                    let name = self.agent_name.as_ref().map(ToString::to_string);
                    if self.home.saved.agent_name != name {
                        self.home.saved.agent_name = name;
                        self.schedule_save(cx);
                    }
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
            Operation::ApprovalSettings(action) => self.finish_approval_settings(action, reply, cx),
            Operation::Credentials(action) => self.finish_credentials(action, reply, cx),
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
                let result = reply.into_hydrated_snapshot(Resume::NAME);
                self.opened(
                    key,
                    Operation::ResumeAfterModelCompaction(key, receipt),
                    result,
                    cx,
                )
            }
            Operation::ReadModelCatalog => self.catalog_received(reply, cx),
            Operation::ReadForkQuotas => {
                // A failed read keeps the last figures; the context popup says it failed.
                let quota = reply.decode::<hermes_desktop_gpui::model_catalog::ReadForkQuotas>();
                self.models.quota_failed = quota.is_err();
                if let Ok(quota) = quota {
                    self.models.quotas = if quota.enabled {
                        quota.accounts
                    } else {
                        Vec::new()
                    };
                }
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
                    self.apply_active_sessions(page.sessions, cx);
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
                    self.apply_active_sessions(poll.active_sessions, cx);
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
                if std::mem::take(&mut self.relist) {
                    self.refresh_list(false, cx);
                }
            }
            Operation::History { append, revision } => {
                if self.history.revision != revision {
                    return;
                }
                self.history.loading = false;
                match reply.decode::<List>() {
                    Ok(mut page) => {
                        if !append {
                            self.history.rows.clear();
                        }
                        page.sessions.retain(|row| {
                            self.listed_chat(row)
                                && !self
                                    .history
                                    .rows
                                    .iter()
                                    .any(|existing| existing.session_id == row.session_id)
                        });
                        self.history.rows.extend(page.sessions);
                        self.history.cursor = page.next_cursor;
                    }
                    Err(reason) => self.history.error = Some(reason),
                }
            }
            Operation::Create(key) => self.opened(
                key,
                Operation::Create(key),
                reply.into_hydrated_snapshot(Create::NAME),
                cx,
            ),
            Operation::Resume(key) => {
                hermes_desktop_gpui::kpi::mark("resume_reply", key);
                self.opened(
                    key,
                    Operation::Resume(key),
                    reply.into_hydrated_snapshot(Resume::NAME),
                    cx,
                )
            }
            Operation::NewestMessages(key) => self.newest_messages(key, reply, cx),
            Operation::Peek(id) => self.peeked(id, reply, cx),
            Operation::ReadThinking(key, row) => self.thinking_read(key, row, reply, cx),
            Operation::OlderMessages(key, cursor, view) => {
                self.older_messages(key, &cursor, view, reply, cx)
            }
            Operation::DeliverOutbox(key, id) => self.outbox_reply(key, &id, reply, cx),
            Operation::BusyInput {
                tile,
                session,
                text,
                attachments,
            } => self.busy_input_written(tile, &session, text, attachments, reply, cx),
            Operation::Transcribe(key) => self.transcribed(key, reply, cx),
            // Best effort, as in the CLI: the local cache already holds the prompt.
            Operation::PromptHistoryAdd => {}
            Operation::ReadStt => self.stt_read(reply),
            Operation::RetryTurn(key, request_id) => {
                self.retry_turn_reply(key, request_id, reply, cx)
            }
            Operation::ReadUsageHold(key, session_id) => {
                self.usage_hold_read(key, &session_id, reply, cx)
            }
            Operation::ReadLogin {
                tile,
                session_id,
                input_id,
                expanded,
            } => self.usage_login_read(tile, &session_id, &input_id, expanded, reply, cx),
            Operation::ExpandWaiting {
                tile,
                session_id,
                input_id,
            } => self.waiting_skill_expanded(tile, &session_id, &input_id, reply, cx),
            Operation::ChooseUsageHold {
                tile,
                session_id,
                request_id,
            } => self.usage_hold_chosen(tile, &session_id, &request_id, reply, cx),
            Operation::VoiceDefault(writing) => self.live_default_reply(writing, reply, cx),
            Operation::PickStt(name) => self.stt_picked(name, reply, cx),
            Operation::MessageAction(pending) => self.message_action_reply(pending, reply, cx),
            Operation::MessageRewound(key, text, typed) => {
                let result = reply.into_hydrated_snapshot(Resume::NAME);
                self.opened(key, Operation::MessageRewound(key, text, typed), result, cx)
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
            Operation::Answer(key, kind, prompt) => {
                if let Some(tile) = self.tile_mut(key) {
                    let answer = match kind {
                        PromptKind::Approval => reply.decode::<Approve>(),
                        PromptKind::Clarify => reply.decode::<Clarify>(),
                    };
                    match answer {
                        Ok(answer) => {
                            tile.prompt_answered(&answer.prompt_id, &answer.status);
                        }
                        Err(reason) => {
                            tile.answer_refused(&prompt, cx);
                            tile.notice = Some(reason);
                        }
                    }
                }
                self.tick_prompts(key, cx);
            }
            Operation::SettleMissed(key, prompt) => self.missed_settled(key, prompt, reply),
            Operation::Inbox => {
                self.inbox.loading = false;
                match reply.decode::<Inbox>() {
                    Ok(page) => {
                        self.inbox.items = page.items;
                        self.inbox.unread = page.unread_count;
                        self.inbox.error = None;
                    }
                    Err(reason) => self.inbox.error = Some(reason),
                }
            }
            Operation::Read => match reply.decode::<ReadInbox>() {
                Ok(ack) => {
                    if let Some(item) = self
                        .inbox
                        .items
                        .iter_mut()
                        .find(|item| item.session_id == ack.session_id)
                    {
                        if item.unread && !ack.unread {
                            self.inbox.unread = self.inbox.unread.saturating_sub(1);
                        }
                        item.unread = ack.unread;
                    }
                }
                Err(reason) => self.inbox.error = Some(reason),
            },
            Operation::Detach => {}
        }
    }

    pub(super) fn describe(&mut self, reply: Reply, cx: &mut Context<Self>) {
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
                self.offer_conclave(
                    hermes_desktop_gpui::conclave::View::offered(&runtime.capabilities),
                    cx,
                );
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

    pub(super) fn setup_ready(&mut self, status: Readiness, cx: &mut Context<Self>) {
        self.configured = status.provider_configured;
        if !self.configured {
            self.transition_boot(Boot::Setup);
        }
        // Sidebar rows go out first on the serial RPC lane so cold start reaches interactive
        // before slower background inventory calls (`projects.*`, `upstream.status`,
        // `profiles.list`, `plugins.manage`).
        self.refresh_list(false, cx);
        self.reconnect_routines(cx);
        self.notices_connected(cx);
        if self.visible_page() == Some(crate::pages::Page::Results) {
            self.open_results(cx);
        } else if self.visible_page() == Some(crate::pages::Page::Artifacts) {
            self.open_artifacts(cx);
        }
        self.read_fleet(cx);
        self.pantheon_connected(cx);
        self.session_links_connected(cx);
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

    pub(super) fn snapshot(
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
                let retry = hermes_desktop_gpui::delivery::retryable(&reason);
                if let Some(tile) = self.tile_mut(key) {
                    tile.drop_preview();
                    tile.refreshing = false;
                    tile.creating = None;
                    // It waits for the next attach or Retry, not for the outbox watch.
                    if let Some(entry) = tile.outbox.first_mut().filter(|entry| {
                        entry.kept.is_none() && entry.delivery == OutboxDelivery::Queued
                    }) {
                        entry.delivery = OutboxDelivery::Failed {
                            retry_on_attach: true,
                        };
                    }
                    if retry && tile.has_undelivered() {
                        if let Some(send) = &mut tile.optimistic {
                            send.hold();
                        }
                        self.retry_delivery_later(key, cx);
                    } else {
                        if let Some(send) = &mut tile.optimistic {
                            send.fail(false);
                        }
                        tile.notice = Some(reason);
                    }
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
                if let Some(entry) = tile.outbox.first_mut().filter(|entry| entry.kept.is_none()) {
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
        // `install` paints these prompts: their `message.start` echo adds nothing.
        if snapshot.not_modified != Some(true) {
            for prompt in snapshot.pending.iter().filter(|p| p.is_opening_prompt()) {
                self.own_inputs.note(&prompt.input_id);
            }
        }
        let spoken = self.voice.spoken_lines(&stored_session_id).to_vec();
        let home = self.home.saved.owns(key);
        let reread;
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
            reread = tile.install(hydrated, home);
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
            self.tick_prompts(key, cx);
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
        self.usage_hold_resumed(key, cx);
        if created
            && self
                .tile_ref(key)
                .is_some_and(|tile| tile.creating.is_none())
        {
            self.stage_attachment(key, None, cx);
        }
        self.refresh_status_stack(key, cx);
        self.read_open_thinking(cx);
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
        if replay_overflowed || reread {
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

    pub(super) fn submitted(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        self.schedule_save(cx);
        let refused = reply.declined_before_admission();
        let retryable = reply.retryable();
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
        let audience = tile.submit_view();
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
                // Read before the receipt's generation is taken: it joined the turn already on screen.
                if ack.status == "started" && ack.execution_generation == Some(tile.generation) {
                    tile.main_steer(audience);
                }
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
                        tile.approvals.moved_on();
                    }
                    tile.in_home_view(audience, |tile| tile.clear_sent_images());
                    tile.send_attempts = 0;
                }
                if !completed && !already_reconciled {
                    tile.push_view_message(audience, Message::plain("user", sent.text));
                    tile.animated_from = tile.messages.len();
                    tile.flush_transcript_activity();
                }
                if tile.sequence <= sent.sequence {
                    // A resend can queue behind a turn that is still running.
                    tile.running =
                        ack.status == "started" || tile.running && ack.status == "queued";
                    if let Some(generation) = ack.execution_generation {
                        tile.generation = generation;
                    }
                }
                // "terminal" answers a retry whose turn already ran: the stored chat has the reply.
                if (completed || ack.status == "terminal")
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
            _ if retryable && tile.optimistic.as_ref().is_some_and(|send| send.visible()) => {
                self.hold_optimistic_send(key, cx);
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
}
