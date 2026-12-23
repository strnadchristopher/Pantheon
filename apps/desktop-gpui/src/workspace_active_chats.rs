//! The Active list every client shares (`active_chats`, D7) and each row's latest line
//! (`session_latest`, D4).
//!
//! The gateway owns Active: opening a chat here adds it, closing its tile removes it, and every
//! change on any client arrives as `active_chats.changed` with the whole list. The sidebar's Active
//! group is that list, so a chat closed on the phone leaves it here at once, and its tile closes
//! with it (`closed`). A chat that left Active by being archived keeps its tile: someone may be
//! reading it. What is opened or closed while the gateway is away is told on the next connection.
//! An older gateway answers "unknown method" and Active stays "the chats open in a tile here".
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
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Call {
    Read,
    /// The chat, and which of this window's opens and closes it was.
    Add(String, u64),
    Remove(String, u64),
}

#[derive(Default)]
pub(crate) struct Shared {
    /// The gateway serves the shared list. False until it answered, and on an older gateway.
    pub supported: bool,
    pub revision: u64,
    pub rows: Vec<SessionRow>,
    /// Pushed row lines by session id; newer than anything a listed row carries.
    latest: HashMap<String, (f64, String)>,
    /// Chats a person closed on any client and nobody opened since.
    closed: BTreeSet<String>,
    /// Opened (true) or closed here, and not yet answered by the gateway.
    owed: BTreeMap<String, (bool, u64)>,
    sequence: u64,
    /// The active tile was closed from elsewhere: take the keys back if they went with it.
    pub(crate) refocus: bool,
}

impl Shared {
    /// The connection is gone. What the gateway was not told yet waits for the next one.
    pub(crate) fn disconnect(&mut self) {
        *self = Self {
            owed: std::mem::take(&mut self.owed),
            sequence: self.sequence,
            refocus: self.refocus,
            ..Self::default()
        };
    }

    fn owe(&mut self, session_id: &str, open: bool) -> Call {
        self.sequence += 1;
        self.owed
            .insert(session_id.to_owned(), (open, self.sequence));
        Self::told(session_id, open, self.sequence)
    }

    fn told(session_id: &str, open: bool, sequence: u64) -> Call {
        if open {
            Call::Add(session_id.to_owned(), sequence)
        } else {
            Call::Remove(session_id.to_owned(), sequence)
        }
    }

    /// The gateway answered this open or close. A later one for the same chat is still owed.
    fn settle(&mut self, call: &Call) {
        if let Call::Add(id, sequence) | Call::Remove(id, sequence) = call
            && self.owed.get(id).is_some_and(|(_, last)| last == sequence)
        {
            self.owed.remove(id);
        }
    }

    /// Whether a tile showing this chat should close: closed somewhere, and not just opened here.
    fn closed_elsewhere(&self, session_id: &str) -> bool {
        self.closed.contains(session_id) && !self.owed.contains_key(session_id)
    }

    /// Take a list the gateway sent, unless it is older than the one held.
    pub(crate) fn install(&mut self, list: ActiveChats) -> bool {
        if self.supported && list.revision < self.revision {
            return false;
        }
        self.supported = true;
        self.revision = list.revision;
        self.rows = list.sessions;
        self.closed = list.closed.into_iter().collect();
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
        if !session_id.is_empty() {
            let call = self.active_chats.owe(session_id, true);
            self.tell_active(call, cx);
        }
    }

    /// A saved workspace, the Updates chat or a pick shows a chat that was closed before: tell the
    /// gateway it is open again, or its earlier close would shut the tile at once.
    pub(super) fn reopen_closed_chat(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if self.active_chats.closed_elsewhere(session_id) {
            self.active_chat_opened(session_id, cx);
        }
    }

    /// The person closed `session_id`'s tile: it leaves Active on every client. The gateway
    /// deletes a chat nobody ever wrote in, and lets a running turn finish in the background.
    pub(super) fn active_chat_closed(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if !session_id.is_empty() {
            let call = self.active_chats.owe(session_id, false);
            self.tell_active(call, cx);
        }
    }

    /// Send one open or close. Before the list was read it stays owed: the read's reply sends it.
    fn tell_active(&mut self, call: Call, cx: &mut Context<Self>) {
        if !self.active_chats.supported {
            return;
        }
        let operation = Operation::ActiveChats(call.clone());
        match call {
            Call::Read => self.call(operation, ReadActiveChats {}, cx),
            Call::Add(session_id, _) => self.call(operation, AddActiveChat { session_id }, cx),
            Call::Remove(session_id, _) => {
                self.call(operation, RemoveActiveChat { session_id }, cx)
            }
        };
    }

    /// Close the tiles of chats a person closed on another client. Work goes on in the background
    /// and unsent words are parked, as when closing here. A tile in a call, dictating or holding
    /// files, and one shown in a board's or Oracle's panel, stays until it is free.
    pub(super) fn close_chats_closed_elsewhere(&mut self, cx: &mut Context<Self>) {
        if self.active_chats.closed.is_empty() {
            return;
        }
        let gone: Vec<u64> = self
            .layout_tiles()
            .filter(|tile| {
                tile.stored
                    .as_deref()
                    .is_some_and(|id| self.active_chats.closed_elsewhere(id))
                    && self.boards.shown != Some(tile.key)
                    && !self.voice.has_call(tile.key)
                    && tile.recorder.is_none()
                    && !tile.transcribing
                    && !tile.staging
                    && !tile.picking_attachments
                    && !Self::holds_attachments(tile)
            })
            .map(|tile| tile.key)
            .collect();
        for key in gone {
            let parks = self
                .tabs
                .iter()
                .any(|tile| tile.key == key && Self::needs_parking(tile, cx));
            if parks && !self.make_parking_room() {
                continue;
            }
            if self.leave_layout(key, true, cx) {
                self.active_chats.refocus = true;
            }
        }
    }

    fn install_active(&mut self, mut list: ActiveChats, cx: &mut Context<Self>) {
        list.sessions.retain(|row| self.listed_chat(row));
        if self.active_chats.install(list) {
            self.close_chats_closed_elsewhere(cx);
            cx.notify();
        }
    }

    pub(super) fn active_chats_reply(&mut self, call: Call, reply: Reply, cx: &mut Context<Self>) {
        self.active_chats.settle(&call);
        match reply.decode::<ReadActiveChats>() {
            Ok(list) => {
                self.install_active(list, cx);
                if call == Call::Read {
                    for (id, (open, sequence)) in self.active_chats.owed.clone() {
                        self.tell_active(Shared::told(&id, open, sequence), cx);
                    }
                }
            }
            // An older gateway: Active stays the chats open here. A refused add or remove
            // changes nothing; the next push or read says what is true.
            Err(_) if call == Call::Read => {
                self.active_chats = Shared::default();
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
                    self.install_active(list, cx);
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
            closed: Vec::new(),
        }
    }

    fn closed(revision: u64, ids: &[&str]) -> ActiveChats {
        ActiveChats {
            closed: ids.iter().map(|id| (*id).to_owned()).collect(),
            ..list(revision, &[])
        }
    }

    #[test]
    fn a_chat_closed_elsewhere_closes_here_and_an_archived_one_does_not() {
        let mut shared = Shared::default();
        shared.install(list(1, &["a", "b"]));
        shared.install(closed(2, &["a"]));
        assert!(shared.closed_elsewhere("a"));
        // "b" left Active without anyone closing it.
        assert!(!shared.closed_elsewhere("b"));
    }

    #[test]
    fn a_chat_opened_here_again_is_not_closed_by_its_earlier_close() {
        let mut shared = Shared::default();
        shared.install(list(1, &["a"]));
        let first = shared.owe("a", true);
        let close = shared.owe("a", false);
        let again = shared.owe("a", true);
        shared.settle(&first);
        shared.settle(&close);
        shared.install(closed(2, &["a"]));
        assert!(!shared.closed_elsewhere("a"));
        shared.settle(&again);
        shared.install(list(3, &["a"]));
        assert!(!shared.closed_elsewhere("a"));
    }

    #[test]
    fn what_was_closed_while_away_is_still_owed_on_the_next_connection() {
        let mut shared = Shared::default();
        shared.install(list(9, &["a"]));
        shared.owe("a", false);
        shared.disconnect();
        assert!(!shared.supported);
        assert_eq!(shared.owed.get("a"), Some(&(false, 1)));
        // Another gateway may count from a lower revision.
        assert!(shared.install(list(2, &["a"])));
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
