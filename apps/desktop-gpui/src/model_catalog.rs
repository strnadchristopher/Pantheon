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
}

impl Method for ReadModelCatalog {
    const NAME: &'static str = "model.options";
    type Reply = ModelCatalog;
}

#[derive(Deserialize)]
pub struct ModelCatalog {
    pub providers: Vec<ModelProvider>,
}

#[derive(Deserialize)]
pub struct ModelProvider {
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub models: Vec<String>,
    pub unavailable_models: Option<Vec<String>>,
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
    pub fn remaining(&self) -> String {
        format!(
            "{} / {}",
            self.five_hour.remaining(),
            self.weekly.remaining()
        )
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
