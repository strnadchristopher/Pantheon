//! The backend's update status, read the way every client reads it: `docs/backend-update-status.md`.
//! This is the contract's client rules and its one request; `backend_update_ui.rs` polls and paints.

use serde::Deserialize;
use std::time::{Duration, Instant};

const SCHEMA: u64 = 1;
const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_BODY: u64 = 64 * 1024;
const DEFAULT_HOLD_S: f64 = 30.;
const DEFAULT_STEPS: u32 = 5;
const MAX_STEPS: u32 = 12;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Running,
    Restoring,
    Stalled,
    Succeeded,
    Failed,
    #[serde(other)]
    Unknown,
}

impl State {
    fn active(self) -> bool {
        matches!(self, Self::Running | Self::Restoring | Self::Stalled)
    }
}

#[derive(Clone, Debug, Deserialize)]
struct Fault {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Status {
    schema: u64,
    state: State,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    step_label: Option<String>,
    #[serde(default)]
    step_total: Option<u32>,
    #[serde(default)]
    progress: Option<f32>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    error: Option<Fault>,
    #[serde(default)]
    hold_s: Option<f64>,
}

/// What one request found out.
#[derive(Clone, Debug)]
pub enum Answer {
    Status(Status),
    /// The backend answered and has no such contract.
    Unsupported,
    /// Nobody answered, or a proxy did.
    Nothing,
}

/// What the bar shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub state: State,
    pub run_id: Option<String>,
    pub title: &'static str,
    /// The step, or why the update failed.
    pub text: String,
    /// Finished steps, and how many there are. The step after the finished ones is the current one.
    pub finished: u32,
    pub steps: u32,
}

#[derive(Default)]
pub struct Tracker {
    held: Option<(Status, Instant)>,
    dismissed: Option<String>,
}

impl Tracker {
    pub fn answer(&mut self, answer: Answer, at: Instant) {
        match answer {
            Answer::Status(status) => self.held = Some((status, at)),
            Answer::Unsupported => self.held = None,
            // An update in progress is allowed to go quiet for `hold_s`; anything else is just down.
            Answer::Nothing => {
                if self.held.as_ref().is_some_and(|(status, since)| {
                    let hold = status.hold_s.unwrap_or(DEFAULT_HOLD_S).clamp(0., 3600.);
                    !status.state.active()
                        || at.saturating_duration_since(*since).as_secs_f64() > hold
                }) {
                    self.held = None;
                }
            }
        }
    }

    pub fn dismiss(&mut self) {
        self.dismissed = self
            .held
            .as_ref()
            .and_then(|(status, _)| status.run_id.clone());
        self.held = None;
    }

    pub fn active(&self) -> bool {
        self.held
            .as_ref()
            .is_some_and(|(status, _)| status.schema == SCHEMA && status.state.active())
    }

    pub fn shown(&self) -> Option<Shown> {
        let (status, _) = self.held.as_ref()?;
        if status.schema != SCHEMA {
            return None;
        }
        let title = match status.state {
            State::Running | State::Restoring => "Backend update in progress",
            State::Stalled => "Backend update stalled",
            State::Failed => "Backend update failed",
            State::Idle | State::Succeeded | State::Unknown => return None,
        };
        let failed = status.state == State::Failed;
        if failed && status.run_id.is_some() && status.run_id == self.dismissed {
            return None;
        }
        let text = if failed {
            status
                .error
                .as_ref()
                .and_then(|error| error.message.clone())
        } else {
            // The detail says more than the label it belongs to: "3 chats still running".
            status.detail.clone().or_else(|| status.step_label.clone())
        };
        let steps = status
            .step_total
            .unwrap_or(DEFAULT_STEPS)
            .clamp(1, MAX_STEPS);
        let progress = status.progress.unwrap_or_default().clamp(0., 1.);
        Some(Shown {
            state: status.state,
            run_id: status.run_id.clone(),
            title,
            text: text.unwrap_or_default(),
            finished: (progress * steps as f32).round() as u32,
            steps,
        })
    }
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .build()
        .into()
}

/// One read of `<origin>/api/backend-update`. Blocks for up to three seconds.
pub fn fetch(agent: &ureq::Agent, origin: &str) -> Answer {
    let url = format!("{}/api/backend-update", origin.trim_end_matches('/'));
    match agent.get(&url).call() {
        Ok(mut reply) => reply
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .ok()
            .and_then(|body| serde_json::from_slice(&body).ok())
            .map_or(Answer::Nothing, Answer::Status),
        Err(ureq::Error::StatusCode(401 | 403 | 404)) => Answer::Unsupported,
        Err(_) => Answer::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status(value: serde_json::Value) -> Answer {
        Answer::Status(serde_json::from_value(value).unwrap())
    }

    fn running() -> Answer {
        status(
            json!({"schema": 1, "state": "running", "run_id": "a", "step": "stopping",
            "step_label": "Stopping the backend", "step_index": 3, "step_total": 5, "progress": 0.4,
            "detail": null, "error": null, "hold_s": 30, "later_field": [1]}),
        )
    }

    #[test]
    fn a_silent_backend_is_only_an_update_when_one_was_running() {
        let start = Instant::now();
        let mut tracker = Tracker::default();
        tracker.answer(Answer::Nothing, start);
        assert_eq!(tracker.shown(), None);
        tracker.answer(status(json!({"schema": 1, "state": "idle"})), start);
        tracker.answer(Answer::Nothing, start);
        assert_eq!(tracker.shown(), None);

        tracker.answer(running(), start);
        tracker.answer(Answer::Nothing, start + Duration::from_secs(29));
        let shown = tracker.shown().unwrap();
        assert_eq!(
            (
                shown.title,
                shown.text.as_str(),
                shown.finished,
                shown.steps
            ),
            ("Backend update in progress", "Stopping the backend", 2, 5)
        );
        tracker.answer(Answer::Nothing, start + Duration::from_secs(31));
        assert_eq!(tracker.shown(), None);
    }

    #[test]
    fn the_server_decides_when_it_is_over() {
        let now = Instant::now();
        for (state, title) in [
            ("stalled", Some("Backend update stalled")),
            ("restoring", Some("Backend update in progress")),
            ("succeeded", None),
            ("idle", None),
            ("a_later_state", None),
        ] {
            let mut tracker = Tracker::default();
            tracker.answer(running(), now);
            tracker.answer(status(json!({"schema": 1, "state": state})), now);
            assert_eq!(tracker.shown().map(|shown| shown.title), title, "{state}");
        }
        let mut tracker = Tracker::default();
        tracker.answer(running(), now);
        tracker.answer(Answer::Unsupported, now);
        assert_eq!(tracker.shown(), None);
        tracker.answer(status(json!({"schema": 2, "state": "running"})), now);
        assert_eq!(tracker.shown(), None);
        assert!(!tracker.active());
    }

    #[test]
    fn a_dismissed_failure_stays_dismissed_but_the_next_run_shows() {
        let failed = |run: &str| {
            status(json!({"schema": 1, "state": "failed", "run_id": run,
                "error": {"code": "unhealthy", "message": "The previous version is back."}}))
        };
        let now = Instant::now();
        let mut tracker = Tracker::default();
        tracker.answer(failed("a"), now);
        assert_eq!(
            tracker.shown().unwrap().text,
            "The previous version is back."
        );
        tracker.dismiss();
        tracker.answer(failed("a"), now);
        assert_eq!(tracker.shown(), None);
        tracker.answer(failed("b"), now);
        assert!(tracker.shown().is_some());
    }
}
