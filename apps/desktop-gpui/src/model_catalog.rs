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
    #[serde(default)]
    pub reasoning_efforts: Vec<crate::wire::Effort>,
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

#[derive(Deserialize)]
pub struct ForkQuotas {
    pub enabled: bool,
    pub accounts: Vec<QuotaAccount>,
}

#[derive(Deserialize)]
pub struct QuotaAccount {
    pub label: String,
    five_hour: QuotaWindow,
    weekly: QuotaWindow,
}

impl QuotaAccount {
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
}

#[derive(Deserialize)]
struct QuotaWindow {
    status: QuotaStatus,
    remaining_pct: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum QuotaStatus {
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

    #[test]
    fn a_window_the_provider_lacks_is_left_out() {
        assert_eq!(account("unsupported", "known").remaining(), "37%");
        assert_eq!(account("known", "known").remaining(), "82% / 37%");
        assert_eq!(account("unknown", "stale").remaining(), "Unknown / Stale");
    }
}
