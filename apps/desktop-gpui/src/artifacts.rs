//! What threads made (`artifacts.list`): one page at a time, newest first, for one kind and text.
//!
//! The gateway answers with what it has recorded and looks for more behind the read, so the newest
//! page is read again while it is on screen and joined to the older ones already here.
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// How soon the newest page is read again: while the gateway is still recording, and otherwise.
const RECORDING: Duration = Duration::from_secs(2);
const RESTING: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", from = "String")]
pub enum Kind {
    Image,
    WebApp,
    Report,
    File,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Image, Self::WebApp, Self::Report, Self::File];
}

/// A kind this build does not know is still a file it can open.
impl From<String> for Kind {
    fn from(kind: String) -> Self {
        match kind.as_str() {
            "image" => Self::Image,
            "web_app" => Self::WebApp,
            "report" => Self::Report,
            _ => Self::File,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub session_id: String,
    /// The title of the thread that made it.
    pub thread: String,
    pub path: String,
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ListArtifacts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Only those after this one (a page's `next`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}
impl Method for ListArtifacts {
    const NAME: &'static str = "artifacts.list";
    type Reply = Listed;
}

#[derive(Debug, Deserialize)]
pub struct Listed {
    pub artifacts: Vec<Artifact>,
    pub counts: HashMap<Kind, usize>,
    #[serde(default)]
    pub next: Option<String>,
    pub indexing: bool,
}

#[derive(Debug, Default)]
pub struct Gallery {
    kind: Option<Kind>,
    query: String,
    items: Vec<Artifact>,
    counts: HashMap<Kind, usize>,
    next: Option<String>,
    /// The read in flight, and the token its reply must carry.
    reading: Option<ListArtifacts>,
    token: u64,
    /// When the newest page last arrived for this kind and text.
    fresh: Option<Instant>,
    /// Newest pages in a row that came while the gateway was recording.
    recording: u32,
    failed: Option<String>,
}

impl Gallery {
    pub fn items(&self) -> &[Artifact] {
        &self.items
    }

    pub fn kind(&self) -> Option<Kind> {
        self.kind
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn count(&self, kind: Option<Kind>) -> usize {
        match kind {
            Some(kind) => self.counts.get(&kind).copied().unwrap_or_default(),
            None => self.counts.values().sum(),
        }
    }

    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    pub fn loaded(&self) -> bool {
        self.fresh.is_some() && self.failed.is_none()
    }

    /// The gateway is working through past threads. One short pass is not worth saying.
    pub fn gathering(&self) -> bool {
        self.recording > 1
    }

    /// Show another kind or text. What is here and still fits stays until the answer comes.
    pub fn choose(&mut self, kind: Option<Kind>, query: &str) -> bool {
        if self.kind == kind && self.query == query {
            return false;
        }
        self.kind = kind;
        self.query = query.to_owned();
        let query = query.to_lowercase();
        self.items.retain(|item| {
            kind.is_none_or(|kind| item.kind == kind)
                && (item.title.to_lowercase().contains(&query)
                    || item.thread.to_lowercase().contains(&query))
        });
        self.next = None;
        self.fresh = None;
        self.reading = None;
        true
    }

    /// Claim the read of the newest page.
    pub fn read_newest(&mut self) -> Option<(u64, ListArtifacts)> {
        self.begin(None)
    }

    /// Claim the newest page again once it is due.
    pub fn read_due(&mut self, now: Instant) -> Option<(u64, ListArtifacts)> {
        let every = if self.recording > 0 {
            RECORDING
        } else {
            RESTING
        };
        let due = self.fresh.is_none_or(|at| now.duration_since(at) >= every);
        (due && self.failed.is_none())
            .then(|| self.begin(None))
            .flatten()
    }

    /// Claim the page after the last one.
    pub fn read_older(&mut self) -> Option<(u64, ListArtifacts)> {
        if self.failed.is_some() {
            return None;
        }
        let next = self.next.clone()?;
        self.begin(Some(next))
    }

    fn begin(&mut self, before: Option<String>) -> Option<(u64, ListArtifacts)> {
        if self.reading.is_some() {
            return None;
        }
        self.failed = None;
        self.token += 1;
        let read = ListArtifacts {
            kind: self.kind,
            query: (!self.query.is_empty()).then(|| self.query.clone()),
            before,
        };
        self.reading = Some(read.clone());
        Some((self.token, read))
    }

    pub fn finish(&mut self, token: u64, reply: Result<Listed, String>, now: Instant) {
        if token != self.token {
            return;
        }
        let Some(read) = self.reading.take() else {
            return;
        };
        let page = match reply {
            Ok(page) => page,
            Err(reason) => {
                self.failed = Some(reason);
                return;
            }
        };
        self.counts = page.counts;
        if read.before.is_some() {
            self.items.extend(page.artifacts);
            self.next = page.next;
            return;
        }
        // The older pages still follow when the newest one ends inside what was here.
        let rest = (self.fresh.is_some() && page.next.is_some())
            .then(|| page.artifacts.last())
            .flatten()
            .and_then(|last| self.items.iter().position(|item| item.id == last.id))
            .map(|at| self.items.split_off(at + 1))
            .unwrap_or_default();
        if rest.is_empty() {
            self.next = page.next;
        }
        self.items = page.artifacts;
        self.items.extend(rest);
        self.recording = if page.indexing { self.recording + 1 } else { 0 };
        self.fresh = Some(now);
    }

    /// The connection is gone and the read with it.
    pub fn disconnect(&mut self) {
        self.reading = None;
    }

    /// The thread a stored file is read through.
    pub fn thread_of(&self, path: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|item| item.path == path)
            .map(|item| item.session_id.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(ids: &[&str], next: Option<&str>, indexing: bool) -> Result<Listed, String> {
        let artifacts = ids
            .iter()
            .map(|id| {
                json!({"id": id, "kind": if id.starts_with('i') { "image" } else { "report" },
                    "title": format!("Title {id}"), "session_id": "s", "thread": "Release",
                    "path": format!("/a/{id}"), "size": 3, "created_at": 1.5})
            })
            .collect::<Vec<_>>();
        Ok(serde_json::from_value(
            json!({"artifacts": artifacts, "counts": {"image": 2, "report": 1},
            "next": next, "indexing": indexing}),
        )
        .unwrap())
    }

    fn ids(gallery: &Gallery) -> Vec<&str> {
        gallery
            .items()
            .iter()
            .map(|item| item.id.as_str())
            .collect()
    }

    #[test]
    fn a_newer_page_joins_the_older_ones() {
        let (mut gallery, now) = (Gallery::default(), Instant::now());
        let (token, read) = gallery.read_newest().unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), json!({}));
        assert!(gallery.read_older().is_none() && gallery.read_newest().is_none());
        gallery.finish(token, page(&["i3", "i2"], Some("i2"), true), now);
        let (token, read) = gallery.read_older().unwrap();
        assert_eq!(read.before.as_deref(), Some("i2"));
        gallery.finish(token, page(&["i1"], None, false), now);
        assert_eq!(ids(&gallery), ["i3", "i2", "i1"]);
        assert!(gallery.read_due(now).is_none());
        let (token, _) = gallery.read_due(now + RECORDING).unwrap();
        gallery.finish(token, page(&["i4", "i3"], Some("i3"), false), now);
        assert_eq!(ids(&gallery), ["i4", "i3", "i2", "i1"]);
        assert!(gallery.read_older().is_none(), "the end was already here");
        // Nothing in common: the older pages may have a gap before them, so they are read again.
        let (token, _) = gallery.read_newest().unwrap();
        gallery.finish(token, page(&["i9", "i8"], Some("i8"), false), now);
        assert_eq!(ids(&gallery), ["i9", "i8"]);
        assert_eq!(
            gallery.read_older().unwrap().1.before.as_deref(),
            Some("i8")
        );
    }

    #[test]
    fn another_kind_keeps_what_fits_and_ignores_the_late_reply() {
        let (mut gallery, now) = (Gallery::default(), Instant::now());
        let (token, _) = gallery.read_newest().unwrap();
        gallery.finish(token, page(&["i1", "r1"], None, false), now);
        assert_eq!(
            (gallery.count(None), gallery.count(Some(Kind::File))),
            (3, 0)
        );
        let (late, _) = gallery.read_newest().unwrap();
        assert!(gallery.choose(Some(Kind::Report), "release"));
        assert!(!gallery.choose(Some(Kind::Report), "release"));
        assert_eq!(ids(&gallery), ["r1"]);
        let (token, read) = gallery.read_newest().unwrap();
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            json!({"kind": "report", "query": "release"})
        );
        gallery.finish(late, page(&["i1"], None, false), now);
        assert_eq!(ids(&gallery), ["r1"]);
        gallery.finish(token, page(&["r2", "r1"], None, false), now);
        assert_eq!(ids(&gallery), ["r2", "r1"]);
    }

    #[test]
    fn a_failed_read_keeps_what_was_shown_and_waits_to_be_asked() {
        let (mut gallery, now) = (Gallery::default(), Instant::now());
        let (token, _) = gallery.read_newest().unwrap();
        gallery.finish(token, page(&["i1"], Some("i1"), false), now);
        let (token, _) = gallery.read_older().unwrap();
        gallery.finish(token, Err("gateway closed".into()), now);
        assert_eq!(ids(&gallery), ["i1"]);
        assert!(gallery.read_due(now + RESTING).is_none() && gallery.read_older().is_none());
        assert!(gallery.read_newest().is_some() && gallery.failed().is_none());
    }

    #[test]
    fn a_kind_from_a_newer_gateway_is_a_file() {
        assert_eq!(
            serde_json::from_value::<Kind>(json!("song")).unwrap(),
            Kind::File
        );
    }
}
