//! Voice devices: the microphone streams 20 ms frames, the speaker drains a
//! flushable queue. Devices live on their own thread; only PCM frames, the
//! playback queue and an error string cross into the UI.
//!
//! Nothing is recorded to disk and the microphone is open only while a voice
//! session is: dropping `Devices` closes both streams.
use crate::voice::{FRAME_SAMPLES, Playback};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub struct Devices {
    pub frames: async_channel::Receiver<Vec<i16>>,
    playback: Arc<Mutex<Playback>>,
    /// The output device's rate (fixture: 48 kHz).
    pub output_rate: u32,
    stop: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
}

impl Devices {
    pub fn play(&self, pcm: &[i16], rate: u32) {
        if let Ok(mut queue) = self.playback.lock() {
            queue.push(pcm, rate, self.output_rate);
        }
    }

    /// Remove a strongly correlated copy of recently played audio.
    pub fn subtract_echo(&self, microphone: &mut [i16]) {
        let reference = self.playback.lock().ok().map(|queue| queue.reference());
        if let Some(reference) = reference {
            reference.subtract(microphone);
        }
    }

    /// Barge-in: silence the speaker now.
    pub fn flush(&self) {
        if let Ok(mut queue) = self.playback.lock() {
            queue.flush();
        }
    }

    /// Seconds of reply audio still queued.
    pub fn queued_seconds(&self) -> f32 {
        self.playback.lock().map_or(0., |queue| {
            queue.queued() as f32 / self.output_rate.max(1) as f32
        })
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
        if muted {
            while self.frames.try_recv().is_ok() {}
        }
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|e| e.clone())
    }

    /// A scripted microphone for the isolated acceptance fixture: while the
    /// control file says `speak`, a voiced tone; otherwise room noise. The
    /// speaker drains in real time without touching any device.
    pub fn fixture(control: PathBuf) -> Self {
        let (send, frames) = async_channel::bounded(256);
        let stop = Arc::new(AtomicBool::new(false));
        let playback = Arc::new(Mutex::new(Playback::default()));
        let muted = Arc::new(AtomicBool::new(false));
        let (stopped, drain, muted_input) = (stop.clone(), playback.clone(), muted.clone());
        let active = control.with_extension("active");
        std::thread::spawn(move || {
            let _ = std::fs::write(&active, "active");
            let mut phase = 0f32;
            let mut sink = vec![0f32; 960];
            while !stopped.load(Ordering::Relaxed) {
                let speaking = !muted_input.load(Ordering::Acquire)
                    && std::fs::read_to_string(&control)
                        .map(|text| text.trim() == "speak")
                        .unwrap_or(false);
                let frame: Vec<i16> = (0..FRAME_SAMPLES)
                    .map(|_| {
                        phase += 0.07;
                        let level = if speaking { 0.35 } else { 0.0008 };
                        ((phase.sin() + 0.4 * (phase * 2.7).sin()) * level * i16::MAX as f32) as i16
                    })
                    .collect();
                if send.try_send(frame).is_err() && send.is_closed() {
                    break;
                }
                if let Ok(mut queue) = drain.lock() {
                    queue.fill(&mut sink, 1);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = std::fs::remove_file(active);
        });
        Self {
            frames,
            playback,
            output_rate: 48_000,
            stop,
            muted,
            error: Arc::new(Mutex::new(None)),
        }
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.frames.close();
    }
}

#[cfg(feature = "desktop")]
mod device {
    use super::*;
    use crate::voice::Downsampler;
    use cpal::{
        FromSample, Sample, SampleFormat, SizedSample,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };

    impl Devices {
        /// Opens the default microphone and speaker. Fails with a short,
        /// user-facing reason (never a device path or driver string).
        pub fn open() -> Result<Self, String> {
            let (send, frames) = async_channel::bounded(256);
            let stop = Arc::new(AtomicBool::new(false));
            let playback = Arc::new(Mutex::new(Playback::default()));
            let error = Arc::new(Mutex::new(None));
            let (ready_send, ready) = std::sync::mpsc::channel();
            let muted = Arc::new(AtomicBool::new(false));
            let (stopped, queue, failed, muted_input) =
                (stop.clone(), playback.clone(), error.clone(), muted.clone());
            // cpal streams are not Send everywhere: they live and die here.
            std::thread::spawn(move || {
                let error_for_resume = failed.clone();
                let opened = open_streams(send, queue, failed, muted_input.clone());
                match opened {
                    Ok((input, output, rate)) => {
                        if ready_send.send(Ok(rate)).is_ok() {
                            let mut paused = false;
                            while !stopped.load(Ordering::Relaxed) {
                                let mute = muted_input.load(Ordering::Acquire);
                                if mute != paused {
                                    // The callback also checks mute, since pause support varies by host.
                                    if mute {
                                        let _ = input.pause();
                                    } else if input.play().is_err() {
                                        *error_for_resume.lock().unwrap() =
                                            Some("Could not resume the microphone".into());
                                        break;
                                    }
                                    paused = mute;
                                }
                                std::thread::sleep(Duration::from_millis(20));
                            }
                        }
                        drop(input);
                        drop(output);
                    }
                    Err(reason) => {
                        let _ = ready_send.send(Err(reason));
                    }
                }
            });
            let output_rate = match ready.recv_timeout(Duration::from_secs(5)) {
                Ok(result) => result?,
                Err(_) => {
                    stop.store(true, Ordering::Relaxed);
                    return Err("Microphone did not open in time".into());
                }
            };
            Ok(Self {
                frames,
                playback,
                output_rate,
                stop,
                muted,
                error,
            })
        }
    }

    type Opened = (cpal::Stream, cpal::Stream, u32);

    fn open_streams(
        frames: async_channel::Sender<Vec<i16>>,
        playback: Arc<Mutex<Playback>>,
        error: Arc<Mutex<Option<String>>>,
        muted: Arc<AtomicBool>,
    ) -> Result<Opened, String> {
        let host = cpal::default_host();
        let mic = host.default_input_device().ok_or("No microphone found")?;
        let speaker = host
            .default_output_device()
            .ok_or("No speaker or headphones found")?;
        let input_config = mic
            .default_input_config()
            .map_err(|_| "Microphone is unavailable. Check its permissions.")?;
        let output_config = speaker
            .default_output_config()
            .map_err(|_| "Speaker is unavailable")?;
        let rate = output_config.sample_rate().0;
        let input = match input_config.sample_format() {
            SampleFormat::F32 => {
                input::<f32>(&mic, &input_config.into(), frames, error.clone(), muted)
            }
            SampleFormat::I16 => {
                input::<i16>(&mic, &input_config.into(), frames, error.clone(), muted)
            }
            SampleFormat::U16 => {
                input::<u16>(&mic, &input_config.into(), frames, error.clone(), muted)
            }
            _ => Err("Microphone sample format is unsupported".into()),
        }?;
        let output = match output_config.sample_format() {
            SampleFormat::F32 => output::<f32>(&speaker, &output_config.into(), playback, error),
            SampleFormat::I16 => output::<i16>(&speaker, &output_config.into(), playback, error),
            SampleFormat::U16 => output::<u16>(&speaker, &output_config.into(), playback, error),
            _ => Err("Speaker sample format is unsupported".into()),
        }?;
        input
            .play()
            .map_err(|_| "Could not start the microphone. Check its permissions.")?;
        output.play().map_err(|_| "Could not start the speaker")?;
        Ok((input, output, rate))
    }

    fn input<T: SizedSample + Copy>(
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        frames: async_channel::Sender<Vec<i16>>,
        error: Arc<Mutex<Option<String>>>,
        muted: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, String>
    where
        f32: FromSample<T>,
    {
        let mut downsampler = Downsampler::new(config.sample_rate.0, config.channels);
        let mut scratch = Vec::new();
        device
            .build_input_stream(
                config,
                move |data: &[T], _| {
                    if muted.load(Ordering::Acquire) {
                        return;
                    }
                    scratch.clear();
                    scratch.extend(data.iter().map(|s| f32::from_sample(*s)));
                    for frame in downsampler.push(&scratch) {
                        // A stalled UI drops frames rather than growing memory.
                        let _ = frames.try_send(frame);
                    }
                },
                move |_| {
                    *error.lock().unwrap() = Some("Microphone disconnected".into());
                },
                None,
            )
            .map_err(|_| "Could not open the microphone. Check its permissions.".into())
    }

    fn output<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        playback: Arc<Mutex<Playback>>,
        error: Arc<Mutex<Option<String>>>,
    ) -> Result<cpal::Stream, String> {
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
                    *error.lock().unwrap() = Some("Speaker disconnected".into());
                },
                None,
            )
            .map_err(|_| "Could not open the speaker".into())
    }
}
