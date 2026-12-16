//! A project's decision ledger (`projects.decisions.*`, capability `project-decisions-v1`).
//!
//! The gateway owns the rows in the profile's projects database; this is the client's view of
//! one project at a time. Reads are fenced so a reply for an earlier project or an earlier read
//! never replaces a newer one, and every write answers with the row the gateway stored.
use crate::wire::Method;
use serde::{Deserialize, Serialize};

pub const CAPABILITY: &str = "project-decisions-v1";
/// Shown before "Show all".
pub const FIRST: usize = 3;

#[derive(Debug, Serialize)]
pub struct ListDecisions {
    pub project_id: String,
}
impl Method for ListDecisions {
    const NAME: &'static str = "projects.decisions.list";
    type Reply = DecisionPage;
}

#[derive(Debug, Serialize)]
pub struct SaveDecision {
    pub project_id: String,
    pub id: String,
    pub decision: String,
    pub rationale: String,
    /// Absent records a new decision; present corrects the one read at this revision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}
impl Method for SaveDecision {
    const NAME: &'static str = "projects.decisions.save";
    type Reply = DecisionReply;
}

#[derive(Debug, Serialize)]
pub struct ActDecision {
    pub project_id: String,
    pub id: String,
    pub revision: u64,
    pub action: &'static str,
}
impl Method for ActDecision {
    const NAME: &'static str = "projects.decisions.act";
    type Reply = DecisionReply;
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Decision {
    pub id: String,
    pub project_id: String,
    pub decision: String,
    #[serde(default)]
    pub rationale: String,
    pub revision: u64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub dismissed_at: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct DecisionPage {
    pub decisions: Vec<Decision>,
}

#[derive(Debug, Deserialize)]
pub struct DecisionReply {
    pub decision: Decision,
}

/// What a write was for, so its reply lands in the right place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    Save { project: String, id: String },
    Dismiss { project: String, id: String },
    Restore { project: String, id: String },
}

#[derive(Debug, Default)]
pub struct Ledger {
    /// The project these rows belong to.
    pub project: Option<String>,
    pub items: Vec<Decision>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    /// The fence of the read in flight.
    read: u64,
    /// A write in flight; its row's actions wait.
    pub writing: Option<Write>,
    /// The decision just dismissed, offered back with Restore.
    pub dismissed: Option<Decision>,
    /// A write's refusal, shown beside the ledger; the person's text is kept.
    pub notice: Option<String>,
    pub show_all: bool,
}

impl Ledger {
    /// Start a read for `project`, returning its fence. A different project starts clean.
    pub fn begin_read(&mut self, project: &str) -> u64 {
        if self.project.as_deref() != Some(project) {
            *self = Self {
                read: self.read,
                ..Self::default()
            };
            self.project = Some(project.to_owned());
        }
        self.read += 1;
        self.loading = true;
        self.error = None;
        self.read
    }

    /// A read's answer. Stale fences and other projects are ignored.
    pub fn finish_read(
        &mut self,
        project: &str,
        fence: u64,
        result: Result<Vec<Decision>, String>,
    ) -> bool {
        if self.project.as_deref() != Some(project) || fence != self.read {
            return false;
        }
        self.loading = false;
        match result {
            Ok(items) => {
                self.items = items;
                self.loaded = true;
            }
            // Keep what was shown; say it may be out of date.
            Err(reason) => self.error = Some(reason),
        }
        true
    }

    pub fn active(&self) -> impl Iterator<Item = &Decision> {
        self.items.iter().filter(|d| d.dismissed_at.is_none())
    }

    pub fn begin_write(&mut self, write: Write) -> bool {
        if self.writing.is_some() {
            return false;
        }
        self.notice = None;
        self.writing = Some(write);
        true
    }

    /// The gateway's stored row for `write`. Returns false when it belongs elsewhere.
    pub fn finish_write(&mut self, write: &Write, result: Result<Decision, String>) -> bool {
        if self.writing.as_ref() != Some(write) {
            return false;
        }
        self.writing = None;
        let project = match write {
            Write::Save { project, .. }
            | Write::Dismiss { project, .. }
            | Write::Restore { project, .. } => project,
        };
        if self.project.as_deref() != Some(project) {
            return true;
        }
        match result {
            Ok(row) => {
                self.items.retain(|known| known.id != row.id);
                if matches!(write, Write::Dismiss { .. }) {
                    self.dismissed = Some(row);
                } else {
                    if matches!(write, Write::Restore { .. }) {
                        self.dismissed = None;
                    }
                    self.items.push(row);
                }
                self.items.sort_by(|a, b| {
                    b.updated_at
                        .cmp(&a.updated_at)
                        .then_with(|| b.id.cmp(&a.id))
                });
            }
            Err(reason) => self.notice = Some(reason),
        }
        true
    }

    pub fn busy(&self) -> bool {
        self.writing.is_some()
    }
}

/// A refusal in plain words. A revision conflict means someone else changed the row.
pub fn refusal(reason: &str) -> String {
    // Transports spell the reason code either way ("revision_conflict", "revision conflict").
    let code = reason.to_ascii_lowercase().replace(' ', "_");
    if code.contains("revision_conflict") {
        "This decision changed elsewhere. The list was reloaded; check it and try again.".into()
    } else if code.contains("not_found") {
        "This project or decision no longer exists.".into()
    } else if code.contains("invalid_params") {
        "Write the decision in up to 500 characters (the reason in up to 2,000).".into()
    } else {
        format!("Couldn't save: {}", reason.lines().next().unwrap_or(reason))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decision(id: &str, at: i64) -> Decision {
        Decision {
            id: id.into(),
            project_id: "p".into(),
            decision: format!("Decision {id}"),
            rationale: String::new(),
            revision: 1,
            created_at: at,
            updated_at: at,
            dismissed_at: None,
        }
    }

    #[test]
    fn reads_for_an_older_fence_or_another_project_are_ignored() {
        let mut ledger = Ledger::default();
        let first = ledger.begin_read("p");
        let second = ledger.begin_read("p");
        assert!(!ledger.finish_read("p", first, Ok(vec![decision("old", 1)])));
        assert!(ledger.loading);
        assert!(ledger.finish_read("p", second, Ok(vec![decision("a", 2)])));
        assert_eq!(ledger.items.len(), 1);
        let other = ledger.begin_read("q");
        assert!(ledger.items.is_empty(), "another project starts clean");
        assert!(!ledger.finish_read("p", second, Ok(vec![decision("late", 3)])));
        assert!(ledger.finish_read("q", other, Err("gateway closed".into())));
        assert_eq!(ledger.error.as_deref(), Some("gateway closed"));
        assert!(!ledger.loaded);
    }

    #[test]
    fn writes_land_on_their_row_and_dismissal_can_be_restored() {
        let mut ledger = Ledger::default();
        let fence = ledger.begin_read("p");
        ledger.finish_read("p", fence, Ok(vec![decision("a", 2), decision("b", 1)]));
        let save = Write::Save {
            project: "p".into(),
            id: "c".into(),
        };
        assert!(ledger.begin_write(save.clone()));
        assert!(
            !ledger.begin_write(Write::Dismiss {
                project: "p".into(),
                id: "a".into()
            }),
            "one write at a time"
        );
        assert!(ledger.finish_write(&save, Ok(decision("c", 3))));
        assert_eq!(
            ledger
                .items
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>(),
            ["c", "a", "b"]
        );

        let dismiss = Write::Dismiss {
            project: "p".into(),
            id: "a".into(),
        };
        ledger.begin_write(dismiss.clone());
        let mut gone = decision("a", 4);
        gone.dismissed_at = Some(4);
        ledger.finish_write(&dismiss, Ok(gone));
        assert_eq!(ledger.active().count(), 2);
        assert_eq!(ledger.dismissed.as_ref().map(|d| d.id.as_str()), Some("a"));

        let restore = Write::Restore {
            project: "p".into(),
            id: "a".into(),
        };
        ledger.begin_write(restore.clone());
        ledger.finish_write(&restore, Ok(decision("a", 5)));
        assert!(ledger.dismissed.is_none());
        assert_eq!(ledger.items[0].id, "a");

        let failed = Write::Save {
            project: "p".into(),
            id: "a".into(),
        };
        ledger.begin_write(failed.clone());
        ledger.finish_write(&failed, Err(refusal("revision_conflict")));
        assert!(
            ledger
                .notice
                .as_deref()
                .unwrap()
                .contains("changed elsewhere")
        );
        assert_eq!(ledger.items.len(), 3, "a refused write changes nothing");
        assert_eq!(refusal("revision conflict"), refusal("revision_conflict"));
        assert!(refusal("Not found").contains("no longer exists"));
        assert!(refusal("gateway closed").starts_with("Couldn't save: gateway closed"));
    }
}
