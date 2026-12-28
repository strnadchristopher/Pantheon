//! Native Live voice transport and device-independent audio processing.
mod continuity;
mod promise;
mod spoken;
use crate::wire::{Message, Snapshot};
use base64::{Engine, engine::general_purpose::STANDARD};
pub use continuity::*;
pub use promise::*;
use serde_json::{Value, json};
pub use spoken::*;
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant},
};

pub const UPLOAD_RATE: u32 = 24_000;
pub const FRAME_MS: u32 = 20;
pub const FRAME_SAMPLES: usize = (UPLOAD_RATE * FRAME_MS / 1000) as usize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EngineChoice {
    #[default]
    Gpt,
    ChatGpt,
    /// GPT-Live billed to the gateway profile's Nous credits through the Nous tool gateway.
    Nous,
    ElevenLabs,
    Grok,
    Gemini,
}

impl EngineChoice {
    pub const ALL: [Self; 6] = [
        Self::Gpt,
        Self::ChatGpt,
        Self::Nous,
        Self::ElevenLabs,
        Self::Grok,
        Self::Gemini,
    ];

    pub fn from_wire(engine: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.wire() == engine)
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Gpt => "gpt-live",
            Self::ChatGpt => "chatgpt-live",
            Self::Nous => "nous-live",
            Self::ElevenLabs => "elevenlabs-live",
            Self::Grok => "grok-live",
            Self::Gemini => "gemini-live",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gpt => "GPT-Live API",
            Self::ChatGpt => "ChatGPT plan",
            Self::Nous => "Nous credits",
            Self::ElevenLabs => "ElevenLabs",
            Self::Grok => "Grok",
            Self::Gemini => "Gemini",
        }
    }

    pub fn disclosure(self) -> &'static str {
        match self {
            Self::Gpt => {
                "OpenAI receives the audio and text. Usage is billed to the gateway profile’s OpenAI API account."
            }
            Self::ChatGpt => {
                "OpenAI receives the audio and text. This uses the gateway profile’s ChatGPT subscription allowance only."
            }
            Self::Nous => {
                "OpenAI receives the audio and text through the Nous tool gateway. Usage is billed per second to the gateway profile’s Nous credits."
            }
            Self::ElevenLabs => {
                "ElevenLabs receives the audio and text. This uses the gateway profile’s ElevenLabs account and its plan or usage billing."
            }
            Self::Grok => {
                "xAI receives the audio and text. Usage is billed to the gateway profile’s xAI API account."
            }
            Self::Gemini => {
                "Google receives the audio and text. Usage counts toward the gateway profile’s Gemini API quota and billing plan."
            }
        }
    }

    pub fn uses_gpt_live(self) -> bool {
        matches!(self, Self::Gpt | Self::ChatGpt | Self::Nous)
    }

    /// What the consent panel says this call bills. Grok can run on the SuperGrok plan when
    /// Settings → Voice puts the plan first and the profile is signed in.
    pub fn disclosure_for(self, billing: Option<Billing>) -> &'static str {
        match (self, billing) {
            (Self::Grok, Some(Billing::Subscription)) => {
                "xAI receives the audio and text. This uses the gateway profile’s SuperGrok plan allowance only."
            }
            _ => self.disclosure(),
        }
    }
}

/// The credential a native call bills, disclosed before consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Billing {
    Subscription,
    ApiKey,
    /// GPT-Live only: the Nous credits through the Nous tool gateway.
    Nous,
}

impl Billing {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::ApiKey => "api_key",
            Self::Nous => "nous",
        }
    }

    pub fn parse(value: Option<&str>) -> Option<Self> {
        match value? {
            "subscription" => Some(Self::Subscription),
            "api_key" => Some(Self::ApiKey),
            "nous" => Some(Self::Nous),
            _ => None,
        }
    }
}

pub fn open_frame(
    stream: u64,
    session_id: &str,
    subscription_id: &str,
    history: &[(String, String)],
    engine: Option<EngineChoice>,
    billing: Option<Billing>,
) -> Value {
    let mut frame = json!({"voice_live": "open", "stream": stream, "session_id": session_id,
                           "subscription_id": subscription_id, "history": history});
    if let Some(engine) = engine {
        frame["engine"] = json!(engine.wire());
    }
    // Only Grok takes a disclosed source; the GPT engines name theirs.
    if let (Some(EngineChoice::Grok), Some(billing)) = (engine, billing) {
        frame["billing"] = json!(billing.wire());
    }
    frame
}

pub fn started_engine(requested: Option<EngineChoice>, message: &Value) -> Option<EngineChoice> {
    let expected = requested.unwrap_or_default();
    match message.get("engine") {
        Some(engine) if engine.as_str() == Some(expected.wire()) => Some(expected),
        None if requested.is_none() => Some(expected),
        _ => None,
    }
}

pub fn pcm_frame(stream: u64, samples: &[i16]) -> Value {
    json!({"voice_live": "pcm", "stream": stream, "data": STANDARD.encode(pcm_bytes(samples))})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    Thinking,
    Commentary,
    Result,
}

pub fn update_frame(
    stream: u64,
    delegation: &str,
    content: &str,
    kind: Update,
    engine: EngineChoice,
) -> Value {
    let event = match kind {
        Update::Thinking => "session.thinking.append",
        Update::Commentary | Update::Result => "session.commentary.append",
    };
    let mut message = json!({"type": event, "delegation_id": delegation, "content": content});
    if kind == Update::Result && !engine.uses_gpt_live() {
        message["final"] = json!(true);
    }
    json!({"voice_live": "send", "stream": stream, "message": message})
}

pub fn interrupt_frame(stream: u64) -> Value {
    json!({"voice_live": "interrupt", "stream": stream})
}

/// The request a handed-over result answered was replaced: drop results still queued behind
/// the voice in the gateway bridge (Grok, ElevenLabs, Gemini; GPT-Live keeps no such queue).
pub fn drop_queued_frame(stream: u64) -> Value {
    json!({"voice_live": "drop_queued", "stream": stream})
}

pub fn close_frame(stream: u64) -> Value {
    json!({"voice_live": "close", "stream": stream})
}

/// Match the refreshed transcript only while it is still at the receipt's execution.
/// Transcript rows have no admission ID, so ambiguous or advanced snapshots stay silent.
pub fn settled_reply(
    snapshot: &Snapshot,
    messages: &[Message],
    generation: Option<u64>,
    after_row: u64,
    input: &str,
) -> Option<String> {
    if snapshot.running || generation != Some(snapshot.execution_generation) {
        return None;
    }
    let mut rows = messages.iter().filter(|row| {
        row.row_id.is_some_and(|id| id > after_row) && !row.archived && row.display_kind.is_none()
    });
    let user = rows.find(|row| row.role == "user")?;
    if user.text_str() != input {
        return None;
    }
    let mut reply = None;
    for row in rows {
        match row.role.as_str() {
            "user" => return None,
            "assistant" if row.tool_calls.is_empty() && !row.text_str().trim().is_empty() => {
                reply = Some(row.text());
            }
            _ => {}
        }
    }
    reply
}

/// A user row the user said aloud to a voice chat while a task ran: the steer row the backend
/// stored for a spoken correction, or the next turn a late one became (`voice_aside`).
pub fn spoken_correction(row: &Message) -> bool {
    let flag = |metadata: &Value| metadata["voice_aside"].as_bool() == Some(true);
    row.role == "user"
        && matches!(row.display_kind.as_deref(), None | Some("steer"))
        && match &row.display_metadata {
            // Stored rows may carry the metadata as its JSON text.
            Value::String(text) => serde_json::from_str(text).is_ok_and(|value| flag(&value)),
            value => flag(value),
        }
}

/// What a corrected voice task leaves to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Corrected {
    /// The reply written after the last spoken correction.
    Reply(String),
    /// Nothing answers the correction yet (still running, or its turn has not started).
    Wait,
    /// A turn nobody said aloud followed: the voice has nothing of its own to read.
    Abandon,
}

/// The answer to a task the user corrected aloud. Only what follows the last spoken-correction
/// row is ever voiced, so the answer they steered away from is never read out, whether the
/// correction joined the running turn (a steer row) or landed late and became the next turn.
pub fn corrected_reply(
    snapshot: &Snapshot,
    messages: &[Message],
    generation: u64,
    after_row: u64,
    input: &str,
) -> Corrected {
    if snapshot.running || snapshot.execution_generation < generation {
        return Corrected::Wait;
    }
    let mut rows = messages
        .iter()
        .filter(|row| row.row_id.is_some_and(|id| id > after_row) && !row.archived);
    if rows
        .by_ref()
        .find(|row| row.role == "user" && row.display_kind.is_none())
        .is_none_or(|user| user.text_str() != input)
    {
        return Corrected::Abandon;
    }
    let (mut corrected, mut reply) = (false, None);
    for row in rows {
        if spoken_correction(row) {
            corrected = true;
            reply = None;
        } else if row.role == "user" && row.display_kind.is_none() {
            return Corrected::Abandon;
        } else if row.role == "assistant"
            && row.display_kind.is_none()
            && row.tool_calls.is_empty()
            && !row.text_str().trim().is_empty()
        {
            reply = Some(row.text());
        }
    }
    match reply {
        Some(text) if corrected => Corrected::Reply(text),
        _ => Corrected::Wait,
    }
}

/// The voice's reply is over once it has been quiet this long.
const REPLY_QUIET_MS: u64 = 700;
/// How long the voice's reply to words it did not hand off is awaited before judging them.
pub const UNDELEGATED_WAIT: Duration = Duration::from_secs(4);

/// What becomes of words the live voice answered without opening a delegation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undelegated {
    /// The voice's reply to them is not over yet.
    Wait,
    /// It promised work only the agent can do ("Sure, I'll check that.") and never handed it
    /// off: the words go to the agent as the request the voice promised.
    Recover,
    /// The voice answered them itself.
    Voice,
    /// It only acknowledged them ("Mm-hmm."): the user paused mid-request, so the words are
    /// held and start the next utterance.
    Listening,
}

/// How long acknowledged words wait to be joined to the rest of the request.
pub const HELD_FOR: Duration = Duration::from_secs(30);

pub fn judge_undelegated(reply: &str, quiet: bool, waited: Duration) -> Undelegated {
    if !(quiet && !reply.is_empty() || waited >= UNDELEGATED_WAIT) {
        Undelegated::Wait
    } else if promises_work(reply) {
        Undelegated::Recover
    } else if backchannel(reply) {
        Undelegated::Listening
    } else {
        Undelegated::Voice
    }
}

#[derive(Debug)]
struct Fragment {
    start: u64,
    end: u64,
    text: String,
    user: bool,
}

#[derive(Debug)]
pub struct Delegation {
    pub id: String,
    pub offset: u64,
    pub heard_at: Instant,
}

#[derive(Debug, Default)]
pub struct Conversation {
    fragments: VecDeque<Fragment>,
    consumed: Option<u64>,
    discarded_through: Option<u64>,
    last_input: Option<Instant>,
    last_output: Option<Instant>,
    seen: HashSet<String>,
    pub pending: VecDeque<Delegation>,
}

impl Conversation {
    pub fn transcript(&mut self, message: &Value, user: bool, now: Instant) {
        if let (Some(start), Some(end), Some(text)) = (
            message["start_ms"].as_u64(),
            message["end_ms"].as_u64(),
            message["delta"].as_str(),
        ) && start <= end
            && !text.is_empty()
            && !self.fragments.iter().any(|item| {
                item.user == user && item.start == start && item.end == end && item.text == text
            })
        {
            if user {
                self.last_input = Some(now);
            } else {
                self.last_output = Some(now);
            }
            self.fragments.push_back(Fragment {
                start,
                end,
                text: text.chars().take(2501).collect(),
                user,
            });
            if self.fragments.len() > 64
                && let Some(item) = self.fragments.pop_front().filter(|item| item.user)
            {
                self.discarded_through = self.discarded_through.max(Some(item.end));
            }
        }
    }

    pub fn delegate(&mut self, id: &str, offset: u64, now: Instant) {
        if id.is_empty()
            || id.len() > 128
            || self.seen.len() == 1024
            || !self.seen.insert(id.into())
            || self.pending.len() >= 8
        {
            return;
        }
        self.pending.push_back(Delegation {
            id: id.into(),
            offset,
            heard_at: now,
        });
    }

    pub fn caption(&self, user: bool) -> String {
        let Some(latest) = self.fragments.iter().rev().find(|item| item.user == user) else {
            return String::new();
        };
        let mut start = latest.start;
        let mut parts = Vec::new();
        for item in self
            .fragments
            .iter()
            .rev()
            .filter(|item| item.user == user)
            .take(12)
        {
            if start.saturating_sub(item.end) > u64::from(END_MS) {
                break;
            }
            start = start.min(item.start);
            parts.push(item);
        }
        parts.sort_by_key(|item| (item.start, item.end));
        let caption: String = parts
            .into_iter()
            .flat_map(|item| item.text.chars())
            .take(240)
            .collect();
        if private_text(&caption) {
            String::new()
        } else {
            caption
        }
    }

    /// The Live transcript is a stream of timed deltas. Wait for the captured utterance to
    /// end, for the deltas to settle, and for them to cover its voiced audio before acting.
    #[cfg(test)]
    pub fn take_utterance(&mut self, offset: u64, speech: &Speech, now: Instant) -> Option<String> {
        let text = self.utterance(Some(offset), speech, now)?;
        self.consume(speech);
        Some(text)
    }

    /// Output only. The caller has already matched the settled transcript to
    /// speech; this cannot authorize a new task or change a running one.
    pub fn question_route(&self, stream: u64, intent: Intent, speech: &Speech) -> Option<Route> {
        if !matches!(intent, Intent::Replay | Intent::Status) {
            return None;
        }
        let (start, end) = speech.range()?;
        let last = self
            .fragments
            .iter()
            .filter(|part| part.user && part.end > start && part.start < end)
            .map(|part| part.end)
            .max()?;
        Some(Route {
            stream,
            target: ReplyTarget::Transcript(last),
        })
    }

    /// What the voice said since `start` on the input timeline (its reply to words said then),
    /// and whether it has been quiet long enough for that reply to be over. The rest of a
    /// sentence it was already saying when they were said is not a reply to them.
    pub fn voice_reply(&self, start: u64, now: Instant) -> (String, bool) {
        let mut parts: Vec<_> = self.fragments.iter().filter(|item| !item.user).collect();
        parts.sort_by_key(|item| (item.start, item.end));
        let mut replying = parts.partition_point(|item| item.start < start);
        while replying > 0
            && replying < parts.len()
            && !ends_sentence(&parts[replying - 1].text)
            && parts[replying]
                .start
                .saturating_sub(parts[replying - 1].end)
                <= END_MS.into()
        {
            replying += 1;
        }
        parts.drain(..replying);
        let reply: String = parts
            .into_iter()
            .flat_map(|item| item.text.chars())
            .collect();
        let quiet = self
            .last_output
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(REPLY_QUIET_MS));
        (reply.trim().to_owned(), quiet)
    }

    /// The user talked over the voice: it was speaking when words began at `start`.
    pub fn talked_over(&self, start: u64) -> bool {
        self.fragments.iter().any(|item| {
            !item.user
                && item.start < start
                && item.end.saturating_add(END_MS.into()) > start
                && !ends_sentence(&item.text)
        })
    }

    pub fn consume(&mut self, speech: &Speech) {
        self.consumed = speech.range().map(|(_, end)| end);
    }

    pub fn settling(&self, now: Instant) -> bool {
        self.last_input
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(SETTLE_MS))
    }

    pub fn superseded(&self, offset: u64, speech: &Speech) -> bool {
        self.consumed.is_some_and(|end| offset <= end)
            || speech
                .voiced
                .first()
                .is_some_and(|(start, _)| offset < *start)
    }

    pub fn utterance(&self, offset: Option<u64>, speech: &Speech, now: Instant) -> Option<String> {
        if self.last_input.is_none() || self.settling(now) {
            return None;
        }
        self.said(offset, speech)
    }

    /// A finished utterance that only says to stop. It acts without waiting for the deltas to
    /// settle: they already cover everything that was said.
    pub fn stop_said(&self, speech: &Speech) -> Option<String> {
        self.said(None, speech)
            .filter(|text| intent(text) == Intent::Cancel)
    }

    fn said(&self, offset: Option<u64>, speech: &Speech) -> Option<String> {
        let (start, end) = speech.range()?;
        if offset.is_some_and(|offset| {
            offset < start
                || offset > speech.uploaded + u64::from(FRAME_MS)
                || offset.saturating_sub(end) > 4000
        }) || self
            .consumed
            .max(self.discarded_through)
            .is_some_and(|floor| floor > start)
        {
            return None;
        }
        let mut fragments: Vec<_> = self
            .fragments
            .iter()
            .filter(|item| item.user && item.end > start && item.start < end)
            .collect();
        fragments.sort_by_key(|item| (item.start, item.end));
        if fragments.first()?.start.saturating_add(END_MS.into()) < start
            || fragments.last()?.end > end.saturating_add(END_MS.into())
            || fragments
                .windows(2)
                .any(|pair| pair[0].end > pair[1].start.saturating_add(FRAME_MS.into()))
            || !speech.covered_by(&fragments)
        {
            return None;
        }
        let text: String = fragments
            .into_iter()
            .flat_map(|item| item.text.chars())
            .take(2501)
            .collect();
        let text = text.trim();
        if text.is_empty() || text.chars().count() > 2500 {
            return None;
        }
        Some(text.to_owned())
    }

    pub fn context(&self, projects: &[String], current: Option<&str>) -> String {
        let mut lines = vec![
            "Answer for this chat and profile only. Use the agent's tools for requested project details. Ask before a project is ambiguous.".to_owned(),
        ];
        if let Some(current) = current {
            lines.push(format!("This chat's project: {}", bounded_name(current)));
        }
        if !projects.is_empty() {
            lines.push(format!(
                "Project names in this profile: {}",
                projects
                    .iter()
                    .take(12)
                    .map(|name| bounded_name(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        lines.join("\n")
    }
}

pub(super) fn ends_sentence(text: &str) -> bool {
    text.trim_end().ends_with(['.', '?', '!', '…'])
}

fn bounded_name(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_control())
        .take(100)
        .collect()
}

/// The checked-in Live contract supplies no audio-done marker or response IDs.
/// Flush on local speech and keep playback fenced until a fresh socket is ready.
#[derive(Default)]
pub struct Duplex {
    detector: Vad,
    output_until: Option<Instant>,
    interrupted: bool,
    pub revision: u64,
}

impl Duplex {
    pub fn speaking(&self, now: Instant) -> bool {
        self.output_until.is_some_and(|until| now < until)
    }

    pub fn microphone(&mut self, frame: &[i16], now: Instant) -> bool {
        let speaking = self.speaking(now);
        let level = rms(frame);
        let state = self.detector.feed(level, speaking);
        if state != Voice::Started || !speaking {
            return false;
        }
        self.revision += 1;
        self.output_until = None;
        self.interrupted = true;
        true
    }

    pub fn stream_started(&mut self) {
        self.interrupted = false;
        self.detector = Vad::default();
    }

    pub fn play(&mut self, now: Instant, seconds: f32) -> bool {
        if self.interrupted {
            return false;
        }
        self.output_until = Some(now + Duration::from_secs_f32(seconds.clamp(0.08, 1.) + 0.12));
        true
    }
}

/// What one frame means for the utterance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    Quiet,
    Started,
    Continuing,
    Ended,
}

/// Energy VAD with an adaptive noise floor. While the agent is speaking the
/// trigger rises (its own voice reaches the microphone), so only a deliberate
/// barge-in starts an utterance.
#[derive(Clone, Debug)]
pub struct Vad {
    floor: f32,
    active: bool,
    loud_ms: u32,
    quiet_ms: u32,
}

impl Default for Vad {
    fn default() -> Self {
        Self {
            floor: 0.004,
            active: false,
            loud_ms: 0,
            quiet_ms: 0,
        }
    }
}

/// Speech must last this long to start an utterance (barge-in a bit longer).
const START_MS: u32 = 120;
const BARGE_MS: u32 = 200;
pub const BARGE_PREROLL_FRAMES: usize = (BARGE_MS as usize / FRAME_MS as usize) + 2;
/// This much quiet ends it.
const END_MS: u32 = 700;
/// Transcript deltas have stopped arriving after this. `Speech::covered_by` is what proves the
/// words are complete; this only lets the punctuation and a late hand-off catch up.
const SETTLE_MS: u64 = 600;

/// Track voiced ranges on the same 24 kHz PCM timeline sent to this socket.
#[derive(Default)]
pub struct Speech {
    detector: Vad,
    uploaded: u64,
    voiced: Vec<(u64, u64)>,
    ended: bool,
    incomplete: bool,
    pub started_at: Option<Instant>,
}

impl Speech {
    #[cfg(test)]
    pub fn upload(&mut self, frame: &[i16], speaking: bool) {
        self.upload_at(frame, speaking, Instant::now());
    }

    pub fn active(&self) -> bool {
        !self.voiced.is_empty() && !self.ended
    }

    /// Milliseconds of microphone audio sent on this stream: where transcript timing stands now.
    pub fn uploaded(&self) -> u64 {
        self.uploaded
    }

    pub fn upload_at(&mut self, frame: &[i16], speaking: bool, now: Instant) {
        let start = self.uploaded;
        self.uploaded += u64::from(FRAME_MS);
        let level = rms(frame);
        let loud = level > self.detector.threshold(speaking);
        let state = self.detector.feed(level, speaking);
        if loud {
            if self.ended {
                self.voiced.clear();
                self.ended = false;
                self.incomplete = false;
            }
            if self.voiced.is_empty() {
                self.started_at = Some(now);
            }
            if self
                .voiced
                .first()
                .is_some_and(|range| start - range.0 > 15_000)
            {
                self.incomplete = true;
            } else if let Some(last) = self.voiced.last_mut().filter(|range| range.1 == start) {
                last.1 = self.uploaded;
            } else {
                self.voiced.push((start, self.uploaded));
            }
        } else if state == Voice::Ended {
            self.ended = true;
        } else if !self.ended && state == Voice::Quiet && self.detector.loud_ms == 0 {
            self.voiced.clear();
        }
    }

    pub fn invalidate(&mut self) {
        self.incomplete = !self.voiced.is_empty();
    }

    /// The finished utterance's span on the upload timeline, when there is one.
    pub fn range(&self) -> Option<(u64, u64)> {
        (self.ended && !self.incomplete).then_some(())?;
        Some((self.voiced.first()?.0, self.voiced.last()?.1))
    }

    fn covered_by(&self, fragments: &[&Fragment]) -> bool {
        // Allow one frame of quantization at each edge of a voiced range.
        let tolerance = u64::from(FRAME_MS);
        self.voiced.iter().all(|&(start, end)| {
            let mut covered = start.saturating_add(tolerance);
            for item in fragments
                .iter()
                .filter(|item| item.end > start && item.start < end)
            {
                if item.start > covered {
                    break;
                }
                covered = covered.max(item.end);
                if covered.saturating_add(tolerance) >= end {
                    return true;
                }
            }
            false
        })
    }
}

impl Vad {
    fn threshold(&self, agent_speaking: bool) -> f32 {
        let base = (self.floor * 3.2).max(0.012);
        if agent_speaking { base * 2.4 } else { base }
    }

    pub fn feed(&mut self, level: f32, agent_speaking: bool) -> Voice {
        let loud = level > self.threshold(agent_speaking);
        if !self.active {
            // Track the room's noise only while nobody is speaking.
            if !loud {
                self.floor = self.floor * 0.95 + level * 0.05;
            }
            if loud {
                self.loud_ms += FRAME_MS;
                let needed = if agent_speaking { BARGE_MS } else { START_MS };
                if self.loud_ms >= needed {
                    self.active = true;
                    self.quiet_ms = 0;
                    return Voice::Started;
                }
            } else {
                self.loud_ms = self.loud_ms.saturating_sub(FRAME_MS * 2);
            }
            return Voice::Quiet;
        }
        if loud {
            self.quiet_ms = 0;
        } else {
            self.quiet_ms += FRAME_MS;
            if self.quiet_ms >= END_MS {
                self.active = false;
                self.loud_ms = 0;
                return Voice::Ended;
            }
        }
        Voice::Continuing
    }
}

pub fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.;
    }
    let sum: f64 = frame
        .iter()
        .map(|s| {
            let v = *s as f64 / i16::MAX as f64;
            v * v
        })
        .sum();
    (sum / frame.len() as f64).sqrt() as f32
}

/// A frame's level for the microphone meter: its peak (0-1), as dictation's
/// recorder reads it, so both meters move alike for the same voice.
pub fn mic_level(frame: &[i16]) -> f32 {
    let peak = frame.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    (peak as f32 / i16::MAX as f32).min(1.)
}

// ---------------------------------------------------------------------------
// PCM

pub fn pcm_bytes(frame: &[i16]) -> Vec<u8> {
    frame.iter().flat_map(|s| s.to_le_bytes()).collect()
}

pub fn pcm_samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

/// Mixes interleaved device samples to mono and resamples linearly to
/// `UPLOAD_RATE`, carrying phase across callbacks; yields 20 ms frames.
#[derive(Debug)]
pub struct Downsampler {
    rate: u32,
    channels: usize,
    position: f64,
    previous: f32,
    pending: Vec<i16>,
}

impl Downsampler {
    pub fn new(rate: u32, channels: u16) -> Self {
        Self {
            rate: rate.max(1),
            channels: channels.max(1) as usize,
            position: 0.,
            previous: 0.,
            pending: Vec::new(),
        }
    }

    pub fn push(&mut self, interleaved: &[f32]) -> Vec<Vec<i16>> {
        let step = self.rate as f64 / UPLOAD_RATE as f64;
        let mono: Vec<f32> = interleaved
            .chunks(self.channels)
            .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
            .collect();
        // `position` is measured from `previous` (index -1 of this block).
        while self.position < mono.len() as f64 {
            let i = self.position.floor();
            let t = (self.position - i) as f32;
            let a = if i < 1. {
                self.previous
            } else {
                mono[i as usize - 1]
            };
            let b = mono[i as usize];
            let v = (a + (b - a) * t).clamp(-1., 1.);
            self.pending.push((v * i16::MAX as f32).round() as i16);
            self.position += step;
        }
        self.position -= mono.len() as f64;
        if let Some(last) = mono.last() {
            self.previous = *last;
        }
        let mut frames = Vec::new();
        while self.pending.len() >= FRAME_SAMPLES {
            frames.push(self.pending.drain(..FRAME_SAMPLES).collect());
        }
        frames
    }
}

const ECHO_RATE: u32 = 8_000;
const ECHO_HISTORY: usize = (ECHO_RATE / 4) as usize;
const ECHO_DECIMATION: usize = (UPLOAD_RATE / ECHO_RATE) as usize;

/// Recent speaker samples as played, at 8 kHz. The mic runs at 24 kHz.
/// Only strongly correlated playback is removed, so near-end speech can
/// still reach the provider and the local interruption detector.
#[derive(Clone, Debug)]
pub struct EchoReference {
    samples: [i16; ECHO_HISTORY],
    next: usize,
    phase: u32,
}

impl Default for EchoReference {
    fn default() -> Self {
        Self {
            samples: [0; ECHO_HISTORY],
            next: 0,
            phase: 0,
        }
    }
}

impl EchoReference {
    fn play(&mut self, sample: f32, rate: u32) {
        self.phase += ECHO_RATE;
        if self.phase >= rate {
            self.phase -= rate;
            self.samples[self.next] = (sample * i16::MAX as f32) as i16;
            self.next = (self.next + 1) % ECHO_HISTORY;
        }
    }

    fn at(&self, offset: usize) -> f32 {
        self.samples[(self.next + offset) % ECHO_HISTORY] as f32
    }

    pub fn subtract(&self, microphone: &mut [i16]) {
        let frames = microphone.len() / ECHO_DECIMATION;
        if frames == 0 || frames >= ECHO_HISTORY {
            return;
        }
        let mic_energy: f32 = microphone
            .iter()
            .step_by(ECHO_DECIMATION * 4)
            .map(|&sample| (sample as f32).powi(2))
            .sum();
        if mic_energy < 100_000. {
            return;
        }
        let mut best = (0.0, 0.0, 0);
        for start in 0..(ECHO_HISTORY - frames) {
            let (mut dot, mut ref_energy) = (0.0, 0.0);
            for i in (0..frames).step_by(4) {
                let reference = self.at(start + i);
                dot += reference * microphone[i * ECHO_DECIMATION] as f32;
                ref_energy += reference * reference;
            }
            if dot > 0.0 && ref_energy > 100_000. {
                let correlation = dot / (ref_energy * mic_energy).sqrt();
                if correlation > best.0 {
                    best = (correlation, dot / ref_energy, start);
                }
            }
        }
        let (correlation, gain, start) = best;
        if correlation < 0.82 || gain > 2.0 {
            return;
        }
        for (i, mic) in microphone.iter_mut().enumerate() {
            let offset = start + i / ECHO_DECIMATION;
            let fraction = (i % ECHO_DECIMATION) as f32 / ECHO_DECIMATION as f32;
            let echo = self.at(offset) * (1. - fraction) + self.at(offset + 1) * fraction;
            *mic = (*mic as f32 - echo * gain).clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        }
    }
}

/// The playback queue: samples at the device rate, flushable at once.
#[derive(Debug, Default)]
pub struct Playback {
    queue: VecDeque<f32>,
    reference: EchoReference,
    rate: u32,
}

impl Playback {
    /// Queue PCM at `rate`, resampled to `device_rate`.
    pub fn push(&mut self, pcm: &[i16], rate: u32, device_rate: u32) {
        self.rate = device_rate.max(ECHO_RATE);
        let step = rate.max(1) as f64 / device_rate.max(1) as f64;
        let mut position = 0.;
        while position < pcm.len() as f64 {
            let i = position.floor() as usize;
            let t = (position - i as f64) as f32;
            let a = pcm[i] as f32 / i16::MAX as f32;
            let b = pcm.get(i + 1).copied().unwrap_or(pcm[i]) as f32 / i16::MAX as f32;
            if self.queue.len() < device_rate as usize {
                self.queue.push_back(a + (b - a) * t);
            }
            position += step;
        }
    }

    /// Barge-in: silence now.
    pub fn flush(&mut self) {
        self.queue.clear();
    }

    /// Fill a device buffer (interleaved, `channels` wide); silence when empty.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        for frame in out.chunks_mut(channels.max(1)) {
            let sample = self.queue.pop_front().unwrap_or(0.);
            self.reference.play(sample, self.rate.max(ECHO_RATE));
            frame.fill(sample);
        }
    }

    pub fn reference(&self) -> EchoReference {
        self.reference.clone()
    }

    pub fn queued(&self) -> usize {
        self.queue.len()
    }
}

/// Frames the transport delivers back.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// A Live event projected by the gateway.
    Message { stream: u64, message: Value },
    /// Binary PCM from the speech socket.
    Pcm { stream: u64, data: Vec<u8> },
    /// The socket is gone; `reason` is a short code. `key`: the setting to replace when the
    /// provider rejected the API key (an env var name or a `voice.*` config path).
    Closed {
        stream: u64,
        reason: String,
        key: Option<String>,
    },
}

/// Parses a transport frame; `None` when it is not an audio frame.
pub fn parse(value: &Value) -> Option<Incoming> {
    let stream = value["stream"].as_u64()?;
    match value["audio_in"].as_str()? {
        "message" => Some(Incoming::Message {
            stream,
            message: value["message"].clone(),
        }),
        "pcm" => {
            let data = base64::engine::general_purpose::STANDARD
                .decode(value["data"].as_str()?)
                .ok()?;
            Some(Incoming::Pcm { stream, data })
        }
        "closed" => Some(Incoming::Closed {
            stream,
            reason: value["reason"]
                .as_str()
                .filter(|r| {
                    r.len() <= 80 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .unwrap_or("closed")
                .to_owned(),
            key: value["key"]
                .as_str()
                .filter(|key| {
                    (1..=64).contains(&key.len())
                        && key.starts_with(|ch: char| ch.is_ascii_alphabetic())
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
                })
                .map(str::to_owned),
        }),
        _ => None,
    }
}

/// The notice a closed call leaves. A rejected API key says so and names where to replace it.
pub fn failure_notice(reason: &str, key: Option<&str>, engine: EngineChoice) -> String {
    if reason != "api_key_rejected" {
        return failure_label(reason).to_owned();
    }
    let vendor = match engine {
        EngineChoice::Gpt | EngineChoice::ChatGpt | EngineChoice::Nous => "OpenAI",
        EngineChoice::ElevenLabs => "ElevenLabs",
        EngineChoice::Grok => "xAI",
        EngineChoice::Gemini => "Gemini",
    };
    let fix = match key {
        Some(key) if key.starts_with("voice.") => format!("Replace {key} in config.yaml."),
        Some(key) => {
            format!("Replace your {vendor} API key ({key}) in Settings → Providers → API keys.")
        }
        None => format!("Replace your {vendor} API key in Settings → Providers → API keys."),
    };
    format!("{vendor} rejected the API key. {fix}")
}

pub fn failure_label(reason: &str) -> &'static str {
    match reason {
        "no_key" => "The gateway profile needs an OpenAI API key for GPT-Live.",
        "missing_credential" => {
            "The gateway profile needs credentials for the selected voice provider."
        }
        "missing_webrtc" => "The gateway needs WebRTC support for the selected voice provider.",
        "allowance" => "The selected voice account’s allowance is unavailable or exhausted.",
        "billing_choice" => {
            "Settings → Voice sets this provider to the other account. Change it there or pick the other provider."
        }
        "unsupported_engine" => "This gateway does not support the selected voice provider.",
        // GPT-Live on Nous credits: why the Nous tool gateway refused, and the way out. Out of
        // credits arrives as "allowance".
        "nous_refused_403" => {
            "Live voice on Nous credits needs a paid Nous subscription or purchased credits. Upgrade your Nous plan or pick another provider."
        }
        "nous_refused_429" => {
            "Your Nous account has too many live calls open. Hang up another live call and try again."
        }
        "nous_refused_401" => {
            "Nous refused the sign-in. Sign in to Nous again (hermes auth add nous)."
        }
        "nous_refused" => "The Nous tool gateway refused the live call. Try again in a moment.",
        "custom_origin" => "Native GPT-Live requires the OpenAI endpoint in the gateway profile.",
        "unauthorized" => "The gateway refused voice for this chat.",
        "disconnected" | "gateway_closed" => {
            "Voice disconnected. Start again when the chat reconnects."
        }
        "provider_error" => {
            "The selected voice provider could not continue. Check the gateway profile and try again."
        }
        "backlog" => "The gateway got too busy and the call dropped. Want to reconnect?",
        _ => "The voice call dropped. Want to reconnect?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_open_omits_engine_and_explicit_subscription_is_never_rewritten() {
        assert!(
            open_frame(1, "chat", "sub", &[], None, None)
                .get("engine")
                .is_none()
        );
        assert_eq!(
            open_frame(2, "chat", "sub", &[], Some(EngineChoice::ChatGpt), None)["engine"],
            "chatgpt-live"
        );
        // Only Grok carries the disclosed billing source.
        let plan = Some(Billing::Subscription);
        assert_eq!(
            open_frame(3, "chat", "sub", &[], Some(EngineChoice::Grok), plan)["billing"],
            "subscription"
        );
        assert!(
            open_frame(4, "chat", "sub", &[], Some(EngineChoice::ChatGpt), plan)
                .get("billing")
                .is_none()
        );
        assert!(
            EngineChoice::Grok
                .disclosure_for(plan)
                .contains("SuperGrok plan")
        );
        assert_eq!(
            EngineChoice::Grok.disclosure_for(Some(Billing::ApiKey)),
            EngineChoice::Grok.disclosure()
        );
        assert!(
            started_engine(Some(EngineChoice::ChatGpt), &json!({"engine":"gpt-live"})).is_none()
        );
        assert!(started_engine(Some(EngineChoice::ChatGpt), &json!({})).is_none());
        assert_eq!(started_engine(None, &json!({})), Some(EngineChoice::Gpt));
    }

    #[test]
    fn only_non_gpt_terminal_commentary_uses_the_final_field() {
        for engine in EngineChoice::ALL {
            for kind in [Update::Thinking, Update::Commentary, Update::Result] {
                let frame = update_frame(1, "work", "A short result.", kind, engine);
                assert_eq!(
                    frame["message"].get("final").and_then(Value::as_bool),
                    (kind == Update::Result && !engine.uses_gpt_live()).then_some(true)
                );
            }
        }
        assert_eq!(
            interrupt_frame(17),
            json!({"voice_live":"interrupt","stream":17})
        );
        assert_eq!(
            drop_queued_frame(17),
            json!({"voice_live":"drop_queued","stream":17})
        );
    }

    #[test]
    fn downsampling_mixes_resamples_and_frames() {
        let mut d = Downsampler::new(48_000, 2);
        let block: Vec<f32> = (0..48_000 * 2 / 50).map(|_| 0.5).collect();
        let frames = d.push(&block);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), FRAME_SAMPLES);
        assert!(frames[0][10] > 16_000 && frames[0][10] < 16_500);
        let mut d = Downsampler::new(UPLOAD_RATE, 1);
        assert_eq!(d.push(&[0.; FRAME_SAMPLES / 2]).len(), 0);
        assert_eq!(d.push(&[0.; FRAME_SAMPLES / 2]).len(), 1);
    }

    #[test]
    fn playback_resamples_and_flushes_at_once() {
        let mut p = Playback::default();
        p.push(&[1000; 240], 24_000, 48_000);
        assert_eq!(p.queued(), 480);
        let mut out = [1.; 8];
        p.fill(&mut out, 2);
        assert!(out[0] > 0. && out[0] == out[1]);
        p.flush();
        assert_eq!(p.queued(), 0);
        p.fill(&mut out, 2);
        assert!(out.iter().all(|s| *s == 0.));
    }

    #[test]
    fn delegation_uses_its_timeline_and_consumes_the_utterance_once() {
        let mut conversation = Conversation::default();
        let mut speech = Speech::default();
        let now = Instant::now();
        let loud = [10000; FRAME_SAMPLES];
        let quiet = [0; FRAME_SAMPLES];
        conversation.transcript(
            &json!({"start_ms":0,"end_ms":160,"delta":"Send it"}),
            true,
            now,
        );
        // The provider can delegate at the first fragment while the user is still talking.
        for _ in 0..20 {
            speech.upload(&loud, false);
        }
        assert_eq!(
            conversation.take_utterance(160, &speech, now + Duration::from_secs(2)),
            None
        );
        for _ in 0..35 {
            speech.upload(&quiet, false);
        }
        assert_eq!(
            conversation.take_utterance(160, &speech, now + Duration::from_secs(2)),
            None
        );
        let correction = now + Duration::from_secs(3);
        conversation.transcript(
            &json!({"start_ms":160,"end_ms":400,"delta":" to Lee only"}),
            true,
            correction,
        );
        assert_eq!(
            conversation.take_utterance(160, &speech, correction + Duration::from_millis(500)),
            None
        );
        let settled = correction + Duration::from_secs(2);
        assert_eq!(
            conversation
                .take_utterance(160, &speech, settled)
                .as_deref(),
            Some("Send it to Lee only")
        );
        assert_eq!(conversation.take_utterance(160, &speech, settled), None);
        for _ in 0..10 {
            speech.upload(&loud, false);
        }
        for _ in 0..35 {
            speech.upload(&quiet, false);
        }
        conversation.transcript(
            &json!({"start_ms":1100,"end_ms":1300,"delta":"Later"}),
            true,
            settled,
        );
        let later = settled + Duration::from_secs(2);
        assert_eq!(conversation.take_utterance(160, &speech, later), None);
        assert_eq!(
            conversation.take_utterance(1320, &speech, later).as_deref(),
            Some("Later")
        );
    }

    #[test]
    fn stop_acts_before_the_transcript_settles_and_only_when_it_is_all_that_was_said() {
        let now = Instant::now();
        for (text, end, stops) in [
            ("Stop.", 200, true),
            ("Stop the music.", 200, false),
            // The rest of the sentence is spoken but not transcribed yet.
            ("Stop", 100, false),
        ] {
            let mut conversation = Conversation::default();
            let mut speech = Speech::default();
            for _ in 0..10 {
                speech.upload(&[10000; FRAME_SAMPLES], false);
            }
            conversation.transcript(&json!({"start_ms":0,"end_ms":end,"delta":text}), true, now);
            assert_eq!(conversation.stop_said(&speech), None, "still speaking");
            for _ in 0..35 {
                speech.upload(&[0; FRAME_SAMPLES], false);
            }
            assert_eq!(conversation.utterance(None, &speech, now), None);
            assert_eq!(conversation.stop_said(&speech).is_some(), stops, "{text}");
            conversation.consume(&speech);
            assert_eq!(conversation.stop_said(&speech), None, "acts once");
        }
    }

    #[test]
    fn transcript_with_an_uncovered_voiced_interval_is_not_submitted() {
        let mut conversation = Conversation::default();
        let mut speech = Speech::default();
        let now = Instant::now();
        for _ in 0..30 {
            speech.upload(&[10000; FRAME_SAMPLES], false);
        }
        for _ in 0..35 {
            speech.upload(&[0; FRAME_SAMPLES], false);
        }
        for (start, end, text) in [(0, 200, "Send it"), (420, 600, " to Lee")] {
            conversation.transcript(
                &json!({"start_ms":start,"end_ms":end,"delta":text}),
                true,
                now,
            );
        }
        assert_eq!(
            conversation.take_utterance(610, &speech, now + Duration::from_secs(3)),
            None
        );
    }

    #[test]
    fn duplicate_transcript_and_delegations_cannot_route_twice_or_replace_the_utterance() {
        let mut conversation = Conversation::default();
        let mut speech = Speech::default();
        let now = Instant::now();
        for _ in 0..10 {
            speech.upload(&[10000; FRAME_SAMPLES], false);
        }
        for _ in 0..35 {
            speech.upload(&[0; FRAME_SAMPLES], false);
        }
        for _ in 0..2 {
            conversation.transcript(
                &json!({"start_ms":0,"end_ms":200,"delta":"Cancel that task"}),
                true,
                now,
            );
            conversation.delegate("work", 200, now);
        }
        let settled = now + Duration::from_secs(2);
        assert_eq!(conversation.pending.len(), 1);
        assert_eq!(
            conversation
                .utterance(Some(200), &speech, settled)
                .as_deref(),
            Some("Cancel that task")
        );
        assert_eq!(conversation.utterance(Some(2000), &speech, settled), None);
        conversation.transcript(
            &json!({"start_ms":20,"end_ms":200,"delta":"Use the draft"}),
            true,
            now,
        );
        assert_eq!(conversation.utterance(Some(200), &speech, settled), None);
    }

    #[test]
    fn a_hand_off_for_the_voices_own_monologue_files_only_the_users_words() {
        // Upstream #169044 (recorded live): at call start GPT-Live voiced an invented "user"
        // question and opened a delegation for it before the user said a word. A hand-off carries
        // only words the user's input transcription produced, never the voice's own lines.
        let monologue = "Hey there. I sent a friend request to somebody on Facebook. \
                         What could have happened to that friend request?";
        let mut conversation = Conversation::default();
        let mut speech = Speech::default();
        let now = Instant::now();
        for _ in 0..45 {
            speech.upload(&[0; FRAME_SAMPLES], false);
        }
        conversation.transcript(
            &json!({"start_ms":0,"end_ms":700,"delta":monologue}),
            false,
            now,
        );
        conversation.delegate("item_own", 700, now);
        let settled = now + Duration::from_secs(2);
        assert_eq!(conversation.utterance(Some(700), &speech, settled), None);

        let mut speech = Speech::default();
        for _ in 0..10 {
            speech.upload(&[10000; FRAME_SAMPLES], false);
        }
        for _ in 0..35 {
            speech.upload(&[0; FRAME_SAMPLES], false);
        }
        let mut conversation = Conversation::default();
        conversation.transcript(
            &json!({"start_ms":0,"end_ms":200,"delta":monologue}),
            false,
            now,
        );
        conversation.transcript(
            &json!({"start_ms":0,"end_ms":200,"delta":"What's the weather like in Tokyo right now?"}),
            true,
            now,
        );
        conversation.delegate("item_user", 200, now);
        assert_eq!(
            conversation
                .utterance(Some(200), &speech, settled)
                .as_deref(),
            Some("What's the weather like in Tokyo right now?")
        );
    }

    #[test]
    fn a_refreshed_terminal_turn_can_only_speak_its_matching_reply() {
        let mut snapshot: Snapshot = serde_json::from_value(json!({
            "session_id":"chat","stored_session_id":"chat","subscription_id":"sub",
            "running":false,"authority_epoch":1,"replay_epoch":"chat","last_sequence":10,
            "execution_generation":7,"info":{},"messages":[
                {"role":"user","row_id":13,"text":"Read my notes"},
                {"role":"assistant","row_id":14,"text":"Earlier answer"},
                {"role":"user","row_id":15,"text":"Read my notes"},
                {"role":"tool","row_id":16,"text":"Private tool output"},
                {"role":"assistant","row_id":17,"text":"Current answer"}
            ]
        }))
        .unwrap();
        let rows = &snapshot.messages;
        assert_eq!(
            settled_reply(&snapshot, rows, Some(7), 14, "Read my notes").as_deref(),
            Some("Current answer")
        );
        assert_eq!(
            settled_reply(&snapshot, rows, Some(6), 14, "Read my notes"),
            None
        );
        assert_eq!(
            settled_reply(&snapshot, rows, Some(7), 12, "Read my notes"),
            None
        );
        assert_eq!(
            settled_reply(&snapshot, rows, Some(7), 14, "Something else"),
            None
        );
        snapshot.running = true;
        assert_eq!(
            settled_reply(&snapshot, &snapshot.messages, Some(7), 14, "Read my notes"),
            None
        );
    }

    #[test]
    fn a_hand_off_the_voice_promised_but_never_opened_is_recovered_once_its_reply_ends() {
        let mut conversation = Conversation::default();
        let now = Instant::now();
        conversation.transcript(
            &json!({"start_ms":0,"end_ms":900,"delta":"What's the weather on Mount Fuji?"}),
            true,
            now,
        );
        conversation.transcript(
            &json!({"start_ms":1200,"end_ms":1200,"delta":"Sure, I'll check that."}),
            false,
            now + Duration::from_millis(300),
        );
        let early = now + Duration::from_millis(500);
        let (reply, quiet) = conversation.voice_reply(0, early);
        assert_eq!(reply, "Sure, I'll check that.");
        assert_eq!(
            judge_undelegated(&reply, quiet, Duration::from_millis(500)),
            Undelegated::Wait
        );
        let later = now + Duration::from_millis(1100);
        let (reply, quiet) = conversation.voice_reply(0, later);
        assert_eq!(
            judge_undelegated(&reply, quiet, Duration::from_secs(1)),
            Undelegated::Recover
        );
        // The voice answered itself; and with no reply at all, the words stay the voice's.
        assert_eq!(
            judge_undelegated("Mount Fuji.", true, Duration::from_secs(1)),
            Undelegated::Voice
        );
        assert_eq!(
            judge_undelegated("", true, Duration::from_secs(1)),
            Undelegated::Wait
        );
        assert_eq!(
            judge_undelegated("", true, UNDELEGATED_WAIT),
            Undelegated::Voice
        );
        // Talked over: the end of the sentence the voice was already saying answers nothing.
        let mut conversation = Conversation::default();
        for (start, end, text, user) in [
            (0, 900, "The decisions that", false),
            (700, 1000, "Open", true),
            (900, 1200, " need you.", false),
            (1000, 1500, " YouTube", true),
        ] {
            let message = json!({"start_ms":start,"end_ms":end,"delta":text});
            conversation.transcript(&message, user, now);
        }
        assert!(conversation.talked_over(700));
        assert_eq!(conversation.voice_reply(700, later).0, "");
        // The recorded GTA take: "Mm." after half a request is listening, not an answer.
        assert_eq!(
            judge_undelegated("Mm.", true, Duration::from_secs(1)),
            Undelegated::Listening
        );
        assert_eq!(
            judge_undelegated("Mm-hmm.", false, UNDELEGATED_WAIT),
            Undelegated::Listening
        );
    }

    #[test]
    fn a_rejected_key_says_so_and_where_to_replace_it() {
        let closed = |key: Value| {
            parse(&json!({"audio_in":"closed","stream":3,"reason":"api_key_rejected","key":key}))
        };
        let Some(Incoming::Closed { reason, key, .. }) = closed(json!("XAI_API_KEY")) else {
            panic!("closed frame")
        };
        assert_eq!(
            failure_notice(&reason, key.as_deref(), EngineChoice::Grok),
            "xAI rejected the API key. Replace your xAI API key (XAI_API_KEY) in Settings → Providers → API keys."
        );
        assert_eq!(
            failure_notice(
                &reason,
                Some("voice.elevenlabs_live.api_key"),
                EngineChoice::ElevenLabs
            ),
            "ElevenLabs rejected the API key. Replace voice.elevenlabs_live.api_key in config.yaml."
        );
        // A key name that is not a setting name is never shown.
        let Some(Incoming::Closed { key, .. }) = closed(json!("sk-live secret")) else {
            panic!("closed frame")
        };
        assert_eq!(key, None);
        assert_eq!(
            failure_notice("missing_credential", None, EngineChoice::Gpt),
            failure_label("missing_credential")
        );
    }

    #[test]
    fn a_spoken_correction_voices_only_the_answer_after_it() {
        let snapshot = |running: bool, generation: u64, rows: Value| -> (Snapshot, Vec<Message>) {
            let snapshot: Snapshot = serde_json::from_value(json!({
                "session_id":"chat","stored_session_id":"chat","subscription_id":"sub",
                "running":running,"authority_epoch":1,"replay_epoch":"chat","last_sequence":10,
                "execution_generation":generation,"info":{},"messages":rows
            }))
            .unwrap();
            let rows = snapshot.messages.clone();
            (snapshot, rows)
        };
        let ask = "Which of Lisbon, Madrid and Paris is warmest?";
        // The turn took the steer: its row (flagged, metadata as stored JSON text) cuts the old answer.
        let (taken, rows) = snapshot(
            false,
            7,
            json!([
                {"role":"user","row_id":11,"text":ask},
                {"role":"assistant","row_id":12,"text":"Paris will be"},
                {"role":"user","row_id":13,"text":"Swap Paris for Rome.","display_kind":"steer",
                 "display_metadata":"{\"voice_aside\": true}"},
                {"role":"assistant","row_id":14,"text":"Rome it is. Lisbon is warmest."}
            ]),
        );
        assert_eq!(
            corrected_reply(&taken, &rows, 7, 10, ask),
            Corrected::Reply("Rome it is. Lisbon is warmest.".into())
        );
        // The steer landed after the final answer: the old answer is never the voice's to read,
        // and the corrected one is, once the next turn (the late correction) answers it.
        let old = json!([
            {"role":"user","row_id":11,"text":ask},
            {"role":"assistant","row_id":12,"text":"Paris is warmest."}
        ]);
        let (finished, rows) = snapshot(false, 7, old.clone());
        assert_eq!(
            corrected_reply(&finished, &rows, 7, 10, ask),
            Corrected::Wait
        );
        let mut late = old.as_array().unwrap().clone();
        late.push(
            json!({"role":"user","row_id":13,"text":"Swap Paris for Rome.",
                         "display_metadata":{"voice_aside":true}}),
        );
        let (running, rows) = snapshot(true, 8, json!(late));
        assert_eq!(
            corrected_reply(&running, &rows, 7, 10, ask),
            Corrected::Wait
        );
        late.push(json!({"role":"assistant","row_id":14,"text":"Lisbon is warmest."}));
        let (answered, rows) = snapshot(false, 8, json!(late));
        assert_eq!(
            corrected_reply(&answered, &rows, 7, 10, ask),
            Corrected::Reply("Lisbon is warmest.".into())
        );
        // A typed turn in between is not the voice's: nothing of it is read.
        let (typed, rows) = snapshot(
            false,
            8,
            json!([
                {"role":"user","row_id":11,"text":ask},
                {"role":"assistant","row_id":12,"text":"Paris is warmest."},
                {"role":"user","row_id":13,"text":"Unrelated typed question"},
                {"role":"assistant","row_id":14,"text":"Typed answer."}
            ]),
        );
        assert_eq!(
            corrected_reply(&typed, &rows, 7, 10, ask),
            Corrected::Abandon
        );
    }

    #[test]
    fn speaker_reference_removes_echo_and_leaves_unrelated_mic_input() {
        let sequence: Vec<i16> = (0..180)
            .map(|index| {
                let random = (index as u32).wrapping_mul(2_654_435_761).rotate_left(7);
                ((random >> 15) as i16) / 4
            })
            .collect();
        let mut playback = Playback::default();
        playback.push(&sequence, ECHO_RATE, ECHO_RATE);
        playback.fill(&mut [0.; 180], 1);
        let mut mic: Vec<i16> = sequence
            .windows(2)
            .take(160)
            .flat_map(|pair| {
                (0..3).map(move |phase| {
                    (pair[0] as f32 * (3 - phase) as f32 / 3. + pair[1] as f32 * phase as f32 / 3.)
                        as i16
                })
            })
            .collect();
        let reference = playback.reference();
        assert!(rms(&mic) > 0.02);
        reference.subtract(&mut mic);
        assert!(rms(&mic) < 0.002);
        let mut independent = vec![7000; FRAME_SAMPLES];
        reference.subtract(&mut independent);
        assert_eq!(independent, vec![7000; FRAME_SAMPLES]);
    }

    #[test]
    fn the_call_meter_reads_the_frame_peak() {
        assert_eq!(mic_level(&[]), 0.);
        assert_eq!(mic_level(&[0; 8]), 0.);
        assert_eq!(mic_level(&[100, -i16::MAX, 3]), 1.);
        // i16::MIN is louder than full scale; the meter still tops out at 1.
        assert_eq!(mic_level(&[i16::MIN]), 1.);
        assert!((mic_level(&[0, 16384, -8192]) - 0.5).abs() < 0.001);
    }

    #[test]
    fn barge_in_suppresses_audio_already_in_transit() {
        let mut duplex = Duplex::default();
        let now = Instant::now();
        assert!(duplex.play(now, 1.));
        let loud = [10000; FRAME_SAMPLES];
        for frame in 0..9 {
            assert!(!duplex.microphone(&loud, now + Duration::from_millis(frame * 20)));
        }
        let interrupt = now + Duration::from_millis(180);
        assert!(duplex.microphone(&loud, interrupt));
        assert_eq!(duplex.revision, 1);
        assert!(!duplex.play(interrupt, 0.5));
        assert!(!duplex.play(interrupt + Duration::from_millis(310), 0.1));
        for frame in 1..=50 {
            duplex.microphone(
                &[0; FRAME_SAMPLES],
                interrupt + Duration::from_millis(frame * 20),
            );
        }
        assert!(!duplex.play(interrupt + Duration::from_secs(2), 0.1));
        duplex.stream_started();
        assert!(duplex.play(interrupt + Duration::from_secs(2), 0.1));
    }
}
