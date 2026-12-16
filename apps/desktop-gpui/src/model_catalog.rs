use crate::wire::Method;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelChoice {
    pub model: String,
    pub provider: String,
}

#[derive(Serialize)]
pub struct ReadModelCatalog {
    pub explicit_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
}

impl Method for ReadModelCatalog {
    const NAME: &'static str = "model.options";
    type Reply = ModelCatalog;
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelCatalog {
    pub providers: Vec<ModelProvider>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub not_modified: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelProvider {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub models: Vec<String>,
    pub unavailable_models: Option<Vec<String>>,
    #[serde(default)]
    pub capabilities: std::collections::BTreeMap<String, ModelCapabilities>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelCapabilities {
    #[serde(default = "reasoning_enabled")]
    pub reasoning: bool,
    #[serde(default = "full_ladder", deserialize_with = "optional_levels")]
    pub reasoning_efforts: Vec<crate::wire::Effort>,
}
// model.options: omitted or null means the full ladder, [] means no controls.
fn full_ladder() -> Vec<crate::wire::Effort> {
    use crate::wire::Effort::*;
    vec![Minimal, Low, Medium, High, Xhigh, Max]
}
fn optional_levels<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<crate::wire::Effort>, D::Error> {
    let mut levels = Vec::new();
    let Some(names) = Option::<Vec<String>>::deserialize(d)? else {
        return Ok(full_ladder());
    };
    for name in names {
        if let Ok(level) = serde_json::from_value(serde_json::Value::String(name))
            && !levels.contains(&level)
        {
            levels.push(level);
        }
    }
    Ok(levels)
}
fn reasoning_enabled() -> bool {
    true
}

#[derive(Serialize)]
pub struct ReadForkQuotas {}

impl Method for ReadForkQuotas {
    const NAME: &'static str = "fork.subscriptions";
    type Reply = ForkQuotas;
}

#[derive(Clone, Debug, Deserialize)]
pub struct ForkQuotas {
    pub enabled: bool,
    pub accounts: Vec<QuotaAccount>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct QuotaAccount {
    /// The account's stable id. For Claude seats it is the provider slug
    /// (`claude-max`, `claude-1`, `claude-2`); routing matches on it, never on the label.
    #[serde(default)]
    pub id: String,
    pub label: String,
    pub five_hour: QuotaWindow,
    pub weekly: QuotaWindow,
}

/// What a subscription can still spend, as far as fresh readings tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Headroom {
    /// Every window the provider has was read recently: the smallest remaining percent.
    Fresh(f64),
    /// A recent reading says a window is used up.
    Exhausted,
    /// Missing, stale or unreadable: no basis for comparing.
    Unknown,
}

impl QuotaAccount {
    /// Min remaining across the windows the provider supports. Stale or
    /// unknown readings never count as fresh; a fresh spent window wins.
    pub fn headroom(&self) -> Headroom {
        let windows: Vec<&QuotaWindow> = [&self.five_hour, &self.weekly]
            .into_iter()
            .filter(|window| !matches!(window.status, QuotaStatus::Unsupported))
            .collect();
        let known = |window: &&QuotaWindow| {
            matches!(window.status, QuotaStatus::Known)
                .then_some(window.remaining_pct)
                .flatten()
                .filter(|pct| pct.is_finite())
        };
        if windows
            .iter()
            .filter_map(known)
            .any(|remaining| remaining <= 0.)
        {
            return Headroom::Exhausted;
        }
        if windows.is_empty() || windows.iter().any(|window| known(window).is_none()) {
            return Headroom::Unknown;
        }
        Headroom::Fresh(
            windows
                .iter()
                .filter_map(known)
                .fold(f64::INFINITY, f64::min),
        )
    }

    /// False when neither window carries a number (all Unknown/Unsupported).
    pub fn has_data(&self) -> bool {
        self.five_hour.has_data() || self.weekly.has_data()
    }
    /// A window the provider does not have (OpenAI has no 5h limit) is left out, not shown as a dash.
    pub fn remaining(&self) -> String {
        [&self.five_hour, &self.weekly]
            .into_iter()
            .filter(|window| !matches!(window.status, QuotaStatus::Unsupported))
            .map(QuotaWindow::remaining)
            .collect::<Vec<_>>()
            .join(" / ")
    }

    /// The chip's tooltip: says the numbers are what is *left*, per window.
    pub fn describe(&self) -> String {
        [
            ("in the 5-hour window", "5-hour window", &self.five_hour),
            ("this week", "Weekly", &self.weekly),
        ]
        .into_iter()
        .filter(|(_, _, window)| !matches!(window.status, QuotaStatus::Unsupported))
        .map(
            |(when, name, window)| match (window.status, window.remaining_pct) {
                (QuotaStatus::Known, Some(_)) => format!("{} left {when}", window.remaining()),
                _ => format!("{name}: {}", window.remaining().to_lowercase()),
            },
        )
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct QuotaWindow {
    pub status: QuotaStatus,
    #[serde(default)]
    pub remaining_pct: Option<f64>,
    /// Epoch seconds; older gateways and unknown windows leave it out.
    #[serde(default)]
    pub resets_at: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaStatus {
    Known,
    Unknown,
    Stale,
    Unsupported,
}

impl QuotaWindow {
    fn has_data(&self) -> bool {
        matches!(self.status, QuotaStatus::Known | QuotaStatus::Stale)
            && self.remaining_pct.is_some()
    }
    fn remaining(&self) -> String {
        match self.status {
            QuotaStatus::Known => self.remaining_pct.map_or_else(
                || "Unknown".into(),
                |remaining| format!("{}%", remaining.round()),
            ),
            QuotaStatus::Unknown => "Unknown".into(),
            QuotaStatus::Stale => "Stale".into(),
            QuotaStatus::Unsupported => "—".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(five_hour: &str, weekly: &str) -> QuotaAccount {
        serde_json::from_value(serde_json::json!({
            "label": "Fixture",
            "five_hour": {"status": five_hour, "remaining_pct": 82.0},
            "weekly": {"status": weekly, "remaining_pct": 37.0},
        }))
        .unwrap()
    }

    fn seat(id: &str, five_hour: (&str, Option<f64>), weekly: (&str, Option<f64>)) -> QuotaAccount {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "label": "Same label",
            "five_hour": {"status": five_hour.0, "remaining_pct": five_hour.1},
            "weekly": {"status": weekly.0, "remaining_pct": weekly.1},
        }))
        .unwrap()
    }

    #[test]
    fn headroom_is_the_smallest_fresh_window_and_never_trusts_stale_readings() {
        let fresh = seat("claude-1", ("known", Some(80.)), ("known", Some(30.)));
        assert_eq!(fresh.headroom(), Headroom::Fresh(30.));
        let one_window = seat("claude-1", ("unsupported", None), ("known", Some(55.)));
        assert_eq!(one_window.headroom(), Headroom::Fresh(55.));
        let stale = seat("claude-1", ("known", Some(80.)), ("stale", Some(90.)));
        assert_eq!(stale.headroom(), Headroom::Unknown);
        let spent = seat("claude-1", ("known", Some(0.)), ("stale", Some(90.)));
        assert_eq!(spent.headroom(), Headroom::Exhausted);
        let unread = seat("claude-1", ("unknown", None), ("unknown", None));
        assert_eq!(unread.headroom(), Headroom::Unknown);
        let none = seat("claude-1", ("unsupported", None), ("unsupported", None));
        assert_eq!(none.headroom(), Headroom::Unknown);
    }

    #[test]
    fn describe_says_the_percentages_are_what_is_left() {
        let both = seat("claude-1", ("known", Some(73.)), ("known", Some(41.)));
        assert_eq!(
            both.describe(),
            "73% left in the 5-hour window · 41% left this week"
        );
        let weekly_only = seat("codex", ("unsupported", None), ("stale", Some(90.)));
        assert_eq!(weekly_only.describe(), "Weekly: stale");
    }

    #[test]
    fn accounts_without_an_id_still_parse() {
        assert_eq!(account("known", "known").id, "");
    }

    #[test]
    fn resets_at_is_read_when_present_and_optional_when_missing() {
        let account: QuotaAccount = serde_json::from_value(serde_json::json!({
            "label": "Claude Max",
            "five_hour": {"status": "known", "remaining_pct": 62.0, "resets_at": 1765550400.5},
            "weekly": {"status": "known", "remaining_pct": 41},
        }))
        .unwrap();
        assert_eq!(account.five_hour.resets_at, Some(1765550400.5));
        assert_eq!(account.weekly.resets_at, None);
        assert_eq!(account.weekly.remaining_pct, Some(41.));
        let unknown: QuotaWindow =
            serde_json::from_value(serde_json::json!({"status": "unknown"})).unwrap();
        assert_eq!(unknown.status, QuotaStatus::Unknown);
        assert_eq!((unknown.remaining_pct, unknown.resets_at), (None, None));
    }

    #[test]
    fn a_window_the_provider_lacks_is_left_out() {
        assert_eq!(account("unsupported", "known").remaining(), "37%");
        assert_eq!(account("known", "known").remaining(), "82% / 37%");
        assert_eq!(account("unknown", "stale").remaining(), "Unknown / Stale");
    }
}
