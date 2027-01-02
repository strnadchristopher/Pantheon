//! What a running thread is doing, whether it is alive and how long is left (`live_progress` in
//! `gateway.ready` `features`): the words and the bar of an In Progress line.
//!
//! The gateway states the figures; nothing here invents one. Without a figure there is no bar, and
//! without a basis for a time there is none either.

use serde::Deserialize;

/// More pieces than this read better as one bar than as segments.
const SEGMENTS_MAX: u32 = 12;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Bar {
    /// `bytes`, `items` or `percent`.
    pub unit: String,
    pub done: f64,
    pub total: f64,
    /// Bytes a second.
    pub rate: Option<f64>,
    /// Seconds left as of `at`.
    pub left: Option<f64>,
    /// Shortest and longest seconds one item took.
    pub each: Option<[f64; 2]>,
    pub at: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Steps {
    pub done: u32,
    pub running: u32,
    pub total: u32,
    pub each: Option<[f64; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LiveProgress {
    /// Plain words; empty while the agent thinks.
    pub action: String,
    /// The command behind them, for whoever asks.
    pub command: String,
    pub started_at: Option<f64>,
    pub active_at: f64,
    pub bar: Option<Bar>,
    pub steps: Option<Steps>,
    pub usual: Option<[f64; 2]>,
    pub quiet: bool,
    pub checking: bool,
}

/// How a line draws how far along it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gauge {
    /// From 0 to 1.
    Bar(f32),
    /// One piece each.
    Segments { done: u32, running: u32, total: u32 },
}

impl LiveProgress {
    /// The bar or the segments; `None` for open-ended work, which only shows that it is alive.
    pub fn gauge(&self) -> Option<Gauge> {
        if let Some(bar) = self.bar.as_ref().filter(|bar| bar.total > 0.) {
            let total = bar.total as u32;
            if bar.unit == "items" && total <= SEGMENTS_MAX {
                let done = bar.done as u32;
                // "Installing 4 of 6" names the one it is on.
                let finished = done.saturating_sub(1);
                return Some(Gauge::Segments {
                    done: finished,
                    running: done - finished,
                    total,
                });
            }
            return Some(Gauge::Bar((bar.done / bar.total).clamp(0., 1.) as f32));
        }
        self.steps
            .as_ref()
            .filter(|steps| steps.total > 1)
            .map(|steps| Gauge::Segments {
                done: steps.done,
                running: steps.running,
                total: steps.total,
            })
    }

    /// "7.4 of 12 GB at 19 MB/s. Step 2 of 5", or what shows it is alive.
    pub fn detail(&self, now: f64, agent: &str) -> String {
        if self.quiet {
            let quiet = format!("Quiet for {}", span(now - self.active_at));
            return if self.checking {
                format!("{quiet}. {agent} is checking on it")
            } else {
                quiet
            };
        }
        let figure = self.bar.as_ref().map(Bar::words);
        let step = (self.steps.as_ref().filter(|steps| steps.total > 1)).map(|steps| {
            format!(
                "Step {} of {}",
                (steps.done + 1).min(steps.total),
                steps.total
            )
        });
        let said: Vec<String> = figure.into_iter().chain(step).collect();
        if said.is_empty() || self.bar.is_none() {
            return said
                .into_iter()
                .chain([self.alive(now)])
                .collect::<Vec<_>>()
                .join(". ");
        }
        said.join(". ")
    }

    fn alive(&self, now: f64) -> String {
        match (now - self.active_at).max(0.) as u64 {
            0..2 => "Active now".into(),
            seconds @ 2..60 => format!("Active {seconds} seconds ago"),
            seconds => format!("Active {} ago", span(seconds as f64)),
        }
    }

    /// The time at the end of the line: what is left when that is known, else the usual, else nothing.
    pub fn time(&self, now: f64) -> Option<String> {
        if self.quiet {
            return None;
        }
        if let Some(bar) = &self.bar {
            if let Some(left) = bar.left {
                let left = left - (now - bar.at).max(0.);
                return Some(if left < 5. {
                    "almost done".into()
                } else {
                    format!("about {} left", span(left))
                });
            }
            return bar
                .each
                .map(|each| format!("usually {} each", between(each)));
        }
        if let Some(usual) = self.usual {
            return Some(format!("usually {}", between(usual)));
        }
        (self.steps.as_ref()?.each).map(|each| format!("steps took {}", between(each)))
    }
}

impl Bar {
    fn words(&self) -> String {
        match self.unit.as_str() {
            "bytes" => {
                let (scale, unit) = scale(self.total);
                let rate = self.rate.filter(|rate| *rate > 0.).map(|rate| {
                    let (scale, unit) = self::scale(rate);
                    format!(" at {} {unit}/s", short(rate / scale))
                });
                format!(
                    "{} of {} {unit}{}",
                    short(self.done / scale),
                    short(self.total / scale),
                    rate.unwrap_or_default()
                )
            }
            "items" => format!("{} of {}", self.done as u64, self.total as u64),
            _ => format!("{}%", self.done as u64),
        }
    }
}

fn scale(bytes: f64) -> (f64, &'static str) {
    match bytes {
        b if b >= 1e9 => (1e9, "GB"),
        b if b >= 1e6 => (1e6, "MB"),
        b if b >= 1e3 => (1e3, "KB"),
        _ => (1., "B"),
    }
}

fn short(value: f64) -> String {
    if value >= 10. || (value - value.round()).abs() < 0.05 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

/// "40 sec", "4 min", "1 h 20 min".
fn span(seconds: f64) -> String {
    let seconds = seconds.max(0.).round() as u64;
    let minutes = (seconds + 30) / 60;
    match seconds {
        0..60 => format!("{} sec", seconds.max(1)),
        _ if minutes < 60 => format!("{minutes} min"),
        _ if minutes % 60 == 0 => format!("{} h", minutes / 60),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

fn between([low, high]: [f64; 2]) -> String {
    let (least, most) = (span(low), span(high));
    match (least.split_once(' '), most.split_once(' ')) {
        _ if least == most => format!("about {most}"),
        (Some((number, unit)), Some((_, same))) if unit == same => format!("{number} to {most}"),
        _ => format!("{least} to {most}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn progress(value: serde_json::Value) -> LiveProgress {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_download_says_size_speed_step_and_time_left() {
        let said = progress(json!({"action": "Downloading x", "active_at": 100.0,
            "bar": {"unit": "bytes", "done": 7.4e9, "total": 12e9, "rate": 19e6, "left": 270.0, "each": null, "at": 100.0},
            "steps": {"done": 1, "running": 1, "total": 5, "each": null}}));
        assert_eq!(
            said.detail(101., "Noah"),
            "7.4 of 12 GB at 19 MB/s. Step 2 of 5"
        );
        assert_eq!(said.time(130.).as_deref(), Some("about 4 min left"));
        assert_eq!(said.time(368.).as_deref(), Some("almost done"));
        assert!(matches!(said.gauge(), Some(Gauge::Bar(part)) if (part - 0.6167).abs() < 0.001));
    }

    #[test]
    fn counted_work_is_one_segment_a_piece() {
        let said = progress(
            json!({"active_at": 1.0, "bar": {"unit": "items", "done": 4, "total": 6, "rate": null,
            "left": null, "each": [120.0, 240.0], "at": 1.0}}),
        );
        assert_eq!(
            said.gauge(),
            Some(Gauge::Segments {
                done: 3,
                running: 1,
                total: 6
            })
        );
        assert_eq!(said.time(2.).as_deref(), Some("usually 2 to 4 min each"));
    }

    #[test]
    fn open_ended_work_has_no_bar_and_no_made_up_time() {
        let said = progress(json!({"action": "Reading notes.md", "active_at": 97.0}));
        assert_eq!((said.gauge(), said.time(100.)), (None, None));
        assert_eq!(said.detail(100., "Noah"), "Active 3 seconds ago");
    }

    #[test]
    fn quiet_work_says_so_and_who_looks_at_it_only_once_asked() {
        let mut said = progress(json!({"active_at": 0.0, "quiet": true}));
        assert_eq!(said.detail(240., "Noah"), "Quiet for 4 min");
        said.checking = true;
        assert_eq!(
            said.detail(600., "Noah"),
            "Quiet for 10 min. Noah is checking on it"
        );
    }
}
