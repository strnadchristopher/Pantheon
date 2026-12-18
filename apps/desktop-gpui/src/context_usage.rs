//! A chat's context-window use, as the gateway measures it.
//!
//! Two producers: `session.context_breakdown` (used/max, its source, and an estimated split by
//! category) and the `usage` block of `message.complete` (used/max and source only). Neither is a
//! subscription quota. A missing window size or reading stays unknown; nothing is filled in.
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize)]
pub struct ReadContext {
    pub session_id: String,
}
impl Method for ReadContext {
    const NAME: &'static str = "session.context_breakdown";
    type Reply = Breakdown;
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Category {
    pub id: String,
    pub label: String,
    pub tokens: u64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Breakdown {
    pub categories: Vec<Category>,
    pub context_max: u64,
    pub context_used: u64,
    pub estimated_total: u64,
    pub context_source: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The provider's own token count for the last request.
    Provider,
    /// The provider's count plus an estimate of what was added since.
    ProviderPlusEstimate,
    /// Hermes's estimate; the provider has not reported yet.
    Estimate,
    Unknown,
}

impl Source {
    pub fn parse(value: &str) -> Self {
        match value {
            "provider_usage" => Self::Provider,
            "provider_usage_plus_estimate" => Self::ProviderPlusEstimate,
            "local_estimate" => Self::Estimate,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Provider => "Measured by the provider",
            Self::ProviderPlusEstimate => "Provider measurement plus an estimate of newer messages",
            Self::Estimate => "Estimated by Hermes; the provider hasn't reported yet",
            Self::Unknown => "Source not reported",
        }
    }
}

/// What the view shows. `categories` is empty when only a turn's usage was seen.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub used: u64,
    /// 0: the model's window size is unknown.
    pub max: u64,
    pub source: Source,
    pub categories: Vec<Category>,
    pub model: String,
}

pub const WHAT: &str = "What the model reads on every turn of this chat: its instructions, tool \
definitions, skills, memory and the conversation so far.";
pub const COMPACTION: &str = "Compacting keeps the system prompt, the start of this chat and its most \
recent messages as they are, and replaces the turns in between with a written summary. Details from \
those turns remain only as far as the summary keeps them.";
pub const NEW_CHAT: &str = "A new chat starts with the same instructions, tools, skills and memory, and \
none of this conversation.";
pub const NOT_QUOTA: &str = "This is this chat's context window, not your plan's usage quota.";

impl Reading {
    pub fn from_breakdown(breakdown: Breakdown) -> Self {
        Self {
            used: breakdown.context_used,
            max: breakdown.context_max,
            source: Source::parse(&breakdown.context_source),
            categories: breakdown.categories,
            model: breakdown.model,
        }
    }

    /// The `usage` block of a settled turn (`context_usage_fields`): empty until the gateway has
    /// both a reading and a window size, and then nothing is shown from it.
    pub fn from_usage(usage: &Value) -> Option<Self> {
        let used = usage["context_used"].as_u64()?;
        let max = usage["context_max"].as_u64()?;
        Some(Self {
            used,
            max,
            source: Source::parse(usage["context_source"].as_str().unwrap_or_default()),
            categories: Vec::new(),
            model: usage["model"].as_str().unwrap_or_default().to_owned(),
        })
    }

    /// A newer turn's figures, keeping the last split (which the view marks as older).
    pub fn with_turn(&self, turn: Self) -> Self {
        Self {
            categories: self.categories.clone(),
            model: if turn.model.is_empty() {
                self.model.clone()
            } else {
                turn.model
            },
            ..turn
        }
    }

    pub fn percent(&self) -> Option<u64> {
        (self.max > 0).then(|| (self.used.min(self.max) * 100 + self.max / 2) / self.max)
    }

    /// The status-bar chip.
    pub fn chip(&self) -> String {
        match self.percent() {
            Some(percent) => format!("Context {percent}%"),
            None => "Context —".into(),
        }
    }

    pub fn amount(&self) -> String {
        match (self.used, self.max) {
            (0, 0) => "No reading yet".into(),
            (used, 0) => format!("{} tokens · window size unknown", thousands(used)),
            (used, max) => format!("{} of {} tokens", thousands(used), thousands(max)),
        }
    }

    /// Category rows with their share of the estimated split, largest first.
    pub fn split(&self) -> Vec<(String, u64, u64)> {
        let total: u64 = self.categories.iter().map(|c| c.tokens).sum();
        let mut rows: Vec<_> = self
            .categories
            .iter()
            .filter(|c| c.tokens > 0)
            .map(|c| {
                let label = if c.label.is_empty() {
                    c.id.replace('_', " ")
                } else {
                    c.label.clone()
                };
                (
                    label,
                    c.tokens,
                    if total == 0 {
                        0
                    } else {
                        (c.tokens * 100 + total / 2) / total
                    },
                )
            })
            .collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1));
        rows
    }
}

pub fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_values_stay_unknown() {
        assert_eq!(
            Reading::from_usage(&json!({})),
            None,
            "no reading, nothing shown"
        );
        assert_eq!(Reading::from_usage(&json!({"context_used": 10})), None);
        let breakdown: Breakdown = serde_json::from_value(json!({
            "categories": [], "context_max": 0, "context_percent": 0, "context_used": 0,
            "estimated_total": 0, "context_estimated": false, "context_source": "provider_usage", "model": ""}))
        .unwrap();
        let reading = Reading::from_breakdown(breakdown);
        assert_eq!(
            (reading.percent(), reading.chip().as_str()),
            (None, "Context —")
        );
        assert_eq!(reading.amount(), "No reading yet");
        let sized = Reading {
            used: 1200,
            ..reading.clone()
        };
        assert_eq!(sized.amount(), "1,200 tokens · window size unknown");
        assert_eq!(Source::parse("something_new"), Source::Unknown);
    }

    #[test]
    fn a_breakdown_reports_measured_and_estimated_parts_apart() {
        let breakdown: Breakdown = serde_json::from_value(json!({
            "categories": [
                {"id": "system_prompt", "label": "System prompt", "tokens": 3000, "color": "x"},
                {"id": "conversation", "label": "Conversation", "tokens": 9000},
                {"id": "mcp", "label": "", "tokens": 0}],
            "context_max": 200000, "context_percent": 6, "context_used": 12500,
            "estimated_total": 12000, "context_estimated": true, "context_source": "local_estimate",
            "model": "mock-model", "prompt_cache": null}))
        .unwrap();
        let reading = Reading::from_breakdown(breakdown);
        assert_eq!(reading.chip(), "Context 6%");
        assert_eq!(reading.amount(), "12,500 of 200,000 tokens");
        assert_eq!(reading.source, Source::Estimate);
        assert_eq!(
            reading.split(),
            [
                ("Conversation".to_owned(), 9000, 75),
                ("System prompt".to_owned(), 3000, 25)
            ]
        );

        let turn = Reading::from_usage(&json!({"context_used": 150000, "context_max": 200000,
            "context_percent": 75, "context_source": "provider_usage", "context_estimated": false}))
        .unwrap();
        let merged = reading.with_turn(turn);
        assert_eq!(
            (merged.chip().as_str(), merged.source),
            ("Context 75%", Source::Provider)
        );
        assert_eq!(
            merged.categories.len(),
            3,
            "the older split is kept and marked older by the view"
        );
        assert_eq!(merged.model, "mock-model");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
