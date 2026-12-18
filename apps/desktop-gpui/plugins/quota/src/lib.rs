//! Native quota page, pane, status contribution and persisted display settings.
use hermes_native_plugin::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub struct Quota;
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Payload {
    #[serde(default)]
    pub providers: BTreeMap<String, Provider>,
    pub age_s: Option<f64>,
    pub fetched_at: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Provider {
    #[serde(default)]
    pub account_balances: Vec<Balance>,
    pub api_calls_available: Option<bool>,
    pub unavailable_reason: Option<String>,
    #[serde(default)]
    pub windows: Vec<Window>,
    #[serde(default)]
    pub details: Vec<String>,
    #[serde(default)]
    pub accounts: Vec<Provider>,
    pub label: Option<String>,
    pub account_label: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Balance {
    pub currency: String,
    pub total_balance: Value,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Window {
    pub label: String,
    pub used_percent: Option<f64>,
    pub reset_at: Option<String>,
}
#[derive(Deserialize)]
pub struct CliReply {
    pub code: i32,
    #[serde(default)]
    pub blocked: bool,
    #[serde(default)]
    pub output: String,
}
/// Diagnostics can precede cli.exec JSON. Bound candidate scans like Electron.
pub fn payload(reply: Value) -> Result<Payload, String> {
    if reply.get("providers").is_some() {
        return serde_json::from_value(reply).map_err(|e| e.to_string());
    }
    let result: CliReply =
        serde_json::from_value(reply).map_err(|_| "Invalid quota command reply")?;
    if result.blocked || result.code != 0 {
        return Err("Quota backend unavailable".into());
    }
    if result.output.len() > 1024 * 1024 {
        return Err("Quota response too large".into());
    }
    for (at, _) in result.output.match_indices('{').take(1024) {
        let mut deserializer = serde_json::Deserializer::from_str(&result.output[at..]);
        if let Ok(v) = Value::deserialize(&mut deserializer) {
            if v["providers"].is_object() {
                return serde_json::from_value(v).map_err(|e| e.to_string());
            }
        }
    }
    Err("Quota output has no providers".into())
}
/// Seconds since the epoch for an RFC 3339 / ISO 8601 timestamp (`2026-12-09T17:24:59Z`,
/// optional fraction, `Z` or `±hh:mm`). `None` when it is not one.
pub fn parse_iso(text: &str) -> Option<i64> {
    let t = text.trim();
    let (date, rest) = t.split_once(['T', ' '])?;
    let mut d = date.split('-').map(|n| n.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    if d.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let split = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let (clock, zone) = rest.split_at(split);
    let mut c = clock.split(':');
    let h: i64 = c.next()?.parse().ok()?;
    let mi: i64 = c.next()?.parse().ok()?;
    let sec: i64 = c
        .next()
        .map_or(Some(0), |s| s.split('.').next()?.parse().ok())?;
    let offset = match zone.as_bytes().first() {
        None | Some(b'Z' | b'z') => 0,
        Some(sign) => {
            let (zh, zm) = zone[1..].split_once(':').unwrap_or((&zone[1..], "0"));
            let o = zh.parse::<i64>().ok()? * 3600 + zm.parse::<i64>().ok()? * 60;
            if *sign == b'-' { -o } else { o }
        }
    };
    // Days from civil (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + sec - offset)
}

/// "resets in 2d 3h" / "resets in 45m" / "reset" for a timestamp relative to `now` (epoch s).
/// Unparseable text is passed through unchanged so nothing is hidden.
pub fn humanize_reset(reset_at: &str, now: i64) -> String {
    let Some(at) = parse_iso(reset_at) else {
        return format!("Resets {reset_at}");
    };
    let left = at - now;
    if left <= 0 {
        return "Reset due".into();
    }
    let (d, h, m) = (left / 86400, left % 86400 / 3600, left % 3600 / 60);
    let text = match (d, h, m) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    };
    format!("Resets in {text}")
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The status chip shows what is left in the tightest window. Its hover says
/// so, naming that window first and then the others, so "73%" is not read as used.
pub fn status_hint(id: &str, windows: &[Window]) -> Option<String> {
    let mut left: Vec<(f64, &str)> = windows
        .iter()
        .filter_map(|w| Some(((100. - w.used_percent?).clamp(0., 100.), w.label.trim())))
        .collect();
    left.sort_by(|a, b| a.0.total_cmp(&b.0));
    let parts: Vec<String> = left
        .iter()
        .map(|(n, label)| format!("{n:.0}% left in the {} window", label.to_lowercase()))
        .collect();
    (!parts.is_empty()).then(|| format!("{id}: {}", parts.join(" · ")))
}

/// Heading for one account: the account label when it adds something, never "x x".
pub fn heading(id: &str, label: &str) -> String {
    let label = label.trim();
    if label.is_empty() || label.eq_ignore_ascii_case(id) {
        id.to_owned()
    } else if label.to_lowercase().contains(&id.to_lowercase()) {
        label.to_owned()
    } else {
        format!("{id} · {label}")
    }
}

pub const REFRESH_TIMEOUT_SECS: u16 = 120;
const CONTRIBUTIONS: &[Contribution] = &[
    Contribution::new("page", "Quota", Area::Page),
    Contribution::new("pane", "Quota", Area::Pane).docked("showDockedPane", false),
    Contribution::new("open", "Open Quota", Area::Command).opens("pane", true, false),
    Contribution::new("settings", "Quota settings", Area::Settings),
    Contribution::new("status", "Quota", Area::Status),
];
impl Plugin for Quota {
    fn id(&self) -> &'static str {
        "quota"
    }
    fn name(&self) -> &'static str {
        "Quota Widget"
    }
    fn contributions(&self) -> &'static [Contribution] {
        CONTRIBUTIONS
    }
    fn load(&self, _: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        Ok(vec![request("data", rpc.quota::<CliReply>(false)?)])
    }
    fn poll_interval(&self, view: &View) -> Option<u64> {
        Some(
            view.saved
                .get("refreshInterval")
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .clamp(5, 3600),
        )
    }
    /// The interval re-reads the plugin's precomputed cache (`status --cached`,
    /// no provider I/O). Only the user's Refresh runs `quota refresh`.
    fn poll(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        self.load(view, rpc)
    }
    fn render(&self, view: &View) -> Node {
        let mut root = Node::new("quota", Kind::Column, "").children([
            Node::new("title", Kind::Heading, "Quota"),
            Node::button("refresh", "Refresh quota", "refresh", Value::Null),
        ]);
        if view.surface == "status" {
            let mut status = Node::new("quota-status", Kind::Row, "");
            if view.saved.get("showStatusBar") == Some(&Value::Bool(false)) {
                return status;
            }
            let data = match payload(view.data.clone()) {
                Ok(data) => data,
                // Still loading: the host shows its own pending state.
                Err(_) if view.data.is_null() => return status,
                // A cached reply that is blocked, failed or has no providers is
                // reported, not hidden; the pane carries the detail and Refresh.
                Err(_) => {
                    status.children.push(Node::button(
                        "quota-status/unavailable",
                        "Quota unavailable",
                        "open-pane",
                        Value::Null,
                    ));
                    return status;
                }
            };
            {
                for (id, p) in data.providers {
                    if p.unavailable_reason.as_deref() == Some("no-credentials")
                        || view.saved.get(&format!("disabled:{id}")) == Some(&Value::Bool(true))
                    {
                        continue;
                    }
                    let p = if p.accounts.is_empty() {
                        p
                    } else {
                        p.accounts
                            .iter()
                            .find(|a| {
                                a.unavailable_reason.is_none()
                                    && a.windows
                                        .iter()
                                        .filter_map(|w| w.used_percent)
                                        .all(|n| n < 100.)
                            })
                            .or_else(|| p.accounts.first())
                            .cloned()
                            .unwrap_or_default()
                    };
                    let remaining = if p.unavailable_reason.is_none() {
                        p.windows
                            .iter()
                            .filter_map(|w| w.used_percent)
                            .map(|n| (100. - n).clamp(0., 100.))
                            .reduce(f64::min)
                    } else {
                        None
                    };
                    // Unknown / unsupported providers are not worth a chip.
                    let Some(remaining) = remaining else { continue };
                    let mut chip = Node::button(
                        format!("quota-status/{id}"),
                        format!("{id}: {remaining:.0}%"),
                        "open-pane",
                        Value::Null,
                    );
                    if let Some(hint) = status_hint(&id, &p.windows) {
                        chip = chip.tooltip(hint);
                    }
                    status.children.push(chip);
                }
            }
            return status;
        }
        if view.surface == "settings" {
            for (key, label, default) in [
                ("showStatusBar", "Show status bar indicator", true),
                ("showDockedPane", "Show docked quota pane", false),
                ("dense", "Show resets and details", true),
            ] {
                let on = view
                    .saved
                    .get(key)
                    .and_then(Value::as_bool)
                    .unwrap_or(default);
                root.children.push(
                    Node::new(key, Kind::Check(on), label)
                        .action("setting", json!({"key":key,"value":!on})),
                );
            }
            let n = view
                .saved
                .get("refreshInterval")
                .and_then(Value::as_u64)
                .unwrap_or(60);
            root.children.push(
                Node::new(
                    "interval",
                    Kind::Input {
                        value: n.to_string(),
                        multiline: false,
                    },
                    "Refresh interval (5–3600 seconds)",
                )
                .action("setting", json!({"key":"refreshInterval"})),
            );
            if let Ok(data) = payload(view.data.clone()) {
                root.children
                    .push(Node::new("providers", Kind::Heading, "Enabled providers"));
                for id in data.providers.keys() {
                    let key = format!("disabled:{id}");
                    let disabled = view.saved.get(&key) == Some(&Value::Bool(true));
                    root.children.push(
                        Node::new(format!("provider/{id}"), Kind::Check(!disabled), id)
                            .action("setting", json!({"key":key,"value":!disabled})),
                    );
                }
            }
            return root;
        }
        match payload(view.data.clone()) {
            Err(e) => root.children.push(Node::new("error", Kind::Error, e)),
            Ok(data) => {
                let dense = view.saved.get("dense") != Some(&Value::Bool(false));
                if let Some(age) = data.age_s {
                    root.children.push(Node::new(
                        "age",
                        Kind::Muted,
                        format!("Checked {age:.0}s ago"),
                    ));
                }
                if data.providers.is_empty() {
                    root.children
                        .push(Node::new("empty", Kind::Muted, "No quota data yet"));
                }
                let now = now();
                let mut hidden = 0usize;
                for (id, provider) in data.providers {
                    if view.saved.get(&format!("disabled:{id}")) == Some(&Value::Bool(true)) {
                        continue;
                    }
                    let accounts = if provider.accounts.is_empty() {
                        vec![provider]
                    } else {
                        provider.accounts
                    };
                    for (ai, p) in accounts.into_iter().enumerate() {
                        if p.unavailable_reason.is_some()
                            || (p.windows.is_empty()
                                && p.account_balances.is_empty()
                                && p.api_calls_available.is_none())
                        {
                            hidden += 1;
                            continue;
                        }
                        let key = format!("{id}/{ai}");
                        let label = p.label.or(p.account_label).unwrap_or_else(|| {
                            if ai > 0 {
                                format!("Account {}", ai + 1)
                            } else {
                                String::new()
                            }
                        });
                        root.children.push(Node::new(
                            format!("{key}/title"),
                            Kind::Heading,
                            heading(&id, &label),
                        ));
                        let mut seen: Vec<String> = Vec::new();
                        let mut note = |root: &mut Node, k: String, text: String| {
                            let lower = text.trim().to_lowercase();
                            if !lower.is_empty() && !seen.contains(&lower) {
                                seen.push(lower);
                                root.children.push(Node::new(k, Kind::Muted, text));
                            }
                        };
                        if p.windows.is_empty() {
                            root.children.push(Node::new(
                                format!("{key}/unknown"),
                                Kind::Muted,
                                "No window data",
                            ));
                        } else {
                            for (wi, w) in p.windows.into_iter().enumerate() {
                                let remaining = w
                                    .used_percent
                                    .filter(|n| n.is_finite())
                                    .map(|n| (100. - n).clamp(0., 100.));
                                root.children.push(Node::new(
                                    format!("{key}/w{wi}"),
                                    Kind::Progress {
                                        value: remaining,
                                        max: 100.,
                                    },
                                    format!(
                                        "{}: {} left",
                                        w.label,
                                        remaining
                                            .map(|n| format!("{n:.0}%"))
                                            .unwrap_or_else(|| "Unknown".into())
                                    ),
                                ));
                                if dense {
                                    if let Some(reset) = w.reset_at {
                                        root.children.push(Node::new(
                                            format!("{key}/reset{wi}"),
                                            Kind::Muted,
                                            humanize_reset(&reset, now),
                                        ));
                                    }
                                }
                            }
                        }
                        for (i, b) in p.account_balances.iter().enumerate() {
                            if b.currency.len() == 3
                                && b.currency.bytes().all(|b| b.is_ascii_uppercase())
                            {
                                root.children.push(Node::new(
                                    format!("{key}/balance{i}"),
                                    Kind::Metric,
                                    format!("{} {}", b.currency, string(&b.total_balance)),
                                ));
                            }
                        }
                        if let Some(available) = p.api_calls_available {
                            note(
                                &mut root,
                                format!("{key}/available"),
                                format!(
                                    "API calls available: {}",
                                    if available { "Yes" } else { "No" }
                                ),
                            );
                        }
                        if dense {
                            for (i, d) in p.details.into_iter().enumerate() {
                                note(&mut root, format!("{key}/d{i}"), d);
                            }
                        }
                    }
                }
                if hidden > 0 {
                    root.children.push(Node::new(
                        "unavailable",
                        Kind::Muted,
                        format!("{hidden} unavailable"),
                    ));
                }
            }
        }
        root
    }
    fn act(&self, _view: &View, a: &Action, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        match a.name.as_str() {
            "open-pane" => Ok(vec![Effect::Open {
                surface: "pane".into(),
                resource: String::new(),
            }]),
            // A refresh contacts every configured provider; 30s is the cached-read budget.
            "refresh" => Ok(vec![request(
                "refresh",
                rpc.quota::<CliReply>(true)?.timeout(REFRESH_TIMEOUT_SECS)?,
            )]),
            "setting" => {
                let key = a.value["key"].as_str().ok_or("Missing setting")?;
                let v = if key == "refreshInterval" {
                    let n = a.value["value"]
                        .as_u64()
                        .or_else(|| a.value["value"].as_str().and_then(|s| s.parse().ok()))
                        .ok_or("Enter seconds")?;
                    json!(n.clamp(5, 3600))
                } else if ["showStatusBar", "showDockedPane", "dense"].contains(&key)
                    || key.starts_with("disabled:")
                {
                    json!(a.value["value"].as_bool().ok_or("Expected toggle")?)
                } else {
                    return Err("Unknown quota setting".into());
                };
                Ok(vec![save(key, v)])
            }
            _ => Err("Unknown quota action".into()),
        }
    }
}
