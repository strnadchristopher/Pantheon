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
const CONTRIBUTIONS: &[Contribution] = &[
    Contribution::new("page", "Quota", Area::Page),
    Contribution::new("pane", "Quota", Area::Pane),
    Contribution::new("open", "Open Quota", Area::Command),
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
    fn render(&self, view: &View) -> Node {
        let mut root = Node::new("quota", Kind::Column, "").children([
            Node::new("title", Kind::Heading, "Quota"),
            Node::button("refresh", "Refresh quota", "refresh", Value::Null),
        ]);
        if view.surface == "settings" {
            for (key, label, default) in [
                ("showStatusBar", "Show status bar indicator", true),
                ("showDockedPane", "Show docked quota pane", true),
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
                        if p.unavailable_reason.as_deref() == Some("no-credentials") {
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
                            format!("{id} {label}"),
                        ));
                        if let Some(reason) = p.unavailable_reason {
                            root.children.push(Node::new(
                                format!("{key}/reason"),
                                Kind::Muted,
                                format!("Unavailable ({reason})"),
                            ));
                        } else if p.windows.is_empty() {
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
                                            format!("Reset {reset}"),
                                        ));
                                    }
                                }
                            }
                        }
                        if dense {
                            for (i, d) in p.details.into_iter().enumerate() {
                                root.children.push(Node::new(
                                    format!("{key}/d{i}"),
                                    Kind::Muted,
                                    d,
                                ));
                            }
                        }
                    }
                }
            }
        }
        root
    }
    fn act(&self, _view: &View, a: &Action, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        match a.name.as_str() {
            "refresh" => Ok(vec![request("refresh", rpc.quota::<CliReply>(true)?)]),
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
