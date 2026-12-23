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
    Edit,
    Repair,
    Ask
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
    /// The internal name (gateways with `routine_repair` send the plain title as `name`).
    #[serde(default)]
    pub slug: Option<String>,
    /// One plain line under the title: what the routine does.
    #[serde(default)]
    pub about: Option<String>,
    #[serde(default)]
    pub repair: Option<Repair>,
}

impl Routine {
    pub fn attention(&self) -> bool {
        self.needs_you.is_some()
            || (self.state == State::Error && !self.repairing())
            || self.review.as_ref().is_some_and(|s| !s.trim().is_empty())
    }

    /// Pantheon is working on it right now (investigating, or checking a fix).
    pub fn repairing(&self) -> bool {
        self.repair.as_ref().is_some_and(Repair::active)
    }

    /// The internal name, when it differs from the title shown.
    pub fn internal_name(&self) -> Option<&str> {
        self.slug
            .as_deref()
            .filter(|slug| !slug.trim().is_empty() && *slug != self.name)
    }

    pub fn schedule_label(&self) -> &str {
        self.schedule_text.as_deref().unwrap_or(&self.schedule)
    }

    pub fn state_label(&self) -> &'static str {
        if self.repairing() {
            return "Being fixed";
        }
        if self.needs_you.as_ref().is_some_and(Need::is_ask) {
            return "Needs you";
        }
        match self.state {
            State::Active => "Scheduled",
            State::Running => "Running",
            State::Paused => "Paused",
            State::Finished => "Finished",
            State::Error => "Stopped working",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Need {
    pub reason: String,
    pub session_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// An ask: the action in plain words, and what to do.
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    /// Stable key of an ask; `Action::Ask` with this value marks it done.
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub actions: Vec<NeedAction>,
    /// What happens meanwhile ("It keeps checking quietly…").
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

impl Need {
    pub fn is_ask(&self) -> bool {
        self.kind.as_deref() == Some("ask")
    }

    pub fn headline(&self) -> &str {
        self.subject.as_deref().unwrap_or(&self.reason)
    }

    pub fn text(&self) -> Option<&str> {
        self.subject
            .as_ref()
            .map(|_| self.body.as_deref().unwrap_or(&self.reason))
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct NeedAction {
    pub label: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub run: bool,
}

impl NeedAction {
    /// Only web pages open from a button.
    pub fn link(&self) -> Option<&str> {
        self.url
            .as_deref()
            .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
    }
}

#[derive(Debug, Deserialize)]
pub struct Repair {
    pub enabled: bool,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub headline: Option<String>,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub cause: Option<String>,
    #[serde(default)]
    pub changed: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl Repair {
    pub fn active(&self) -> bool {
        matches!(self.status.as_deref(), Some("investigating" | "verifying"))
    }
}

#[derive(Debug, Deserialize)]
pub struct NeedEvent {
    pub routine_id: String,
    pub name: String,
    pub reason: String,
    pub needs_you_count: usize,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
}

impl NeedEvent {
    /// The notification's title and text.
    pub fn notice(&self) -> (&str, &str) {
        (
            self.subject.as_deref().unwrap_or(&self.name),
            self.body.as_deref().unwrap_or(&self.reason),
        )
    }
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

impl Outcome {
    /// The history line's label in plain words.
    pub fn label(&self) -> &str {
        match self.status.as_str() {
            "change" => "Result",
            "briefing" => "Briefing",
            "failure" => "Run stopped",
            "quiet" => "Quiet run",
            "repair_investigating" => "Pantheon looked into it",
            "repair_verifying" => "Pantheon tried a fix",
            "repair_fixed" => "Fixed by Pantheon",
            "repair_needs_you" => "Asked for your help",
            "repair_not_failure" => "Not a problem",
            "repair_waiting" => "Repair postponed",
            "repair_recovered" => "Working again",
            other => other,
        }
    }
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
            (Action::Repair, Some("on" | "off" | "now")) => true,
            (Action::Ask, Some(value)) => !value.trim().is_empty(),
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
            Action::Repair => job.repair.is_some() && job.state != State::Finished,
            Action::Ask => job
                .needs_you
                .as_ref()
                .and_then(|need| need.key.as_deref())
                .is_some_and(|key| Some(key) == self.value.as_deref()),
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

/// How far `iso` is from `now` (epoch seconds), in short words: `5h ago`, `in 2h`, `now`.
/// `None` without a zone: the clock it was read on is unknown.
pub fn relative_time(iso: &str, now: i64) -> Option<String> {
    let seconds = epoch(iso)? - now;
    let span = crate::project_board::age(seconds.abs());
    Some(if span == "now" {
        span
    } else if seconds > 0 {
        format!("in {span}")
    } else {
        format!("{span} ago")
    })
}

fn epoch(iso: &str) -> Option<i64> {
    let (date, time) = iso.split_once(['T', ' '])?;
    let number = |text: &str, range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (
        number(date, 0..4)?,
        number(date, 5..7)?,
        number(date, 8..10)?,
    );
    let (hour, minute) = (number(time, 0..2)?, number(time, 3..5)?);
    let offset = if time.ends_with('Z') {
        0
    } else {
        let at = time.rfind(['+', '-'])?;
        let zone = time.get(at + 1..)?;
        let minutes = number(zone, 0..2)? * 60 + number(zone, 3..5)?;
        if time.get(at..=at)? == "-" {
            -minutes
        } else {
            minutes
        }
    };
    // Days since 1970-01-01, counting years from March so a leap day ends one.
    let (y, m) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 719_469;
    Some(((days * 24 + hour) * 60 + minute - offset) * 60)
}

pub fn discussion(item: &Item) -> String {
    format!(
        "Help me review this job update.\n\n{}",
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
    fn asks_and_repairs_read_plainly_and_gate_their_actions() {
        let s: Snapshot = from_value(json!({
            "routines":[{"id":"guard","name":"Keep the qBittorrent port open","slug":"qbittorrent-windscribe-port-guard",
            "about":"Checks the torrent port every hour.","source":"cron","schedule":"every 60m","state":"active",
            "notify":"changes","lifetime":"ongoing","mode":"script","history":[{"at":"2026-12-21T08:00:00Z",
            "status":"repair_fixed","summary":"Fixed by Pantheon."}],
            "repair":{"enabled":true,"status":"needs_you","headline":"Pantheon needs your help"},
            "needs_you":{"kind":"ask","key":"new-port","subject":"Time for a new qBittorrent port",
            "body":"Get one from Windscribe.","reason":"Get one from Windscribe.",
            "actions":[{"label":"Open Windscribe","url":"https://windscribe.com"},{"label":"Bad","url":"file:///etc"},
            {"label":"Check again","run":true}]}},
            {"id":"bookmarks","name":"Collect X bookmarks","source":"cron","schedule":"every 15m","state":"error",
            "notify":"changes","lifetime":"ongoing","mode":"script","history":[],
            "repair":{"enabled":true,"status":"investigating"}}],
            "items":[]
        }))
        .unwrap();
        let (guard, bookmarks) = (&s.routines[0], &s.routines[1]);
        let need = guard.needs_you.as_ref().unwrap();
        assert!(need.is_ask() && guard.attention());
        assert_eq!(need.headline(), "Time for a new qBittorrent port");
        assert_eq!(need.text(), Some("Get one from Windscribe."));
        assert_eq!(need.actions[0].link(), Some("https://windscribe.com"));
        assert_eq!(need.actions[1].link(), None);
        assert_eq!(guard.state_label(), "Needs you");
        assert_eq!(
            guard.internal_name(),
            Some("qbittorrent-windscribe-port-guard")
        );
        assert_eq!(guard.history[0].label(), "Fixed by Pantheon");
        // Being fixed: not shouting for attention while Pantheon works on it.
        assert!(bookmarks.repairing() && !bookmarks.attention());
        assert_eq!(bookmarks.state_label(), "Being fixed");
        let write = |action, id: &str, value: &str| Write {
            action,
            id: id.into(),
            value: Some(value.into()),
        };
        assert!(write(Action::Ask, "guard", "new-port").allowed(&s));
        assert!(!write(Action::Ask, "guard", "other").allowed(&s));
        assert!(write(Action::Repair, "bookmarks", "now").allowed(&s));
        assert!(!write(Action::Repair, "bookmarks", "maybe").valid());
        // An older gateway: no repair card, no title fields; still reads.
        let old: Snapshot = from_value(
            json!({"routines":[{"id":"r","name":"r","source":"cron","schedule":"x",
            "state":"error","notify":"changes","lifetime":"ongoing","mode":"script","history":[],
            "needs_you":{"reason":"The last run failed."}}],"items":[]}),
        )
        .unwrap();
        assert!(old.routines[0].attention() && !write(Action::Repair, "r", "on").allowed(&old));
        assert_eq!(old.routines[0].needs_you.as_ref().unwrap().text(), None);
    }

    #[test]
    fn times_read_relative_to_now_in_any_zone() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch("2024-02-29T12:30:00+00:00"), Some(1_709_209_800));
        assert_eq!(
            epoch("2024-03-01T00:00:00.123456-05:30"),
            Some(1_709_271_000)
        );
        let now = 1_709_209_800;
        let said = |iso| relative_time(iso, now);
        assert_eq!(said("2024-02-29T14:30:00Z").as_deref(), Some("in 2h"));
        assert_eq!(said("2024-02-29T06:30:00-01:00").as_deref(), Some("5h ago"));
        assert_eq!(said("2024-02-29T12:30:20Z").as_deref(), Some("now"));
        assert_eq!(said("2024-02-29T12:30:00"), None, "no zone");
        assert_eq!(said("界界界界"), None);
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
