//! What the right sidebar's Quota tab shows for each `fork.subscriptions` window:
//! the same rings, numbers and reset notes as Archie's Waybar usage card.
use crate::model_catalog::{QuotaAccount, QuotaStatus, QuotaWindow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    FiveHour,
    Week,
}

impl Span {
    pub fn caption(self) -> &'static str {
        match self {
            Self::FiveHour => "5h",
            Self::Week => "Week",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::FiveHour => "5-hour window",
            Self::Week => "Weekly window",
        }
    }
}

/// Each window warns near its limit (Waybar's `level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gauge {
    pub span: Span,
    pub status: QuotaStatus,
    /// Remaining share of the ring (0..=1); `None` paints only the track.
    pub fill: Option<f32>,
    /// Centre of the ring: "62%", or "?" when nothing is known.
    pub value: String,
    /// The small line under the ring: "Resets in 2h 14m", "Unknown", "Stale".
    pub note: String,
    pub tooltip: String,
    pub level: Level,
}

/// Local wall-clock text for a reset, given `now` (both epoch seconds).
pub type Clock = fn(f64, f64) -> String;

pub fn ring_fraction(remaining_pct: f64) -> f32 {
    if remaining_pct.is_finite() {
        (remaining_pct / 100.).clamp(0., 1.) as f32
    } else {
        0.
    }
}

pub fn level(remaining_pct: f64) -> Level {
    if remaining_pct <= 5. {
        Level::Critical
    } else if remaining_pct <= 20. {
        Level::Warning
    } else {
        Level::Normal
    }
}

fn percent(remaining_pct: f64) -> String {
    format!("{}%", remaining_pct.clamp(0., 100.).round())
}

/// Same wording as the quota plugin's `humanize_reset` and the Waybar card:
/// "Resets in 2d 3h" / "Resets in 2h 14m" / "Resets in 12m".
pub fn reset_text(resets_at: f64, now: f64) -> String {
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

/// "resets in 2h 14m (3:40 PM)" for tooltips; "reset due (3:40 PM)" once past.
fn reset_detail(resets_at: f64, now: f64, clock: Clock) -> String {
    let text = reset_text(resets_at, now);
    let mut chars = text.chars();
    let lower = chars
        .next()
        .map(|c| c.to_lowercase().chain(chars).collect::<String>())
        .unwrap_or_default();
    let at = clock(resets_at, now);
    if at.is_empty() {
        lower
    } else {
        format!("{lower} ({at})")
    }
}

/// One ring, or `None` for a window the provider does not have (OpenAI's 5h).
pub fn gauge(window: &QuotaWindow, span: Span, now: f64, clock: Clock) -> Option<Gauge> {
    let reset = window.resets_at.filter(|at| at.is_finite());
    let known = window.remaining_pct.filter(|pct| pct.is_finite());
    let (fill, value, note, summary, level) = match (window.status, known) {
        (QuotaStatus::Unsupported, _) => return None,
        (QuotaStatus::Known, Some(pct)) => (
            Some(ring_fraction(pct)),
            percent(pct),
            reset.map(|at| reset_text(at, now)).unwrap_or_default(),
            format!("{} left", percent(pct)),
            level(pct),
        ),
        (QuotaStatus::Stale, Some(pct)) => (
            Some(ring_fraction(pct)),
            percent(pct),
            "Stale".into(),
            format!("{} left at last read · stale", percent(pct)),
            Level::Normal,
        ),
        (QuotaStatus::Stale, None) => (
            None,
            "?".into(),
            "Stale".into(),
            "stale, no recent reading".into(),
            Level::Normal,
        ),
        (QuotaStatus::Known | QuotaStatus::Unknown, _) => (
            None,
            "?".into(),
            "Unknown".into(),
            "usage unknown".into(),
            Level::Normal,
        ),
    };
    let mut tooltip = format!("{} · {summary}", span.title());
    if let Some(at) = reset {
        tooltip.push_str(" · ");
        tooltip.push_str(&reset_detail(at, now, clock));
    }
    Some(Gauge {
        span,
        status: window.status,
        fill,
        value,
        note,
        tooltip,
        level,
    })
}

/// The 5h and Week rings, in that order; a missing window stays a gap so columns align.
pub fn gauges(account: &QuotaAccount, now: f64, clock: Clock) -> [Option<Gauge>; 2] {
    [
        gauge(&account.five_hour, Span::FiveHour, now, clock),
        gauge(&account.weekly, Span::Week, now, clock),
    ]
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// "3:40 PM", or "Tue 3:40 PM" when the reset is on another day.
pub fn clock_text(hour: u32, minute: u32, weekday: Option<usize>) -> String {
    let (h12, half) = match hour % 24 {
        0 => (12, "AM"),
        h @ 1..=11 => (h, "AM"),
        12 => (12, "PM"),
        h => (h - 12, "PM"),
    };
    let time = format!("{h12}:{minute:02} {half}");
    match weekday.and_then(|day| WEEKDAYS.get(day)) {
        Some(day) => format!("{day} {time}"),
        None => time,
    }
}

struct Local {
    hour: u32,
    minute: u32,
    weekday: usize,
    day: (i64, i64),
}

#[cfg(unix)]
fn local(at: f64) -> Option<Local> {
    let at = at.floor() as libc::time_t;
    // SAFETY: localtime_r writes only into the caller-owned `tm`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&at, &mut tm).is_null() };
    ok.then(|| Local {
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        weekday: tm.tm_wday as usize,
        day: (tm.tm_year as i64, tm.tm_yday as i64),
    })
}

#[cfg(not(unix))]
fn local(at: f64) -> Option<Local> {
    let seconds = at.floor() as i64;
    let days = seconds.div_euclid(86400);
    let of_day = seconds.rem_euclid(86400);
    Some(Local {
        hour: (of_day / 3600) as u32,
        minute: (of_day % 3600 / 60) as u32,
        weekday: (days + 4).rem_euclid(7) as usize,
        day: (0, days),
    })
}

/// The system's local wall clock (UTC where no zone database is available).
pub fn local_clock(at: f64, now: f64) -> String {
    let (Some(at), Some(now)) = (local(at), local(now)) else {
        return String::new();
    };
    let text = clock_text(
        at.hour,
        at.minute,
        (at.day != now.day).then_some(at.weekday),
    );
    if cfg!(unix) {
        text
    } else {
        format!("{text} UTC")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_765_540_000.;

    fn fixed(_: f64, _: f64) -> String {
        "3:40 PM".into()
    }

    fn account(value: serde_json::Value) -> QuotaAccount {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn reset_text_matches_the_waybar_card() {
        let at = |seconds: f64| reset_text(NOW + seconds, NOW);
        assert_eq!(at(2. * 86400. + 3. * 3600. + 59.), "Resets in 2d 3h");
        assert_eq!(at(2. * 3600. + 14. * 60. + 30.), "Resets in 2h 14m");
        assert_eq!(at(3600.), "Resets in 1h 0m");
        assert_eq!(at(12. * 60. + 5.), "Resets in 12m");
        assert_eq!(at(20.), "Resets in under a minute");
        assert_eq!(at(0.), "Reset due");
        assert_eq!(at(-90.), "Reset due");
        assert_eq!(reset_text(f64::NAN, NOW), "Reset due");
    }

    #[test]
    fn ring_fraction_is_clamped_to_the_circle() {
        assert_eq!(ring_fraction(62.), 0.62);
        assert_eq!(ring_fraction(0.), 0.);
        assert_eq!(ring_fraction(100.), 1.);
        assert_eq!(ring_fraction(140.), 1.);
        assert_eq!(ring_fraction(-5.), 0.);
        assert_eq!(ring_fraction(f64::NAN), 0.);
        assert_eq!(ring_fraction(f64::INFINITY), 0.);
    }

    #[test]
    fn levels_warn_near_the_limit() {
        assert_eq!(level(62.), Level::Normal);
        assert_eq!(level(20.), Level::Warning);
        assert_eq!(level(5.), Level::Critical);
    }

    #[test]
    fn unsupported_five_hour_window_is_hidden_and_weekly_kept() {
        let openai = account(serde_json::json!({
            "label": "OpenAI",
            "five_hour": {"status": "unsupported"},
            "weekly": {"status": "known", "remaining_pct": 74, "resets_at": NOW + 3. * 86400.},
        }));
        let [short, week] = gauges(&openai, NOW, fixed);
        assert!(short.is_none());
        let week = week.unwrap();
        assert_eq!(week.span, Span::Week);
        assert_eq!(week.value, "74%");
        assert_eq!(week.note, "Resets in 3d 0h");
        assert_eq!(
            week.tooltip,
            "Weekly window · 74% left · resets in 3d 0h (3:40 PM)"
        );
    }

    #[test]
    fn known_unknown_and_stale_windows_never_invent_a_percent() {
        let claude = account(serde_json::json!({
            "label": "Claude Max",
            "five_hour": {"status": "known", "remaining_pct": 62.4,
                          "resets_at": NOW + 2. * 3600. + 14. * 60.},
            "weekly": {"status": "unknown"},
        }));
        let [short, week] = gauges(&claude, NOW, fixed);
        let short = short.unwrap();
        assert_eq!(
            (short.fill, short.value.as_str(), short.note.as_str()),
            (Some(0.624), "62%", "Resets in 2h 14m")
        );
        assert_eq!(
            short.tooltip,
            "5-hour window · 62% left · resets in 2h 14m (3:40 PM)"
        );
        let week = week.unwrap();
        assert_eq!(
            (week.fill, week.value.as_str(), week.note.as_str()),
            (None, "?", "Unknown")
        );
        assert!(!week.tooltip.contains('%'));
        // "known" without a number is still unknown, not 0%.
        let empty: QuotaWindow =
            serde_json::from_value(serde_json::json!({"status": "known"})).unwrap();
        assert_eq!(
            gauge(&empty, Span::Week, NOW, fixed).unwrap().note,
            "Unknown"
        );
        let stale: QuotaWindow = serde_json::from_value(serde_json::json!(
            {"status": "stale", "remaining_pct": 8, "resets_at": NOW - 60.}
        ))
        .unwrap();
        let stale = gauge(&stale, Span::FiveHour, NOW, fixed).unwrap();
        assert_eq!((stale.note.as_str(), stale.level), ("Stale", Level::Normal));
        assert_eq!(
            stale.tooltip,
            "5-hour window · 8% left at last read · stale · reset due (3:40 PM)"
        );
    }

    #[test]
    fn clock_text_is_twelve_hour_with_a_weekday_for_other_days() {
        assert_eq!(clock_text(15, 40, None), "3:40 PM");
        assert_eq!(clock_text(0, 5, None), "12:05 AM");
        assert_eq!(clock_text(12, 0, None), "12:00 PM");
        assert_eq!(clock_text(9, 0, Some(2)), "Tue 9:00 AM");
        assert!(!local_clock(NOW + 600., NOW).is_empty());
    }
}
