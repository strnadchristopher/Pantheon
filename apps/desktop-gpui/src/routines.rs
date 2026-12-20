//! Typed dashboard contract shared by the native workspace and HTTP transport.
use crate::wire::Method;
use serde::{Deserialize, Serialize};

pub const SNAPSHOT_ROUTE: &str = "/api/routines";
pub const ACTION_ROUTE: &str = "/api/routines/action";

#[derive(Serialize)]
pub struct Read {}

impl Method for Read {
    const NAME: &'static str = SNAPSHOT_ROUTE;
    const HTTP_GET: bool = true;
    type Reply = Snapshot;
}

macro_rules! wire_enum {
    ($name:ident { $($value:ident),+ }) => {
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($value),+ }
    };
}

wire_enum!(Source { Cron, Webhook });
wire_enum!(State {
    Active,
    Running,
    Paused,
    Finished,
    Error
});
wire_enum!(Notify {
    Changes,
    Failures,
    Off
});
wire_enum!(Lifetime {
    Ongoing,
    Review,
    Briefing,
    Once
});
wire_enum!(Mode {
    Script,
    Gated,
    Agent,
    Event
});
wire_enum!(Kind {
    Change,
    Decision,
    Briefing,
    Failure
});
wire_enum!(Action {
    Pause,
    Resume,
    Run,
    Keep,
    Notify,
    Lifetime,
    Dismiss,
    Care,
    Budget,
    Undo,
    Edit
});

#[derive(Debug, Default, Deserialize)]
pub struct Snapshot {
    pub routines: Vec<Routine>,
    pub items: Vec<Item>,
    #[serde(default)]
    pub needs_you_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub source: Source,
    pub schedule: String,
    pub schedule_text: Option<String>,
    pub needs_you: Option<Need>,
    pub state: State,
    pub why: Option<String>,
    pub origin_session_id: Option<String>,
    pub last_at: Option<String>,
    pub next_at: Option<String>,
    pub last_result: Option<String>,
    pub review: Option<String>,
    pub notify: Notify,
    pub lifetime: Lifetime,
    pub review_at: Option<String>,
    pub mode: Mode,
    pub history: Vec<Outcome>,
    pub care: Option<Care>,
}

impl Routine {
    pub fn attention(&self) -> bool {
        self.needs_you.is_some()
            || self.state == State::Error
            || self.review.as_ref().is_some_and(|s| !s.trim().is_empty())
    }

    pub fn schedule_label(&self) -> &str {
        self.schedule_text.as_deref().unwrap_or(&self.schedule)
    }

    pub fn state_label(&self) -> &'static str {
        match self.state {
            State::Active => "Scheduled",
            State::Running => "Running",
            State::Paused => "Paused",
            State::Finished => "Finished",
            State::Error => "Failed",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Need {
    pub reason: String,
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NeedEvent {
    pub routine_id: String,
    pub name: String,
    pub reason: String,
    pub needs_you_count: usize,
}

#[derive(Serialize)]
pub struct ReadShared {}

impl Method for ReadShared {
    const NAME: &'static str = "routines.snapshot";
    type Reply = Snapshot;
}

#[derive(Serialize)]
#[serde(transparent)]
pub struct WriteShared(pub Write);

impl Method for WriteShared {
    const NAME: &'static str = "routines.action";
    type Reply = Snapshot;
}

#[derive(Serialize)]
pub struct Presence {
    pub foreground: bool,
}

impl Method for Presence {
    const NAME: &'static str = "client.presence";
    type Reply = serde_json::Value;
}

#[derive(Debug, Deserialize)]
pub struct Outcome {
    pub at: String,
    pub status: String,
    pub summary: Option<String>,
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Care {
    pub enabled: bool,
    pub tokens: Option<u64>,
    pub calls: Option<u64>,
    pub budget: Option<u64>,
    pub status: Option<String>,
    pub detail: Option<String>,
    pub can_undo: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Item {
    pub id: String,
    pub routine_id: String,
    pub title: String,
    pub summary: String,
    pub kind: Kind,
    pub at: String,
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    pub action: Action,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl Method for Write {
    const NAME: &'static str = ACTION_ROUTE;
    const HTTP_POST: bool = true;
    type Reply = Snapshot;
}

impl Write {
    pub fn valid(&self) -> bool {
        if self.id.trim().is_empty() {
            return false;
        }
        match (self.action, self.value.as_deref()) {
            (
                Action::Pause
                | Action::Resume
                | Action::Run
                | Action::Keep
                | Action::Dismiss
                | Action::Undo,
                None,
            ) => true,
            (Action::Notify, Some("changes" | "failures" | "off")) => true,
            (Action::Lifetime, Some("ongoing" | "review" | "briefing")) => true,
            (Action::Care, Some("on" | "off")) => true,
            (Action::Budget, Some(value)) => {
                !value.is_empty()
                    && value.bytes().all(|b| b.is_ascii_digit())
                    && value.parse::<u64>().is_ok()
            }
            (Action::Edit, Some(value)) => {
                !value.trim().is_empty() && !value.contains(['\n', '\r'])
            }
            _ => false,
        }
    }

    pub fn allowed(&self, snapshot: &Snapshot) -> bool {
        if !self.valid() {
            return false;
        }
        if self.action == Action::Dismiss {
            return snapshot.items.iter().any(|item| item.id == self.id);
        }
        let Some(job) = snapshot.routines.iter().find(|job| job.id == self.id) else {
            return false;
        };
        if self.action == Action::Notify {
            return true;
        }
        if job.source == Source::Webhook {
            return false;
        }
        match self.action {
            Action::Pause => matches!(job.state, State::Active | State::Running | State::Error),
            Action::Resume => job.state == State::Paused,
            Action::Run => !matches!(job.state, State::Running | State::Finished),
            Action::Keep => job.review.is_some() || job.lifetime == Lifetime::Review,
            Action::Lifetime => job.lifetime != Lifetime::Once,
            Action::Edit => job.state != State::Finished,
            Action::Care | Action::Budget => job.care.is_some(),
            Action::Undo => job.care.as_ref().is_some_and(|care| care.can_undo),
            Action::Dismiss | Action::Notify => false,
        }
    }
}

/// Dashboard timestamps carry their own offset. Keep it visible when presenting
/// the calendar date and clock time without changing the server's timezone.
pub fn display_time(iso: &str) -> String {
    let Some((date, time)) = iso.split_once(['T', ' ']) else {
        return "Time unavailable".into();
    };
    let (Some(year), Some(month), Some(day), Some(clock)) = (
        date.get(..4),
        date.get(5..7),
        date.get(8..10),
        time.get(..5),
    ) else {
        return "Time unavailable".into();
    };
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Some(month) = month
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| months.get(n))
    else {
        return "Time unavailable".into();
    };
    let zone = if time.ends_with('Z') || time.ends_with("+00:00") {
        "UTC"
    } else {
        time.find(['+', '-'])
            .and_then(|i| time.get(i..))
            .unwrap_or_default()
    };
    format!(
        "{month} {} {year}, {clock} {zone}",
        day.trim_start_matches('0')
    )
    .trim_end()
    .into()
}

pub fn discussion(item: &Item) -> String {
    format!(
        "Help me review this routine update.\n\n{}",
        quote(
            &format!(
                "{}\n{}",
                item.title.chars().take(160).collect::<String>(),
                item.summary.chars().take(720).collect::<String>()
            ),
            900
        )
    )
}

pub fn quote(text: &str, limit: usize) -> String {
    let bounded = text.chars().take(limit).collect::<String>();
    bounded
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json};

    #[test]
    fn snapshot_and_actions_respect_webhooks_once_and_item_ids() {
        let mut s: Snapshot = from_value(json!({
            "routines":[{"id":"job","name":"Daily","source":"webhook","schedule":"Request",
            "state":"active","notify":"changes","lifetime":"once","mode":"event","history":[]}],
            "items":[{"id":"item","routine_id":"job","title":"Changed","summary":"Result","kind":"change","at":"2026-04-03T08:00:00Z"}]
        })).unwrap();
        let action = |action, id: &str, value: Option<&str>| Write {
            action,
            id: id.into(),
            value: value.map(str::to_owned),
        };
        assert!(action(Action::Notify, "job", Some("off")).allowed(&s));
        assert!(!action(Action::Pause, "job", None).allowed(&s));
        assert!(!action(Action::Dismiss, "job", None).allowed(&s));
        assert!(action(Action::Dismiss, "item", None).allowed(&s));
        s.routines[0].source = Source::Cron;
        assert!(action(Action::Pause, "job", None).allowed(&s));
        assert!(!action(Action::Lifetime, "job", Some("review")).allowed(&s));
        assert!(!action(Action::Budget, "job", Some("+50")).valid());
        assert!(action(Action::Budget, "job", Some("0")).valid());
        assert!(from_value::<Snapshot>(json!({"items":[]})).is_err());
    }

    #[test]
    fn update_text_is_quoted_and_bounded_on_character_boundaries() {
        let item = Item {
            id: "1".into(),
            routine_id: "r".into(),
            title: "Résumé".into(),
            summary: format!("First line\n{}", "界".repeat(2000)),
            kind: Kind::Change,
            at: String::new(),
            session_id: None,
        };
        let text = discussion(&item);
        assert!(text.contains("> Résumé\n> First line\n> 界"));
        assert!(text.chars().count() < 950);
        assert_eq!(
            display_time("2026-04-03T08:00:00-05:00"),
            "Apr 3 2026, 08:00 -05:00"
        );
        assert_eq!(display_time("界界界界"), "Time unavailable");
    }
}
