//! Native GPT-Live transport and device-independent audio processing.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub const UPLOAD_RATE: u32 = 24_000;
pub const FRAME_MS: u32 = 20;
pub const FRAME_SAMPLES: usize = (UPLOAD_RATE * FRAME_MS / 1000) as usize;

pub fn open_frame(stream: u64, session_id: &str, history: &[(String, String)]) -> Value {
    json!({"voice_live": "open", "stream": stream, "session_id": session_id, "history": history})
}

pub fn pcm_frame(stream: u64, samples: &[i16]) -> Value {
    json!({"voice_live": "pcm", "stream": stream, "data": STANDARD.encode(pcm_bytes(samples))})
}

pub fn update_frame(stream: u64, delegation: &str, content: &str, spoken: bool) -> Value {
    let kind = if spoken {
        "session.commentary.append"
    } else {
        "session.thinking.append"
    };
    let content: String = content
        .chars()
        .scan(0, |bytes, ch| {
            *bytes += ch.len_utf8();
            (*bytes <= 1000).then_some(ch)
        })
        .collect();
    json!({"voice_live": "send", "stream": stream,
           "message": {"type": kind, "delegation_id": delegation, "content": content}})
}

pub fn close_frame(stream: u64) -> Value {
    json!({"voice_live": "close", "stream": stream})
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
    pub revision: u64,
}

#[derive(Debug, Default)]
pub struct Conversation {
    fragments: VecDeque<Fragment>,
    consumed: Option<u64>,
    pub pending: VecDeque<Delegation>,
}

impl Conversation {
    pub fn transcript(&mut self, message: &Value, user: bool) {
        if let (Some(start), Some(end), Some(text)) = (
            message["start_ms"].as_u64(),
            message["end_ms"].as_u64(),
            message["delta"].as_str(),
        ) && start <= end
            && !text.is_empty()
        {
            self.fragments.push_back(Fragment {
                start,
                end,
                text: text.chars().take(1500).collect(),
                user,
            });
            if self.fragments.len() > 32 {
                self.fragments.pop_front();
            }
        }
    }

    /// Delegation metadata carries a timeline position. Select the nearby
    /// user fragments and consume them at most once.
    pub fn take_utterance(&mut self, offset: u64) -> Option<String> {
        let mut end = None;
        let mut fragments = Vec::new();
        for item in self
            .fragments
            .iter()
            .rev()
            .filter(|item| item.start <= offset)
        {
            if !item.user {
                if end.is_some() {
                    break;
                }
                continue;
            }
            if self.consumed.is_some_and(|used| item.end <= used)
                || end.is_none() && offset.saturating_sub(item.end) > 4000
                || end.is_some_and(|latest: u64| latest.saturating_sub(item.start) > 15_000)
                || fragments
                    .last()
                    .is_some_and(|next: &&Fragment| next.start.saturating_sub(item.end) > 1000)
            {
                break;
            }
            end = end.or(Some(item.end));
            fragments.push(item);
        }
        fragments.reverse();
        let text: String = fragments
            .into_iter()
            .flat_map(|item| item.text.chars())
            .take(2500)
            .collect();
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        self.consumed = end;
        Some(text.to_owned())
    }

    pub fn context(&self, projects: &[String], current: Option<&str>, offset: u64) -> String {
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
        for item in self
            .fragments
            .iter()
            .rev()
            .filter(|item| item.start <= offset)
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            let role = if item.user { "User" } else { "Voice" };
            let text: String = item.text.chars().take(500).collect();
            lines.push(format!("{role}: {}", text.trim()));
        }
        lines.join("\n").chars().take(6000).collect()
    }
}

fn bounded_name(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_control())
        .take(100)
        .collect()
}

/// The Live primary socket has no audio-done marker or response IDs.
/// While local speech overlaps playback, flush and suppress in-flight audio.
#[derive(Default)]
pub struct Duplex {
    detector: Vad,
    output_until: Option<Instant>,
    suppress_until: Option<Instant>,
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
        if matches!(state, Voice::Started | Voice::Continuing)
            && level > self.detector.threshold(speaking)
        {
            self.suppress_until = Some(now + Duration::from_millis(300));
        }
        if state != Voice::Started || !speaking {
            return false;
        }
        self.revision += 1;
        self.output_until = None;
        true
    }

    pub fn play(&mut self, now: Instant, seconds: f32) -> bool {
        if self.suppress_until.is_some_and(|until| now < until) {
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
/// This much quiet ends it.
const END_MS: u32 = 700;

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

/// The playback queue: samples at the device rate, flushable at once.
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
    /// The socket is gone; `reason` is a short code.
    Closed { stream: u64, reason: String },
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
        }),
        _ => None,
    }
}

pub fn failure_label(reason: &str) -> &'static str {
    match reason {
        "no_key" => "The gateway profile needs an OpenAI API key for GPT-Live.",
        "unauthorized" => "The gateway refused voice for this chat.",
        "disconnected" | "gateway_closed" => {
            "Voice disconnected. Start again when the chat reconnects."
        }
        "provider_error" => {
            "GPT-Live could not continue. Check the gateway's OpenAI access and try again."
        }
        _ => "Voice ended. Start again to reconnect.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for (start, end, text) in [
            (100, 400, "Read"),
            (400, 600, " my notes"),
            (1800, 2000, "Later"),
        ] {
            conversation.transcript(&json!({"start_ms":start,"end_ms":end,"delta":text}), true);
        }
        assert_eq!(
            conversation.take_utterance(650).as_deref(),
            Some("Read my notes")
        );
        assert_eq!(conversation.take_utterance(650), None);
        assert_eq!(conversation.take_utterance(2200).as_deref(), Some("Later"));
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
        assert!(duplex.play(interrupt + Duration::from_millis(310), 0.1));
    }
}
