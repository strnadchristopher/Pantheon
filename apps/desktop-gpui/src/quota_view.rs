//! The context popup's Provider Usage: each `fork.subscriptions` account's 5h and weekly
//! rings, worded like Archie's Waybar usage card. Every figure is the share *left*.
use crate::model_catalog::{QuotaAccount, QuotaStatus, QuotaWindow};

/// Each window warns near its limit (Waybar's `level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gauge {
    /// "5h" or "Week"
    pub caption: &'static str,
    /// Share left (0..=1); `None` draws only the track.
    pub fill: Option<f32>,
    /// Inside the ring: "62%", "?" with no figure, "—" for a window the provider lacks.
    pub value: String,
    /// Under the ring: "Resets in 2h 14m", "Stale", "Unknown", "Not available", or nothing.
    pub note: String,
    pub stale: bool,
    pub level: Level,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub label: String,
    /// The 5-hour window, then the weekly one.
    pub gauges: [Gauge; 2],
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

fn gauge(caption: &'static str, window: &QuotaWindow, now: f64) -> Gauge {
    let known = window
        .remaining_pct
        .filter(|pct| {
            pct.is_finite() && matches!(window.status, QuotaStatus::Known | QuotaStatus::Stale)
        })
        .map(|pct| pct.clamp(0., 100.));
    let stale = window.status == QuotaStatus::Stale;
    let missing = window.status == QuotaStatus::Unsupported;
    Gauge {
        caption,
        fill: known.map(|pct| (pct / 100.) as f32),
        value: match known {
            Some(pct) => format!("{}%", pct.round()),
            None if missing => "—".into(),
            None => "?".into(),
        },
        note: if missing {
            "Not available".into()
        } else if stale {
            "Stale".into()
        } else if known.is_none() {
            "Unknown".into()
        } else {
            window
                .resets_at
                .filter(|at| at.is_finite())
                .map(|at| reset_text(at, now))
                .unwrap_or_default()
        },
        stale,
        level: known.filter(|_| !stale).map_or(Level::Normal, level),
    }
}

/// Every account's two rings; `now` is epoch seconds.
pub fn accounts(accounts: &[QuotaAccount], now: f64) -> Vec<Account> {
    accounts
        .iter()
        .map(|account| Account {
            label: account.label.clone(),
            gauges: [
                gauge("5h", &account.five_hour, now),
                gauge("Week", &account.weekly, now),
            ],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_765_540_000.;

    fn window(value: serde_json::Value) -> Gauge {
        gauge("5h", &serde_json::from_value(value).unwrap(), NOW)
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
    fn a_ring_is_the_share_left_and_stays_on_the_circle() {
        for (pct, fill, value, level) in [
            (100., 1., "100%", Level::Normal),
            (62.4, 0.624, "62%", Level::Normal),
            (20., 0.2, "20%", Level::Warning),
            (5., 0.05, "5%", Level::Critical),
            (0., 0., "0%", Level::Critical),
            (140., 1., "100%", Level::Normal),
            (-5., 0., "0%", Level::Critical),
        ] {
            let ring = window(serde_json::json!({"status": "known", "remaining_pct": pct}));
            assert_eq!(
                (ring.fill, ring.value.as_str(), ring.level),
                (Some(fill), value, level)
            );
        }
    }

    #[test]
    fn a_window_without_a_figure_never_invents_a_percent() {
        for (window_json, value, note) in [
            (
                serde_json::json!({"status": "unsupported"}),
                "—",
                "Not available",
            ),
            (serde_json::json!({"status": "unknown"}), "?", "Unknown"),
            (
                serde_json::json!({"status": "unknown", "remaining_pct": 50}),
                "?",
                "Unknown",
            ),
            (
                serde_json::json!({"status": "known", "resets_at": NOW + 60.}),
                "?",
                "Unknown",
            ),
            (serde_json::json!({"status": "stale"}), "?", "Stale"),
        ] {
            let ring = window(window_json);
            assert_eq!(
                (ring.fill, ring.value.as_str(), ring.note.as_str()),
                (None, value, note)
            );
        }
        // An old figure is still a figure, but never an alarm.
        let old = window(serde_json::json!({"status": "stale", "remaining_pct": 3}));
        assert_eq!(
            (old.value.as_str(), old.note.as_str(), old.level),
            ("3%", "Stale", Level::Normal)
        );
    }

    #[test]
    fn an_account_keeps_both_columns_when_it_has_one_window() {
        let openai: Vec<QuotaAccount> = serde_json::from_value(serde_json::json!([
            {"label": "OpenAI",
             "five_hour": {"status": "unsupported"},
             "weekly": {"status": "known", "remaining_pct": 14, "resets_at": NOW + 3. * 86400.}},
        ]))
        .unwrap();
        let [account] = &accounts(&openai, NOW)[..] else {
            panic!("one account")
        };
        let [short, week] = &account.gauges;
        assert_eq!((short.caption, short.fill), ("5h", None));
        assert_eq!(
            (week.caption, week.value.as_str(), week.note.as_str()),
            ("Week", "14%", "Resets in 3d 0h")
        );
    }
}
