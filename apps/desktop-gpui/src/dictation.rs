//! Microphone capture stays on its owning thread; only PCM and level readings cross into UI.
use base64::Engine;

/// PCM16 mono WAV accepted by the same transcription upload as the Electron client.
pub fn wav(samples: &[f32], rate: u32, channels: u16) -> Result<Vec<u8>, String> {
    if channels == 0 || rate == 0 || samples.is_empty() {
        return Err("No audio recorded".into());
    }
    let frames = samples.len() / channels as usize;
    let byte_count = frames
        .checked_mul(2)
        .filter(|count| *count <= 24 * 1024 * 1024)
        .ok_or("Recording is too large")? as u32;
    let mut out = Vec::with_capacity(byte_count as usize + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + byte_count).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&byte_count.to_le_bytes());
    for frame in samples.chunks_exact(channels as usize) {
        let sample = frame.iter().copied().sum::<f32>() / channels as f32;
        let sample = if sample.is_finite() {
            sample.clamp(-1., 1.)
        } else {
            0.
        };
        out.extend_from_slice(&((sample * i16::MAX as f32).round() as i16).to_le_bytes());
    }
    Ok(out)
}

/// How both transports report a transcription the backend refused, keeping its
/// reason (`transcription_failed: <detail>`). Every other failure stays a code.
pub const TRANSCRIPTION_FAILED: &str = "transcription_failed: ";

/// The backend's reason as one short line, or `None` when it carries nothing to show.
pub fn refusal_reason(detail: &str) -> Option<String> {
    let line: String = detail
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect();
    (!line.is_empty()).then_some(line)
}

/// The notice for a failed transcription reply.
pub fn failure_notice(reason: &str) -> String {
    match reason
        .strip_prefix(TRANSCRIPTION_FAILED)
        .and_then(refusal_reason)
    {
        Some(detail) => format!("Could not transcribe · {detail}"),
        None => format!("Dictation unavailable · {reason}"),
    }
}

pub fn upload_data_url(wav: &[u8]) -> String {
    format!(
        "data:audio/wav;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(wav)
    )
}

#[cfg(feature = "desktop")]
mod capture {
    use super::wav;
    use cpal::{
        FromSample, Sample, SampleFormat, SizedSample,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };
    use std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU32, Ordering},
        },
        time::{Duration, Instant},
    };

    pub struct Recorder {
        stop: Arc<AtomicBool>,
        level: Arc<AtomicU32>,
        pub result: async_channel::Receiver<Result<Vec<u8>, String>>,
    }
    impl Recorder {
        pub fn start() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let level = Arc::new(AtomicU32::new(0));
            let (send, result) = async_channel::bounded(1);
            let (stopped, meter) = (stop.clone(), level.clone());
            std::thread::spawn(move || {
                let _ = send.send_blocking(record(stopped, meter));
            });
            Self {
                stop,
                level,
                result,
            }
        }
        /// Synthetic PCM only for the explicit isolated fixture launch.
        pub fn fixture() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let level = Arc::new(AtomicU32::new(0.55f32.to_bits()));
            let (send, result) = async_channel::bounded(1);
            let stopped = stop.clone();
            std::thread::spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                let _ = send.send_blocking(wav(&[0., 0.25, -0.25, 0.], 16000, 1));
            });
            Self {
                stop,
                level,
                result,
            }
        }
        pub fn stop(&self) {
            self.stop.store(true, Ordering::Relaxed);
        }
        pub fn level(&self) -> f32 {
            f32::from_bits(self.level.load(Ordering::Relaxed))
        }
    }
    impl Drop for Recorder {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn record(stop: Arc<AtomicBool>, level: Arc<AtomicU32>) -> Result<Vec<u8>, String> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("No microphone found")?;
        let supported = device
            .default_input_config()
            .map_err(|_| "Microphone is unavailable. Check its permissions.")?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
        let error = Arc::new(Mutex::new(None));
        let stream = match format {
            SampleFormat::F32 => {
                input::<f32>(&device, &config, samples.clone(), level, error.clone())
            }
            SampleFormat::I16 => {
                input::<i16>(&device, &config, samples.clone(), level, error.clone())
            }
            SampleFormat::U16 => {
                input::<u16>(&device, &config, samples.clone(), level, error.clone())
            }
            _ => return Err("Microphone sample format is unsupported".into()),
        }?;
        stream
            .play()
            .map_err(|_| "Could not start microphone. Check its permissions.")?;
        let start = Instant::now();
        while !stop.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(120) {
            if error.lock().unwrap().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(stream);
        if let Some(error) = error.lock().unwrap().take() {
            return Err(error);
        }
        let samples = samples.lock().unwrap();
        wav(&samples, config.sample_rate.0, config.channels)
    }

    fn input<T: SizedSample + Copy>(
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        samples: Arc<Mutex<Vec<f32>>>,
        level: Arc<AtomicU32>,
        error: Arc<Mutex<Option<String>>>,
    ) -> Result<cpal::Stream, String>
    where
        f32: FromSample<T>,
    {
        // Keep callbacks bounded even if a driver continues to deliver after the two minute limit.
        let limit = config.sample_rate.0 as usize * config.channels as usize * 120;
        device
            .build_input_stream(
                config,
                move |data: &[T], _| {
                    let mut buffer = samples.lock().unwrap();
                    let room = limit.saturating_sub(buffer.len());
                    let mut peak = 0f32;
                    for sample in data.iter().take(room) {
                        let value = f32::from_sample(*sample);
                        peak = peak.max(value.abs());
                        buffer.push(value);
                    }
                    level.store(peak.min(1.).to_bits(), Ordering::Relaxed);
                },
                move |_| {
                    *error.lock().unwrap() =
                        Some("Microphone disconnected. Try recording again.".into());
                },
                None,
            )
            .map_err(|_| "Could not open microphone. Check its permissions.".into())
    }
}
#[cfg(feature = "desktop")]
pub use capture::Recorder;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stereo_is_downmixed_and_encoded_as_pcm16_wav() {
        let encoded = wav(&[1., -1., 0.5, 0.5, -1., -1.], 16000, 2).unwrap();
        assert_eq!(&encoded[..4], b"RIFF");
        assert_eq!(&encoded[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(encoded[22..24].try_into().unwrap()), 1);
        assert_eq!(
            u32::from_le_bytes(encoded[24..28].try_into().unwrap()),
            16000
        );
        assert_eq!(&encoded[44..], &[0, 0, 0, 64, 1, 128]);
        let url = upload_data_url(&encoded);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(url.strip_prefix("data:audio/wav;base64,").unwrap())
            .unwrap();
        assert_eq!(decoded, encoded);
    }
    #[test]
    fn a_refused_transcription_says_why_and_other_failures_stay_codes() {
        assert_eq!(
            failure_notice("transcription_failed: Groq rejected the key:\n  check GROQ_API_KEY"),
            "Could not transcribe · Groq rejected the key: check GROQ_API_KEY"
        );
        assert_eq!(
            failure_notice("transcription_failed:   "),
            "Dictation unavailable · transcription_failed:   "
        );
        assert_eq!(
            failure_notice("gateway_read_failed"),
            "Dictation unavailable · gateway_read_failed"
        );
        assert_eq!(refusal_reason(&"x".repeat(500)).unwrap().len(), 200);
    }

    #[test]
    fn invalid_audio_is_rejected_and_nonfinite_samples_are_silent() {
        assert!(wav(&[], 16000, 1).is_err());
        assert!(wav(&[1.], 0, 1).is_err());
        assert!(wav(&[1.], 16000, 0).is_err());
        assert_eq!(&wav(&[f32::NAN], 16000, 1).unwrap()[44..], &[0, 0]);
    }
}
