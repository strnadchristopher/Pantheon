//! Artifacts media without a browser: which outputs get a 48px thumbnail, a
//! bounded lazy queue that reads them, and an inline video player paced one
//! gateway second at a time.
//!
//! The UI owns gateway reads, image decoding and the window; this module owns
//! the decisions (what to read next, which frame to show, which audio to
//! queue, which reply is stale) so they are testable without either.
use crate::right_sidebar::Output;
use base64::Engine;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    sync::atomic::{AtomicU64, Ordering},
};

/// Frames per gateway second (`preview=video` answers up to this many).
pub const FPS: u32 = 15;
/// `audio` is raw s16le mono at this rate.
pub const AUDIO_RATE: u32 = 24_000;
const SAMPLES_PER_FRAME: usize = (AUDIO_RATE / FPS) as usize;
/// Thumbnail reads in flight per panel.
pub const THUMB_READS: usize = 2;
/// Seconds read ahead of the one playing.
const PREFETCH: u32 = 1;

/// Every queue and player gets its own number, so a reply meant for a replaced
/// panel or an earlier play-through can never land on the current one.
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
fn next_token() -> u64 {
    NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)
}

pub fn is_video(path: &str) -> bool {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let ext = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    !ext.contains('/') && matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi")
}

/// Where an artifact's thumbnail comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbSource<'a> {
    /// A `data:image/` URL already in the chat: decoded locally, never read.
    Inline(&'a str),
    /// A file the gateway reads with `preview=thumb` (a video's poster frame).
    Gateway { path: &'a str, video: bool },
}
impl<'a> ThumbSource<'a> {
    pub fn path(&self) -> &'a str {
        match *self {
            Self::Inline(path) | Self::Gateway { path, .. } => path,
        }
    }
}

/// Images and videos on the gateway's filesystem, and inline data images. Web
/// URLs and other schemes are never read automatically.
pub fn thumb_source(output: &Output) -> Option<ThumbSource<'_>> {
    let (path, image) = match output {
        Output::Image(path) => (path.as_str(), true),
        Output::File(path) => (path.as_str(), false),
        _ => return None,
    };
    if path.starts_with("data:") {
        return (image && path.starts_with("data:image/")).then_some(ThumbSource::Inline(path));
    }
    if external(path) {
        return None;
    }
    let video = !image && is_video(path);
    (image || video).then_some(ThumbSource::Gateway { path, video })
}

/// `https://…`, `file:…`, `artifact:…`: a scheme longer than a drive letter.
fn external(path: &str) -> bool {
    path.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// The queue key for a thumbnail. Long inline images are fingerprinted rather
/// than hashed whole on every frame.
pub fn thumb_key(path: &str) -> Cow<'_, str> {
    if path.len() <= 256 {
        return Cow::Borrowed(path);
    }
    let head = path.get(..96).unwrap_or_default();
    let tail = path.get(path.len() - 96..).unwrap_or_default();
    Cow::Owned(format!("{}:{head}…{tail}", path.len()))
}

#[derive(Debug, PartialEq)]
pub enum Thumb<T> {
    Loading,
    Ready(T),
    Failed,
}

/// Lazy thumbnail reads: only what the open Artifacts list asks for, in list
/// order, at most [`THUMB_READS`] at once.
pub struct ThumbQueue<T> {
    generation: u64,
    entries: HashMap<String, Thumb<T>>,
    reading: usize,
}
impl<T> Default for ThumbQueue<T> {
    fn default() -> Self {
        Self {
            generation: next_token(),
            entries: HashMap::new(),
            reading: 0,
        }
    }
}
impl<T> ThumbQueue<T> {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn get(&self, key: &str) -> Option<&Thumb<T>> {
        self.entries.get(key)
    }
    pub fn ready(&self, key: &str) -> Option<&T> {
        match self.entries.get(key) {
            Some(Thumb::Ready(thumb)) => Some(thumb),
            _ => None,
        }
    }
    /// Read slots still free.
    pub fn free(&self) -> usize {
        THUMB_READS.saturating_sub(self.reading)
    }
    /// Claims `key` for a read; false when it is known or the queue is full.
    pub fn start(&mut self, key: &str) -> bool {
        if self.free() == 0 || self.entries.contains_key(key) {
            return false;
        }
        self.entries.insert(key.to_owned(), Thumb::Loading);
        self.reading += 1;
        true
    }
    /// A read's answer; false (and ignored) when it is stale.
    pub fn finish(&mut self, generation: u64, key: &str, thumb: Option<T>) -> bool {
        if generation != self.generation {
            return false;
        }
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        if !matches!(entry, Thumb::Loading) {
            return false;
        }
        *entry = thumb.map_or(Thumb::Failed, Thumb::Ready);
        self.reading -= 1;
        true
    }
    /// A lost connection: unanswered and failed reads retry later, shown
    /// thumbnails stay, and any late answer is ignored.
    pub fn reset(&mut self) {
        self.generation = next_token();
        self.entries
            .retain(|_, thumb| matches!(thumb, Thumb::Ready(_)));
        self.reading = 0;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// The poster, before Play.
    Idle,
    /// Playing, waiting for the current second.
    Buffering,
    Playing,
    Paused,
    Ended,
    Failed(String),
}

pub struct Second<T> {
    pub frames: Vec<T>,
    pub audio: Vec<i16>,
}

/// What one paced tick asks of the UI.
#[derive(Debug, Default, PartialEq)]
pub struct Tick {
    /// PCM to queue on the speaker (s16 mono at [`AUDIO_RATE`]).
    pub audio: Option<Vec<i16>>,
    /// The frame, status or clock changed: repaint.
    pub changed: bool,
}

/// One inline video: holds at most the playing second and the next, and
/// shows one frame per [`FPS`] tick.
pub struct Video<T> {
    pub path: String,
    pub session_id: String,
    token: u64,
    status: Status,
    /// Position of the next frame to show.
    second: u32,
    frame: usize,
    /// Queue audio from `frame` on the next tick (after a pause).
    resume_audio: bool,
    shown: Option<T>,
    elapsed_ms: u32,
    buffer: BTreeMap<u32, Second<T>>,
    reading: Vec<u32>,
    /// The final second, once the gateway says `done`.
    last: Option<u32>,
    /// Finished seconds; the frame on screen may still be one of them.
    stale: Vec<T>,
    /// Frames no longer shown, for the UI to release.
    retired: Vec<T>,
}

impl<T: Clone> Video<T> {
    pub fn new(path: String, session_id: String) -> Self {
        Self {
            path,
            session_id,
            token: next_token(),
            status: Status::Idle,
            second: 0,
            frame: 0,
            resume_audio: false,
            shown: None,
            elapsed_ms: 0,
            buffer: BTreeMap::new(),
            reading: Vec::new(),
            last: None,
            stale: Vec::new(),
            retired: Vec::new(),
        }
    }
    pub fn token(&self) -> u64 {
        self.token
    }
    pub fn status(&self) -> &Status {
        &self.status
    }
    /// Playing or waiting to: the pacing timer keeps running.
    pub fn active(&self) -> bool {
        matches!(self.status, Status::Playing | Status::Buffering)
    }
    pub fn frame(&self) -> Option<&T> {
        self.shown.as_ref()
    }
    pub fn elapsed_ms(&self) -> u32 {
        self.elapsed_ms
    }
    /// Play, resume, or (from the end, an error or a stop) replay from 0:00.
    pub fn play(&mut self) {
        match self.status {
            Status::Playing | Status::Buffering => {}
            Status::Paused => {
                self.status = Status::Buffering;
                self.resume_audio = true;
            }
            Status::Idle | Status::Ended | Status::Failed(_) => {
                self.token = next_token();
                self.stale.extend(
                    std::mem::take(&mut self.buffer)
                        .into_values()
                        .flat_map(|s| s.frames),
                );
                self.reading.clear();
                self.last = None;
                self.second = 0;
                self.frame = 0;
                self.resume_audio = false;
                self.elapsed_ms = 0;
                self.status = Status::Buffering;
            }
        }
    }
    pub fn pause(&mut self) {
        if self.active() {
            self.status = Status::Paused;
        }
    }
    /// Hidden, switched away or deselected: release every frame and ignore
    /// replies in flight. Play starts again from 0:00.
    pub fn stop(&mut self) {
        self.token = next_token();
        self.retired.extend(
            std::mem::take(&mut self.buffer)
                .into_values()
                .flat_map(|s| s.frames),
        );
        self.retired.append(&mut self.stale);
        self.retired.extend(self.shown.take());
        self.reading.clear();
        self.last = None;
        self.second = 0;
        self.frame = 0;
        self.resume_audio = false;
        self.elapsed_ms = 0;
        if !matches!(self.status, Status::Failed(_)) {
            self.status = Status::Idle;
        }
    }
    /// Seconds to read now: the playing one and [`PREFETCH`] ahead, each once.
    pub fn wanted(&mut self) -> Vec<u32> {
        if !matches!(
            self.status,
            Status::Buffering | Status::Playing | Status::Paused
        ) {
            return Vec::new();
        }
        let mut wanted = Vec::new();
        for second in self.second..=self.second + PREFETCH {
            if self.last.is_some_and(|last| second > last) {
                break;
            }
            if !self.buffer.contains_key(&second) && !self.reading.contains(&second) {
                self.reading.push(second);
                wanted.push(second);
            }
        }
        wanted
    }
    /// A second's reply. Stale replies (another play-through, a stopped
    /// player) are dropped and their frames retired; false when ignored.
    pub fn receive(
        &mut self,
        token: u64,
        second: u32,
        reply: Result<(Second<T>, bool), String>,
    ) -> bool {
        if token != self.token || !self.reading.contains(&second) {
            if let Ok((stale, _)) = reply {
                self.retired.extend(stale.frames);
            }
            return false;
        }
        self.reading.retain(|s| *s != second);
        match reply {
            Err(reason) => {
                self.status = Status::Failed(reason);
            }
            Ok((data, _)) if data.frames.is_empty() => {
                if second == 0 {
                    self.status = Status::Failed("This video has no frames to show.".into());
                } else {
                    // Read past the end: the previous second was the last.
                    self.last = Some(self.last.map_or(second - 1, |last| last.min(second - 1)));
                }
            }
            Ok((data, done)) => {
                if done {
                    self.last = Some(self.last.map_or(second, |last| last.min(second)));
                }
                if self.last.is_some_and(|last| second > last) || second < self.second {
                    self.retired.extend(data.frames);
                } else {
                    self.buffer.insert(second, data);
                }
            }
        }
        true
    }
    /// One [`FPS`] step: show the next frame, start a second's audio, or wait.
    pub fn tick(&mut self) -> Tick {
        let mut tick = Tick::default();
        if !self.active() {
            return tick;
        }
        let Some(current) = self.buffer.get(&self.second) else {
            if self.last.is_some_and(|last| self.second > last) {
                self.status = Status::Ended;
                tick.changed = true;
            } else if self.status == Status::Playing {
                self.status = Status::Buffering;
                tick.changed = true;
            }
            return tick;
        };
        if self.status == Status::Buffering {
            self.status = Status::Playing;
        }
        let frame = self.frame.min(current.frames.len() - 1);
        if frame == 0 || self.resume_audio {
            let start = (frame * SAMPLES_PER_FRAME).min(current.audio.len());
            if start < current.audio.len() {
                tick.audio = Some(current.audio[start..].to_vec());
            }
            self.resume_audio = false;
        }
        self.shown = Some(current.frames[frame].clone());
        self.retired.append(&mut self.stale);
        self.elapsed_ms = self.second * 1000 + (frame as u32 + 1) * 1000 / FPS;
        self.frame = frame + 1;
        tick.changed = true;
        if self.frame >= current.frames.len() {
            if self.last == Some(self.second) {
                self.status = Status::Ended;
            } else if let Some(done) = self.buffer.remove(&self.second) {
                self.stale.extend(done.frames);
                self.second += 1;
                self.frame = 0;
            }
        }
        tick
    }
    /// Frames the UI should release (they are no longer on screen).
    pub fn take_retired(&mut self) -> Vec<T> {
        std::mem::take(&mut self.retired)
    }
    #[cfg(test)]
    fn buffered(&self) -> Vec<u32> {
        self.buffer.keys().copied().collect()
    }
}

/// `audio`: base64 s16le mono. Empty (silent) or malformed audio is silence,
/// never a failed video; a second is capped at two seconds of samples.
pub fn decode_pcm(audio: &str) -> Vec<i16> {
    if audio.is_empty() {
        return Vec::new();
    }
    base64::engine::general_purpose::STANDARD
        .decode(audio.trim())
        .map(|bytes| {
            bytes
                .chunks_exact(2)
                .take(AUDIO_RATE as usize * 2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                .collect()
        })
        .unwrap_or_default()
}

/// `m:ss`.
pub fn clock(ms: u32) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(feature = "desktop")]
pub use speaker::Speaker;

#[cfg(feature = "desktop")]
mod speaker {
    use super::AUDIO_RATE;
    use crate::voice::Playback;
    use cpal::{
        FromSample, SampleFormat, SizedSample,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };
    use std::{
        sync::{Arc, Mutex, mpsc},
        time::Duration,
    };

    enum Command {
        Play(Vec<i16>),
        Flush,
    }

    /// Video audio: the default output device only, never a microphone. The
    /// stream lives on its own thread (cpal streams are not Send everywhere),
    /// opens without blocking the UI and closes when the `Speaker` drops.
    pub struct Speaker {
        send: mpsc::Sender<Command>,
        error: Arc<Mutex<Option<String>>>,
    }

    impl Speaker {
        pub fn open() -> Self {
            let (send, receive) = mpsc::channel();
            let error = Arc::new(Mutex::new(None));
            let failed = error.clone();
            let _ = std::thread::Builder::new()
                .name("artifact-audio".into())
                .spawn(move || {
                    let playback = Arc::new(Mutex::new(Playback::default()));
                    let (stream, rate) = match open(playback.clone(), failed.clone()) {
                        Ok(opened) => opened,
                        Err(reason) => {
                            if let Ok(mut error) = failed.lock() {
                                *error = Some(reason.into());
                            }
                            return;
                        }
                    };
                    loop {
                        match receive.recv_timeout(Duration::from_millis(100)) {
                            Ok(Command::Play(pcm)) => {
                                if let Ok(mut queue) = playback.lock() {
                                    queue.push(&pcm, AUDIO_RATE, rate);
                                }
                            }
                            Ok(Command::Flush) => {
                                if let Ok(mut queue) = playback.lock() {
                                    queue.flush();
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    drop(stream);
                });
            Self { send, error }
        }
        pub fn play(&self, pcm: Vec<i16>) {
            let _ = self.send.send(Command::Play(pcm));
        }
        /// Pause: silence what is queued now.
        pub fn flush(&self) {
            let _ = self.send.send(Command::Flush);
        }
        /// A short, user-facing reason the speaker is unavailable.
        pub fn error(&self) -> Option<String> {
            self.error.lock().ok().and_then(|error| error.clone())
        }
    }

    fn open(
        playback: Arc<Mutex<Playback>>,
        error: Arc<Mutex<Option<String>>>,
    ) -> Result<(cpal::Stream, u32), &'static str> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("No speaker or headphones found")?;
        let config = device
            .default_output_config()
            .map_err(|_| "Speaker is unavailable")?;
        let rate = config.sample_rate().0;
        let stream = match config.sample_format() {
            SampleFormat::F32 => output::<f32>(&device, &config.into(), playback, error),
            SampleFormat::I16 => output::<i16>(&device, &config.into(), playback, error),
            SampleFormat::U16 => output::<u16>(&device, &config.into(), playback, error),
            _ => Err("Speaker sample format is unsupported"),
        }?;
        stream.play().map_err(|_| "Could not start the speaker")?;
        Ok((stream, rate))
    }

    fn output<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        playback: Arc<Mutex<Playback>>,
        error: Arc<Mutex<Option<String>>>,
    ) -> Result<cpal::Stream, &'static str> {
        let channels = config.channels as usize;
        let mut scratch = Vec::new();
        device
            .build_output_stream(
                config,
                move |data: &mut [T], _| {
                    scratch.resize(data.len(), 0f32);
                    if let Ok(mut queue) = playback.lock() {
                        queue.fill(&mut scratch, channels);
                    } else {
                        scratch.fill(0.);
                    }
                    for (out, sample) in data.iter_mut().zip(&scratch) {
                        *out = T::from_sample(*sample);
                    }
                },
                move |_| {
                    if let Ok(mut error) = error.lock() {
                        *error = Some("Speaker disconnected".into());
                    }
                },
                None,
            )
            .map_err(|_| "Could not open the speaker")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn second(frames: std::ops::Range<u32>, audio: usize) -> Second<u32> {
        Second {
            frames: frames.collect(),
            audio: vec![7; audio],
        }
    }

    #[test]
    fn only_local_media_gets_a_thumbnail_and_web_urls_are_never_read() {
        let image = Output::Image("./plots/latency.png".into());
        assert_eq!(
            thumb_source(&image),
            Some(ThumbSource::Gateway {
                path: "./plots/latency.png",
                video: false
            })
        );
        let video = Output::File("/workspace/out/demo.MP4".into());
        assert_eq!(
            thumb_source(&video),
            Some(ThumbSource::Gateway {
                path: "/workspace/out/demo.MP4",
                video: true
            })
        );
        let windows = Output::Image(r"C:\out\chart.png".into());
        assert!(matches!(
            thumb_source(&windows),
            Some(ThumbSource::Gateway { .. })
        ));
        let inline = Output::Image("data:image/png;base64,AAAA".into());
        assert_eq!(
            thumb_source(&inline),
            Some(ThumbSource::Inline("data:image/png;base64,AAAA"))
        );
        for skipped in [
            Output::Image("https://example.com/chart.png".into()),
            Output::File("https://example.com/demo.mp4".into()),
            Output::File("file:///tmp/demo.mp4".into()),
            Output::File("/workspace/report.pdf".into()),
            Output::File("data:text/plain;base64,AAAA".into()),
            Output::Metric("42 ms".into()),
        ] {
            assert_eq!(thumb_source(&skipped), None, "{skipped:?}");
        }
        assert!(is_video("clip.webm?raw=1") && is_video("a/b.mov"));
        assert!(!is_video("archive.mp4/readme") && !is_video("movie"));
    }

    #[test]
    fn thumbnail_reads_are_bounded_lazy_and_ignore_stale_answers() {
        let mut queue = ThumbQueue::<u8>::default();
        assert!(queue.start("a") && queue.start("b"));
        assert!(!queue.start("c"), "at most THUMB_READS in flight");
        assert!(!queue.start("a"), "never read twice");
        let generation = queue.generation();
        assert!(queue.finish(generation, "a", Some(1)));
        assert!(!queue.finish(generation, "a", Some(9)), "answered once");
        assert_eq!(queue.ready("a"), Some(&1));
        assert!(queue.start("c"));
        queue.reset();
        assert!(!queue.finish(generation, "b", Some(2)), "stale after reset");
        assert_eq!(queue.ready("a"), Some(&1), "shown thumbnails survive");
        assert!(queue.get("b").is_none() && queue.free() == THUMB_READS);
        assert!(queue.start("b"));
        assert!(queue.finish(queue.generation(), "b", None));
        assert_eq!(queue.get("b"), Some(&Thumb::Failed));
        assert!(!queue.start("b"), "a failed read waits for a reconnect");
        assert_ne!(
            ThumbQueue::<u8>::default().generation(),
            ThumbQueue::<u8>::default().generation()
        );
        let long = format!("data:image/png;base64,{}", "A".repeat(4000));
        assert!(thumb_key(&long).len() < 256);
        assert_eq!(thumb_key("short.png"), "short.png");
    }

    #[test]
    fn video_reads_one_second_ahead_and_paces_frames_with_audio() {
        let mut video = Video::<u32>::new("/v.mp4".into(), "s".into());
        assert!(video.wanted().is_empty(), "nothing is read before Play");
        assert_eq!(video.tick(), Tick::default());
        video.play();
        let token = video.token();
        assert_eq!(video.wanted(), vec![0, 1]);
        assert!(video.wanted().is_empty(), "each second is read once");
        assert!(!video.tick().changed, "buffering until second 0 arrives");
        assert!(video.receive(token, 0, Ok((second(0..15, 24_000), false))));
        let first = video.tick();
        assert_eq!(first.audio.as_ref().map(Vec::len), Some(24_000));
        assert_eq!(
            (video.frame(), video.status()),
            (Some(&0), &Status::Playing)
        );
        for _ in 1..15 {
            assert!(video.tick().audio.is_none());
        }
        assert_eq!(video.elapsed_ms(), 1000);
        assert!(video.tick().audio.is_none());
        assert_eq!(video.status(), &Status::Buffering, "waits for second 1");
        assert_eq!(
            video.frame(),
            Some(&14),
            "the last frame stays up meanwhile"
        );
        assert!(video.receive(token, 1, Ok((second(100..105, 0), true))));
        assert!(
            video.wanted().is_empty(),
            "done: nothing past the last second"
        );
        let tick = video.tick();
        assert!(tick.audio.is_none(), "silent seconds queue no audio");
        assert_eq!(video.frame(), Some(&100));
        assert_eq!(video.take_retired(), (0..15).collect::<Vec<_>>());
        for _ in 0..4 {
            video.tick();
        }
        assert_eq!(video.status(), &Status::Ended);
        assert_eq!(clock(video.elapsed_ms()), "0:01");
        assert_eq!(video.buffered(), vec![1]);
    }

    #[test]
    fn pause_resumes_audio_mid_second_and_replay_restarts_with_a_new_token() {
        let mut video = Video::<u32>::new("/v.mp4".into(), "s".into());
        video.play();
        let token = video.token();
        video.wanted();
        video.receive(token, 0, Ok((second(0..15, 24_000), false)));
        video.tick();
        video.tick();
        video.pause();
        assert!(!video.active() && video.tick() == Tick::default());
        video.play();
        let resumed = video.tick();
        assert_eq!(resumed.audio.map(|a| a.len()), Some(24_000 - 2 * 1600));
        assert_eq!(video.frame(), Some(&2));
        video.stop();
        assert_eq!(video.status(), &Status::Idle);
        assert_eq!(
            video.take_retired().len(),
            15 + 1,
            "buffer and the shown frame"
        );
        assert!(video.frame().is_none());
        assert!(
            !video.receive(token, 1, Ok((second(50..51, 0), false))),
            "stale"
        );
        assert_eq!(
            video.take_retired(),
            vec![50],
            "stale frames are released too"
        );
        video.play();
        assert_ne!(video.token(), token);
        assert_eq!(video.wanted(), vec![0, 1]);
    }

    #[test]
    fn video_errors_and_short_or_old_replies_end_gracefully() {
        let mut video = Video::<u32>::new("/v.mp4".into(), "s".into());
        video.play();
        let token = video.token();
        video.wanted();
        assert!(video.receive(token, 1, Ok((second(0..0, 0), false))));
        assert!(video.receive(token, 0, Ok((second(0..3, 0), false))));
        for _ in 0..3 {
            video.tick();
        }
        assert_eq!(
            video.status(),
            &Status::Ended,
            "an empty next second ends it"
        );

        let mut video = Video::<u32>::new("/v.mp4".into(), "s".into());
        video.play();
        let token = video.token();
        video.wanted();
        assert!(video.receive(token, 0, Ok((second(0..0, 0), false))));
        assert!(matches!(video.status(), Status::Failed(_)));
        video.play();
        assert_eq!(
            video.status(),
            &Status::Buffering,
            "Play retries after a failure"
        );
        let token = video.token();
        video.wanted();
        assert!(video.receive(token, 0, Err("Video unavailable".into())));
        assert_eq!(video.status(), &Status::Failed("Video unavailable".into()));
        assert!(video.wanted().is_empty());
    }

    #[test]
    fn pcm_is_little_endian_and_malformed_audio_is_silence() {
        let encoded = base64::engine::general_purpose::STANDARD.encode([1u8, 0, 0xff, 0x7f, 9]);
        assert_eq!(decode_pcm(&encoded), vec![1, i16::MAX]);
        assert!(decode_pcm("").is_empty());
        assert!(decode_pcm("not base64!").is_empty());
        assert_eq!(clock(65_400), "1:05");
    }
}
