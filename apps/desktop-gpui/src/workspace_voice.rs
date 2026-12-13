use super::{Boot, Operation, Sent, Submission, Tile, Workspace};
use crate::{
    composer_ui::hint,
    probe,
    theme::Palette,
    ui::{button, column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::{Mode, Reply},
    voice::{self, Conversation, Delegation, Duplex, Incoming, Speech},
    voice_io::Devices,
    wire::{Event, Submit, SubmitReply, VoiceTurn},
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use uuid::Uuid;

const START_TIMEOUT: Duration = Duration::from_secs(25);
const TRANSCRIPT_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_BUFFERED_FRAMES: usize = 600;
const CAPABILITY: &str = "native-live-voice-v1";

#[derive(Default)]
pub(super) struct Voice {
    next_stream: u64,
    consent_for: Option<u64>,
    call: Option<Call>,
}

struct Call {
    id: u64,
    stream: u64,
    tile: u64,
    session: Option<(String, u64, String)>,
    created: Instant,
    devices: Option<Devices>,
    started: bool,
    muted: bool,
    speaking: bool,
    agent: String,
    projects: Vec<String>,
    conversation: Conversation,
    duplex: Duplex,
    speech: Speech,
    preroll: VecDeque<Vec<i16>>,
    upload: VecDeque<Vec<i16>>,
    task: Option<AgentTask>,
}

struct AgentTask {
    delegation: Delegation,
    input: String,
    text: String,
    after_row: u64,
    admission: Option<String>,
    generation: Option<u64>,
    terminal: Option<Terminal>,
    told_to_answer: bool,
}

enum Terminal {
    Completed,
    Stopped,
    Failed,
}

impl Voice {
    pub(super) fn take_close(&mut self) -> Option<(u64, u64)> {
        self.consent_for = None;
        self.call.take().map(|call| (call.tile, call.stream))
    }

    pub(super) fn has_call(&self, key: u64) -> bool {
        self.call.as_ref().is_some_and(|call| call.tile == key)
    }

    pub(super) fn creating(&self, key: u64) -> bool {
        self.call
            .as_ref()
            .is_some_and(|call| call.tile == key && call.session.is_none())
    }
}

impl Workspace {
    pub(crate) fn end_voice(&mut self, notice: Option<&str>) {
        if let Some((key, stream)) = self.voice.take_close() {
            self.send_voice(voice::close_frame(stream));
            if let Some(notice) = notice
                && let Some(tile) = self.tile_mut(key)
            {
                tile.notice = Some(notice.into());
            }
        }
    }

    fn send_voice(&self, frame: Value) -> bool {
        self.gateway
            .as_ref()
            .is_some_and(|gateway| gateway.audio(frame).is_ok())
    }

    fn voice_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|capability| capability == CAPABILITY)
        })
    }

    fn toggle_voice(&mut self, key: u64, cx: &mut Context<Self>) {
        if self
            .voice
            .call
            .as_ref()
            .is_some_and(|call| call.tile == key)
        {
            self.end_voice(None);
        } else if key == self.active && self.boot == Boot::Ready {
            self.voice.consent_for = (self.voice.consent_for != Some(key)).then_some(key);
        }
        cx.notify();
    }

    fn start_voice(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.active != key
            || self.boot != Boot::Ready
            || self.voice.consent_for != Some(key)
            || !self.voice_supported()
        {
            return;
        }
        self.voice.consent_for = None;
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
            return;
        };
        if tile.refreshing || tile.recorder.is_some() || tile.transcribing {
            return;
        }
        let has_session = tile.session.is_some();
        if !has_session && tile.stored.is_some() {
            return;
        }
        self.voice.next_stream += 1;
        let stream = self.voice.next_stream;
        let agent = self
            .agent_name
            .as_ref()
            .map_or("Hermes", |name| name.as_ref())
            .to_owned();
        self.voice.call = Some(Call {
            id: stream,
            stream,
            tile: key,
            session: None,
            created: Instant::now(),
            devices: None,
            started: false,
            muted: false,
            speaking: false,
            agent,
            projects: Vec::new(),
            conversation: Conversation::default(),
            duplex: Duplex::default(),
            speech: Speech::default(),
            preroll: VecDeque::new(),
            upload: VecDeque::new(),
            task: None,
        });
        if let Some(tile) = self.tile_mut(key) {
            tile.notice = None;
        }
        if has_session {
            self.voice_attached(key, cx);
        } else {
            self.create_tile(key, None, cx);
        }
        cx.notify();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
                let keep = weak.update(cx, |app, cx| app.voice_tick(stream, cx));
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn voice_attached(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(call) = self.voice.call.as_ref().filter(|call| call.tile == key) else {
            return;
        };
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
            return;
        };
        let Some(snapshot) = tile.session.as_ref() else {
            return;
        };
        let identity = (
            snapshot.session_id.clone(),
            snapshot.authority_epoch,
            snapshot.subscription_id.clone(),
        );
        if let Some(prior) = &call.session {
            if prior != &identity {
                self.end_voice(Some("The chat changed. Start voice again."));
            }
            return;
        }
        let history = Self::voice_history(tile);
        let stream = call.stream;
        if !self.send_voice(voice::open_frame(
            stream,
            &identity.0,
            &identity.2,
            &history,
        )) {
            self.end_voice(Some("Could not connect voice to the gateway."));
            return;
        }
        if let Some(call) = &mut self.voice.call {
            call.session = Some(identity);
        }
        cx.notify();
    }

    fn voice_history(tile: &Tile) -> Vec<(String, String)> {
        let mut history: Vec<_> = tile
            .messages
            .iter()
            .rev()
            .filter(|row| {
                matches!(row.role.as_str(), "user" | "assistant")
                    && row.display_kind.is_none()
                    && !row.archived
            })
            .filter_map(|row| {
                let text = row.text();
                (!text.trim().is_empty())
                    .then(|| (row.role.clone(), text.chars().take(750).collect()))
            })
            .take(8)
            .collect();
        history.reverse();
        history
    }

    fn restart_voice_stream(&mut self, now: Instant) -> bool {
        let history = Self::voice_history(self.tile());
        let call = self.voice.call.as_mut().expect("active voice call");
        let Some((session, _, subscription)) = &call.session else {
            return false;
        };
        let old = call.stream;
        self.voice.next_stream += 1;
        call.stream = self.voice.next_stream;
        call.created = now;
        call.conversation = Conversation::default();
        call.speech = Speech::default();
        let open = voice::open_frame(call.stream, session, subscription, &history);
        self.send_voice(voice::close_frame(old)) && self.send_voice(open)
    }

    fn open_voice_devices(&mut self, stream: u64, cx: &mut Context<Self>) {
        let fixture = match &self.launch.mode {
            Mode::Fixture { .. } => self
                .state_dir
                .as_ref()
                .and_then(|dir| dir.parent())
                .map(|dir| dir.join("voice-mic.fixture"))
                .filter(|path| path.is_file()),
            _ => None,
        };
        let simulated = matches!(self.launch.mode, Mode::Fixture { .. });
        let opening = cx.background_executor().spawn(async move {
            if simulated {
                fixture
                    .map(Devices::fixture)
                    .ok_or_else(|| "Voice fixture microphone is missing.".into())
            } else {
                Devices::open()
            }
        });
        cx.spawn(async move |weak, cx| {
            let devices = opening.await;
            let _ = weak.update(cx, |app, cx| {
                if let Some(call) = app.voice.call.as_mut().filter(|call| call.stream == stream) {
                    match devices {
                        Ok(devices) => call.devices = Some(devices),
                        Err(reason) => app.end_voice(Some(&reason)),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn voice_frame(&mut self, frame: Incoming, cx: &mut Context<Self>) {
        let stream = match &frame {
            Incoming::Message { stream, .. }
            | Incoming::Pcm { stream, .. }
            | Incoming::Closed { stream, .. } => *stream,
        };
        let active = self.active;
        let Some(call) = self
            .voice
            .call
            .as_mut()
            .filter(|call| call.stream == stream && call.tile == active)
        else {
            return;
        };
        match frame {
            Incoming::Closed { reason, .. } => self.end_voice(Some(voice::failure_label(&reason))),
            Incoming::Pcm { data, .. } if call.started && !data.is_empty() => {
                if let Some(devices) = &call.devices {
                    let samples = voice::pcm_samples(&data);
                    let seconds =
                        devices.queued_seconds() + samples.len() as f32 / voice::UPLOAD_RATE as f32;
                    if call.duplex.play(Instant::now(), seconds) {
                        devices.play(&samples, voice::UPLOAD_RATE);
                    }
                }
            }
            Incoming::Message { message, .. } => match message["type"].as_str() {
                Some("session.started") if !call.started => {
                    call.started = true;
                    call.duplex.stream_started();
                    if let Some(agent) = message["agent"].as_str() {
                        call.agent = agent.chars().take(120).collect();
                    }
                    call.projects = message["projects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .take(12)
                        .map(|name| name.chars().take(100).collect())
                        .collect();
                    if call.devices.is_none() {
                        self.open_voice_devices(stream, cx);
                    }
                }
                Some("session.input_transcript.delta") => {
                    call.conversation.transcript(&message, true, Instant::now())
                }
                Some("session.output_transcript.delta") => {
                    call.conversation
                        .transcript(&message, false, Instant::now())
                }
                Some("session.delegation.created") if call.devices.is_some() => {
                    if let (Some(id), Some(offset)) = (
                        message["delegation"]["id"].as_str(),
                        message["offset_ms"].as_u64(),
                    ) {
                        if call.conversation.pending.len() >= 4 {
                            self.send_voice(voice::update_frame(
                                stream,
                                id,
                                "The chat is busy. Ask the user to try again in a moment.",
                                true,
                            ));
                        } else {
                            call.conversation.pending.push_back(Delegation {
                                id: id.into(),
                                offset,
                                heard_at: Instant::now(),
                                revision: call.duplex.revision,
                            });
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn voice_tick(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let Some(call) = self.voice.call.as_mut().filter(|call| call.id == id) else {
            return false;
        };
        let now = Instant::now();
        if self.active != call.tile || self.boot != Boot::Ready {
            self.end_voice(None);
            cx.notify();
            return false;
        }
        if !call.started || call.devices.is_none() {
            if now.duration_since(call.created) >= START_TIMEOUT {
                self.end_voice(Some("Voice did not connect in time. Try again."));
                cx.notify();
                return false;
            }
        }
        let Some(devices) = &call.devices else {
            return true;
        };
        if let Some(reason) = devices.error() {
            self.end_voice(Some(&reason));
            cx.notify();
            return false;
        }
        if call.upload.len() + devices.frames.len() > MAX_BUFFERED_FRAMES
            || devices.frames.is_full()
        {
            self.end_voice(Some(
                "Voice could not keep up with the microphone. Start again.",
            ));
            cx.notify();
            return false;
        }
        let mut restart = false;
        let mut interrupt_generation = None;
        if call.muted {
            while devices.frames.try_recv().is_ok() {}
            call.upload.push_back(vec![0; voice::FRAME_SAMPLES]);
        } else {
            while let Ok(mut frame) = devices.frames.try_recv() {
                if call.duplex.speaking(now) {
                    devices.subtract_echo(&mut frame);
                }
                if !call.started {
                    call.upload.push_back(frame);
                    continue;
                }
                call.preroll.push_back(frame.clone());
                if call.preroll.len() > voice::BARGE_PREROLL_FRAMES {
                    call.preroll.pop_front();
                }
                if call.duplex.microphone(&frame, now) {
                    devices.flush();
                    call.started = false;
                    call.upload = std::mem::take(&mut call.preroll);
                    restart = true;
                    interrupt_generation = call.task.as_ref().and_then(|task| task.generation);
                } else {
                    call.upload.push_back(frame);
                }
            }
        }
        let speaking = call.duplex.speaking(now);
        if call.speaking != speaking {
            call.speaking = speaking;
            cx.notify();
        }
        let frames: Vec<_> = if call.started {
            let stream = call.stream;
            (0..4)
                .filter_map(|_| call.upload.pop_front())
                .map(|frame| {
                    call.speech.upload(&frame, speaking);
                    voice::pcm_frame(stream, &frame)
                })
                .collect()
        } else {
            Vec::new()
        };
        if restart && !self.restart_voice_stream(now) {
            self.end_voice(Some("Could not reconnect voice to the gateway."));
            cx.notify();
            return false;
        }
        if interrupt_generation.is_some_and(|generation| self.tile().generation == generation)
            && self.tile().prompts.is_empty()
        {
            self.interrupt(cx);
        }
        if frames.into_iter().any(|frame| !self.send_voice(frame)) {
            self.end_voice(Some(
                "Voice lost its connection to the gateway. Start again to reconnect.",
            ));
            cx.notify();
            return false;
        }
        // A failed refresh still leaves a terminal receipt authoritative for task lifetime.
        if !self.tile().refreshing {
            self.finish_voice_task(self.active, false);
        }
        self.dispatch_voice(now, cx);
        true
    }

    fn dispatch_voice(&mut self, now: Instant, cx: &mut Context<Self>) {
        let Some(call) = self.voice.call.as_mut() else {
            return;
        };
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == call.tile) else {
            return;
        };
        let Some(snapshot) = tile.session.as_ref() else {
            return;
        };
        let Some(delegation) = call.conversation.pending.front() else {
            return;
        };
        // Capture can be ahead of the uploaded timeline after a slow frame or socket restart.
        // Drain it before treating the previous quiet range as the end of the user's request.
        if !call.started
            || !call.upload.is_empty()
            || call
                .devices
                .as_ref()
                .is_some_and(|devices| !devices.frames.is_empty())
        {
            return;
        }
        let elapsed = now.duration_since(delegation.heard_at);
        if call.task.is_some()
            || tile.running
            || !tile.prompts.is_empty()
            || tile.refreshing
            || tile.submission.pending().is_some()
            || tile.submission.recovery().is_some()
            || tile.busy_input
            || !tile.outbox.is_empty()
            || tile.optimistic.as_ref().is_some_and(|send| send.visible())
        {
            if elapsed > Duration::from_secs(30) {
                let item = call
                    .conversation
                    .pending
                    .pop_front()
                    .expect("pending delegation");
                let stream = call.stream;
                self.send_voice(voice::update_frame(
                    stream,
                    &item.id,
                    "The chat is still busy. Ask the user to repeat the request when it is ready.",
                    true,
                ));
            }
            return;
        }
        if call
            .session
            .as_ref()
            .is_none_or(|(sid, epoch, subscription)| {
                *sid != snapshot.session_id
                    || *epoch != snapshot.authority_epoch
                    || *subscription != snapshot.subscription_id
            })
        {
            self.end_voice(Some("The chat changed. Start voice again."));
            return;
        }
        let Some(text) = call
            .conversation
            .take_utterance(delegation.offset, &call.speech, now)
        else {
            if elapsed >= TRANSCRIPT_TIMEOUT {
                let item = call
                    .conversation
                    .pending
                    .pop_front()
                    .expect("pending delegation");
                let stream = call.stream;
                self.send_voice(voice::update_frame(
                    stream,
                    &item.id,
                    "Ask the user to repeat their request.",
                    true,
                ));
            }
            return;
        };
        let delegation = call
            .conversation
            .pending
            .pop_front()
            .expect("pending delegation");
        let input = Uuid::new_v4().to_string();
        let key = call.tile;
        let call_id = call.id;
        let sequence = tile.sequence;
        let after_row = tile
            .messages
            .iter()
            .filter_map(|row| row.row_id)
            .max()
            .unwrap_or(0);
        let turn = Submit {
            session_id: snapshot.session_id.clone(),
            input_id: input.clone(),
            text: text.clone(),
            typed_style: None,
            attachments: Vec::new(),
            queued: None,
            enhance: None,
            voice: Some(VoiceTurn {
                voice_turn: false,
                surface: "voice-live",
                voice_context: call.conversation.context(
                    &call.projects,
                    snapshot
                        .info
                        .session_project
                        .as_ref()
                        .map(|project| project.name.as_str()),
                    delegation.offset,
                ),
                interrupted: delegation.revision != 0,
            }),
        };
        if self.call(Operation::VoiceSubmit(key, call_id), turn, cx) {
            if let Some(call) = &mut self.voice.call {
                call.task = Some(AgentTask {
                    delegation,
                    input: input.clone(),
                    text: text.clone(),
                    after_row,
                    admission: None,
                    generation: None,
                    terminal: None,
                    told_to_answer: false,
                });
            }
            if let Some(tile) = self.tile_mut(key) {
                tile.transition_submission(Submission::AwaitingReceipt(Sent {
                    text,
                    sequence,
                    voice_input: Some(input),
                    voice_generation: None,
                }));
            }
            cx.notify();
        } else {
            self.end_voice(Some("Could not deliver voice input to the chat."));
        }
    }

    pub(super) fn voice_submitted(&mut self, key: u64, call_id: u64, reply: &Reply) {
        let owner = self
            .identity
            .as_ref()
            .map(|identity| identity.profile_id.as_str());
        let Some(call) = self
            .voice
            .call
            .as_mut()
            .filter(|call| call.id == call_id && call.tile == key)
        else {
            return;
        };
        let Some(task) = &mut call.task else {
            return;
        };
        if let Reply::Result(value) = reply
            && let Ok(SubmitReply::Admission(receipt)) = SubmitReply::deserialize(value)
            && matches!(receipt.status.as_str(), "started" | "queued" | "terminal")
            && let Some((session, epoch, _)) = &call.session
            && receipt.target.session_id == *session
            && Some(receipt.target.profile_id.as_str()) == owner
            && receipt.authority_epoch == *epoch
        {
            task.admission = receipt.admission_id;
            task.generation = receipt.execution_generation.or(task.generation);
            if receipt.status == "terminal" {
                task.terminal = Some(match receipt.outcome.as_deref() {
                    Some("completed") => Terminal::Completed,
                    Some("interrupted" | "cancelled") => Terminal::Stopped,
                    _ => Terminal::Failed,
                });
            }
        } else {
            let task = call.task.take().expect("active voice task");
            if task.delegation.revision != call.duplex.revision {
                return;
            }
            let stream = call.stream;
            self.send_voice(voice::update_frame(
                stream,
                &task.delegation.id,
                "The chat could not confirm the request. Ask the user to check the chat.",
                true,
            ));
        }
    }

    pub(super) fn finish_voice_task(&mut self, key: u64, refreshed: bool) {
        let Some(call) = self.voice.call.as_mut().filter(|call| call.tile == key) else {
            return;
        };
        if call
            .task
            .as_ref()
            .is_none_or(|task| task.terminal.is_none())
        {
            return;
        }
        let task = call.task.take().expect("terminal voice task");
        if task.delegation.revision != call.duplex.revision {
            return;
        }
        let stream = call.stream;
        let result = match task.terminal.expect("terminal receipt") {
            Terminal::Completed => refreshed
                .then(|| {
                    let tile = self.tabs.iter().find(|tile| tile.key == key)?;
                    voice::settled_reply(
                        tile.session.as_ref()?,
                        &tile.messages,
                        task.generation,
                        task.after_row,
                        &task.text,
                    )
                })
                .flatten()
                .unwrap_or_else(|| "The request finished. Review the result in the chat.".into()),
            Terminal::Stopped => "The chat stopped the request.".into(),
            Terminal::Failed => {
                "The chat could not complete this request. Details are in the chat.".into()
            }
        };
        self.send_voice(voice::update_frame(
            stream,
            &task.delegation.id,
            &result,
            true,
        ));
    }

    pub(super) fn voice_event(&mut self, key: u64, event: &Event, stream_text: Option<String>) {
        let Some(call) = self.voice.call.as_mut().filter(|call| {
            call.tile == key
                && call
                    .session
                    .as_ref()
                    .is_some_and(|(sid, _, _)| event.session_id.as_deref() == Some(sid.as_str()))
        }) else {
            return;
        };
        let Some(task) = &mut call.task else {
            return;
        };
        let generation = event.generation();
        if event.kind == "message.start" && event.text("submission_id") == Some(task.input.as_str())
        {
            task.generation = generation;
        }
        let matches = generation.is_some() && generation == task.generation
            || task
                .admission
                .as_deref()
                .is_some_and(|id| event.text("admission_id") == Some(id))
            || event.payload["persisted_turn"]["submission_id"].as_str()
                == Some(task.input.as_str());
        if !matches
            || task.delegation.revision != call.duplex.revision && event.kind != "message.complete"
        {
            return;
        }
        let stream = call.stream;
        let (id, content, spoken) = match event.kind.as_str() {
            "message.complete" => {
                let task = call.task.take().expect("active voice task");
                if task.delegation.revision != call.duplex.revision {
                    return;
                }
                let result = match event.text("status") {
                    Some("complete") if event.payload.get("text").is_none() => {
                        stream_text.unwrap_or_default()
                    }
                    Some("complete") => event.text("text").unwrap_or_default().to_owned(),
                    Some("interrupted") => "The chat stopped the request.".into(),
                    _ => {
                        "The chat could not complete this request. Details are in the chat.".into()
                    }
                };
                (task.delegation.id, result, true)
            }
            "tool.start" => {
                let name = event
                    .text("name")
                    .or_else(|| event.text("tool"))
                    .unwrap_or_default();
                let label = hermes_desktop_gpui::praxis::tool_label(name);
                (
                    task.delegation.id.clone(),
                    format!("The agent is using {label}."),
                    false,
                )
            }
            "approval.request" | "clarify.request" if !task.told_to_answer => {
                task.told_to_answer = true;
                let label = if event.kind == "approval.request" {
                    "Approval is waiting in the chat. Ask the user to review it using the chat controls."
                } else {
                    "The chat needs an answer. Ask the user to use the clarification controls."
                };
                (task.delegation.id.clone(), label.into(), true)
            }
            _ => return,
        };
        if !content.trim().is_empty() {
            self.send_voice(voice::update_frame(stream, &id, &content, spoken));
        }
    }

    pub(crate) fn voice_button(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = tile.key;
        let live = self
            .voice
            .call
            .as_ref()
            .is_some_and(|call| call.tile == key);
        let capable = self.voice_supported();
        let disabled = !live
            && (!capable
                || self.boot != Boot::Ready
                || tile.recorder.is_some()
                || tile.transcribing
                || tile.refreshing
                || tile.session.is_none() && tile.stored.is_some());
        let label = if live {
            "End Live voice"
        } else if self.boot == Boot::Ready && !capable {
            "This gateway does not support Live voice"
        } else {
            "Live voice"
        };
        button("live-voice", "", palette)
            .relative()
            .size(px(28.))
            .px_0()
            .justify_center()
            .when(live, |view| view.bg(palette.selected))
            .when(disabled, |view| view.opacity(0.45))
            .child(crate::icons::icon(
                "pulse",
                if live {
                    palette.brand_ink
                } else {
                    palette.muted
                },
                15.,
            ))
            .children(probe::region(
                &(key == self.active).then(|| self.probe.clone()).flatten(),
                "voice-toggle",
                None,
            ))
            .tooltip(move |_, cx| hint(label, palette, cx))
            .when(!disabled, |view| {
                view.on_click(cx.listener(move |app, _, _, cx| {
                    app.activate_tile(key, cx);
                    app.toggle_voice(key, cx);
                }))
            })
    }

    pub(crate) fn voice_panel(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = tile.key;
        let panel = column()
            .w_full()
            .relative()
            .gap(px(5.))
            .p(px(8.))
            .rounded(px(8.))
            .bg(palette.ink.opacity(0.05))
            .text_size(px(12.));
        if self.voice.consent_for == Some(key) {
            return Some(panel
                .child("Start GPT-Live voice?")
                .child(div().text_color(palette.muted).child(
                    "OpenAI receives your microphone audio, recent chat messages, and the agent’s replies to spoken requests. Those replies can include fresh tool results. You can mute or end voice anytime.",
                ))
                .child(row().gap(px(6.))
                    .child(button("voice-confirm", "Start voice", palette).relative()
                        .children(probe::region(&self.probe, "voice-confirm", None))
                        .on_click(cx.listener(move |app, _, _, cx| app.start_voice(key, cx))))
                    .child(button("voice-cancel", "Cancel", palette).relative()
                        .children(probe::region(&self.probe, "voice-cancel", None))
                        .on_click(cx.listener(move |app, _, _, cx| app.toggle_voice(key, cx)))))
                .into_any_element());
        }
        let call = self.voice.call.as_ref().filter(|call| call.tile == key)?;
        let (status, anchor) = if call.devices.is_none() {
            ("Connecting", "voice-connecting")
        } else if call.muted {
            ("Microphone muted", "voice-muted")
        } else if call.speaking {
            ("Speaking · listening", "voice-speaking")
        } else if !tile.prompts.is_empty() {
            ("Waiting for the chat", "voice-waiting")
        } else {
            ("Listening", "voice-listening")
        };
        Some(
            panel
                .children(probe::region(&self.probe, anchor, None))
                .child(
                    row()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(palette.muted)
                                .child(format!("{} · {status}", call.agent)),
                        )
                        .when(call.devices.is_some(), |line| {
                            line.child(
                                button(
                                    "voice-mute",
                                    if call.muted { "Unmute" } else { "Mute" },
                                    palette,
                                )
                                .relative()
                                .children(probe::region(&self.probe, "voice-mute", None))
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        if let Some(call) =
                                            app.voice.call.as_mut().filter(|call| call.tile == key)
                                        {
                                            call.muted = !call.muted;
                                            if call.muted {
                                                call.preroll.clear();
                                                call.upload.clear();
                                                call.speech.invalidate();
                                            }
                                            if let Some(devices) = &call.devices {
                                                devices.set_muted(call.muted);
                                            }
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .child(
                            button("voice-end", "End voice", palette)
                                .relative()
                                .children(probe::region(&self.probe, "voice-end", None))
                                .on_click(
                                    cx.listener(move |app, _, _, cx| app.toggle_voice(key, cx)),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
