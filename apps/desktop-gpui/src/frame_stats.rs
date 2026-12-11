//! Opt-in frame timing (`PANTHEON_FRAME_LOG=1`), printed to stderr every 120 frames.
//!
//! `render` is the time spent building a view's element tree. `interval` is the
//! time between consecutive renders of the same view; while something animates
//! (e.g. the streaming reveal) it is the real frame cadence, including layout and
//! paint, so a frame that blows the vsync budget shows up as a long interval.
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::OnceLock,
    time::{Duration, Instant},
};

const WINDOW: usize = 120;
/// Gaps longer than this are idle time between bursts, not frames.
const IDLE: Duration = Duration::from_millis(250);

static ENABLED: OnceLock<bool> = OnceLock::new();

#[inline]
pub fn enabled() -> bool {
    *ENABLED.get_or_init(|| std::env::var_os("PANTHEON_FRAME_LOG").is_some())
}

#[derive(Default)]
struct Series {
    render: Vec<Duration>,
    interval: Vec<Duration>,
    last: Option<Instant>,
}

thread_local!(static SERIES: RefCell<HashMap<&'static str, Series>> = RefCell::new(HashMap::new()));

pub struct Frame {
    label: &'static str,
    start: Instant,
}

impl Frame {
    pub fn begin() -> Option<Self> {
        Self::begin_named("workspace")
    }

    pub fn begin_named(label: &'static str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let start = Instant::now();
        SERIES.with(|series| {
            let mut series = series.borrow_mut();
            let entry = series.entry(label).or_default();
            if let Some(last) = entry.last {
                let gap = start.saturating_duration_since(last);
                if gap < IDLE {
                    entry.interval.push(gap);
                } else if entry.render.len() >= 10 {
                    // An idle gap ends a burst (a scroll fling, a streamed reply): report it.
                    report(label, entry);
                }
            }
            entry.last = Some(start);
        });
        Some(Frame { label, start })
    }

    pub fn record_sample(label: &'static str, took: Duration) {
        if !enabled() {
            return;
        }
        SERIES.with(|series| {
            let mut series = series.borrow_mut();
            let entry = series.entry(label).or_default();
            entry.render.push(took);
            if entry.render.len() >= WINDOW {
                report(label, entry);
            }
        });
    }
}

fn percentiles(samples: &mut [Duration]) -> String {
    if samples.is_empty() {
        return "n=0".into();
    }
    samples.sort();
    let at = |p: f32| samples[((samples.len() - 1) as f32 * p).round() as usize];
    format!(
        "p50={:.2}ms p95={:.2}ms max={:.2}ms n={}",
        at(0.50).as_secs_f64() * 1e3,
        at(0.95).as_secs_f64() * 1e3,
        at(1.0).as_secs_f64() * 1e3,
        samples.len()
    )
}

fn report(label: &str, entry: &mut Series) {
    eprintln!(
        "frame_stats {} render {} | interval {}",
        label,
        percentiles(&mut entry.render),
        percentiles(&mut entry.interval)
    );
    entry.render.clear();
    entry.interval.clear();
}

impl Drop for Frame {
    fn drop(&mut self) {
        let took = self.start.elapsed();
        SERIES.with(|series| {
            let mut series = series.borrow_mut();
            let entry = series.entry(self.label).or_default();
            entry.render.push(took);
            if entry.render.len() >= WINDOW {
                report(self.label, entry);
            }
        });
    }
}
