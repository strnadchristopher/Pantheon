//! Message mutations use the canonical owner's revision and generation fences.
use super::*;
use serde::Serialize;

#[derive(Debug, Serialize)]
struct Mutation {
    session_id: String,
    request_id: String,
    operation: &'static str,
    expected_revision: u64,
    expected_generation: u64,
    payload: serde_json::Value,
}
impl Method for Mutation {
    const NAME: &'static str = "session.mutate";
    type Reply = serde_json::Value;
}
pub(super) enum Pending {
    Rewind {
        key: u64,
        text: String,
        typed: bool,
    },
    Branch {
        key: u64,
    },
    /// `/new` in a chat: the same tile starts over, as the CLI's `/new` does.
    Reset {
        key: u64,
        text: String,
    },
}
impl Pending {
    fn key(&self) -> u64 {
        match self {
            Self::Rewind { key, .. } | Self::Branch { key } | Self::Reset { key, .. } => *key,
        }
    }
}

impl Workspace {
    /// `/new` typed in a chat: the gateway's `reset` gives the chat an empty
    /// transcript, so the model forgets the old history, and the tile stays where
    /// it is. Oracle, board threads and ordinary chats all take this path. A tile
    /// with no session yet is already fresh. False when the reset could not be sent;
    /// the tile's notice then says why and the typed text stays.
    pub(super) fn reset_in_place(&mut self, key: u64, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_ref(key) else {
            return false;
        };
        if tile.session.is_none() {
            return true;
        }
        if tile.running || tile.submission.pending().is_some() {
            if let Some(tile) = self.tile_mut(key) {
                tile.notice = Some("Stop the reply first, then /new starts over here.".into());
            }
            cx.notify();
            return false;
        }
        let sent = self.message_mutation(
            key,
            "reset",
            serde_json::json!({}),
            Pending::Reset {
                key,
                text: text.to_owned(),
            },
            cx,
        );
        if !sent && let Some(tile) = self.tile_mut(key) {
            tile.notice.get_or_insert_with(|| {
                "Could not start over. Reconnect and try /new again.".into()
            });
            cx.notify();
        }
        sent
    }

    pub(crate) fn edit_message(
        &mut self,
        key: u64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.running || tile.refreshing || tile.submission.pending().is_some() {
            return;
        }
        let Some(msg) = tile
            .messages
            .get(index)
            .filter(|m| m.role == "user" && !m.archived)
        else {
            return;
        };
        let Some(row) = msg.row_id else {
            tile.notice = Some("Reload this chat before editing this message".into());
            cx.notify();
            return;
        };
        let text = msg.text();
        let text = tile.take_references(&text, cx);
        tile.editing_message = Some(row);
        tile.draft
            .update(cx, |editor, cx| editor.set_text(text, cx));
        tile.draft.read(cx).focus.focus(window);
        self.active = key;
        cx.notify();
    }
    pub(crate) fn cancel_message_edit(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(tile) = self.tile_mut(key) {
            tile.editing_message = None;
        }
        cx.notify();
    }
    pub(crate) fn retry_message(&mut self, key: u64, index: usize, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let Some(user) = tile.messages[..index.min(tile.messages.len())]
            .iter()
            .rev()
            .find(|m| {
                m.role == "user"
                    && !m.archived
                    && !hermes_desktop_gpui::transcript::is_machine_notice(m)
            })
        else {
            return;
        };
        let Some(row) = user.row_id else {
            if let Some(tile) = self.tile_mut(key) {
                tile.notice = Some("Reload this chat before retrying this reply".into());
            }
            cx.notify();
            return;
        };
        self.rewind_message(key, row, user.text(), false, cx);
    }
    pub(super) fn rewind_message(
        &mut self,
        key: u64,
        row: u64,
        text: String,
        typed: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.message_mutation(
            key,
            "rewind",
            serde_json::json!({"target_message_id": row}),
            Pending::Rewind { key, text, typed },
            cx,
        )
    }
    pub(crate) fn fork_message(&mut self, key: u64, index: usize, cx: &mut Context<Self>) {
        if self.layout_full(cx) {
            return;
        }
        let Some(row) = self
            .tabs
            .iter()
            .find(|t| t.key == key)
            .and_then(|t| t.messages.get(index))
            .filter(|m| !m.archived)
            .and_then(|m| m.row_id)
        else {
            return;
        };
        self.message_mutation(
            key,
            "branch",
            serde_json::json!({"through_message_id": row}),
            Pending::Branch { key },
            cx,
        );
    }
    fn message_mutation(
        &mut self,
        key: u64,
        operation: &'static str,
        payload: serde_json::Value,
        pending: Pending,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.tile_ref(key) else {
            return false;
        };
        if tile.running
            || tile.refreshing
            || tile.submission.pending().is_some()
            || tile.submission.recovery().is_some()
            || self.boot != Boot::Ready
        {
            return false;
        }
        // An edited message is sent again with the chats it refers to; uploads cannot follow it.
        let edits = matches!(pending, Pending::Rewind { .. })
            && tile
                .editing_message
                .is_some_and(|row| payload["target_message_id"].as_u64() == Some(row));
        let blocked = tile
            .images
            .iter()
            .any(|image| !edits || image.reference.is_none() || image.source.is_some());
        if operation == "rewind" && blocked {
            if let Some(tile) = self.tile_mut(key) {
                tile.notice =
                    Some("Remove the attachments before editing or retrying a message".into());
            }
            cx.notify();
            return false;
        }
        let Some(session) = &tile.session else {
            return false;
        };
        let Some(revision) = session.revision else {
            if let Some(tile) = self.tile_mut(key) {
                tile.notice = Some("This backend cannot safely change message history. Update the backend and reload.".into());
            }
            cx.notify();
            return false;
        };
        let params = Mutation {
            session_id: session.session_id.clone(),
            request_id: Uuid::new_v4().to_string(),
            operation,
            expected_revision: revision,
            expected_generation: tile.generation,
            payload,
        };
        let sent = self.call(Operation::MessageAction(pending), params, cx);
        if let Some(tile) = self.tile_mut(key) {
            tile.refreshing = sent;
        }
        cx.notify();
        sent
    }
    pub(super) fn message_action_reply(
        &mut self,
        pending: Pending,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let key = pending.key();
        if let Some(tile) = self.tile_mut(key) {
            tile.refreshing = false;
        }
        match reply.decode::<Mutation>() {
            Ok(receipt) => match pending {
                Pending::Rewind { key, text, typed } => {
                    if let Some(tile) = self.tile_mut(key) {
                        tile.editing_message = None;
                        tile.selection.update(cx, |s, cx| {
                            s.anchor = None;
                            s.end = None;
                            s.menu = None;
                            s.texts.clear();
                            cx.notify();
                        });
                        // A submit failure still leaves the intended ask recoverable.
                        if tile.draft.read(cx).text.is_empty() {
                            tile.restore_message(&text, cx);
                        }
                    }
                    let Some(session_id) = self
                        .tabs
                        .iter()
                        .find(|t| t.key == key)
                        .and_then(|t| t.stored.clone())
                    else {
                        return;
                    };
                    let compact = self.compact_wire_supported();
                    let sent = self.call(
                        Operation::MessageRewound(key, text, typed),
                        Resume {
                            session_id,
                            display_projection: true,
                            omit_messages: false,
                            display_only: compact,
                            include_inventory: compact.then_some(false),
                            if_none_match: None,
                            after_message_count: None,
                            after_display_count: None,
                            prefix_etag: None,
                            compact_artifacts: false,
                        },
                        cx,
                    );
                    if let Some(tile) = self.tile_mut(key) {
                        tile.refreshing = sent;
                    }
                }
                Pending::Reset { key, .. } => {
                    if let Some(tile) = self.tile_mut(key) {
                        tile.editing_message = None;
                        tile.notice = None;
                        tile.reset_home_transcripts();
                        // The old transcript's fences describe a history that is gone.
                        tile.transcript_etag = None;
                        tile.prefix_etag = None;
                    }
                    self.resume(key, cx);
                }
                Pending::Branch { .. } => {
                    if let Some(id) = receipt.get("branched_session_id").and_then(|s| s.as_str()) {
                        self.next_tile += 1;
                        let mut tile = Tile::new(self.next_tile, cx);
                        tile.stored = Some(id.to_owned());
                        tile.title = "Forked chat".into();
                        Self::watch_draft(&tile.draft, cx);
                        let key = tile.key;
                        self.tabs.push(tile);
                        self.active = key;
                        self.focus_on_landing = true;
                        self.resume(key, cx);
                    }
                }
            },
            Err(reason) => {
                if let Some(tile) = self.tile_mut(key) {
                    if let Pending::Rewind { text, .. } | Pending::Reset { text, .. } = &pending {
                        if tile.draft.read(cx).text.is_empty() {
                            tile.restore_message(text, cx);
                        }
                    }
                    tile.notice = Some(if matches!(pending, Pending::Reset { .. }) {
                        format!(
                            "Could not start over: {reason}. Refreshing the chat; try /new again."
                        )
                    } else {
                        format!(
                            "Could not change this message: {reason}. Refreshing the chat; try the action again."
                        )
                    });
                }
                // Refresh fences and history after a refusal; never replay the mutation automatically.
                self.resume(key, cx);
            }
        }
        cx.notify();
    }
    pub(super) fn message_rewound(
        &mut self,
        key: u64,
        text: String,
        typed: bool,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let result = reply.into_hydrated_snapshot("session.resume");
        let ok = result.is_ok();
        self.snapshot(key, result, false, cx);
        let submitted = ok && self.submit_text(key, text.clone(), typed, cx);
        if !submitted && let Some(tile) = self.tile_mut(key) {
            // The ask may already be back on the composer as its words and chips.
            let references = tile
                .images
                .iter()
                .filter_map(|image| image.reference.as_deref())
                .collect::<Vec<_>>();
            let on_composer =
                hermes_desktop_gpui::session_ref::append(&tile.draft.read(cx).text, &references)
                    == hermes_desktop_gpui::session_ref::append(&text, &references);
            if !on_composer && tile.submission == Submission::Idle {
                tile.transition_submission(Submission::Recovery(Recovery {
                    text,
                    uncertain: false,
                }));
            }
        }
    }
}
