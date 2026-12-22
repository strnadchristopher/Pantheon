//! The context popup's quota rows: one per `fork.subscriptions` window, worded like
//! Archie's Waybar usage card.
use crate::model_catalog::{QuotaAccount, QuotaStatus, QuotaWindow};

/// Each window warns near its limit (Waybar's `level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// "Claude Max · 5h"
    pub label: String,
    /// "62% left", or "Unknown" when there is no figure.
    pub value: String,
    /// "Resets in 2h 14m", "Stale", or nothing.
    pub note: String,
    pub level: Level,
}

fn level(remaining_pct: f64) -> Level {
    if remaining_pct <= 5. {
        Level::Critical
    } else if remaining_pct <= 20. {
        Level::Warning
    } else {
        Level::Normal
    }
}

/// Same wording as the quota plugin's `humanize_reset` and the Waybar card:
/// "Resets in 2d 3h" / "Resets in 2h 14m" / "Resets in 12m".
fn reset_text(resets_at: f64, now: f64) -> String {
    if !resets_at.is_finite() || resets_at <= now {
        return "Reset due".into();
    }
    let left = (resets_at - now) as i64;
    let (d, h, m) = (left / 86400, left % 86400 / 3600, left % 3600 / 60);
    let text = match (d, h, m) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    };
    format!("Resets in {text}")
}

/// `None` for a window the provider does not have (OpenAI's 5h).
fn window_row(account: &str, caption: &str, window: &QuotaWindow, now: f64) -> Option<Row> {
    if window.status == QuotaStatus::Unsupported {
        return None;
    }
    let known = window
        .remaining_pct
        .filter(|pct| pct.is_finite() && window.status != QuotaStatus::Unknown);
    let stale = window.status == QuotaStatus::Stale;
    Some(Row {
        label: format!("{account} · {caption}"),
        value: known.map_or("Unknown".into(), |pct| {
            format!("{}% left", pct.clamp(0., 100.).round())
        }),
        note: if stale {
            "Stale".into()
        } else {
            window
                .resets_at
                .filter(|at| at.is_finite())
                .map(|at| reset_text(at, now))
                .unwrap_or_default()
        },
        level: known.filter(|_| !stale).map_or(Level::Normal, level),
    })
}

/// Every account's 5-hour then weekly window; `now` is epoch seconds.
pub fn rows(accounts: &[QuotaAccount], now: f64) -> Vec<Row> {
    accounts
        .iter()
        .flat_map(|account| {
            [("5h", &account.five_hour), ("Week", &account.weekly)]
                .into_iter()
                .filter_map(|(caption, window)| window_row(&account.label, caption, window, now))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_765_540_000.;

    fn row(label: &str, value: &str, note: &str, level: Level) -> Row {
        Row {
            label: label.into(),
            value: value.into(),
            note: note.into(),
            level,
        }
    }

    #[test]
    fn reset_text_matches_the_waybar_card() {
        let at = |seconds: f64| reset_text(NOW + seconds, NOW);
        assert_eq!(at(2. * 86400. + 3. * 3600. + 59.), "Resets in 2d 3h");
        assert_eq!(at(2. * 3600. + 14. * 60. + 30.), "Resets in 2h 14m");
        assert_eq!(at(12. * 60. + 5.), "Resets in 12m");
        assert_eq!(at(20.), "Resets in under a minute");
        assert_eq!(at(-90.), "Reset due");
        assert_eq!(reset_text(f64::NAN, NOW), "Reset due");
    }

    #[test]
    fn each_window_is_one_row_and_never_invents_a_percent() {
        let accounts: Vec<QuotaAccount> = serde_json::from_value(serde_json::json!([
            {"label": "OpenAI",
             "five_hour": {"status": "unsupported"},
             "weekly": {"status": "known", "remaining_pct": 14, "resets_at": NOW + 3. * 86400.}},
            {"label": "Claude Max",
             "five_hour": {"status": "known", "remaining_pct": 62.4,
                           "resets_at": NOW + 2. * 3600. + 14. * 60.},
             "weekly": {"status": "known"}},
            {"label": "Spare",
             "five_hour": {"status": "stale", "remaining_pct": 3, "resets_at": NOW - 60.},
             "weekly": {"status": "unknown"}},
        ]))
        .unwrap();
        assert_eq!(
            rows(&accounts, NOW),
            [
                row(
                    "OpenAI · Week",
                    "14% left",
                    "Resets in 3d 0h",
                    Level::Warning
                ),
                row(
                    "Claude Max · 5h",
                    "62% left",
                    "Resets in 2h 14m",
                    Level::Normal
                ),
                row("Claude Max · Week", "Unknown", "", Level::Normal),
                row("Spare · 5h", "3% left", "Stale", Level::Normal),
                row("Spare · Week", "Unknown", "", Level::Normal),
            ]
        );
        assert_eq!(level(5.), Level::Critical);
    }
}
