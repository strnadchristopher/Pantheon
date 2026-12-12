//! Read projections for the gateway's Library and Routines HTTP endpoints.
use crate::wire::{Message, Method};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    sync::LazyLock,
};

pub type Rows = Vec<(String, String)>;

#[derive(Serialize)]
pub struct LibrarySessions {
    limit: usize,
    offset: usize,
    min_messages: usize,
    archived: &'static str,
    order: &'static str,
}

impl Default for LibrarySessions {
    fn default() -> Self {
        Self {
            limit: 30,
            offset: 0,
            min_messages: 1,
            archived: "exclude",
            order: "recent",
        }
    }
}

impl Method for LibrarySessions {
    const NAME: &'static str = "/api/profiles/sessions";
    const HTTP_GET: bool = true;
    type Reply = LibrarySessionPage;
}

#[derive(Deserialize)]
pub struct LibrarySessionPage {
    pub sessions: VecDeque<LibrarySession>,
    pub errors: Vec<ProfileReadError>,
}

#[derive(Deserialize)]
pub struct ProfileReadError {
    pub profile: String,
    pub error: String,
}

#[derive(Deserialize)]
pub struct LibrarySession {
    pub id: String,
    title: Option<String>,
    preview: Option<String>,
    last_active: Option<f64>,
    started_at: Option<f64>,
}

impl LibrarySession {
    fn title(&self) -> &str {
        self.title
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .or(self.preview.as_deref())
            .unwrap_or("Untitled session")
            .trim()
    }
}

#[derive(Serialize)]
pub struct LibraryTranscript<'a> {
    session_id: &'a str,
    limit: usize,
    offset: usize,
    order: &'static str,
    include_compacted: bool,
    inline_images: bool,
}

impl LibraryTranscript<'_> {
    pub fn new(session_id: &str, offset: usize) -> LibraryTranscript<'_> {
        LibraryTranscript {
            session_id,
            limit: 100,
            offset,
            order: "oldest",
            include_compacted: true,
            // The index only needs paths and URLs, so avoid filling pages with image bytes.
            inline_images: false,
        }
    }
}

impl Method for LibraryTranscript<'_> {
    const NAME: &'static str = "/api/sessions/{session_id}/messages";
    const HTTP_GET: bool = true;
    type Reply = TranscriptPage;
}

#[derive(Deserialize)]
pub struct TranscriptPage {
    messages: Vec<ArtifactMessage>,
    pagination: Pagination,
}

#[derive(Deserialize)]
struct ArtifactMessage {
    #[serde(flatten)]
    message: Message,
    timestamp: Option<f64>,
}

#[derive(Deserialize)]
struct Pagination {
    limit: usize,
    offset: usize,
    order: String,
    returned: usize,
}

#[derive(Default)]
pub struct LibraryIndex {
    items: Vec<Artifact>,
    chat_items: HashMap<String, Artifact>,
}

struct Artifact {
    title: String,
    detail: String,
    timestamp: f64,
}

impl LibraryIndex {
    pub fn read(
        &mut self,
        chat: &LibrarySession,
        offset: usize,
        page: TranscriptPage,
    ) -> Result<Option<usize>, String> {
        let p = page.pagination;
        let count = page.messages.len();
        if p.offset != offset
            || p.order != "oldest"
            || p.limit == 0
            || p.returned != count
            || count > p.limit
        {
            return Err("Unexpected transcript pagination".into());
        }
        for row in page.messages {
            let message = row.message;
            if !matches!(message.role.as_str(), "assistant" | "tool") {
                continue;
            }
            let timestamp = row
                .timestamp
                .or(chat.last_active)
                .or(chat.started_at)
                .unwrap_or(0.);
            let timestamp = if timestamp < 10_000_000_000. {
                timestamp * 1000.
            } else {
                timestamp
            };
            let text = message
                .content
                .as_ref()
                .and_then(|content| content.as_str())
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| message.text());
            for (value, kind) in artifacts(&text) {
                let title = artifact_name(&value);
                self.chat_items
                    .entry(value.clone())
                    .or_insert_with(|| Artifact {
                        title,
                        detail: format!("{kind} · {} · {value}", chat.title()),
                        timestamp,
                    });
            }
        }
        Ok((count == p.limit).then_some(offset + count))
    }

    pub fn finish_chat(&mut self, succeeded: bool) {
        if succeeded {
            self.items
                .extend(self.chat_items.drain().map(|(_, item)| item));
        } else {
            self.chat_items.clear();
        }
    }

    pub fn rows(mut self) -> Rows {
        self.items.sort_by(|a, b| {
            b.timestamp
                .total_cmp(&a.timestamp)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.detail.cmp(&b.detail))
        });
        self.items
            .into_iter()
            .map(|item| (item.title, item.detail))
            .collect()
    }
}

static MEDIA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\bMEDIA:\s*(?:"([^"\r\n]+)"|'([^'\r\n]+)'|`([^`\r\n]+)`|([^\s<>"'`]+))"#).unwrap()
});
static REFERENCES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?:\]\(([^\s)]+)\))|((?:https?://|data:image/)[^\s<>"')`]+)|(?:^|[\s("'`])((?:[A-Za-z]:[\\/]|\\\\|/|~[\\/]|\.\.?[\\/])[^\s<>"'`]+)"#,
).unwrap()
});

fn artifacts(text: &str) -> impl Iterator<Item = (String, &'static str)> + '_ {
    MEDIA
        .captures_iter(text)
        .filter_map(|groups| {
            (1..=4)
                .find_map(|i| groups.get(i))
                .and_then(|m| artifact(m.as_str(), true))
        })
        .chain(REFERENCES.captures_iter(text).filter_map(|groups| {
            let value = (1..=3).find_map(|i| groups.get(i))?.as_str();
            artifact(value, false)
        }))
}

fn artifact(candidate: &str, explicit: bool) -> Option<(String, &'static str)> {
    let candidate = candidate.trim().trim_end_matches([')', ',', '.', ';', '*']);
    let decoded;
    let value = if let Some(encoded) = candidate.strip_prefix("#media:") {
        decoded = decode_media_path(encoded)?;
        decoded.as_str()
    } else {
        candidate
    };
    let lower = value.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or_default();
    let suffix = path.rsplit_once('.').map(|(_, suffix)| suffix);
    let url = lower.starts_with("http://") || lower.starts_with("https://");
    let file = value.starts_with(['/', '~'])
        || value.starts_with("./")
        || value.starts_with("../")
        || value.starts_with(r".\")
        || value.starts_with(r"..\")
        || value.starts_with(r"\\")
        || value
            .as_bytes()
            .get(1..3)
            .is_some_and(|start| matches!(start, b":/" | b":\\"));
    if !explicit
        && (path.contains("/.cache/pip/")
            || path.contains("/packages/")
                && url
                && (path.ends_with(".whl") || path.ends_with(".whl.metadata")))
    {
        return None;
    }
    let kind = if lower.starts_with("data:image/") {
        return Some(("Inline image".into(), "Image"));
    } else if (file || url)
        && matches!(
            suffix,
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp")
        )
    {
        "Image"
    } else if url {
        "Link"
    } else if file
        && (explicit
            || matches!(
                suffix,
                Some(
                    "pdf"
                        | "txt"
                        | "json"
                        | "md"
                        | "csv"
                        | "xls"
                        | "xlsx"
                        | "doc"
                        | "docx"
                        | "ppt"
                        | "pptx"
                        | "html"
                        | "zip"
                        | "tar"
                        | "gz"
                        | "avi"
                        | "flac"
                        | "m4a"
                        | "mkv"
                        | "mp3"
                        | "ogg"
                        | "opus"
                        | "wav"
                        | "webm"
                        | "mp4"
                        | "mov"
                )
            ))
    {
        "File"
    } else {
        return None;
    };
    Some((value.into(), kind))
}

fn decode_media_path(encoded: &str) -> Option<String> {
    let mut bytes = encoded.bytes();
    let mut decoded = Vec::with_capacity(encoded.len());
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'%' {
            let high = (bytes.next()? as char).to_digit(16)? as u8;
            let low = (bytes.next()? as char).to_digit(16)? as u8;
            high * 16 + low
        } else {
            byte
        });
    }
    String::from_utf8(decoded).ok()
}

fn artifact_name(value: &str) -> String {
    let path = value.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(value).to_owned()
}

#[derive(Serialize)]
pub struct Routines {}

impl Method for Routines {
    const NAME: &'static str = "/api/cron/jobs";
    const HTTP_GET: bool = true;
    type Reply = Vec<Routine>;
}

#[derive(Deserialize)]
pub struct Routine {
    id: String,
    name: Option<String>,
    enabled: bool,
    state: Option<String>,
    schedule_display: Option<String>,
    last_status: Option<String>,
    last_delivery_error: Option<String>,
}

impl Routine {
    pub fn row(self) -> (String, String) {
        let state = match self.state.as_deref() {
            Some("running") => "Running",
            Some("completed") => "Finished",
            Some("error") => "Needs attention",
            _ if self.last_status.as_deref() == Some("error")
                || self.last_delivery_error.is_some() =>
            {
                "Needs attention"
            }
            Some("paused" | "disabled") => "Paused",
            _ if !self.enabled => "Paused",
            _ => "Scheduled",
        };
        let detail = self
            .schedule_display
            .filter(|schedule| !schedule.is_empty())
            .map_or_else(|| state.into(), |schedule| format!("{state} · {schedule}"));
        (
            self.name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(self.id),
            detail,
        )
    }
}

#[derive(Serialize)]
pub struct CreateRoutine {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub schedule: String,
    pub prompt: String,
    pub deliver: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routine_lifetime: Option<crate::routines::Lifetime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routine_notify: Option<crate::routines::Notify>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_agent: Option<bool>,
}

impl Method for CreateRoutine {
    const NAME: &'static str = "/api/cron/jobs";
    const HTTP_POST: bool = true;
    type Reply = Routine;
}
