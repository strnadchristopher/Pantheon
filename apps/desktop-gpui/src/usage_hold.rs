//! A chat stopped by a spent subscription, as this window shows it (`docs/usage-hold-contract.md`).
//! The gateway owns every decision. Nothing here waits, retries a turn or continues one.
use crate::{
    drafts::{Kept, Settled},
    model_routing::is_subscription,
};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

pub const FEATURE: &str = "usage_hold";
pub const DISMISS: &str = "dismiss";

#[derive(Clone, Debug, Deserialize)]
pub struct UsageHold {
    pub hold_id: String,
    pub revision: u64,
    pub state: String,
    #[serde(default)]
    pub sentence: String,
    pub exhausted: Seat,
    #[serde(default)]
    pub resets_at: Option<f64>,
    #[serde(default)]
    pub options: Vec<HoldOption>,
    #[serde(default)]
    pub selection: Option<Seat>,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub resolution: Option<Resolution>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Seat {
    pub label: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HoldOption {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub model_label: Option<String>,
    #[serde(default)]
    pub remaining_pct: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Resolution {
    pub outcome: String,
    pub resolved_at: f64,
    #[serde(default)]
    pub route: Option<String>,
    #[serde(default)]
    pub model_label: Option<String>,
    #[serde(default)]
    pub continued_session_id: Option<String>,
}

impl UsageHold {
    /// Messages wait while this is true. A state this build does not know holds nothing.
    pub fn open(&self) -> bool {
        matches!(self.state.as_str(), "offered" | "waiting" | "switching")
    }

    /// `OpenAI · 6.3 Astra` when the model changes too, else just `Claude 1`.
    pub fn option_label(&self, option: &HoldOption) -> String {
        match &option.model_label {
            Some(model) if option.model != self.exhausted.model => {
                format!("{} \u{b7} {model}", option.label)
            }
            _ => option.label.clone(),
        }
    }

    pub fn progress(&self) -> String {
        let to = self
            .selection
            .as_ref()
            .map_or("another subscription", |seat| seat.label.as_str());
        let step = match self.phase.as_deref() {
            Some("compacting") => ", compacting the chat",
            Some("starting") => ", picking the work back up",
            Some("new_chat") => ", opening a new chat",
            _ => "",
        };
        format!("Switching to {to}{step}\u{2026}")
    }

    /// The chat the work moved to, until a person writes here again.
    pub fn moved_to(&self, last_typed: Option<f64>) -> Option<(&str, &Resolution)> {
        let resolution = self.resolution.as_ref()?;
        let id = self.continued_in()?;
        last_typed
            .is_none_or(|at| at <= resolution.resolved_at)
            .then_some((id, resolution))
    }

    /// The new chat the work continued in, when it could not go on here.
    pub fn continued_in(&self) -> Option<&str> {
        let resolution = self.resolution.as_ref()?;
        (self.state == "resolved" && resolution.outcome == "continued_in_new_chat")
            .then_some(resolution.continued_session_id.as_deref())
            .flatten()
    }
}

/// What becomes of the messages that waited. Only a known end on a subscription sends them.
pub fn settled(hold: Option<&UsageHold>) -> Settled {
    let Some(end) = hold
        .filter(|hold| hold.state == "resolved")
        .and_then(|hold| hold.resolution.as_ref())
    else {
        return Settled::Keep(Kept::Unknown);
    };
    if end
        .route
        .as_deref()
        .is_some_and(|route| !is_subscription(route))
    {
        return Settled::Keep(Kept::Paid);
    }
    match (end.outcome.as_str(), &end.continued_session_id) {
        ("continued" | "superseded", _) => Settled::Send,
        ("continued_in_new_chat", Some(id)) => Settled::Move(id.clone()),
        ("dismissed", _) => Settled::Keep(Kept::Spent),
        _ => Settled::Keep(Kept::Unknown),
    }
}

/// Usage left, never a guess.
pub fn remaining(option: &HoldOption) -> String {
    option.remaining_pct.map_or_else(
        || "unknown".into(),
        |left| format!("{}% left", left.clamp(0., 100.).floor()),
    )
}

/// One press. Every send of it carries the same id, so the gateway counts it once.
#[derive(Clone, Debug, PartialEq)]
pub struct Tap {
    pub hold_id: String,
    pub option_id: String,
    pub expected_state: String,
    pub request_id: String,
}

/// One chat's hold and this window's unanswered press on it.
#[derive(Debug, Default)]
pub struct Held {
    hold: Option<UsageHold>,
    revision: u64,
    tap: Option<Tap>,
    pub sending: bool,
    pub error: Option<&'static str>,
    asked: bool,
    /// The read of how a hold ended is on its way.
    pub reading: bool,
    /// The login is being read before a waiting message goes out.
    pub login: bool,
}

impl Held {
    pub fn hold(&self) -> Option<&UsageHold> {
        self.hold.as_ref()
    }

    pub fn open(&self) -> Option<&UsageHold> {
        self.hold().filter(|hold| hold.open())
    }

    pub fn chosen(&self) -> Option<&str> {
        self.tap
            .as_ref()
            .filter(|_| self.sending)
            .map(|tap| tap.option_id.as_str())
    }

    /// Take `hold` unless something newer is already shown.
    pub fn apply(&mut self, hold: UsageHold) {
        if hold.revision <= self.revision && self.hold.is_some() || hold.revision < self.revision {
            return;
        }
        if self
            .tap
            .as_ref()
            .is_some_and(|tap| tap.hold_id != hold.hold_id || tap.expected_state != hold.state)
        {
            self.tap = None;
            self.sending = false;
        }
        self.error = None;
        self.revision = hold.revision;
        self.hold = Some(hold);
    }

    pub fn apply_value(&mut self, hold: &Value) {
        if let Ok(hold) = serde_json::from_value(hold.clone()) {
            self.apply(hold);
        }
    }

    /// `session.resume` said what is open now: null drops a card, and how it ended is asked for.
    pub fn resumed(&mut self, hold: &Value) {
        if !hold.is_null() {
            self.apply_value(hold);
        } else if self.open().is_some() {
            self.hold = None;
            self.tap = None;
            self.sending = false;
            self.asked = false;
        }
    }

    /// Whether to read the latest hold: once per opened chat, and after a card went away unseen.
    pub fn ask(&mut self) -> bool {
        self.hold.is_none() && !std::mem::replace(&mut self.asked, true)
    }

    /// The read got no answer: ask again.
    pub fn unread(&mut self) {
        self.reading = false;
        self.asked = false;
    }

    pub fn disconnected(&mut self) {
        self.sending = false;
        self.login = false;
        if self.reading {
            self.unread();
        }
    }

    /// The press to send: the same one again while its answer is unknown.
    pub fn press(&mut self, option_id: &str) -> Option<Tap> {
        if self.sending {
            return None;
        }
        let hold = self.open().filter(|hold| hold.state != "switching")?;
        let same = self.tap.as_ref().filter(|tap| {
            tap.hold_id == hold.hold_id
                && tap.option_id == option_id
                && tap.expected_state == hold.state
        });
        let tap = same.cloned().unwrap_or_else(|| Tap {
            hold_id: hold.hold_id.clone(),
            option_id: option_id.into(),
            expected_state: hold.state.clone(),
            request_id: Uuid::new_v4().to_string(),
        });
        self.tap = Some(tap.clone());
        self.error = None;
        Some(tap)
    }

    /// A press the last connection never answered, to send again on this one.
    pub fn unanswered(&self) -> Option<String> {
        self.tap
            .as_ref()
            .filter(|_| !self.sending)
            .map(|tap| tap.option_id.clone())
    }

    /// The gateway answered `request_id`. False: not this window's current press.
    pub fn answered(&mut self, request_id: &str, confirmed: bool) -> bool {
        if self
            .tap
            .as_ref()
            .is_none_or(|tap| tap.request_id != request_id)
        {
            return false;
        }
        self.sending = false;
        if confirmed {
            self.tap = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hold(id: &str, revision: u64, state: &str) -> Value {
        json!({"hold_id": id, "revision": revision, "state": state, "sentence": "Claude Max ran out of usage.",
            "exhausted": {"route": "claude-max", "label": "Claude Max", "model": "opus"},
            "options": [
                {"id": "a", "kind": "switch", "label": "Claude 1", "model": "opus", "model_label": "Opus 5.6",
                 "remaining_pct": 64.9},
                {"id": "b", "kind": "switch", "label": "OpenAI", "model": "astra", "model_label": "6.3 Astra",
                 "remaining_pct": null},
                {"id": "wait", "kind": "wait", "label": "Wait for reset", "resets_at": null}],
            "a_later_field": true})
    }

    #[test]
    fn options_read_plainly() {
        let shown: UsageHold = serde_json::from_value(hold("h", 1, "offered")).unwrap();
        assert_eq!(shown.option_label(&shown.options[0]), "Claude 1");
        assert_eq!(remaining(&shown.options[0]), "64% left");
        assert_eq!(
            shown.option_label(&shown.options[1]),
            "OpenAI \u{b7} 6.3 Astra"
        );
        assert_eq!(remaining(&shown.options[1]), "unknown");
    }

    #[test]
    fn another_clients_choice_clears_the_card_and_an_older_state_never_returns() {
        let mut held = Held::default();
        held.apply_value(&hold("h", 2, "offered"));
        assert!(held.open().is_some());
        held.apply_value(&hold("h", 4, "resolved"));
        assert!(held.open().is_none());
        held.apply_value(&hold("h", 3, "switching"));
        assert!(held.open().is_none());
        held.apply_value(&hold("next", 5, "offered"));
        assert!(held.open().is_some());
        held.apply_value(&hold("next", 6, "a state from later"));
        assert!(held.open().is_none());
    }

    #[test]
    fn an_unanswered_press_keeps_its_id_and_a_changed_hold_forgets_it() {
        let mut held = Held::default();
        held.apply_value(&hold("h", 1, "offered"));
        let first = held.press("a").unwrap();
        held.sending = true;
        assert!(held.press("b").is_none());
        held.disconnected();
        assert_eq!(held.unanswered().as_deref(), Some("a"));
        assert_eq!(held.press("a").unwrap(), first);
        assert_ne!(held.press("b").unwrap().request_id, first.request_id);
        held.apply_value(&hold("h", 2, "waiting"));
        assert!(held.unanswered().is_none());
        assert_eq!(held.press("a").unwrap().expected_state, "waiting");
    }

    #[test]
    fn resume_without_a_hold_drops_the_card_and_asks_how_it_ended() {
        let mut held = Held::default();
        assert!(held.ask());
        assert!(!held.ask());
        held.resumed(&hold("h", 1, "waiting"));
        held.resumed(&Value::Null);
        assert!(held.open().is_none());
        assert!(held.ask());
        held.reading = true;
        held.disconnected();
        assert!(!held.reading && held.ask());
    }

    #[test]
    fn the_moved_chat_is_linked_until_someone_types_here() {
        let mut value = hold("h", 3, "resolved");
        value["resolution"] = json!({"outcome": "continued_in_new_chat", "resolved_by": "choice",
            "resolved_at": 100.0, "continued_session_id": "new"});
        let moved: UsageHold = serde_json::from_value(value).unwrap();
        assert_eq!(moved.moved_to(Some(90.)).unwrap().0, "new");
        assert!(moved.moved_to(Some(101.)).is_none());
        assert_eq!(settled(Some(&moved)), Settled::Move("new".into()));
    }

    #[test]
    fn waiting_messages_leave_only_after_a_known_end_on_a_subscription() {
        let end = |outcome: &str, route: Option<&str>| {
            let mut value = hold("h", 3, "resolved");
            value["resolution"] = json!({"outcome": outcome, "resolved_at": 1.0, "route": route});
            settled(Some(&serde_json::from_value(value).unwrap()))
        };
        assert_eq!(end("continued", Some("claude-1")), Settled::Send);
        assert_eq!(end("superseded", None), Settled::Send);
        assert_eq!(
            end("continued", Some("fork-deepseek")),
            Settled::Keep(Kept::Paid)
        );
        assert_eq!(end("dismissed", None), Settled::Keep(Kept::Spent));
        assert_eq!(end("a later outcome", None), Settled::Keep(Kept::Unknown));
        assert_eq!(
            end("continued_in_new_chat", None),
            Settled::Keep(Kept::Unknown)
        );
        assert_eq!(settled(None), Settled::Keep(Kept::Unknown));
    }
}
