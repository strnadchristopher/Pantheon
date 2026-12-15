//! Chat-owned outputs and the existing dashboard's Git/file read contracts.
use crate::{
    markdown::{self, MdBlock},
    wire::{Message, Method},
};
use pulldown_cmark::{Event, Parser, Tag};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RightTab {
    #[default]
    Artifacts,
    Changes,
    Routines,
    /// Subscription quota from `fork.subscriptions`; not tied to the active chat.
    Quota,
}

impl RightTab {
    /// Strip order, with each tab's label, icon and probe id.
    pub const ALL: [(Self, &'static str, &'static str, &'static str); 4] = [
        (Self::Artifacts, "Artifacts", "file", "rightbar-artifacts"),
        (Self::Changes, "Changes", "branch", "rightbar-changes"),
        (Self::Routines, "Routines", "clock", "rightbar-routines"),
        (Self::Quota, "Quota", "chart", "rightbar-quota"),
    ];
}

/// A saved tab this build no longer has (an older build's "Praxis") opens
/// the default tab instead of discarding the rest of the preferences.
fn known_tab<'de, D: serde::Deserializer<'de>>(de: D) -> Result<RightTab, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(de)?).unwrap_or_default())
}

/// How the tab strip fits the panel: one rule for the whole header, from the
/// panel's width (280–640px). Tabs, the Refresh control and Close must stay
/// inside the panel at every width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderFit {
    /// 14px labels and a text Refresh.
    Labels,
    /// "Tight": 12px labels, tighter padding, an icon Refresh.
    Tight,
    /// Icon tabs with tooltips, for the narrowest panels.
    Icons,
}
impl HeaderFit {
    /// Measured by the shell acceptance (`rightbar-header-fit.json`, tabs + controls +
    /// padding): 14px labels with Changes' text Refresh 485px, 12px labels 347px,
    /// icons 231px. Each step starts a few px above its need.
    pub const LABELS_FROM: f32 = 492.;
    pub const TIGHT_FROM: f32 = 352.;
    pub fn for_width(width: f32) -> Self {
        if width >= Self::LABELS_FROM {
            Self::Labels
        } else if width >= Self::TIGHT_FROM {
            Self::Tight
        } else {
            Self::Icons
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub open: bool,
    pub width: f32,
    #[serde(deserialize_with = "known_tab")]
    pub tab: RightTab,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            open: false,
            width: 354.,
            tab: RightTab::Artifacts,
        }
    }
}
impl Preferences {
    pub fn load(path: &Path) -> Self {
        let mut prefs: Self = std::fs::read(path)
            .ok()
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default();
        prefs.width = if prefs.width.is_finite() {
            prefs.width.clamp(280., 640.)
        } else {
            354.
        };
        prefs
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, serde_json::to_vec(self)?)?;
        std::fs::rename(temp, path)
    }
    /// Same profile/connection isolation as the native workspace's draft store.
    pub fn path(directory: &Path, scope: &str) -> PathBuf {
        directory.join(format!(
            "right-sidebar-{:x}.json",
            Sha256::digest(scope.as_bytes())
        ))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Image(String),
    File(String),
    Code { language: String, text: String },
    Metric(String),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Artifact {
    pub id: String,
    pub title: String,
    pub meta: String,
    pub output: Output,
}

/// Local file mentions and downloadable web outputs open the chat's artifacts.
/// Ordinary web links retain their browser behavior.
pub fn is_artifact_link(target: &str) -> bool {
    if target.starts_with(['/', '.'])
        || target.starts_with("file:")
        || target.starts_with("artifact:")
        || target.starts_with("data:image/")
    {
        return true;
    }
    if !target.contains(':') {
        return !target.starts_with('#') && target.rsplit_once('.').is_some();
    }
    if !target.starts_with("https://") && !target.starts_with("http://") {
        return false;
    }
    let Ok(url) = url::Url::parse(target) else {
        return false;
    };
    let extension = url
        .path()
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "pdf"
            | "md"
            | "txt"
            | "csv"
            | "json"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "gif"
            | "svg"
            | "zip"
            | "rs"
            | "py"
            | "js"
            | "ts"
            | "html"
            | "xlsx"
            | "docx"
            | "pptx"
    )
}

fn short_name(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_owned()
}
fn file_output(path: String) -> Output {
    let ext = path
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if path.starts_with("data:image/")
        || matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp"
        )
    {
        Output::Image(path)
    } else {
        Output::File(path)
    }
}
fn deliverable(args: &Value, items: &mut Vec<Artifact>) {
    let Some(id) = args["id"].as_str().filter(|v| !v.is_empty()) else {
        return;
    };
    let current = items
        .iter()
        .position(|a| a.id == format!("deliverable:{id}"));
    let prior = current.map(|i| &items[i]);
    let title = args["label"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| prior.map(|a| a.title.clone()))
        .unwrap_or_else(|| id.to_owned());
    let output = if let Some(path) = args["image"].as_str() {
        Output::Image(path.to_owned())
    } else if let Some(value) = args.get("value") {
        Output::Metric(
            format!(
                "{} {}",
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string()),
                args["unit"].as_str().unwrap_or_default()
            )
            .trim()
            .to_owned(),
        )
    } else if let Some(stats) = args["stats"].as_array() {
        Output::Metric(
            stats
                .iter()
                .filter_map(|s| {
                    Some(format!(
                        "{}  {} {}",
                        s["name"].as_str()?,
                        s.get("value")?,
                        s["unit"].as_str().unwrap_or_default()
                    ))
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    } else if let Some(prior) = prior {
        prior.output.clone()
    } else {
        return;
    };
    let kind = match &output {
        Output::Image(_) => "Image",
        _ => "Metric",
    };
    let status = args["status"].as_str().unwrap_or("active");
    let item = Artifact {
        id: format!("deliverable:{id}"),
        title,
        meta: format!("{kind} · {status}"),
        output,
    };
    if let Some(i) = current {
        items[i] = item;
    } else {
        items.push(item);
    }
}
fn deliverable_call(call: &Value, items: &mut Vec<Artifact>) {
    if call["isError"] == true || call["result"]["ok"] == false {
        return;
    }
    let function = call.get("function").unwrap_or(call);
    let name = function["name"]
        .as_str()
        .or_else(|| function["toolName"].as_str())
        .unwrap_or_default();
    if !matches!(name, "deliverable" | "tool_call") {
        return;
    }
    let raw = function
        .get("arguments")
        .or_else(|| function.get("args"))
        .unwrap_or(&Value::Null);
    let parsed;
    let args = if let Some(text) = raw.as_str() {
        parsed = serde_json::from_str(text).unwrap_or(Value::Null);
        &parsed
    } else {
        raw
    };
    if name == "deliverable" {
        deliverable(args, items);
    } else {
        let parsed_calls;
        let calls = args
            .get("calls")
            .or_else(|| args.get("tool_calls"))
            .unwrap_or(args);
        let calls = if let Some(text) = calls.as_str() {
            parsed_calls = serde_json::from_str(text).unwrap_or(Value::Null);
            &parsed_calls
        } else {
            calls
        };
        if let Some(calls) = calls.as_array() {
            for call in calls {
                deliverable_call(call, items);
            }
        } else if calls["name"] == "deliverable" {
            deliverable_call(calls, items);
        }
    }
}

/// Only assistant outputs and explicitly declared tool outputs are promoted. User text,
/// arbitrary terminal logs and generation-tool arguments are never treated as artifacts.
pub fn collect_artifacts(messages: &[Message]) -> Vec<Artifact> {
    let mut items = Vec::new();
    let mut files = BTreeMap::new();
    // The ids of tool results that report `"ok": false`, read once on the first declared output
    // (a scan of every result per call was quadratic in a long chat).
    let mut failed_ids: Option<std::collections::HashSet<&str>> = None;
    for (index, message) in messages.iter().enumerate() {
        if message.role == "assistant" {
            for call in &message.tool_calls {
                let function = call.get("function").unwrap_or(call);
                if !matches!(function["name"].as_str(), Some("deliverable" | "tool_call")) {
                    continue;
                }
                let failed_ids = failed_ids.get_or_insert_with(|| {
                    messages
                        .iter()
                        .filter(|result| result.role == "tool")
                        .filter_map(|result| {
                            let id = result.tool_call_id.as_deref()?;
                            serde_json::from_str::<Value>(&result.text())
                                .ok()
                                .is_some_and(|v| v["ok"] == false)
                                .then_some(id)
                        })
                        .collect()
                });
                let failed = call["id"]
                    .as_str()
                    .is_some_and(|id| failed_ids.contains(id));
                if !failed {
                    deliverable_call(call, &mut items);
                }
            }
            if let Some(parts) = message.content.as_ref().and_then(Value::as_array) {
                for part in parts {
                    if part["type"] == "tool-call"
                        && part["isError"] != true
                        && part["result"]["ok"] != false
                    {
                        deliverable_call(part, &mut items);
                    }
                }
            }
            if items.len() < 200 {
                let text = message.text_str();
                let may_have_code = text.contains("```")
                    || text.contains("~~~")
                    || text.starts_with("    ")
                    || text.starts_with('\t')
                    || text.contains("\n    ")
                    || text.contains("\n\t");
                if may_have_code {
                    for (block, content) in markdown::parse(&text).into_iter().enumerate() {
                        if let MdBlock::Code { lang, text } = content {
                            if text.trim().is_empty() {
                                continue;
                            }
                            let language = if lang.is_empty() { "text".into() } else { lang };
                            items.push(Artifact {
                                id: format!("code:{index}:{block}"),
                                title: format!("{} snippet", language),
                                meta: format!(
                                    "{} · {} · in this chat",
                                    language,
                                    byte_size(text.len())
                                ),
                                output: Output::Code { language, text },
                            });
                            if items.len() >= 200 {
                                break;
                            }
                        }
                    }
                }
                if items.len() < 200
                    && (text.contains("](") || text.contains("]:") || text.contains('<'))
                {
                    // Parse Markdown image/file links structurally; code fences are excluded.
                    let mut code = false;
                    for event in Parser::new(&text) {
                        match event {
                            Event::Start(Tag::CodeBlock(_)) => code = true,
                            Event::End(pulldown_cmark::TagEnd::CodeBlock) => code = false,
                            Event::Start(Tag::Image { dest_url, .. } | Tag::Link { dest_url, .. })
                                if !code =>
                            {
                                let path = dest_url.to_string();
                                let relative_file = !path.contains(':')
                                    && !path.starts_with('#')
                                    && path.rsplit_once('.').is_some();
                                if relative_file
                                    || path.starts_with(['/', '.'])
                                    || path.starts_with("https://")
                                    || path.starts_with("data:image/")
                                {
                                    let output = file_output(path.clone());
                                    files.entry(path.clone()).or_insert(Artifact {
                                        id: path.clone(),
                                        title: short_name(&path),
                                        meta: "File · in this chat".into(),
                                        output,
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if items.len() < 200 && text.contains("MEDIA:") {
                    for line in text.lines() {
                        if let Some(path) = line.trim().strip_prefix("MEDIA:") {
                            let path = path.trim().trim_matches(['"', '\'', '`']).to_owned();
                            if !path.is_empty() {
                                files.entry(path.clone()).or_insert(Artifact {
                                    id: path.clone(),
                                    title: short_name(&path),
                                    meta: "File · in this chat".into(),
                                    output: file_output(path),
                                });
                            }
                        }
                    }
                }
            }
        } else if message.role == "tool" && items.len() < 200 {
            let text = message.text_str();
            if text.contains("MEDIA:") {
                for line in text.lines() {
                    if let Some(path) = line.trim().strip_prefix("MEDIA:") {
                        let path = path.trim().trim_matches(['"', '\'', '`']).to_owned();
                        if !path.is_empty() {
                            files.entry(path.clone()).or_insert(Artifact {
                                id: path.clone(),
                                title: short_name(&path),
                                meta: "File · in this chat".into(),
                                output: file_output(path),
                            });
                        }
                    }
                }
            }
        }
    }
    items.extend(files.into_values());
    items.truncate(200);
    items
}

pub fn byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    }
}

macro_rules! get {
    ($name:ident, $route:literal, $reply:ty, {$($fields:tt)*}) => {
        #[derive(Serialize)] pub struct $name { $($fields)* }
        impl Method for $name { const NAME: &'static str = $route; const HTTP_GET: bool = true; type Reply = $reply; }
    };
}
get!(GitStatus, "/api/git/status", Option<RepoStatus>, { pub path: String });
get!(GitReview, "/api/git/review/list", Review, { pub path: String, pub scope: &'static str });
get!(GitDiff, "/api/git/file-diff", Diff, { pub path: String, pub file: String });
get!(ReadText, "/api/fs/read-text", TextPreview, { pub path: String, pub session_id: String });
get!(ReadImage, "/api/fs/read-data-url", ImagePreview, { pub path: String, pub session_id: String });
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RepoStatus {
    pub branch: String,
    pub default_branch: Option<String>,
}
#[derive(Deserialize, Default)]
pub struct Review {
    pub files: Vec<ChangedFile>,
    pub base: Option<String>,
}
#[derive(Clone, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub added: u64,
    pub removed: u64,
    pub status: String,
    pub staged: bool,
}
#[derive(Deserialize)]
pub struct Diff {
    pub diff: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextPreview {
    pub text: String,
    pub language: Option<String>,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub truncated: bool,
    pub byte_size: Option<usize>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagePreview {
    pub data_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn file_mentions_open_artifacts_and_web_navigation_stays_external() {
        for target in [
            "/workspace/report.pdf",
            "./src/lib.rs",
            "notes.md",
            "file:///tmp/report.pdf",
            "artifact:report",
            "https://example.com/release.pdf?download=1",
        ] {
            assert!(is_artifact_link(target), "{target}");
        }
        for target in [
            "https://example.com/releases",
            "https://example.com",
            "mailto:dev@example.com",
            "#details",
            "javascript:alert(1)",
        ] {
            assert!(!is_artifact_link(target), "{target}");
        }
    }

    #[test]
    fn outputs_fold_deliverables_and_promote_assistant_code_only() {
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"user", "content":"```rust\nprivate\n```"},
            {"role":"assistant", "content":"```rust\nfn main() {}\n```", "tool_calls":[{"function":{"name":"deliverable","arguments":"{\"id\":\"latency\",\"label\":\"Latency\",\"value\":42,\"unit\":\"ms\"}"}}]},
            {"role":"assistant", "tool_calls":[{"function":{"name":"deliverable","arguments":{"id":"latency","value":20,"unit":"ms","status":"done"}}}]},
            {"role":"tool", "content":"MEDIA:/workspace/report.pdf"}
        ])).unwrap();
        let items = collect_artifacts(&rows);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title, "Latency");
        assert_eq!(items[0].output, Output::Metric("20 ms".into()));
        assert!(items[0].meta.ends_with("done"));
        assert!(matches!(&items[1].output, Output::Code { text, .. } if text == "fn main() {}"));
    }
    #[test]
    fn nullable_tool_calls_do_not_reject_a_chat_snapshot() {
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"assistant", "content":"```text\nready\n```", "tool_calls":null}
        ]))
        .unwrap();
        assert_eq!(collect_artifacts(&rows).len(), 1);
    }
    #[test]
    fn refused_outputs_are_ignored_and_legacy_bridges_fold() {
        let messages: Vec<Message> = serde_json::from_value(json!([
            {"role":"assistant","tool_calls":[{"id":"failed","function":{"name":"deliverable","arguments":{"id":"nope","value":1}}}]},
            {"role":"tool","tool_call_id":"failed","content":"{\"ok\":false}"},
            {"role":"assistant","tool_calls":[{"function":{"name":"tool_call","arguments":{"calls":"[{\"name\":\"deliverable\",\"arguments\":{\"id\":\"good\",\"label\":\"Checks\",\"value\":42}}]"}}}]}
        ])).unwrap();
        let items = collect_artifacts(&messages);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Checks");
    }
    #[test]
    fn the_header_steps_down_to_icons_before_the_width_floor() {
        assert_eq!(HeaderFit::for_width(640.), HeaderFit::Labels);
        assert_eq!(
            HeaderFit::for_width(HeaderFit::LABELS_FROM),
            HeaderFit::Labels
        );
        assert_eq!(HeaderFit::for_width(354.), HeaderFit::Tight);
        assert_eq!(
            HeaderFit::for_width(HeaderFit::TIGHT_FROM),
            HeaderFit::Tight
        );
        assert_eq!(HeaderFit::for_width(491.), HeaderFit::Tight);
        assert_eq!(HeaderFit::for_width(351.), HeaderFit::Icons);
        assert_eq!(HeaderFit::for_width(280.), HeaderFit::Icons);
        let tabs: Vec<_> = RightTab::ALL.iter().map(|(tab, ..)| *tab).collect();
        assert_eq!(tabs.last(), Some(&RightTab::Quota));
        assert_eq!(tabs.len(), 4);
        assert!(RightTab::ALL.iter().all(|(_, label, ..)| *label != "Praxis"));
    }

    #[test]
    fn prefs_naming_a_removed_tab_still_load() {
        let dir = std::env::temp_dir().join(format!("pantheon-rightbar-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("right-sidebar.json");
        std::fs::write(&path, br#"{"open":true,"width":420,"tab":"Praxis"}"#).unwrap();
        let prefs = Preferences::load(&path);
        assert_eq!(prefs.tab, RightTab::default());
        assert!(prefs.open, "the open state survives the removed tab");
        assert_eq!(prefs.width, 420.);
        std::fs::write(&path, br#"{"open":true,"tab":42}"#).unwrap();
        let prefs = Preferences::load(&path);
        assert_eq!((prefs.tab, prefs.open), (RightTab::Artifacts, true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prefs_are_isolated_and_clamped_without_touching_shared_settings() {
        let dir = std::env::temp_dir().join(format!("pantheon-rightbar-{}", std::process::id()));
        let path = Preferences::path(&dir, "connection-a\nprofile-a");
        assert_ne!(path, Preferences::path(&dir, "connection-b\nprofile-a"));
        Preferences {
            open: true,
            width: 900.,
            tab: RightTab::Changes,
        }
        .save(&path)
        .unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.open);
        assert_eq!(prefs.width, 640.);
        assert_eq!(prefs.tab, RightTab::Changes);
        Preferences {
            tab: RightTab::Quota,
            ..prefs
        }
        .save(&path)
        .unwrap();
        assert!(
            String::from_utf8(std::fs::read(&path).unwrap())
                .unwrap()
                .contains("\"tab\":\"Quota\"")
        );
        let prefs = Preferences::load(&path);
        assert_eq!((prefs.tab, prefs.open), (RightTab::Quota, true));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
