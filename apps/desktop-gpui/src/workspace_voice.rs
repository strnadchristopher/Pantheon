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
    voice::{
        self, Anchor, Billing, Captions, Conversation, Duplex, EngineChoice, Incoming, Intent,
        Replies, Route, Speech, SpokenLine, Update,
    },
    voice_io::Devices,
    wire::{
        Event, LiveDefault, Message, PromptKind, ReadLiveDefault, SetLiveDefault, Steer, Submit,
        SubmitReply, VoiceAside, VoiceTurn,
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const START_TIMEOUT: Duration = Duration::from_secs(25);
const TRANSCRIPT_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_BUFFERED_FRAMES: usize = 600;
const CAPABILITY: &str = "native-live-voice-v1";
const ENGINE_CAPABILITY: &str = "native-live-voice-engines-v1";

#[derive(Default)]
pub(super) struct Voice {
    next_stream: u64,
    consent_for: Option<u64>,
    choice: EngineChoice,
    /// The user picked a provider in this consent panel; a late account read leaves it alone.
    choice_touched: bool,
    call: Option<Call>,
    dropped: Option<Dropped>,
    live_default: Option<LiveDefault>,
    live_default_busy: bool,
    live_default_error: Option<String>,
    /// Display-only spoken lines per stored chat, laid into its transcript on every install.
    spoken: HashMap<String, Vec<SpokenLine>>,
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
    /// The microphone's level (0-1) for the panel's meter: the loudest frame
    /// heard since the last pump, after echo removal; 0 while muted.
    level: f32,
    engine: Option<EngineChoice>,
    auto_engine: bool,
    billing: Option<Billing>,
    can_interrupt: bool,
    first_audio: bool,
    commentary_at: Option<Instant>,
    agent: String,
    projects: Vec<String>,
    conversation: Conversation,
    captions: Captions,
    duplex: Duplex,
    speech: Speech,
    preroll: VecDeque<(Instant, Vec<i16>)>,
    upload: VecDeque<(Instant, Vec<i16>)>,
    task: Option<AgentTask>,
    /// The last settled task's request anchor and when it settled (voice::line_anchor).
    settled: Option<(Anchor, Instant)>,
    /// Words the voice answered without a delegation, waiting on its reply to be judged
    /// (voice::judge_undelegated): their input range and when judging began.
    undelegated: Option<((u64, u64), Instant)>,
    /// Words the voice only acknowledged ("Mm-hmm."), and when: the start of a request the
    /// user paused in, joined to the next utterance (voice::Undelegated::Listening).
    held: Option<(String, Instant)>,
    replies: Replies,
    steering: Option<Steering>,
    /// The user said or pressed stop: held until the running turn takes the interrupt, so a stop
    /// said while the request is still being admitted is not lost.
    stopping: bool,
}

struct AgentTask {
    route: Route,
    input: String,
    text: String,
    after_row: u64,
    started_at: Instant,
    admission: Option<String>,
    generation: Option<u64>,
    terminal: Option<Terminal>,
    progress: &'static str,
    /// The agent's latest tool drives the desktop (`computer_use`).
    desktop: bool,
    prompt: Option<PromptOffer>,
    /// When the gateway accepted a spoken correction: from then on only the reply after the
    /// correction's row is voiced (voice::corrected_reply), never the answer it replaced.
    corrected: Option<Instant>,
    /// Submitted from a hand-off the voice promised but never opened; a delegation it opens late
    /// for those words joins this task instead of being dropped.
    recovered: bool,
    /// The request joined a turn this call did not start.
    joined: bool,
}

/// A corrected task whose correction never got an answer stops holding the call after this.
const CORRECTED_WAIT: Duration = Duration::from_secs(180);

enum Terminal {
    Completed,
    Result(String),
    Stopped,
    Failed,
}

struct PromptOffer {
    id: String,
    opened_at: Instant,
}

struct Steering {
    generation: u64,
    text: String,
    route: Option<Route>,
}

/// The chat's newest stored row.
fn last_row(tile: &Tile) -> u64 {
    tile.messages
        .iter()
        .filter_map(|row| row.row_id)
        .max()
        .unwrap_or(0)
}

impl Call {
    fn update(&self, route: &Route, content: &str, kind: Update) -> Option<Value> {
        if !self.started || route.stream != self.stream {
            return None;
        }
        match &route.target {
            voice::ReplyTarget::Delegation(id) => Some(voice::update_frame(
                self.stream,
                id,
                content,
                kind,
                self.engine.unwrap_or_default(),
            )),
            voice::ReplyTarget::Transcript(end) if kind != Update::Thinking => Some(
                serde_json::json!({"voice_live": "send", "stream": self.stream,
                    "message": {"type": "session.commentary.append", "reply_to_ms": end, "content": content}}),
            ),
            _ => None,
        }
    }
    /// A correction or newer request replaced the request: a result handed to a gateway-queued
    /// engine and not yet heard is dropped there, and stays in the chat (say "repeat the result").
    fn drop_queued(&mut self) -> Option<Value> {
        if !self.started
            || self.engine.unwrap_or_default().uses_gpt_live()
            || !self.replies.airing()
        {
            return None;
        }
        self.replies.interrupt(self.stream);
        Some(voice::drop_queued_frame(self.stream))
    }

    fn commentary(&mut self, route: &Route, content: &str) -> Option<Value> {
        let frame = self.update(route, content, Update::Commentary)?;
        self.commentary_at = Some(Instant::now());
        Some(frame)
    }
}

/// A call that dropped or never connected: the bar offers to reconnect, then slides out.
struct Dropped {
    /// The call whose tick also runs this offer down.
    id: u64,
    tile: u64,
    sentence: String,
    remaining: Duration,
    ticked: Instant,
    hovered: bool,
    leaving: Option<Instant>,
    height: Rc<Cell<Pixels>>,
}

const OFFER_FOR: Duration = Duration::from_secs(10);
const OFFER_LEAVES: Duration = Duration::from_millis(180);

impl Dropped {
    fn new(id: u64, tile: u64, sentence: &str, now: Instant) -> Self {
        Self {
            id,
            tile,
            sentence: sentence.to_owned(),
            remaining: OFFER_FOR,
            ticked: now,
            hovered: false,
            leaving: None,
            height: Rc::default(),
        }
    }

    /// Runs the offer down, except under the pointer. True once it should start to leave.
    fn tick(&mut self, now: Instant) -> bool {
        let passed = now.duration_since(self.ticked);
        self.ticked = now;
        if !self.hovered {
            self.remaining = self.remaining.saturating_sub(passed);
        }
        self.leaving.is_none() && self.remaining.is_zero()
    }
}

impl Voice {
    /// False once nothing is left of the offer call `id` ended with.
    fn tick_offer(&mut self, id: u64, now: Instant, cx: &mut Context<Workspace>) -> bool {
        let Some(offer) = self.dropped.as_mut().filter(|offer| offer.id == id) else {
            return false;
        };
        if offer.tick(now) {
            offer.leaving = Some(now);
            cx.notify();
        }
        if offer.leaving.is_some_and(|at| {
            crate::shell_widgets::reduced_motion() || now.duration_since(at) >= OFFER_LEAVES
        }) {
            self.dropped = None;
            cx.notify();
            return false;
        }
        true
    }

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

    pub(super) fn spoken_lines(&self, stored: &str) -> &[SpokenLine] {
        self.spoken.get(stored).map_or(&[], Vec::as_slice)
    }
}

impl Workspace {
    pub(super) fn clear_live_default(&mut self) {
        self.voice.live_default = None;
        self.voice.live_default_busy = false;
        self.voice.live_default_error = None;
    }

    pub(crate) fn read_live_default(&mut self, cx: &mut Context<Self>) {
        if self.gateway_features.contains("voice_auto_engine") && !self.voice.live_default_busy {
            self.voice.live_default_busy =
                self.call(Operation::VoiceDefault(false), ReadLiveDefault {}, cx);
        }
    }

    fn set_live_default(&mut self, engine: String, cx: &mut Context<Self>) {
        if !self.voice.live_default_busy {
            self.voice.live_default_error = None;
            self.voice.live_default_busy = self.call(
                Operation::VoiceDefault(true),
                SetLiveDefault {
                    key: "voice.voice_chat_mode",
                    value: engine,
                },
                cx,
            );
            if !self.voice.live_default_busy {
                self.voice.live_default_error =
                    Some("Connect to the gateway to change live voice.".into());
            }
            cx.notify();
        }
    }

    pub(super) fn live_default_reply(
        &mut self,
        writing: bool,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        self.voice.live_default_busy = false;
        if writing {
            if let Err(error) = reply.decode::<SetLiveDefault>() {
                self.voice.live_default_error =
                    Some(format!("Could not save the live voice provider. {error}"));
            }
            self.read_live_default(cx);
        } else {
            match reply.decode::<ReadLiveDefault>() {
                Ok(selection) => self.voice.live_default = Some(selection),
                Err(_) => {
                    self.voice.live_default_error =
                        Some("Could not read the live voice provider.".into())
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn live_provider_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.gateway_features.contains("voice_auto_engine") {
            return Vec::new();
        }
        let mut rows =
            vec![crate::shell_widgets::section("Live voice provider", palette).into_any_element()];
        if let Some(state) = &self.voice.live_default {
            let choices =
                std::iter::once(("auto", "Automatic")).chain(state.fallbacks.iter().filter_map(
                    |engine| Some((engine.as_str(), EngineChoice::from_wire(engine)?.label())),
                ));
            rows.push(
                row()
                    .px(px(10.))
                    .gap(px(6.))
                    .flex_wrap()
                    .children(choices.map(|(engine, label)| {
                        let selected = if state.source == "settings" {
                            engine == state.engine
                        } else {
                            engine == "auto"
                        };
                        let choice = engine.to_owned();
                        let anchor = format!("live-default/{engine}");
                        button(SharedString::from(anchor.clone()), label, palette)
                            .relative()
                            .children(probe::region(&self.probe, anchor, None))
                            .when(selected, |button| button.bg(palette.selected))
                            .when(!selected && !self.voice.live_default_busy, |button| {
                                button.on_click(cx.listener(move |app, _, _, cx| {
                                    app.set_live_default(choice.clone(), cx)
                                }))
                            })
                    }))
                    .into_any_element(),
            );
            rows.push(crate::ui::muted(
                format!("Tries {} first. Live voice shares the microphone and recent chat context with the connected provider.", state.label),
                palette,
            ).px(px(10.)).text_size(crate::theme::scaled(12.)).into_any_element());
        }
        if let Some(error) = &self.voice.live_default_error {
            rows.push(
                crate::ui::muted(error.clone(), palette)
                    .px(px(10.))
                    .into_any_element(),
            );
        }
        rows
    }

    /// File the call's finished spoken lines under its chat and lay them into the transcript.
    /// `flush` (hang-up) releases every line still waiting on a delegation or a claim.
    fn file_spoken(&mut self, now: Instant, flush: bool) {
        let Some(call) = self.voice.call.as_mut() else {
            return;
        };
        let Some(tile) = self.tabs.iter_mut().find(|tile| tile.key == call.tile) else {
            return;
        };
        let Some(stored) = tile.stored.clone() else {
            return;
        };
        let (at, pending) = if flush {
            (now + Duration::from_secs(60), None)
        } else {
            // Words awaiting a delegation, or a judgement of the voice's reply to them, may still
            // become a request row: their lines wait.
            let pending = call.conversation.pending.front().map(|item| item.heard_at);
            let judging = call.undelegated.map(|(_, since)| since);
            (
                now,
                pending.or(judging).map(|since| now.duration_since(since)),
            )
        };
        let ready = call.captions.take_timed(at, pending);
        if ready.is_empty() {
            return;
        }
        // Said while a task runs, or begun before it settled: under its request. Otherwise after
        // the newest row.
        let running = call
            .task
            .as_ref()
            .filter(|task| task.terminal.is_none())
            .map(|task| Anchor::Request {
                after_row: task.after_row,
                text: task.text.clone(),
            });
        let newest = voice::newest_anchor(&tile.messages);
        let lines = self.voice.spoken.entry(stored).or_default();
        lines.extend(ready.into_iter().map(|(speaker, text, began)| SpokenLine {
            speaker,
            text,
            anchor: voice::line_anchor(began, running.as_ref(), call.settled.as_ref(), &newest),
        }));
        if lines.len() > voice::MAX_LINES {
            lines.drain(..lines.len() - voice::MAX_LINES);
        }
        tile.place_spoken(lines);
    }

    /// One display-only spoken line in the transcript: the voice glyph, who spoke, the words.
    pub(crate) fn spoken_row(
        &self,
        msg_ix: usize,
        message: &Message,
        palette: Palette,
        probe: Option<&probe::Probe>,
    ) -> AnyElement {
        let user = message.display_metadata["speaker"].as_str() == Some("user");
        let text = message.text();
        let observed = probe.cloned().map(|probe| {
            let body =
                serde_json::json!({"speaker": if user { "user" } else { "voice" }, "text": text});
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(
                        format!("voice-spoken-line/{msg_ix}"),
                        bounds,
                        None,
                        Some(body.clone()),
                    )
                },
            )
            .absolute()
            .inset_0()
        });
        row()
            .relative()
            .w_full()
            .min_h(px(24.))
            .gap(px(8.))
            .px(px(2.))
            .items_start()
            .children(observed)
            .child(
                div()
                    .w(px(12.))
                    .h(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::icons::icon("pulse", palette.muted.opacity(0.7), 11.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::theme::scaled(13.))
                    .line_height(crate::theme::scaled(20.))
                    .text_color(palette.muted)
                    .child(format!("{} · {text}", if user { "You" } else { "Voice" })),
            )
            .into_any_element()
    }

    pub(crate) fn end_voice(&mut self, notice: Option<&str>) {
        self.file_spoken(Instant::now(), true);
        let id = self.voice.call.as_ref().map_or(0, |call| call.id);
        if let Some((key, stream)) = self.voice.take_close() {
            self.send_voice(voice::close_frame(stream));
            if let Some(notice) = notice {
                if self.gateway_features.contains("voice_auto_engine") {
                    self.voice.dropped = Some(Dropped::new(id, key, notice, Instant::now()));
                } else if let Some(tile) = self.tile_mut(key) {
                    tile.notice = Some(notice.into());
                }
            }
        }
    }

    fn send_voice(&self, frame: Value) -> bool {
        self.gateway
            .as_ref()
            .is_some_and(|gateway| gateway.audio(frame).is_ok())
    }

    fn voice_supported(&self) -> bool {
        self.has_capability(CAPABILITY)
    }

    pub(super) fn toggle_voice(&mut self, key: u64, cx: &mut Context<Self>) {
        if self
            .voice
            .call
            .as_ref()
            .is_some_and(|call| call.tile == key)
        {
            self.end_voice(None);
        } else if self.gateway_features.contains("voice_auto_engine") {
            self.start_voice(key, cx);
        } else if key == self.active && self.boot == Boot::Ready {
            self.voice.consent_for = (self.voice.consent_for != Some(key)).then_some(key);
            self.voice.choice_touched = false;
            self.voice.choice = self.preferred_engine();
            if self.voice.consent_for.is_some() {
                // Settings → Voice may put a plan first: the panel names what the call bills.
                self.request_voice_access(super::voice_settings::Action::Read, cx);
            }
        }
        cx.notify();
    }

    /// GPT-Live's default in the consent panel: what Settings → Voice says the next GPT-Live call
    /// bills. The ChatGPT plan when it comes first and the profile is signed in, else the API
    /// engine. A provider the user picks in the panel always wins (`choice_touched`).
    fn preferred_engine(&self) -> EngineChoice {
        if !self.has_capability(ENGINE_CAPABILITY) {
            return EngineChoice::Gpt;
        }
        match self.voice_access.next("gpt-live") {
            Some(Billing::Subscription) => EngineChoice::ChatGpt,
            _ => EngineChoice::Gpt,
        }
    }

    /// Whether this gateway can run `choice`.
    fn engine_supported(&self, choice: EngineChoice) -> bool {
        choice == EngineChoice::Gpt || self.has_capability(ENGINE_CAPABILITY)
    }

    /// What a call on `choice` bills, when it can carry a disclosed source (Grok).
    fn disclosed_billing(&self, choice: EngineChoice) -> Option<Billing> {
        (choice == EngineChoice::Grok && self.voice_accounts_supported()).then(|| {
            self.voice_access
                .next("grok-live")
                .unwrap_or(Billing::ApiKey)
        })
    }

    pub(super) fn voice_access_loaded(&mut self) {
        if self.voice.consent_for.is_some() && !self.voice.choice_touched {
            self.voice.choice = self.preferred_engine();
        }
    }

    fn start_voice(&mut self, key: u64, cx: &mut Context<Self>) {
        let auto_engine = self.gateway_features.contains("voice_auto_engine");
        if self.active != key
            || self.boot != Boot::Ready
            || !self.voice_supported()
            || !auto_engine
                && (self.voice.consent_for != Some(key)
                    || !self.engine_supported(self.voice.choice))
        {
            return;
        }
        self.voice.consent_for = None;
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if tile.refreshing || tile.recorder.is_some() || tile.transcribing {
            return;
        }
        let has_session = tile.session.is_some();
        if !has_session && tile.stored.is_some() {
            return;
        }
        self.voice.dropped = None;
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
            level: 0.,
            engine: (!auto_engine && self.voice.choice != EngineChoice::Gpt)
                .then_some(self.voice.choice),
            auto_engine,
            billing: (!auto_engine)
                .then(|| self.disclosed_billing(self.voice.choice))
                .flatten(),
            can_interrupt: false,
            first_audio: false,
            commentary_at: None,
            agent,
            projects: Vec::new(),
            conversation: Conversation::default(),
            captions: Captions::default(),
            duplex: Duplex::default(),
            speech: Speech::default(),
            preroll: VecDeque::new(),
            upload: VecDeque::new(),
            task: None,
            settled: None,
            undelegated: None,
            held: None,
            replies: Replies::default(),
            steering: None,
            stopping: false,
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
                let keep = weak.update(cx, |app, cx| {
                    app.voice_tick(stream, cx) || app.voice.tick_offer(stream, Instant::now(), cx)
                });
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
        let Some(tile) = self.tile_ref(key) else {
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
        let mut open = voice::open_frame(
            stream,
            &identity.0,
            &identity.2,
            &history,
            call.engine,
            call.billing,
        );
        if call.auto_engine {
            open["auto_engine"] = true.into();
        }
        if !self.send_voice(open) {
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
                (!text.trim().is_empty() && !voice::private_text(&text))
                    .then(|| (row.role.clone(), text.chars().take(750).collect()))
            })
            .take(8)
            .collect();
        history.reverse();
        history
    }

    fn restart_voice_stream(&mut self, now: Instant) -> bool {
        let call = self.voice.call.as_mut().expect("active voice call");
        let Some((session, _, subscription)) = &call.session else {
            return false;
        };
        let old = call.stream;
        let interrupt = call.can_interrupt.then(|| voice::interrupt_frame(old));
        call.replies.interrupt(old);
        self.voice.next_stream += 1;
        call.stream = self.voice.next_stream;
        call.created = now;
        call.first_audio = false;
        call.commentary_at = None;
        call.can_interrupt = false;
        call.conversation = Conversation::default();
        call.undelegated = None;
        call.held = None;
        call.captions.restart();
        call.speech = Speech::default();
        // The wire does not identify which output a PCM chunk belongs to. Even after
        // best-effort provider interruption, only a new stream fences queued old audio.
        let open = voice::open_frame(
            call.stream,
            session,
            subscription,
            &[],
            call.engine,
            call.billing,
        );
        if let Some(interrupt) = interrupt {
            self.send_voice(interrupt);
        }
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
            Incoming::Closed { reason, key, .. } => {
                let notice = if call.auto_engine && call.engine.is_none() {
                    match reason.as_str() {
                        "allowance" | "billing_choice" => "The available voice accounts could not start a call with their current allowances.",
                        "no_key" | "missing_credential" | "api_key_rejected" => "Live voice needs a usable login from Settings → Voice.",
                        _ => "Live voice could not connect to a provider.",
                    }.into()
                } else {
                    voice::failure_notice(&reason, key.as_deref(), call.engine.unwrap_or_default())
                };
                self.end_voice(Some(&notice));
            }
            Incoming::Pcm { data, .. }
                if call.started && data.len() >= 2 && !call.speech.active() =>
            {
                if let Some(devices) = &call.devices {
                    let samples = voice::pcm_samples(&data);
                    let seconds =
                        devices.queued_seconds() + samples.len() as f32 / voice::UPLOAD_RATE as f32;
                    let now = Instant::now();
                    if call.duplex.play(now, seconds) {
                        devices.play(&samples, voice::UPLOAD_RATE);
                        call.replies.audio(now);
                        if !call.first_audio {
                            call.first_audio = true;
                            hermes_desktop_gpui::kpi::mark("voice_first_audio", stream);
                        }
                    }
                }
            }
            Incoming::Message { message, .. } => match message["type"].as_str() {
                Some("session.started") if !call.started => {
                    let engine = if call.auto_engine && call.engine.is_none() {
                        message["engine"].as_str().and_then(EngineChoice::from_wire)
                    } else {
                        voice::started_engine(call.engine, &message)
                    };
                    let Some(engine) = engine else {
                        self.end_voice(Some("The gateway could not confirm the voice connection."));
                        cx.notify();
                        return;
                    };
                    if call.auto_engine {
                        call.engine = Some(engine);
                    }
                    call.started = true;
                    call.can_interrupt = message["can_interrupt"].as_bool() == Some(true);
                    call.duplex.stream_started();
                    hermes_desktop_gpui::kpi::mark("voice_started", stream);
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
                Some(
                    kind @ ("session.input_transcript.delta" | "session.output_transcript.delta"),
                ) if call.started => {
                    let user = kind == "session.input_transcript.delta";
                    let now = Instant::now();
                    call.conversation.transcript(&message, user, now);
                    call.captions.transcript(user, &message, now);
                    cx.notify();
                }
                Some("session.delegation.created") if call.started && call.devices.is_some() => {
                    if let (Some(id), Some(offset)) = (
                        message["delegation"]["id"].as_str(),
                        message["offset_ms"].as_u64(),
                    ) {
                        call.conversation.delegate(id, offset, Instant::now());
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
        let mut heard = None::<f32>;
        if call.muted {
            while devices.frames.try_recv().is_ok() {}
            call.upload.push_back((now, vec![0; voice::FRAME_SAMPLES]));
            heard = Some(0.);
        } else {
            while let Ok(mut frame) = devices.frames.try_recv() {
                if call.duplex.speaking(now) {
                    devices.subtract_echo(&mut frame);
                }
                heard = Some(heard.unwrap_or(0.).max(voice::mic_level(&frame)));
                if !call.started {
                    call.upload.push_back((now, frame));
                    continue;
                }
                call.preroll.push_back((now, frame.clone()));
                if call.preroll.len() > voice::BARGE_PREROLL_FRAMES {
                    call.preroll.pop_front();
                }
                if call.duplex.microphone(&frame, now) {
                    devices.flush();
                    call.started = false;
                    call.upload = std::mem::take(&mut call.preroll);
                    restart = true;
                    hermes_desktop_gpui::kpi::mark("voice_barge_flush", call.stream);
                } else {
                    call.upload.push_back((now, frame));
                }
            }
        }
        let speaking = call.duplex.speaking(now);
        if call.speaking != speaking {
            call.speaking = speaking;
            cx.notify();
        }
        // The meter repaints only when its bars would visibly move.
        if let Some(level) = heard
            && (level * 20.).round() != (call.level * 20.).round()
        {
            call.level = level;
            cx.notify();
        }
        let frames: Vec<_> = if call.started {
            let stream = call.stream;
            (0..4)
                .filter_map(|_| call.upload.pop_front())
                .map(|(observed, frame)| {
                    call.speech.upload_at(&frame, speaking, observed);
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
        self.press_voice_stop(cx);
        self.drive_voice_output(now, cx);
        self.file_spoken(now, false);
        true
    }

    /// Interrupts the call's own task once its turn can take it. Work the call did not start is
    /// never touched.
    fn press_voice_stop(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self.voice.call.as_mut().filter(|call| call.stopping) else {
            return;
        };
        let Some(task) = call.task.as_ref().filter(|task| task.terminal.is_none()) else {
            call.stopping = false;
            cx.notify();
            return;
        };
        let (key, generation) = (call.tile, task.generation);
        if self.active != key || generation != Some(self.tile().generation) {
            return;
        }
        self.interrupt(cx);
        if self.tile().interrupting
            && let Some(call) = self.voice.call.as_mut()
        {
            call.stopping = false;
        }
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
        let Some((session, epoch, subscription)) = &call.session else {
            return;
        };
        if *session != snapshot.session_id
            || *epoch != snapshot.authority_epoch
            || *subscription != snapshot.subscription_id
        {
            self.end_voice(Some("The chat changed. Start voice again."));
            return;
        }
        // Capture can be ahead of the uploaded timeline after a slow frame or restart.
        if !call.started
            || call.muted
            || !call.upload.is_empty()
            || call
                .devices
                .as_ref()
                .is_none_or(|devices| !devices.frames.is_empty())
        {
            return;
        }
        while call.conversation.pending.front().is_some_and(|delegation| {
            call.conversation
                .superseded(delegation.offset, &call.speech)
        }) {
            let late = call
                .conversation
                .pending
                .pop_front()
                .expect("superseded delegation");
            // The voice opened the hand-off it promised after its words were recovered: it is
            // that task, and its result answers this delegation.
            if let Some(task) = call.task.as_mut().filter(|task| task.recovered) {
                task.route = Route::new(call.stream, &late.id);
                task.recovered = false;
            }
        }
        let delegation = call.conversation.pending.front();
        let Some(text) = call
            .conversation
            .utterance(delegation.map(|item| item.offset), &call.speech, now)
            .or_else(|| call.conversation.stop_said(&call.speech))
        else {
            if delegation
                .is_some_and(|item| now.duration_since(item.heard_at) >= TRANSCRIPT_TIMEOUT)
            {
                let item = call
                    .conversation
                    .pending
                    .pop_front()
                    .expect("pending delegation");
                let route = Route::new(call.stream, &item.id);
                if let Some(frame) = call.commentary(&route, "Please repeat the request.") {
                    self.send_voice(frame);
                }
            }
            return;
        };
        // Words the voice only acknowledged ("Mm.") start this utterance: one request said in
        // pieces. A cancel or a private aside stands alone.
        let text = match call
            .held
            .as_ref()
            .filter(|(_, at)| now.duration_since(*at) <= voice::HELD_FOR)
        {
            Some((held, _))
                if !matches!(voice::intent(&text), Intent::Cancel | Intent::Private) =>
            {
                format!("{held} {text}")
            }
            _ => text,
        };
        let intent = voice::intent(&text);
        let onset = call.speech.started_at.expect("finalized speech onset");
        let owned = call.task.as_ref().is_some_and(|task| {
            tile.running
                && !tile.refreshing
                && !tile.interrupting
                && task.terminal.is_none()
                && task.generation == Some(tile.generation)
                && onset >= task.started_at
        });
        // A turn this call did not start (a typed message, a finished job's wake) takes a spoken
        // request too: the person never waits for the chat to be free.
        let joins = !owned
            && tile.running
            && !tile.refreshing
            && !tile.interrupting
            && call.task.is_none()
            && delegation.is_some();
        // One correction at a time: the next waits for the first one's receipt.
        if call.steering.is_some()
            && ((owned || joins)
                && delegation.is_some()
                && matches!(intent, Intent::Request | Intent::Steer)
                || owned && voice::steers_task(intent, &text))
        {
            return;
        }
        let local_reply = call
            .conversation
            .question_route(call.stream, intent, &call.speech);
        let mut recovered = None;
        if delegation.is_none()
            && local_reply.is_none()
            && !matches!(
                intent,
                Intent::Cancel | Intent::Choice(_) | Intent::Aside | Intent::Private
            )
            && !(owned && voice::steers_task(intent, &text))
        {
            // A request the voice answered without a delegation. GPT-Live sometimes says its
            // hand-off line ("Sure, I'll check that.") and never opens one: judged by its reply.
            let Some(range) = call.speech.range().filter(|_| {
                matches!(intent, Intent::Request | Intent::Steer)
                    && !owned
                    && voice::request_words(&text)
            }) else {
                return;
            };
            let since = match call.undelegated {
                Some((judged, since)) if judged == range => since,
                _ => call.undelegated.insert((range, now)).1,
            };
            let (reply, quiet) = call.conversation.voice_reply(range.0, now);
            let quiet = quiet && !call.duplex.speaking(now);
            let verdict = match voice::judge_undelegated(&reply, quiet, now.duration_since(since)) {
                // Said over the voice and answered by nothing: it was never heard as a request.
                voice::Undelegated::Voice
                    if reply.is_empty() && call.conversation.talked_over(range.0) =>
                {
                    voice::Undelegated::Recover
                }
                verdict => verdict,
            };
            match verdict {
                voice::Undelegated::Wait => return,
                voice::Undelegated::Voice => {
                    call.undelegated = None;
                    call.held = None;
                    call.conversation.consume(&call.speech);
                    return;
                }
                voice::Undelegated::Listening => {
                    call.undelegated = None;
                    call.held = Some((text, now));
                    call.conversation.consume(&call.speech);
                    return;
                }
                voice::Undelegated::Recover => {
                    call.undelegated = None;
                    hermes_desktop_gpui::kpi::mark("voice_handoff_recovered", call.stream);
                    recovered = Some(Route {
                        stream: call.stream,
                        target: voice::ReplyTarget::Transcript(range.1),
                    });
                }
            }
        }
        let recovering = recovered.is_some();
        call.held = None;
        call.conversation.consume(&call.speech);
        let route = call
            .conversation
            .pending
            .pop_front()
            .map(|item| Route::new(call.stream, &item.id))
            .or(recovered);
        hermes_desktop_gpui::kpi::mark("voice_utterance_routed", call.stream);
        let key = call.tile;
        let id = call.id;

        if intent == Intent::Cancel {
            if let Some(task) = call.task.as_mut().filter(|task| task.terminal.is_none()) {
                if let Some(route) = route {
                    task.route = route;
                }
                call.stopping = true;
                hermes_desktop_gpui::kpi::mark("voice_stop", call.stream);
                cx.notify();
            }
            return;
        }
        if let Intent::Choice(index) = intent {
            if owned
                && call.steering.is_none()
                && !tile.approvals.answers.waiting()
                && tile.clarify.read(cx).text.trim().is_empty()
                && let [prompt] = tile.prompts.as_slice()
                && prompt.kind == PromptKind::Clarify
                && prompt.execution_generation == tile.generation
                && prompt.multi_select != Some(true)
                && prompt.edit.is_none()
                && call
                    .task
                    .as_ref()
                    .and_then(|task| task.prompt.as_ref())
                    .is_some_and(|offer| offer.id == prompt.prompt_id && offer.opened_at <= onset)
                && let Some(choice) = prompt
                    .choices
                    .get(index)
                    .filter(|choice| !voice::private_text(choice))
            {
                let prompt_id = prompt.prompt_id.clone();
                let choice = choice.clone();
                if let Some(route) = route {
                    call.task.as_mut().expect("owned voice task").route = route;
                }
                self.answer(prompt_id, choice, cx);
            }
            return;
        }
        if matches!(intent, Intent::Private | Intent::Aside) {
            return;
        }
        if matches!(intent, Intent::Status | Intent::Replay) {
            let Some(route) = route.or(local_reply) else {
                return;
            };
            if (!owned || intent == Intent::Replay) && call.replies.bind_unheard(route.clone()) {
                cx.notify();
                return;
            }
            let progress = if owned {
                let task = call.task.as_mut().expect("owned voice task");
                // A transcript reply is single-use, not a replacement task route.
                if matches!(route.target, voice::ReplyTarget::Delegation(_)) {
                    task.route = route.clone();
                }
                if tile.prompts.is_empty() {
                    task.progress
                } else {
                    "The task is waiting for a response in the chat."
                }
            } else if tile.running {
                "A chat task is running."
            } else if call.replies.waiting() || call.replies.airing() {
                // An already-routed result can play when the conversation is quiet.
                return;
            } else {
                "The latest result is in the chat."
            };
            if let Some(frame) = call.commentary(&route, progress) {
                self.send_voice(frame);
            }
            return;
        }
        if !tile.prompts.is_empty() {
            if let Some(frame) = route.as_ref().and_then(|route| {
                call.commentary(
                    route,
                    "The chat is waiting for an answer on the screen first.",
                )
            }) {
                self.send_voice(frame);
            }
            return;
        }
        // Whatever is said while a turn runs joins that turn: a correction, one more request, or
        // words the voice kept to itself (no delegation).
        let steer = route.is_some() || voice::steers_task(intent, &text);
        if steer && (owned || joins) && !tile.busy_input && call.steering.is_none() {
            // The correction shows as its own row in the chat, never as a caption too.
            if let Some((start, end)) = call.speech.range() {
                call.captions.claim(start, end);
            }
            // Judged whole above ("Use Rome. How's it going?" is a change though "Use Rome." alone
            // is too short to read as one); a status question said in the same breath stays the
            // voice's to answer, so Hermes gets only the change.
            let change = voice::without_status_questions(&text);
            let text = if change.is_empty() { text } else { change };
            let generation = tile.generation;
            let request = Steer {
                session_id: session.clone(),
                execution_generation: generation,
                text: text.clone(),
                // The live voice already answered aloud; the row stays the user's words.
                voice_aside: Some(VoiceAside::LIVE),
                attachments: Vec::new(),
                submission_id: None,
            };
            if joins && let Some(route) = &route {
                call.task = Some(AgentTask {
                    route: route.clone(),
                    input: String::new(),
                    text: text.clone(),
                    after_row: last_row(tile),
                    started_at: now,
                    admission: None,
                    generation: Some(generation),
                    terminal: None,
                    progress: "The agent is working on your request.",
                    desktop: false,
                    prompt: None,
                    corrected: None,
                    recovered: false,
                    joined: true,
                });
            }
            call.steering = Some(Steering {
                generation,
                text,
                route,
            });
            if !self.call(Operation::VoiceSteer(key, id), request, cx) {
                self.voice_steered(
                    key,
                    id,
                    Reply::Refused("Could not send the correction.".into()),
                    cx,
                );
            }
            return;
        }
        // "Actually, close that" after the task finished is the next request: the chat still holds
        // what "that" was.
        let Some(route) = route else { return };
        if call.task.is_some()
            || tile.running
            || tile.refreshing
            || tile.submission.pending().is_some()
            || tile.submission.recovery().is_some()
            || tile.busy_input
            || hermes_desktop_gpui::drafts::sends_by_itself(&tile.outbox)
            || tile.optimistic.as_ref().is_some_and(|send| send.visible())
        {
            if let Some(frame) = call.commentary(&route, "The chat is busy. You can ask for status or repeat the request when the task finishes.") {
                self.send_voice(frame);
            }
            return;
        }
        // The request shows as its prompt row.
        if let Some((start, end)) = call.speech.range() {
            call.captions.claim(start, end);
        }
        self.submit_voice(text, route, recovering, now, cx);
    }

    /// Start a turn of the chat with what the person said.
    fn submit_voice(
        &mut self,
        text: String,
        route: Route,
        recovering: bool,
        now: Instant,
        cx: &mut Context<Self>,
    ) {
        let Some(call) = self.voice.call.as_mut() else {
            return;
        };
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == call.tile) else {
            return;
        };
        let Some(snapshot) = tile.session.as_ref() else {
            return;
        };
        let key = call.tile;
        let input = Uuid::new_v4().to_string();
        let call_id = call.id;
        let sequence = tile.sequence;
        let after_row = last_row(tile);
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
                ),
                interrupted: call.duplex.revision != 0,
            }),
        };
        if self.call(Operation::VoiceSubmit(key, call_id), turn, cx) {
            let mut dropped = None;
            if let Some(call) = &mut self.voice.call {
                // An answer still unheard is not read ahead of this request's answer.
                dropped = call.drop_queued();
                call.replies.hold_unheard();
                call.task = Some(AgentTask {
                    route,
                    input: input.clone(),
                    text: text.clone(),
                    after_row,
                    started_at: now,
                    admission: None,
                    generation: None,
                    terminal: None,
                    progress: "The agent is working on your request.",
                    desktop: false,
                    prompt: None,
                    corrected: None,
                    recovered: recovering,
                    joined: false,
                });
            }
            if let Some(frame) = dropped {
                self.send_voice(frame);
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
            if receipt.status == "terminal" && task.terminal.is_none() {
                task.terminal = Some(match receipt.outcome.as_deref() {
                    Some("completed") => Terminal::Completed,
                    Some("interrupted" | "cancelled") => Terminal::Stopped,
                    _ => Terminal::Failed,
                });
            }
        } else {
            let task = call.task.take().expect("active voice task");
            call.replies.release_held(false);
            call.replies.push(
                task.route,
                "The chat could not confirm the request. Check the chat.",
            );
        }
    }

    pub(super) fn voice_steered(
        &mut self,
        key: u64,
        call_id: u64,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(call) = self
            .voice
            .call
            .as_mut()
            .filter(|call| call.tile == key && call.id == call_id)
        else {
            return;
        };
        let Some(steer) = call.steering.take() else {
            return;
        };
        let accepted = reply.decode::<Steer>().is_ok_and(|ack| {
            ack.status == "queued"
                && ack.execution_generation == steer.generation
                && call
                    .session
                    .as_ref()
                    .is_some_and(|(_, epoch, _)| *epoch == ack.authority_epoch)
        });
        // The turn it was meant to join ended first: the request starts one of its own.
        if !accepted && call.task.as_ref().is_some_and(|task| task.joined) {
            call.task = None;
            let free = self.tabs.iter().any(|tile| {
                tile.key == key && !tile.running && tile.submission.pending().is_none()
            });
            if let Some(route) = steer.route.clone().filter(|_| free) {
                self.submit_voice(steer.text, route, false, Instant::now(), cx);
                return;
            }
        }
        let Some(call) = self.voice.call.as_mut() else {
            return;
        };
        // A result still queued behind the voice is not read after the correction.
        let dropped = accepted.then(|| call.drop_queued()).flatten();
        let frame = if accepted {
            if let Some(task) = call
                .task
                .as_mut()
                .filter(|task| task.generation == Some(steer.generation))
            {
                if let Some(route) = steer.route {
                    task.route = route;
                }
                task.progress = "The correction was sent to the running task.";
                // Whatever finished before this ack (the old answer, or the corrected one when the
                // turn took the steer first) is settled from the transcript: only the reply after
                // the correction's row is voiced.
                task.corrected = Some(Instant::now());
                if matches!(
                    task.terminal,
                    Some(Terminal::Completed | Terminal::Result(_))
                ) {
                    task.terminal = Some(Terminal::Completed);
                }
            }
            None
        } else {
            steer.route.as_ref().and_then(|route| {
                call.commentary(
                    route,
                    "The chat could not confirm the correction. Check the chat.",
                )
            })
        };
        if let Some(tile) = self.tile_mut(key) {
            if accepted {
                let mut message = Message::plain("user", steer.text);
                message.display_kind = Some("composer_steered".into());
                message.display_metadata = serde_json::json!({"voice_aside": true});
                tile.in_transcript(hermes_desktop_gpui::conclave::View::Main, |tile| {
                    tile.push_message(message);
                    tile.scroll_to_bottom();
                });
            } else {
                tile.notice = Some("The chat could not confirm the spoken correction.".into());
            }
        }
        for frame in dropped.into_iter().chain(frame) {
            self.send_voice(frame);
        }
        cx.notify();
    }

    pub(super) fn finish_voice_task(&mut self, key: u64, refreshed: bool) {
        let Some(call) = self.voice.call.as_mut().filter(|call| call.tile == key) else {
            return;
        };
        if call.steering.is_some() {
            return;
        }
        let Some(task) = &mut call.task else { return };
        if let Some(accepted) = task.corrected
            && !matches!(task.terminal, Some(Terminal::Stopped | Terminal::Failed))
        {
            let settled = refreshed
                .then(|| {
                    let tile = self.tabs.iter().find(|tile| tile.key == key)?;
                    Some(voice::corrected_reply(
                        tile.session.as_ref()?,
                        &tile.messages,
                        task.generation?,
                        task.after_row,
                        (!task.joined).then_some(task.text.as_str()),
                    ))
                })
                .flatten();
            task.terminal = Some(Terminal::Result(match settled {
                Some(voice::Corrected::Reply(text)) => text,
                Some(voice::Corrected::Abandon) => "The result is in the chat.".into(),
                _ if task.terminal.is_some()
                    && Instant::now().duration_since(accepted) >= CORRECTED_WAIT =>
                {
                    "The result is in the chat.".into()
                }
                _ => return,
            }));
        } else if task.terminal.is_none()
            && refreshed
            && let Some(tile) = self.tabs.iter().find(|tile| tile.key == key)
            && let Some(snapshot) = &tile.session
            && let Some(generation) = task.generation
        {
            if snapshot.execution_generation > generation {
                call.task = None;
                call.replies.release_held(false);
                return;
            }
            if let Some(text) = voice::settled_reply(
                snapshot,
                &tile.messages,
                Some(generation),
                task.after_row,
                &task.text,
            ) {
                task.terminal = Some(Terminal::Result(text));
            }
        }
        if task.terminal.is_none() {
            return;
        }
        let task = call.task.take().expect("terminal voice task");
        // `answered`: the request has an answer of its own to say, replacing held earlier ones.
        let (result, answered) = match task.terminal.expect("terminal receipt") {
            Terminal::Result(text) => (text, true),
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
                .map_or_else(
                    || {
                        (
                            "The request finished. Review the result in the chat.".into(),
                            false,
                        )
                    },
                    |text| (text, true),
                ),
            Terminal::Stopped => ("The chat stopped the request.".into(), false),
            Terminal::Failed => (
                "The chat could not complete this request. Details are in the chat.".into(),
                false,
            ),
        };
        call.replies.release_held(answered);
        hermes_desktop_gpui::kpi::mark("voice_task_settled", call.stream);
        call.settled = Some((
            Anchor::Request {
                after_row: task.after_row,
                text: task.text.clone(),
            },
            Instant::now(),
        ));
        call.replies.push(task.route, &result);
    }

    fn drive_voice_output(&mut self, now: Instant, cx: &mut Context<Self>) {
        let Some(call) = self.voice.call.as_mut() else {
            return;
        };
        if !call.started
            || call.duplex.speaking(now)
            || call.speech.active()
            || call.conversation.settling(now)
            || !call.conversation.pending.is_empty()
            || !call.upload.is_empty()
            || call.commentary_at.is_some_and(|sent| {
                now.saturating_duration_since(sent) < Duration::from_millis(800)
            })
        {
            return;
        }
        if call.replies.quiet(now) {
            cx.notify();
        }
        let Some((frame, text)) = call.replies.next(call.stream).and_then(|(route, text)| {
            Some((call.update(route, text, Update::Result)?, text.to_owned()))
        }) else {
            return;
        };
        // The voice reads this result next: its words are already in the chat as the answer.
        call.captions.handed(&text, now, call.speech.uploaded());
        let stream = call.stream;
        call.replies.sent(stream, now);
        if self.send_voice(frame) {
            hermes_desktop_gpui::kpi::mark("voice_result_sent", stream);
        } else {
            self.end_voice(Some("Voice lost its connection to the gateway."));
        }
        cx.notify();
    }

    pub(super) fn voice_event(&mut self, key: u64, event: &Event, stream_text: Option<String>) {
        let Some(call) = self.voice.call.as_mut().filter(|call| {
            call.tile == key
                && call.session.as_ref().is_some_and(|(sid, epoch, _)| {
                    event.session_id.as_deref() == Some(sid.as_str())
                        && event.authority_epoch.is_none_or(|actual| actual == *epoch)
                })
        }) else {
            return;
        };
        let Some(task) = &mut call.task else {
            return;
        };
        let generation = event.generation();
        if event.kind == "message.start" && event.text("submission_id") == Some(task.input.as_str())
        {
            task.generation = generation.or(task.generation);
        }
        let persisted_input = event.payload["persisted_turn"]["submission_id"].as_str();
        if task.terminal.is_some()
            || generation
                .zip(task.generation)
                .is_some_and(|(actual, owned)| actual != owned)
            || persisted_input.is_some_and(|input| input != task.input && !task.joined)
            || !(generation.is_some() && generation == task.generation
                || task
                    .admission
                    .as_deref()
                    .is_some_and(|id| event.text("admission_id") == Some(id))
                || persisted_input == Some(task.input.as_str()))
        {
            return;
        }
        let route = task.route.clone();
        let (content, kind) = match event.kind.as_str() {
            "message.complete" => {
                task.terminal = Some(match event.text("status") {
                    Some("complete") if event.payload["paused"].as_bool() != Some(true) => {
                        let text = event
                            .text("text")
                            .filter(|text| !text.trim().is_empty())
                            .map(str::to_owned)
                            .or(stream_text);
                        text.filter(|text| !text.trim().is_empty())
                            .map_or(Terminal::Completed, Terminal::Result)
                    }
                    Some("interrupted") => Terminal::Stopped,
                    _ => Terminal::Failed,
                });
                return;
            }
            "tool.start" | "tool.complete" => {
                if event.kind == "tool.start" {
                    task.desktop = event.text("name") == Some("computer_use");
                }
                let progress = if event.kind == "tool.start" {
                    "The agent is using a tool for your request."
                } else {
                    "A tool step finished. The agent is continuing."
                };
                if task.progress == progress {
                    return;
                }
                task.progress = progress;
                (progress, Update::Thinking)
            }
            "approval.request" | "clarify.request" => {
                let Some(prompt_id) = event.text("prompt_id") else {
                    return;
                };
                if task
                    .prompt
                    .as_ref()
                    .is_some_and(|offer| offer.id == prompt_id)
                {
                    return;
                }
                task.prompt = Some(PromptOffer {
                    id: prompt_id.into(),
                    opened_at: Instant::now(),
                });
                let hint = if event.kind == "approval.request" {
                    "Approval is waiting in the chat. Review it using the chat controls."
                } else {
                    "The chat needs clarification. Read the choices in the chat."
                };
                (hint, Update::Commentary)
            }
            "approval.settled" | "clarify.settled" => {
                if task
                    .prompt
                    .as_ref()
                    .is_some_and(|offer| Some(offer.id.as_str()) == event.text("prompt_id"))
                {
                    task.prompt = None;
                }
                return;
            }
            _ => return,
        };
        let frame = if kind == Update::Commentary {
            call.commentary(&route, content)
        } else {
            call.update(&route, content, kind)
        };
        if let Some(frame) = frame {
            self.send_voice(frame);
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
        // Talk while dictating hands the mic off: dictation ends, then the call opens.
        let dictating = tile.recorder.is_some() || tile.transcribing;
        let disabled = !live
            && (!capable
                || self.boot != Boot::Ready
                || tile.talk_after_dictation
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
                    if dictating {
                        app.talk_over_dictation(key, cx);
                    } else {
                        app.toggle_voice(key, cx);
                    }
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
        let inset = if self.tight_composer {
            12.
        } else {
            crate::theme::CONTENT_PAD
        };
        // The text box's own edge and material, one strip higher.
        let panel = column()
            .w_full()
            .flex_none()
            .relative()
            .border_t_1()
            .border_color(palette.line.opacity(0.55))
            .when(palette.glass, |bar| bar.bg(palette.elevated.opacity(0.28)))
            .text_size(crate::theme::scaled(12.5))
            .line_height(crate::theme::scaled(20.))
            .children(probe::region(&self.probe, "voice-bar", None));
        let line = |tone: Hsla| {
            row()
                .w_full()
                .min_h(px(36.))
                .px(px(inset))
                .gap(px(8.))
                .child(div().size(px(6.)).flex_none().rounded_full().bg(tone))
                .child(crate::icons::icon("pulse", palette.muted, 12.))
        };
        if self.voice.consent_for == Some(key) {
            let selected = self.voice.choice;
            return Some(panel
                .px(px(inset))
                .py(px(12.))
                .gap(px(10.))
                .child("Live voice provider")
                .child(row().gap(px(6.)).flex_wrap().children(EngineChoice::ALL.into_iter().filter(|choice| {
                    self.engine_supported(*choice)
                }).map(|choice| {
                    let anchor = format!("voice-provider/{}", choice.wire());
                    button(SharedString::from(anchor.clone()), choice.label(), palette)
                        .relative()
                        .when(selected == choice, |item| item.bg(palette.selected)
                            .children(probe::region(&self.probe, "voice-provider-selected", None)))
                        .children(probe::region(&self.probe, anchor, None))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if app.voice.consent_for == Some(key) {
                                app.voice.choice = choice;
                                app.voice.choice_touched = true;
                                cx.notify();
                            }
                        }))
                })))
                .child(div().text_color(palette.muted).child(
                    "Voice shares microphone audio, recent chat messages, and agent replies that can include fresh tool results. Keep approvals and secrets in the chat. You can mute or end voice anytime.",
                ))
                .child(div().relative().text_color(palette.muted)
                    .children(probe::region(&self.probe, "voice-disclosure", None))
                    .child(selected.disclosure_for(self.disclosed_billing(selected))))
                .child(row().gap(px(6.))
                    .child(button("voice-confirm", "Start voice", palette).relative()
                        .children(probe::region(&self.probe, "voice-confirm", None))
                        .on_click(cx.listener(move |app, _, _, cx| app.start_voice(key, cx))))
                    .child(button("voice-cancel", "Cancel", palette).relative()
                        .children(probe::region(&self.probe, "voice-cancel", None))
                        .on_click(cx.listener(move |app, _, _, cx| app.toggle_voice(key, cx)))))
                .into_any_element());
        }
        if let Some(offer) = self
            .voice
            .dropped
            .as_ref()
            .filter(|offer| offer.tile == key)
        {
            let height = offer.height.clone();
            let linked = self.boot == Boot::Ready;
            let bar = panel
                .child(
                    canvas(
                        move |bounds, _, _| height.set(bounds.size.height),
                        |_, _, _, _| (),
                    )
                    .absolute()
                    .inset_0(),
                )
                .children(probe::region(&self.probe, "voice-failure", None))
                .child(
                    line(palette.error)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .py(px(8.))
                                .text_color(palette.ink.opacity(0.86))
                                .child(offer.sentence.clone()),
                        )
                        .when(linked, |line| {
                            line.child(
                                button("voice-retry", "Reconnect", palette)
                                    .relative()
                                    .children(probe::region(&self.probe, "voice-retry", None))
                                    .on_click(
                                        cx.listener(move |app, _, _, cx| app.toggle_voice(key, cx)),
                                    ),
                            )
                        })
                        .child(
                            button("voice-dismiss", "", palette)
                                .relative()
                                .flex_none()
                                .size(px(20.))
                                .px_0()
                                .justify_center()
                                .child(crate::icons::icon("close", palette.muted, 12.))
                                .tooltip(crate::shell_widgets::tooltip("Dismiss", palette))
                                .children(probe::region(&self.probe, "voice-dismiss", None))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    if let Some(offer) = app.voice.dropped.as_mut() {
                                        offer.leaving.get_or_insert_with(Instant::now);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .id(("voice-dropped", key))
                .on_hover(cx.listener(|app, over: &bool, _, _| {
                    if let Some(offer) = app.voice.dropped.as_mut() {
                        offer.hovered = *over;
                    }
                }));
            if offer.leaving.is_none() {
                return Some(bar.into_any_element());
            }
            // The dock stands on the text box, so a shrinking frame slides the bar in behind it.
            let full = f32::from(offer.height.get());
            return Some(
                div()
                    .w_full()
                    .flex_none()
                    .overflow_hidden()
                    .child(bar)
                    .with_animation(
                        ("voice-dropped-leaves", key),
                        Animation::new(OFFER_LEAVES).with_easing(ease_out_quint()),
                        move |frame, t| frame.h(px(full * (1. - t))),
                    )
                    .into_any_element(),
            );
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
        let working = call
            .task
            .as_ref()
            .filter(|task| task.terminal.is_none())
            .map(|task| {
                if call.stopping || tile.interrupting {
                    "Stopping…"
                } else if task.desktop {
                    "Controlling the desktop · say “stop” to stop"
                } else {
                    "Working on it · say “stop” to stop"
                }
            });
        let tone = if call.devices.is_none() || call.muted {
            palette.muted
        } else if working.is_some() {
            palette.brand_ink
        } else {
            palette.online
        };
        let user_caption = call.conversation.caption(true);
        let voice_caption = call.conversation.caption(false);
        let waiting = call.replies.waiting_for_route(call.stream);
        // Lines under the bar start where its words do: past the dot and the glyph.
        let note = || div().pl(px(inset + 34.)).pr(px(inset));
        let notes = waiting || !user_caption.is_empty() || !voice_caption.is_empty();
        Some(
            panel
                .children(probe::region(&self.probe, anchor, None))
                .child(
                    line(tone)
                        .when(call.engine.is_some() || !call.auto_engine, |line| {
                            line.children(crate::agent_avatar_ui::avatar(
                                &call.agent,
                                crate::agent_avatar_ui::INLINE,
                            ))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(palette.ink.opacity(0.86))
                                .child(match call.engine {
                                    _ if working.is_some() => working.unwrap_or_default().to_owned(),
                                    Some(engine) => format!("{} · {} · {status}", call.agent, engine.label()),
                                    None if call.auto_engine => status.to_owned(),
                                    None => format!("{} · {} · {status}", call.agent, EngineChoice::Gpt.label()),
                                }),
                        )
                        .when(working.is_some(), |line| {
                            line.children(probe::region(&self.probe, "voice-task", None)).child(
                                button("voice-stop", "Stop", palette)
                                    .relative()
                                    .children(probe::region(&self.probe, "voice-stop", None))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(call) =
                                            app.voice.call.as_mut().filter(|call| call.tile == key)
                                        {
                                            call.stopping = true;
                                        }
                                        app.press_voice_stop(cx);
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(call.devices.is_some(), |line| {
                            line.child(
                                div()
                                    .relative()
                                    .children(probe::region(&self.probe, "voice-mic-level", None))
                                    .child(super::dictation::level_bars(
                                        if call.muted { 0. } else { call.level },
                                        palette,
                                    )),
                            )
                            .child(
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
                .when(!user_caption.is_empty(), |panel| panel.child(note().relative()
                    .children(probe::region(&self.probe, "voice-user-caption", None))
                    .child(format!("You · {user_caption}"))))
                .when(!voice_caption.is_empty(), |panel| panel.child(note().relative()
                    .children(probe::region(&self.probe, "voice-output-caption", None))
                    .child(format!("Voice · {voice_caption}"))))
                .when(waiting, |panel| panel.child(note().relative()
                    .children(probe::region(&self.probe, "voice-unheard-result", None))
                    .text_color(palette.muted).child("Result in chat. Say “repeat the result” to hear it.")))
                .when(call.task.as_ref().and_then(|task| task.prompt.as_ref()).is_some_and(|offer| {
                    matches!(tile.prompts.as_slice(), [prompt] if prompt.prompt_id == offer.id && prompt.kind == PromptKind::Clarify
                        && prompt.multi_select != Some(true) && prompt.edit.is_none() && !prompt.choices.is_empty())
                }), |panel| panel.child(note().relative()
                    .children(probe::region(&self.probe, "voice-clarify-choice", None))
                    .text_color(palette.muted).child("Read the choices in chat and say “answer option two” to select the second.")))
                .when(notes, |panel| panel.pb(px(8.)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Dropped;
    use std::time::{Duration, Instant};

    #[test]
    fn the_reconnect_offer_leaves_after_ten_seconds_and_waits_under_the_pointer() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut offer = Dropped::new(1, 1, "The voice call dropped.", start);
        assert!(!offer.tick(at(9)));
        offer.hovered = true;
        assert!(!offer.tick(at(60)));
        offer.hovered = false;
        assert!(offer.tick(at(61)));
    }
}
