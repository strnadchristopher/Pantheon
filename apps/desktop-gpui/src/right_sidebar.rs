//! Chat-owned outputs and the existing dashboard's Git/file read contracts.
use crate::{
    markdown::{self, MdBlock},
    wire::{Message, Method},
};
use pulldown_cmark::{Event, Parser, Tag};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RightTab {
    #[default]
    Artifacts,
    Changes,
    /// Subscription quota from `fork.subscriptions`; not tied to the active chat.
    Quota,
}

impl RightTab {
    /// Strip order, with each tab's label, icon and probe id.
    pub const ALL: [(Self, &'static str, &'static str, &'static str); 3] = [
        (Self::Artifacts, "Artifacts", "file", "rightbar-artifacts"),
        (Self::Changes, "Changes", "branch", "rightbar-changes"),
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
    // `items` run oldest-first and may still hold superseded copies; the last is current.
    let prior = items.iter().rfind(|a| a.id == format!("deliverable:{id}"));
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
    items.push(item);
}

/// A snippet's id is its content, so the live row and the stored row it settles into (whose
/// indices count different row lists) are the same artifact and a selection survives the swap.
pub fn code_id(language: &str, text: &str) -> String {
    let digest = Sha256::new()
        .chain_update(language.as_bytes())
        .chain_update([0u8])
        .chain_update(text.as_bytes())
        .finalize();
    format!("code:{}", hex16(&digest))
}
fn hex16(bytes: &[u8]) -> String {
    bytes.iter().take(8).map(|b| format!("{b:02x}")).collect()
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

/// The most artifacts a chat lists; the oldest are dropped first.
pub const ARTIFACT_LIMIT: usize = 200;

/// Only assistant outputs and explicitly declared tool outputs are promoted. User text,
/// arbitrary terminal logs and generation-tool arguments are never treated as artifacts.
///
/// Newest first: an artifact's place is the last message that produced or updated it, and
/// within one message later outputs are newer.
pub fn collect_artifacts(messages: &[Message]) -> Vec<Artifact> {
    collect_artifacts_from(messages, 0)
}

/// Like [`collect_artifacts`], offsetting code-snippet indices by `index_offset` so an
/// append-only delta resume produces the exact same `code:{index}:{block}` IDs as a full scan.
pub fn collect_artifacts_from(messages: &[Message], index_offset: usize) -> Vec<Artifact> {
    collect_artifacts_with_display(messages, &[], index_offset)
}

/// Like [`collect_artifacts_from`], resolving `display_ref` pointers against `display` so
/// `compact_artifacts` resume replies do not duplicate assistant text across `messages` and
/// `display_messages`.
pub fn collect_artifacts_with_display(
    messages: &[Message],
    display: &[Message],
    _index_offset: usize,
) -> Vec<Artifact> {
    let mut items = Vec::new();
    // The ids of tool results that report `"ok": false`, read once on the first declared output
    // (a scan of every result per call was quadratic in a long chat).
    let mut failed_ids: Option<std::collections::HashSet<&str>> = None;
    let mut failed = |id: &str| {
        failed_ids
            .get_or_insert_with(|| {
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
            })
            .contains(id)
    };
    for message in messages {
        collect_message(message, display, &mut items, &mut failed);
    }
    newest_first(items)
}

/// Folds one live message into a chat's newest-first artifacts, exactly as `collect_artifacts`
/// would place it at the end of the stored history: a deliverable update keeps its earlier label
/// and output and moves to the top, and existing ids are kept so a selection survives.
pub fn merge_live_artifacts(artifacts: &mut Vec<Artifact>, message: &Message) {
    let mut items: Vec<Artifact> = std::mem::take(artifacts).into_iter().rev().collect();
    // A refusal arrives after its call; the settled history drops it.
    collect_message(message, &[], &mut items, &mut |_| false);
    *artifacts = newest_first(items);
}

/// Oldest-first outputs, repeats included, to the listed order: an artifact produced again (an
/// updated deliverable, a file mentioned again, the same snippet repeated) is listed once, at its
/// newest place and with its newest content, under the same id.
fn newest_first(items: Vec<Artifact>) -> Vec<Artifact> {
    let mut seen = std::collections::HashSet::new();
    let mut listed: Vec<Artifact> = items
        .into_iter()
        .rev()
        .filter(|a| seen.insert(a.id.clone()))
        .collect();
    listed.truncate(ARTIFACT_LIMIT);
    listed
}

/// Appends `message`'s outputs to the oldest-first `items`.
fn collect_message(
    message: &Message,
    display: &[Message],
    items: &mut Vec<Artifact>,
    failed: &mut dyn FnMut(&str) -> bool,
) {
    let text = message
        .display_ref
        .and_then(|idx| display.get(idx))
        .map(Message::text_str)
        .unwrap_or_else(|| message.text_str());
    if message.role == "assistant" {
        for call in &message.tool_calls {
            let function = call.get("function").unwrap_or(call);
            if !matches!(function["name"].as_str(), Some("deliverable" | "tool_call")) {
                continue;
            }
            if !call["id"].as_str().is_some_and(|id| failed(id)) {
                deliverable_call(call, items);
            }
        }
        if let Some(parts) = message.content.as_ref().and_then(Value::as_array) {
            for part in parts {
                if part["type"] == "tool-call"
                    && part["isError"] != true
                    && part["result"]["ok"] != false
                {
                    deliverable_call(part, items);
                }
            }
        }
        if text.contains("```")
            || text.contains("~~~")
            || text.contains("    ")
            || text.contains('\t')
        {
            for content in markdown::parse(&text) {
                if let MdBlock::Code { lang, text } = content {
                    if text.trim().is_empty() {
                        continue;
                    }
                    let language = if lang.is_empty() { "text".into() } else { lang };
                    items.push(Artifact {
                        id: code_id(&language, &text),
                        title: format!("{} snippet", language),
                        meta: format!("{} · {} · in this chat", language, byte_size(text.len())),
                        output: Output::Code { language, text },
                    });
                }
            }
        }
        if text.contains("](") || text.contains("]:") || text.contains('<') {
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
                            items.push(file_artifact(path));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if (message.role == "tool" || message.role == "assistant") && text.contains("MEDIA:") {
        for line in text.lines() {
            if let Some(path) = line.trim().strip_prefix("MEDIA:") {
                let path = path.trim().trim_matches(['"', '\'', '`']).to_owned();
                if !path.is_empty() {
                    items.push(file_artifact(path));
                }
            }
        }
    }
}

pub fn file_artifact(path: String) -> Artifact {
    Artifact {
        id: path.clone(),
        title: short_name(&path),
        meta: "File · in this chat".into(),
        output: file_output(path),
    }
}

/// The path a file output reads from, as the chat wrote it.
fn output_path(output: &Output) -> Option<&str> {
    match output {
        Output::File(path) | Output::Image(path) => Some(path),
        Output::Code { .. } | Output::Metric(_) => None,
    }
}

/// A path as two mentions of one file agree on it: no quotes or `file://`, no `./`.
fn same_file(a: &str, b: &str) -> bool {
    fn plain(path: &str) -> &str {
        let path = path.trim().trim_matches(['"', '\'', '`']);
        let path = path.strip_prefix("file://localhost").unwrap_or(path);
        let path = path.strip_prefix("file://").unwrap_or(path);
        path.strip_prefix("./").unwrap_or(path)
    }
    plain(a) == plain(b)
}

/// The artifact a click names: the listed item with this `id`, else the listed file at this
/// path, else (a file the list does not hold, such as one older than the list's limit) that
/// file on its own. Returns its place in `items` when it is listed.
pub fn artifact_for(items: &[Artifact], id: &str) -> Option<(Option<usize>, Artifact)> {
    if let Some(index) = items.iter().position(|item| item.id == id) {
        return Some((Some(index), items[index].clone()));
    }
    if let Some(index) = items
        .iter()
        .position(|item| output_path(&item.output).is_some_and(|path| same_file(path, id)))
    {
        return Some((Some(index), items[index].clone()));
    }
    let path = id.trim();
    (!path.is_empty() && is_artifact_link(path)).then(|| (None, file_artifact(path.to_owned())))
}

/// How a delivered file is read: in the sidebar, or handed to the computer's default app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileView {
    /// Text, code, data and logs: shown as lines, highlighted by language.
    Text,
    /// Rendered as the chat renders Markdown.
    Markdown,
    Image,
    /// Played inline (`artifact_media`).
    Video,
    /// A document or binary the sidebar cannot show (a PDF, an archive, a spreadsheet).
    External,
}

fn extension(path: &str) -> String {
    let name = path
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

const EXTERNAL: &[&str] = &[
    "pdf", "zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", "doc", "docx", "xls", "xlsx",
    "ppt", "pptx", "odt", "ods", "odp", "key", "numbers", "pages", "epub", "exe", "msi", "dmg",
    "pkg", "deb", "rpm", "appimage", "iso", "img", "bin", "so", "dll", "dylib", "o", "a", "class",
    "jar", "pyc", "wasm", "mp3", "wav", "flac", "ogg", "m4a", "aac", "opus", "sqlite", "db", "psd",
    "ai", "sketch", "fig", "ttf", "otf", "woff", "woff2", "ico", "heic", "tif", "tiff",
];

pub fn file_view(path: &str) -> FileView {
    let ext = extension(path);
    match ext.as_str() {
        "md" | "markdown" | "mdx" => FileView::Markdown,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" => FileView::Image,
        _ if crate::artifact_media::is_video(path) => FileView::Video,
        ext if EXTERNAL.contains(&ext) => FileView::External,
        _ => FileView::Text,
    }
}

/// A file's kind in a few plain words, for its card.
pub fn file_kind(path: &str) -> &'static str {
    let ext = extension(path);
    match file_view(path) {
        FileView::Markdown => "Markdown",
        FileView::Image => "Image",
        FileView::Video => "Video",
        FileView::External => match ext.as_str() {
            "pdf" => "PDF",
            "doc" | "docx" | "odt" | "pages" | "epub" => "Document",
            "xls" | "xlsx" | "ods" | "numbers" => "Spreadsheet",
            "ppt" | "pptx" | "odp" | "key" => "Presentation",
            "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" => "Archive",
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => "Audio",
            _ => "File",
        },
        FileView::Text => match ext.as_str() {
            "json" | "jsonl" | "yaml" | "yml" | "toml" | "xml" | "ini" | "env" => "Data",
            "csv" | "tsv" => "Table",
            "log" | "out" | "err" => "Log",
            "txt" | "text" | "" => "Text",
            "html" | "htm" => "Web page",
            "rs" | "py" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "go" | "java" | "kt" | "swift"
            | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "rb" | "php" | "sh" | "bash" | "zsh"
            | "fish" | "ps1" | "sql" | "lua" | "r" | "scala" | "dart" | "vue" | "svelte"
            | "css" | "scss" | "zig" | "nix" | "ex" | "exs" | "hs" | "ml" | "pl" => "Code",
            _ => "File",
        },
    }
}

/// The file's name, for a card and a Save as… suggestion.
pub fn file_name(path: &str) -> String {
    let path = path.trim().trim_matches(['"', '\'', '`']);
    let path = path.strip_prefix("file://").unwrap_or(path);
    short_name(path)
}

/// One sentence for a preview the gateway refused, by its reason.
pub fn preview_refusal(reason: &str) -> &'static str {
    match reason {
        "http 404" | "not found" | "http_404" => {
            "This file is no longer there. It may have been moved or deleted."
        }
        "http 413" | "http_413" => {
            "This file is too large to show here. Open it with its app instead."
        }
        "http 403" | "http_403" | "permission denied" => {
            "The connected machine does not share this file."
        }
        _ => "This file could not be read. Select it to try again.",
    }
}

/// The bytes of a `data:` URL the gateway's file route answered.
pub fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let (header, data) = url.strip_prefix("data:")?.split_once(',')?;
    if header.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD.decode(data).ok()
    } else {
        Some(data.as_bytes().to_vec())
    }
}

/// Where a file fetched from the connected machine is kept to open it here: its own folder
/// per source path (two `notes.md` never collide), under its own name (so the right app opens it).
pub fn fetched_copy(root: &Path, path: &str) -> PathBuf {
    let digest = Sha256::digest(path.as_bytes());
    let name = file_name(path);
    let name = if name.is_empty() || name == "." || name == ".." {
        "file".to_owned()
    } else {
        name.replace(['/', '\\', ':'], "_")
    };
    root.join(hex16(&digest)).join(name)
}

/// Merge newest-first artifacts collected from an append-only transcript delta into `base`,
/// preserving the exact newest-first ordering, deduplication, and `ARTIFACT_LIMIT` cap of
/// [`collect_artifacts`].
pub fn merge_artifacts(base: &mut Vec<Artifact>, delta: Vec<Artifact>) {
    if delta.is_empty() {
        return;
    }
    let mut seen = std::collections::HashSet::with_capacity(base.len() + delta.len());
    let mut merged = Vec::with_capacity((base.len() + delta.len()).min(ARTIFACT_LIMIT));
    for item in delta.into_iter().chain(base.drain(..)) {
        if seen.insert(item.id.clone()) {
            merged.push(item);
            if merged.len() >= ARTIFACT_LIMIT {
                break;
            }
        }
    }
    *base = merged;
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
// Artifact media through the same authenticated read: a JPEG `thumb` of an image or a
// video's poster, or one `second` of a `video` (frames, s16le mono 24 kHz audio, done).
get!(ReadMedia, "/api/fs/read-data-url", MediaReply, {
    pub path: String,
    pub session_id: String,
    pub preview: MediaPreview,
    pub second: u32,
});
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaPreview {
    Thumb,
    Video,
}
/// `thumb` answers `dataUrl`; `video` answers `frames`/`audio`/`done`. Either may be
/// absent from an older gateway, which the player reports instead of failing to decode.
#[derive(Deserialize, Default, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaReply {
    pub data_url: Option<String>,
    pub frames: Vec<String>,
    pub audio: String,
    pub done: bool,
}
#[cfg(test)]
mod media_wire_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn media_reads_share_the_authenticated_data_url_route() {
        assert_eq!(ReadMedia::NAME, ReadImage::NAME);
        assert!(ReadMedia::HTTP_GET);
        let params = ReadMedia {
            path: "/work/demo.mp4".into(),
            session_id: "s1".into(),
            preview: MediaPreview::Video,
            second: 3,
        };
        assert_eq!(
            serde_json::to_value(params).unwrap(),
            json!({"path":"/work/demo.mp4","session_id":"s1","preview":"video","second":3})
        );
        assert_eq!(
            serde_json::to_value(MediaPreview::Thumb).unwrap(),
            json!("thumb")
        );
        let second: MediaReply = serde_json::from_value(json!({
            "frames": ["data:image/jpeg;base64,AA"],
            "audio": "",
            "done": true
        }))
        .unwrap();
        assert_eq!(
            (second.frames.len(), second.done, second.data_url),
            (1, true, None)
        );
        let thumb: MediaReply =
            serde_json::from_value(json!({"dataUrl":"data:image/jpeg;base64,AA"})).unwrap();
        assert!(thumb.frames.is_empty() && thumb.audio.is_empty() && !thumb.done);
        assert!(thumb.data_url.is_some());
    }
}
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
    fn delivered_files_read_here_or_open_with_their_app() {
        assert_eq!(file_view("/tmp/notes.md"), FileView::Markdown);
        assert_eq!(file_view("/tmp/main.RS"), FileView::Text);
        assert_eq!(file_view("/tmp/data.csv"), FileView::Text);
        assert_eq!(file_view("/tmp/build"), FileView::Text);
        assert_eq!(file_view("/tmp/shot.PNG"), FileView::Image);
        assert_eq!(file_view("/tmp/clip.mp4"), FileView::Video);
        assert_eq!(file_view("/tmp/report.pdf"), FileView::External);
        assert_eq!(file_view("C:\\out\\bundle.zip"), FileView::External);
        assert_eq!(file_kind("/tmp/report.pdf"), "PDF");
        assert_eq!(file_kind("/tmp/server.log"), "Log");
        assert_eq!(file_kind("/tmp/a.py"), "Code");
        assert_eq!(file_kind("/tmp/firmware.dat"), "File");
        assert_eq!(file_name("\"/tmp/my notes – ü.md\""), "my notes – ü.md");
        assert_eq!(file_name("file:///tmp/a.txt"), "a.txt");
        assert_eq!(
            preview_refusal("http 404"),
            "This file is no longer there. It may have been moved or deleted."
        );
        assert!(preview_refusal("http 413").contains("too large"));
        assert!(!preview_refusal("gateway http failed").contains("http"));
        assert_eq!(
            data_url_bytes("data:text/plain;base64,aGk="),
            Some(b"hi".to_vec())
        );
        assert_eq!(data_url_bytes("nope"), None);
        let root = Path::new("/cache");
        let a = fetched_copy(root, "/srv/a/notes.md");
        let b = fetched_copy(root, "/srv/b/notes.md");
        assert_ne!(a, b);
        assert_eq!(a.file_name().unwrap(), "notes.md");
        assert!(fetched_copy(root, "/srv/..").starts_with(root));
        assert!(
            !fetched_copy(root, "C:\\x\\..")
                .to_string_lossy()
                .contains("..")
        );
    }

    #[test]
    fn a_click_names_its_own_artifact() {
        let items = collect_artifacts(&rows(json!([
            {"role":"tool", "content":"MEDIA:/tmp/notes.md"},
            {"role":"assistant", "content":"Here: [plan](<./plan v2 – ünï.md>)\n```rust\nfn a() {}\n```"},
            {"role":"tool", "content":"MEDIA:/tmp/shot.png"},
        ])));
        let pick = |id: &str| artifact_for(&items, id).map(|(at, item)| (at, item.id));
        // Each caller's id selects that very row.
        for (at, item) in items.iter().enumerate() {
            assert_eq!(pick(&item.id), Some((Some(at), item.id.clone())));
        }
        assert!(pick(&code_id("rust", "fn a() {}")).unwrap().0.is_some());
        // A file mentioned another way is still the listed one.
        let notes = items.iter().position(|i| i.id == "/tmp/notes.md");
        assert_eq!(pick("file:///tmp/notes.md").unwrap().0, notes);
        assert_eq!(pick("\"/tmp/notes.md\"").unwrap().0, notes);
        let plan = items.iter().position(|i| i.id == "./plan v2 – ünï.md");
        assert!(plan.is_some());
        assert_eq!(pick("plan v2 – ünï.md").unwrap().0, plan);
        // A file the list does not hold still opens, unlisted; nonsense opens nothing.
        let (at, other) = artifact_for(&items, "/srv/other session/report.csv").unwrap();
        assert_eq!(
            (at, other.output),
            (None, Output::File("/srv/other session/report.csv".into()))
        );
        assert!(artifact_for(&items, "").is_none());
        assert!(artifact_for(&items, "#heading").is_none());
    }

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
        // Newest first: the tool's file, then the updated deliverable, then the earlier snippet.
        assert_eq!(items[0].id, "/workspace/report.pdf");
        assert_eq!(items[1].title, "Latency");
        assert_eq!(items[1].output, Output::Metric("20 ms".into()));
        assert!(items[1].meta.ends_with("done"));
        assert!(matches!(&items[2].output, Output::Code { text, .. } if text == "fn main() {}"));
    }

    fn rows(value: Value) -> Vec<Message> {
        serde_json::from_value(value).unwrap()
    }
    fn ids(items: &[Artifact]) -> Vec<&str> {
        items.iter().map(|a| a.id.as_str()).collect()
    }
    fn mixed_history() -> Vec<Message> {
        rows(json!([
            {"role":"assistant", "content":"See ![chart](./chart.png)\n\n```py\nprint(1)\n```"},
            {"role":"tool", "content":"MEDIA:/tmp/a.pdf"},
            {"role":"assistant", "tool_calls":[{"function":{"name":"deliverable","arguments":{"id":"cov","label":"Coverage","value":80,"unit":"%"}}}]},
            {"role":"assistant", "content":"Wrote [notes](notes.md)."},
            {"role":"assistant", "content":"```sh\nls\n```"}
        ]))
    }

    #[test]
    fn every_source_lists_newest_first() {
        let items = collect_artifacts(&mixed_history());
        let code = |lang: &str, text: &str| code_id(lang, text);
        assert_eq!(
            ids(&items),
            [
                code("sh", "ls").as_str(),
                "notes.md",
                "deliverable:cov",
                "/tmp/a.pdf",
                "./chart.png",
                code("py", "print(1)").as_str(),
            ],
            "files no longer trail the list in path order"
        );
    }

    #[test]
    fn producing_an_artifact_again_moves_it_to_the_top() {
        let mut history = mixed_history();
        history.extend(rows(json!([
            {"role":"assistant", "tool_calls":[{"function":{"name":"deliverable","arguments":{"id":"cov","value":91,"unit":"%","status":"done"}}}]},
            {"role":"tool", "content":"MEDIA:/tmp/a.pdf"}
        ])));
        let items = collect_artifacts(&history);
        assert_eq!(&ids(&items)[..2], ["/tmp/a.pdf", "deliverable:cov"]);
        assert_eq!(items[1].title, "Coverage", "the update keeps its label");
        assert_eq!(items[1].output, Output::Metric("91 %".into()));
        assert_eq!(items.len(), 6, "a repeat is one artifact, not two");
    }

    #[test]
    fn live_rows_merge_into_history_order_with_the_same_ids() {
        let history = mixed_history();
        let (earlier, live) = history.split_at(2);
        let mut artifacts = collect_artifacts(earlier);
        for message in live {
            merge_live_artifacts(&mut artifacts, message);
        }
        // The settled snapshot replaces the live list; a selected id must still be there and
        // the order must not jump.
        assert_eq!(artifacts, collect_artifacts(&history));

        // A live status-only update folds into the earlier deliverable and rises to the top.
        let update = rows(json!([
            {"role":"assistant", "tool_calls":[{"function":{"name":"deliverable","arguments":{"id":"cov","status":"done"}}}]}
        ]));
        merge_live_artifacts(&mut artifacts, &update[0]);
        assert_eq!(artifacts[0].id, "deliverable:cov");
        assert_eq!(artifacts[0].title, "Coverage");
        assert_eq!(artifacts[0].output, Output::Metric("80 %".into()));
        assert_eq!(artifacts.len(), 6);
    }

    #[test]
    fn a_snippet_keeps_its_id_whatever_row_it_is_counted_from() {
        let snippet = rows(json!([{"role":"assistant", "content":"```rust\nfn a() {}\n```"}]));
        let mut padded = rows(json!([
            {"role":"user", "content":"hi"},
            {"role":"assistant", "content":"ok"}
        ]));
        padded.extend(snippet.clone());
        assert_eq!(
            ids(&collect_artifacts(&snippet)),
            ids(&collect_artifacts(&padded))
        );
        let mut live = Vec::new();
        merge_live_artifacts(&mut live, &snippet[0]);
        assert_eq!(ids(&live), ids(&collect_artifacts(&padded)));
        assert_ne!(code_id("rust", "fn a() {}"), code_id("text", "fn a() {}"));
    }

    #[test]
    fn the_limit_keeps_the_newest_artifacts() {
        let media = |name: String| {
            rows(json!([{"role":"tool", "content":format!("MEDIA:/tmp/{name}.txt")}])).remove(0)
        };
        let history: Vec<Message> = (0..ARTIFACT_LIMIT + 5)
            .map(|i| media(i.to_string()))
            .collect();
        let items = collect_artifacts(&history);
        assert_eq!(items.len(), ARTIFACT_LIMIT);
        assert_eq!(items[0].id, format!("/tmp/{}.txt", ARTIFACT_LIMIT + 4));
        assert_eq!(items.last().unwrap().id, "/tmp/5.txt");

        let mut live = items;
        merge_live_artifacts(&mut live, &media("new".into()));
        assert_eq!(live.len(), ARTIFACT_LIMIT);
        assert_eq!(
            live[0].id, "/tmp/new.txt",
            "a full list still takes new output"
        );
        assert_eq!(live.last().unwrap().id, "/tmp/6.txt");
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
        assert_eq!(
            tabs,
            [RightTab::Artifacts, RightTab::Changes, RightTab::Quota]
        );
    }

    #[test]
    fn prefs_naming_a_removed_tab_still_load() {
        let dir =
            std::env::temp_dir().join(format!("pantheon-rightbar-old-{}", std::process::id()));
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
