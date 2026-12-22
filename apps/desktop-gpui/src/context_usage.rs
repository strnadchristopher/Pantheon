//! A chat's context-window use, as the gateway measures it.
//!
//! Two producers: `session.context_breakdown` and the `usage` block of `message.complete`.
//! A missing window size or reading stays unknown; nothing is filled in.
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
pub struct Breakdown {
    pub context_max: u64,
    pub context_used: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub used: u64,
    /// 0: the model's window size is unknown.
    pub max: u64,
}

impl Reading {
    pub fn from_breakdown(breakdown: Breakdown) -> Self {
        Self {
            used: breakdown.context_used,
            max: breakdown.context_max,
        }
    }

    /// The `usage` block of a settled turn (`context_usage_fields`): empty until the gateway has
    /// both a reading and a window size, and then nothing is shown from it.
    pub fn from_usage(usage: &Value) -> Option<Self> {
        Some(Self {
            used: usage["context_used"].as_u64()?,
            max: usage["context_max"].as_u64()?,
        })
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

    /// Used / total tokens.
    pub fn amount(&self) -> String {
        match (self.used, self.max) {
            (0, 0) => "—".into(),
            (used, 0) => format!("{} / —", thousands(used)),
            (used, max) => format!("{} / {}", thousands(used), thousands(max)),
        }
    }
}

fn thousands(value: u64) -> String {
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
        assert_eq!(Reading::from_usage(&json!({})), None);
        assert_eq!(Reading::from_usage(&json!({"context_used": 10})), None);
        let empty = Reading { used: 0, max: 0 };
        assert_eq!(
            (empty.percent(), empty.chip().as_str()),
            (None, "Context —")
        );
        assert_eq!(empty.amount(), "—");
        assert_eq!(
            Reading {
                used: 1200,
                ..empty
            }
            .amount(),
            "1,200 / —"
        );
    }

    #[test]
    fn a_breakdown_reads_as_used_over_total() {
        let breakdown: Breakdown = serde_json::from_value(json!({
            "categories": [{"id": "conversation", "label": "Conversation", "tokens": 9000}],
            "context_max": 200000, "context_used": 12500, "context_source": "local_estimate"}))
        .unwrap();
        let reading = Reading::from_breakdown(breakdown);
        assert_eq!(reading.chip(), "Context 6%");
        assert_eq!(reading.amount(), "12,500 / 200,000");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
