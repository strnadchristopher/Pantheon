//! The session's standing `/goal`, as `session.control.read` / `session.control.update` report it.
//! Presentation only: `/goal` stays the control surface. The states mirror the CLI dock and the TUI
//! goal bar, including a goal paused waiting on the user that re-checks its blocker by itself.
use serde::Deserialize;
use serde_json::Value;

/// `hermes_cli/goals/manager.py::NEEDS_USER_PAUSE_PREFIX`: a pause that re-checks its blocker.
const NEEDS_USER_PAUSE_PREFIX: &str = "waiting on you: ";
/// The hold a needs-user pause becomes once its blocker checks are used up.
const GAVE_UP_PREFIX: &str = "still blocked after ";
/// `UNACHIEVABLE_PAUSE_PREFIX`: the judge ruled the goal cannot be met as stated.
const UNACHIEVABLE_PAUSE_PREFIX: &str = "judged unachievable";
/// `BUDGET_PAUSE_PREFIX`: the goal used every turn of its round; `/goal continue` starts another.
const BUDGET_PAUSE_PREFIX: &str = "turn budget exhausted";
/// A goal untouched this long while its session sits idle has died off: nothing will move it again.
pub const GOAL_STALE_AFTER_SECS: f64 = 6. * 60. * 60.;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct GoalSnapshot {
    pub title: String,
    pub status: String,
    pub turns_used: u64,
    pub max_turns: u64,
    pub paused_reason: Option<String>,
    pub last_verdict: Option<String>,
    pub last_reason: Option<String>,
    pub wait_barrier: Option<Value>,
    /// Epoch seconds the goal was set.
    pub created_at: Option<f64>,
    /// Epoch seconds of the goal's last turn.
    pub updated_at: Option<f64>,
}

impl GoalSnapshot {
    fn paused_reason(&self) -> &str {
        self.paused_reason.as_deref().unwrap_or("")
    }

    fn has_barrier(&self) -> bool {
        self.wait_barrier.as_ref().is_some_and(|b| !b.is_null())
    }

    /// Paused on the user with blocker checks left: their reply is checked and resumes the goal.
    pub fn waiting_on_user(&self) -> bool {
        self.status == "paused" && self.paused_reason().starts_with(NEEDS_USER_PAUSE_PREFIX)
    }

    /// Paused only because it ran out of turns: `/goal continue` runs another round of `max_turns`.
    pub fn budget_spent(&self) -> bool {
        self.status == "paused"
            && !self.has_barrier()
            && self.paused_reason().starts_with(BUDGET_PAUSE_PREFIX)
    }
}

/// `idle 5h` / `idle 2d`: how long a stale goal has gone without a turn.
pub fn idle_label(secs: f64) -> String {
    let hours = (secs / 3600.).floor() as u64;
    if hours < 24 {
        format!("idle {hours}h")
    } else {
        format!("idle {}d", hours / 24)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoalState {
    Active,
    /// Active but parked on a process, session or time barrier.
    Parked,
    Paused,
    /// The judge ruled it unachievable.
    Blocked,
    /// Paused until the user clears a blocker; a reply re-checks it.
    WaitingOnYou,
    /// A turn whose reply (or verify report) the judge is about to check against the blocker.
    Checking,
    /// The blocker check cleared and the goal is running again.
    Resumed,
    /// Three checks missed: the goal holds until `/goal resume`.
    GaveUp,
}

impl GoalState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Goal active",
            Self::Parked => "Goal waiting",
            Self::Paused => "Goal paused",
            Self::Blocked => "Goal blocked",
            Self::WaitingOnYou => "Goal waiting on you",
            Self::Checking => "Checking the blocker…",
            Self::Resumed => "Goal resumed",
            Self::GaveUp => "Still blocked",
        }
    }

    /// Stable id for observations and tests.
    pub fn key(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Parked => "parked",
            Self::Paused => "paused",
            Self::Blocked => "blocked",
            Self::WaitingOnYou => "waitingOnYou",
            Self::Checking => "checking",
            Self::Resumed => "resumed",
            Self::GaveUp => "gaveUp",
        }
    }
}

/// The tile's goal plus the two facts a snapshot alone cannot carry: that the goal just came back
/// from waiting on the user, and that a settled turn's blocker check has not reported yet.
#[derive(Debug, Default)]
pub struct GoalTrack {
    pub goal: Option<GoalSnapshot>,
    /// Updates applied so far: a read issued before an update never overwrites it.
    pub updates: u64,
    resumed_at_turn: Option<u64>,
    awaiting_check: bool,
    /// The last control read failed: the shown goal may not be the one the gateway holds now.
    pub read_failed: bool,
    /// A `/goal continue` or `/goal clear` from the row, until its reply lands.
    pub command: Option<&'static str>,
}

impl GoalTrack {
    /// A `session.control` snapshot's `goal` (null once cleared).
    pub fn apply(&mut self, goal: &Value) {
        self.read_failed = false;
        let incoming = serde_json::from_value::<GoalSnapshot>(goal.clone())
            .ok()
            .filter(|goal| !goal.status.is_empty());
        let was_waiting = self
            .goal
            .as_ref()
            .is_some_and(GoalSnapshot::waiting_on_user);
        self.resumed_at_turn = match &incoming {
            Some(next) if next.status == "active" && was_waiting => Some(next.turns_used),
            // "Resumed" lasts until the goal's next turn is counted (or anything else changes).
            Some(next)
                if next.status == "active" && self.resumed_at_turn == Some(next.turns_used) =>
            {
                self.resumed_at_turn
            }
            _ => None,
        };
        // A periodic read of the unchanged pause is not the check's verdict.
        if incoming != self.goal {
            self.awaiting_check = false;
        }
        self.goal = incoming;
    }

    /// A `session.control.update` event: newer than any read still in flight. The gateway publishes
    /// one after every turn's post-turn hooks, so it also settles a pending blocker check.
    pub fn update(&mut self, goal: &Value) {
        self.updates += 1;
        self.apply(goal);
        self.awaiting_check = false;
    }

    /// The turn settled; a goal waiting on the user is judged against its blocker before the next update.
    pub fn turn_settled(&mut self) {
        if self
            .goal
            .as_ref()
            .is_some_and(GoalSnapshot::waiting_on_user)
        {
            self.awaiting_check = true;
        }
    }

    /// The chip's state, or None when there is no live goal (done and cleared goals leave the shelf).
    pub fn state(&self, running: bool) -> Option<GoalState> {
        let goal = self.goal.as_ref()?;
        match goal.status.as_str() {
            "active" if goal.wait_barrier.as_ref().is_some_and(|b| !b.is_null()) => {
                Some(GoalState::Parked)
            }
            "active" if self.resumed_at_turn.is_some() => Some(GoalState::Resumed),
            "active" => Some(GoalState::Active),
            "paused" if goal.waiting_on_user() && (running || self.awaiting_check) => {
                Some(GoalState::Checking)
            }
            "paused" if goal.waiting_on_user() => Some(GoalState::WaitingOnYou),
            "paused" if goal.paused_reason().starts_with(GAVE_UP_PREFIX) => Some(GoalState::GaveUp),
            "paused"
                if goal.last_verdict.as_deref() == Some("blocked")
                    && goal.paused_reason().starts_with(UNACHIEVABLE_PAUSE_PREFIX) =>
            {
                Some(GoalState::Blocked)
            }
            "paused" => Some(GoalState::Paused),
            _ => None,
        }
    }

    /// What the expanded row says: the reason it holds, then the way forward.
    pub fn detail(&self, state: GoalState) -> Vec<String> {
        let Some(goal) = &self.goal else {
            return Vec::new();
        };
        let reason = goal.paused_reason();
        let blocker = reason
            .strip_prefix(NEEDS_USER_PAUSE_PREFIX)
            .unwrap_or(reason);
        let after_checks = reason
            .strip_prefix(GAVE_UP_PREFIX)
            .and_then(|rest| rest.split_once(": "));
        let mut lines = vec![goal.title.clone()];
        match state {
            GoalState::WaitingOnYou => {
                lines.push(blocker.to_owned());
                lines.push(
                    "Reply once it's done and the goal checks and resumes, or /goal resume.".into(),
                );
            }
            GoalState::Checking => {
                lines.push(blocker.to_owned());
                lines.push("Checking whether the blocker is cleared…".into());
            }
            GoalState::Resumed => lines.push("Blocker cleared, resuming the goal.".into()),
            GoalState::GaveUp => {
                let (checks, blocker) = after_checks.unwrap_or(("3 checks", reason));
                lines.push(blocker.to_owned());
                lines.push(format!(
                    "Still waiting on you after {checks}. The goal holds until /goal resume."
                ));
            }
            GoalState::Paused | GoalState::Blocked => {
                if !reason.is_empty() {
                    lines.push(reason.to_owned());
                }
                lines.push(match self.continue_turns() {
                    Some(turns) => format!("/goal continue for {turns} more turns"),
                    None => "/goal resume to continue".into(),
                });
            }
            GoalState::Parked => {
                if let Some(why) = goal
                    .wait_barrier
                    .as_ref()
                    .and_then(|b| b["reason"].as_str())
                    .filter(|r| !r.is_empty())
                {
                    lines.push(why.to_owned());
                }
            }
            GoalState::Active => {}
        }
        lines.retain(|line| !line.trim().is_empty());
        lines
    }

    /// The chip's label; a held goal names how many checks it ran.
    pub fn label(&self, state: GoalState) -> String {
        let checks = self
            .goal
            .as_ref()
            .and_then(|goal| goal.paused_reason().strip_prefix(GAVE_UP_PREFIX))
            .and_then(|rest| rest.split_once(": "))
            .map(|(checks, _)| checks);
        match (state, checks) {
            (GoalState::GaveUp, Some(checks)) => format!("Still blocked after {checks}"),
            _ => state.label().to_owned(),
        }
    }

    /// `3/20 turns`, the budget the CLI dock and TUI bar show.
    pub fn turns(&self) -> String {
        self.goal
            .as_ref()
            .map(|goal| format!("{}/{} turns", goal.turns_used, goal.max_turns))
            .unwrap_or_default()
    }

    /// The round a Continue would run: the goal's own budget, only once it ran out of turns.
    pub fn continue_turns(&self) -> Option<u64> {
        self.goal
            .as_ref()
            .filter(|goal| goal.budget_spent() && goal.max_turns > 0)
            .map(|goal| goal.max_turns)
    }

    /// Seconds since the goal's last turn (a goal that never ran counts from creation), or None
    /// while something can still move it: a turn is running or a wait barrier owns the next step.
    pub fn idle_secs(&self, running: bool, now: f64) -> Option<f64> {
        let goal = self
            .goal
            .as_ref()
            .filter(|goal| !running && !goal.has_barrier())?;
        let last = goal.updated_at.or(goal.created_at).filter(|at| *at > 0.)?;
        Some((now - last).max(0.))
    }

    /// A goal idle past `GOAL_STALE_AFTER_SECS` gets a one-click dismiss: no running work is left
    /// to lose. Never on a snapshot whose refresh failed (it may not be the goal held now).
    pub fn dismissable(&self, running: bool, now: f64) -> bool {
        !self.read_failed
            && self
                .idle_secs(running, now)
                .is_some_and(|idle| idle >= GOAL_STALE_AFTER_SECS)
    }

    /// The row's muted meta: `Goal paused · 3/250 turns`, plus `· idle 2d` once it went stale.
    pub fn meta(&self, state: GoalState, running: bool, now: f64) -> String {
        let meta = format!("{} · {}", self.label(state), self.turns());
        match self
            .idle_secs(running, now)
            .filter(|_| self.dismissable(running, now))
        {
            Some(idle) => format!("{meta} · {}", idle_label(idle)),
            None => meta,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn waiting(turns: u64) -> Value {
        json!({"title": "Ship the release", "status": "paused", "turns_used": turns, "max_turns": 20,
               "paused_reason": "waiting on you: sign in over VNC", "last_verdict": "blocked"})
    }

    #[test]
    fn a_goal_waiting_on_you_is_checked_while_a_turn_runs_and_until_its_verdict_lands() {
        let mut track = GoalTrack::default();
        track.update(&waiting(3));
        assert_eq!(track.state(false), Some(GoalState::WaitingOnYou));
        assert_eq!(track.state(true), Some(GoalState::Checking));
        track.turn_settled();
        assert_eq!(track.state(false), Some(GoalState::Checking));
        // A periodic read of the same pause is not the verdict.
        track.apply(&waiting(3));
        assert_eq!(track.state(false), Some(GoalState::Checking));
        // A miss: the same pause comes back, and the chip waits on the user again.
        track.update(&waiting(3));
        assert_eq!(track.state(false), Some(GoalState::WaitingOnYou));
    }

    #[test]
    fn a_cleared_blocker_shows_resumed_until_the_next_turn_counts() {
        let mut track = GoalTrack::default();
        track.update(&waiting(3));
        let active = json!({"title": "Ship the release", "status": "active", "turns_used": 3, "max_turns": 20});
        track.update(&active);
        assert_eq!(track.state(true), Some(GoalState::Resumed));
        track.update(&active);
        assert_eq!(track.state(false), Some(GoalState::Resumed));
        track.update(&json!({"title": "Ship the release", "status": "active", "turns_used": 4, "max_turns": 20}));
        assert_eq!(track.state(false), Some(GoalState::Active));
    }

    #[test]
    fn three_missed_checks_hold_the_goal_and_name_the_way_out() {
        let mut track = GoalTrack::default();
        track.update(&json!({"title": "Ship the release", "status": "paused", "turns_used": 6, "max_turns": 20,
                             "paused_reason": "still blocked after 3 checks: sign in over VNC", "last_verdict": "blocked"}));
        assert_eq!(track.state(true), Some(GoalState::GaveUp));
        assert_eq!(
            track.label(GoalState::GaveUp),
            "Still blocked after 3 checks"
        );
        let detail = track.detail(GoalState::GaveUp);
        assert_eq!(detail[1], "sign in over VNC");
        assert!(detail[2].contains("after 3 checks") && detail[2].contains("/goal resume"));
    }

    #[test]
    fn existing_states_keep_their_meaning() {
        let mut track = GoalTrack::default();
        track.update(&json!({"title": "x", "status": "paused", "paused_reason": "judged unachievable: no repo",
                             "last_verdict": "blocked"}));
        assert_eq!(track.state(false), Some(GoalState::Blocked));
        track.update(&json!({"title": "x", "status": "paused", "paused_reason": "user-paused", "last_verdict": "blocked"}));
        assert_eq!(track.state(true), Some(GoalState::Paused));
        track.update(&json!({"title": "x", "status": "active", "wait_barrier": {"type": "pid", "target": 7, "reason": "build"}}));
        assert_eq!(track.state(false), Some(GoalState::Parked));
        track.update(&json!({"title": "x", "status": "done"}));
        assert_eq!(track.state(false), None);
        track.update(&Value::Null);
        assert_eq!(track.state(false), None);
    }

    #[test]
    fn a_goal_out_of_turns_offers_another_round_of_its_budget() {
        let mut track = GoalTrack::default();
        track.update(&json!({"title": "x", "status": "paused", "turns_used": 250, "max_turns": 250,
                             "paused_reason": "turn budget exhausted (250/250)", "last_verdict": "continue"}));
        assert_eq!(track.state(false), Some(GoalState::Paused));
        assert_eq!(track.continue_turns(), Some(250));
        assert_eq!(
            track.detail(GoalState::Paused).last().unwrap(),
            "/goal continue for 250 more turns"
        );
        // Any other pause resumes; it is not a budget round.
        track.update(
            &json!({"title": "x", "status": "paused", "turns_used": 3, "max_turns": 250,
                             "paused_reason": "user-paused"}),
        );
        assert_eq!(track.continue_turns(), None);
        assert_eq!(
            track.detail(GoalState::Paused).last().unwrap(),
            "/goal resume to continue"
        );
    }

    #[test]
    fn only_a_goal_idle_past_six_hours_with_nothing_running_can_be_dismissed() {
        let now = 1_000_000.;
        let paused = |at: f64| {
            json!({"title": "x", "status": "paused", "turns_used": 3, "max_turns": 250,
                                       "paused_reason": "judge model returned unparseable output", "updated_at": at})
        };
        let mut track = GoalTrack::default();
        track.update(&paused(now - 60.));
        assert!(!track.dismissable(false, now));
        assert_eq!(
            track.meta(GoalState::Paused, false, now),
            "Goal paused · 3/250 turns"
        );
        track.update(&paused(now - 2. * 86_400. - 60.));
        assert!(track.dismissable(false, now));
        assert_eq!(
            track.meta(GoalState::Paused, false, now),
            "Goal paused · 3/250 turns · idle 2d"
        );
        // A running turn, or a wait barrier, still owns the next step.
        assert!(!track.dismissable(true, now));
        track.update(&json!({"title": "x", "status": "active", "turns_used": 3, "max_turns": 250,
                             "updated_at": now - 86_400., "wait_barrier": {"type": "pid", "target": 7, "reason": "build"}}));
        assert!(!track.dismissable(false, now));
        // A goal that never ran counts from creation.
        track.update(&json!({"title": "x", "status": "active", "max_turns": 250, "created_at": now - 7. * 3600.}));
        assert!(track.dismissable(false, now));
        assert_eq!(
            track.meta(GoalState::Active, false, now),
            "Goal active · 0/250 turns · idle 7h"
        );
        // A failed refresh may be showing a goal the gateway has since replaced.
        track.read_failed = true;
        assert!(!track.dismissable(false, now));
        track.apply(&json!({"title": "x", "status": "active", "max_turns": 250, "created_at": now - 7. * 3600.}));
        assert!(track.dismissable(false, now));
    }

    #[test]
    fn a_manual_pause_after_resuming_is_not_resumed() {
        let mut track = GoalTrack::default();
        track.update(&waiting(2));
        track.update(&json!({"title": "x", "status": "active", "turns_used": 2, "max_turns": 20}));
        track.update(&json!({"title": "x", "status": "paused", "turns_used": 2, "max_turns": 20, "paused_reason": "user-paused"}));
        track.update(&json!({"title": "x", "status": "active", "turns_used": 2, "max_turns": 20}));
        assert_eq!(track.state(false), Some(GoalState::Active));
    }
}
