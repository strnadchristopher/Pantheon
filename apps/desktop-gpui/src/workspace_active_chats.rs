//! The Active list every client shares (`active_chats`, D7) and each row's latest line
//! (`session_latest`, D4).
//!
//! The gateway owns Active: opening a chat here adds it, closing its tile removes it, and every
//! change on any client arrives as `active_chats.changed` with the whole list. The sidebar's Active
//! group is that list, so a chat closed on the phone leaves it here at once. An older gateway
//! answers "unknown method" and Active stays "the chats open in a tile here".
//!
//! `session.latest` pushes the newest thing a chat did ("Editing workspace.rs", the last reply).
//! The line is kept beside the listed rows, so a page served from the list cache never puts an
//! older line back.
use super::{Operation, Workspace};
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{
        ActiveChats, AddActiveChat, Event, ReadActiveChats, RemoveActiveChat, SessionRow,
        latest_line,
    },
};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Call {
    Read,
    Add(String),
    Remove(String),
}

#[derive(Default)]
pub(crate) struct Shared {
    /// The gateway serves the shared list. False until it answered, and on an older gateway.
    pub supported: bool,
    pub revision: u64,
    pub rows: Vec<SessionRow>,
    /// Pushed row lines by session id; newer than anything a listed row carries.
    latest: HashMap<String, (f64, String)>,
}

impl Shared {
    /// Take a list the gateway sent, unless it is older than the one held.
    pub(crate) fn install(&mut self, list: ActiveChats) -> bool {
        if self.supported && list.revision < self.revision {
            return false;
        }
        self.supported = true;
        self.revision = list.revision;
        self.rows = list.sessions;
        true
    }

    /// Every id a listed chat answers to (its own and its lineage's newest).
    pub(crate) fn ids(&self) -> BTreeSet<String> {
        self.rows
            .iter()
            .flat_map(|row| [Some(row.session_id.clone()), row.resolved_id.clone()])
            .flatten()
            .collect()
    }

    pub(crate) fn rank(&self, session: &SessionRow) -> Option<usize> {
        self.rows.iter().position(|row| {
            row.session_id == session.session_id
                || row.resolved_id.as_deref() == Some(session.session_id.as_str())
                || session.resolved_id.as_deref() == Some(row.session_id.as_str())
                || (row.resolved_id.is_some() && row.resolved_id == session.resolved_id)
        })
    }

    fn update_line(&mut self, session: String, line: String, at: f64) -> bool {
        match self.latest.get_mut(&session) {
            Some((last_at, _)) if at < *last_at => false,
            Some((last_at, last_line)) => {
                *last_at = at;
                if *last_line == line {
                    return false;
                }
                *last_line = line;
                true
            }
            None => {
                self.latest.insert(session, (at, line));
                true
            }
        }
    }

    /// The line a row shows: the newest push, else what the list carried.
    pub(crate) fn line(&self, row: &SessionRow) -> Option<String> {
        [Some(&row.session_id), row.resolved_id.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|id| self.latest.get(id))
            .max_by(|(a, _), (b, _)| a.total_cmp(b))
            .map(|(_, line)| line.clone())
            .or_else(|| row.latest.clone())
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
    }
}

impl Workspace {
    /// On every (re)connect: the list as the gateway holds it now.
    pub(super) fn read_active_chats(&mut self, cx: &mut Context<Self>) {
        if !self.gateway_features.contains("active_chats") {
            return;
        }
        self.call(Operation::ActiveChats(Call::Read), ReadActiveChats {}, cx);
    }

    /// The person opened `session_id` here: it is Active on every client.
    pub(super) fn active_chat_opened(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if self.active_chats.supported && !session_id.is_empty() {
            self.call(
                Operation::ActiveChats(Call::Add(session_id.to_owned())),
                AddActiveChat {
                    session_id: session_id.to_owned(),
                },
                cx,
            );
        }
    }

    /// The person closed `session_id`'s tile: it leaves Active on every client. The gateway
    /// deletes a chat nobody ever wrote in, and lets a running turn finish in the background.
    pub(super) fn active_chat_closed(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if !self.active_chats.supported || session_id.is_empty() {
            return;
        }
        self.call(
            Operation::ActiveChats(Call::Remove(session_id.to_owned())),
            RemoveActiveChat {
                session_id: session_id.to_owned(),
            },
            cx,
        );
    }

    pub(super) fn active_chats_reply(&mut self, call: Call, reply: Reply, cx: &mut Context<Self>) {
        match reply.decode::<ReadActiveChats>() {
            Ok(list) => {
                let list = ActiveChats {
                    sessions: list
                        .sessions
                        .into_iter()
                        .filter(|row| self.listed_chat(row))
                        .collect(),
                    ..list
                };
                if self.active_chats.install(list) {
                    cx.notify();
                }
            }
            // An older gateway: Active stays the chats open here. A refused add or remove
            // changes nothing; the next push or read says what is true.
            Err(_) if call == Call::Read => {
                self.active_chats = Default::default();
                cx.notify();
            }
            Err(_) => {}
        }
    }

    /// `active_chats.changed` and `session.latest`, which name no tile. True when handled.
    pub(super) fn shared_row_event(&mut self, event: &Event, cx: &mut Context<Self>) -> bool {
        match event.kind.as_str() {
            "active_chats.changed" => {
                // A host-wide socket hears sibling profiles too.
                let profile = event.text("profile_id");
                if let (Some(profile), Some(identity)) = (profile, self.identity.as_ref())
                    && profile != identity.profile_id
                {
                    return true;
                }
                if let Ok(list) = serde_json::from_value::<ActiveChats>(event.payload.clone()) {
                    let list = ActiveChats {
                        sessions: list
                            .sessions
                            .into_iter()
                            .filter(|row| self.listed_chat(row))
                            .collect(),
                        ..list
                    };
                    if self.active_chats.install(list) {
                        cx.notify();
                    }
                }
                // Also pushed when finished board work moves to the Archive, or back.
                self.chats_moved(cx);
                true
            }
            "session.latest" => {
                if let Some((session, line)) = latest_line(event)
                    && self.active_chats.update_line(
                        session,
                        line,
                        event.payload["at"].as_f64().unwrap_or_default(),
                    )
                {
                    cx.notify();
                }
                // A tile showing this chat still hears its own events.
                false
            }
            _ => false,
        }
    }

    /// Read the sidebar's chats again, and the Archive while it is on screen.
    fn chats_moved(&mut self, cx: &mut Context<Self>) {
        self.relist = self.listing;
        self.refresh_list(false, cx);
        if self.shell.archived.open {
            self.list_archived(false, cx);
        }
    }

    /// The chats the sidebar's Active group lists: the shared list, or (older gateway) the chats
    /// open in a tile here.
    pub(crate) fn active_group(&self) -> BTreeSet<String> {
        if self.active_chats.supported {
            self.active_chats.ids()
        } else {
            self.open_chats()
        }
    }

    /// What the journeys read: whether the list is shared, its order, and each row's line.
    pub(crate) fn active_chats_observation(&self) -> serde_json::Value {
        let lines: serde_json::Map<String, serde_json::Value> = self
            .rows
            .iter()
            .chain(self.active_chats.rows.iter())
            .filter_map(|row| {
                let line = self.active_chats.line(row)?;
                Some((super::shell_state::session_id(row), line.into()))
            })
            .collect();
        serde_json::json!({
            "shared": self.active_chats.supported,
            "revision": self.active_chats.revision,
            "group": self.active_group(),
            "lines": lines,
        })
    }

    /// Active chats the listed page does not carry (opened long ago, or on another client).
    pub(crate) fn active_rows_beyond(&self, listed: &[SessionRow]) -> Vec<SessionRow> {
        if !self.active_chats.supported {
            return Vec::new();
        }
        self.active_chats
            .rows
            .iter()
            .filter(|row| {
                !listed.iter().any(|known| {
                    known.session_id == row.session_id
                        || known.resolved_id.as_deref() == Some(row.session_id.as_str())
                        || row.resolved_id.as_deref() == Some(known.session_id.as_str())
                        || (known.resolved_id.is_some() && known.resolved_id == row.resolved_id)
                })
            })
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, latest: Option<&str>) -> SessionRow {
        serde_json::from_value(serde_json::json!({
            "session_id": id, "title": id, "running": false, "latest": latest,
        }))
        .unwrap()
    }

    fn list(revision: u64, ids: &[&str]) -> ActiveChats {
        ActiveChats {
            revision,
            sessions: ids.iter().map(|id| row(id, None)).collect(),
        }
    }

    #[test]
    fn a_newer_list_replaces_the_held_one_and_an_older_one_is_ignored() {
        let mut shared = Shared::default();
        assert!(shared.install(list(4, &["a", "b"])));
        assert!(shared.install(list(5, &["b"])));
        assert_eq!(shared.ids(), BTreeSet::from(["b".to_owned()]));
        // A reply that left before the push arrives after it: it must not bring "a" back.
        assert!(!shared.install(list(4, &["a", "b"])));
        assert_eq!(shared.ids(), BTreeSet::from(["b".to_owned()]));
    }

    #[test]
    fn a_pushed_line_wins_over_the_listed_one_and_blank_shows_nothing() {
        let mut shared = Shared::default();
        let listed = row("a", Some("Fixed the build"));
        assert_eq!(shared.line(&listed).as_deref(), Some("Fixed the build"));
        assert!(shared.update_line("a".into(), "Running tests".into(), 2.0));
        assert!(!shared.update_line("a".into(), "Reading files".into(), 1.0));
        assert_eq!(shared.line(&listed).as_deref(), Some("Running tests"));
        assert_eq!(shared.line(&row("b", Some("  "))), None);
        assert_eq!(shared.line(&row("c", None)), None);
    }

    #[test]
    fn the_latest_push_names_its_chat() {
        let event: Event = serde_json::from_value(serde_json::json!({
            "type": "session.latest", "session_id": "a",
            "payload": {"session_id": "a", "latest": "Editing workspace.rs", "latest_kind": "action"},
        }))
        .unwrap();
        assert_eq!(
            latest_line(&event),
            Some(("a".to_owned(), "Editing workspace.rs".to_owned()))
        );
    }
}
