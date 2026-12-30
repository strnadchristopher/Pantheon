//! A local admission survives creation, staging and reconnect with one idempotency key.
use crate::wire::Attachment;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OptimisticSend {
    pub id: String,
    pub text: String,
    pub typed: bool,
    #[serde(default, skip_serializing_if = "crate::conclave::View::is_main")]
    pub audience: crate::conclave::View,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub attachment_names: Vec<String>,
    pub message_floor: usize,
    /// The newest stored row when it was sent, for a transcript later held only in part.
    #[serde(default)]
    pub after_row: Option<u64>,
    pub phase: Phase,
    /// `Failed`, but only for now: it is sent again under the same id without the person.
    #[serde(default)]
    pub held: bool,
    /// Written while the chat was still connecting: it has never left this window.
    #[serde(default)]
    pub unsent: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Preparing,
    Sending,
    Failed { uncertain: bool },
    Acknowledged,
}
impl OptimisticSend {
    pub fn new(id: String, text: String, typed: bool, message_floor: usize) -> Self {
        Self {
            id,
            text,
            typed,
            audience: Default::default(),
            message_floor,
            after_row: None,
            attachments: Vec::new(),
            attachment_names: Vec::new(),
            phase: Phase::Preparing,
            held: false,
            unsent: false,
        }
    }
    pub fn in_flight(&self) -> bool {
        matches!(self.phase, Phase::Preparing | Phase::Sending)
    }
    pub fn visible(&self) -> bool {
        self.phase != Phase::Acknowledged
    }
    pub fn fail(&mut self, uncertain: bool) {
        if self.visible() {
            self.phase = Phase::Failed { uncertain };
            self.held = false;
        }
    }
    /// The connection dropped or the gateway stayed silent. The message waits and goes again.
    pub fn hold(&mut self) {
        if self.in_flight() {
            self.fail(true);
            self.held = true;
        }
    }
    /// The chat is on screen but not connected yet. The message goes once it is.
    pub fn hold_unsent(&mut self) {
        self.hold();
        self.unsent = self.held;
    }
    pub fn waiting(&self) -> bool {
        self.held && matches!(self.phase, Phase::Failed { .. })
    }
    /// Failed for good: only the person can retry or edit it.
    pub fn needs_person(&self) -> bool {
        !self.held && matches!(self.phase, Phase::Failed { .. })
    }
    /// A send read back from disk. Files that were never uploaded died with the process.
    pub fn restore(&mut self) {
        if (self.phase == Phase::Preparing || self.unsent)
            && !self.attachment_names.is_empty()
            && self.attachments.is_empty()
        {
            self.fail(true);
        } else {
            self.hold();
        }
    }
    pub fn retry(&mut self) -> bool {
        if matches!(self.phase, Phase::Failed { .. }) {
            self.phase = Phase::Preparing;
            self.held = false;
            self.unsent = false;
            true
        } else {
            false
        }
    }
    /// The held rows now start elsewhere in the chat: find the floor among them again.
    pub fn rebase(&mut self, rows: impl ExactSizeIterator<Item = Option<u64>>) {
        let count = rows.len();
        self.message_floor = match self.after_row {
            Some(after) => rows
                .enumerate()
                .find(|(_, row)| row.is_some_and(|row| row > after))
                .map_or(count, |(index, _)| index),
            None => self.message_floor.min(count),
        };
    }
    pub fn acknowledge(&mut self) {
        self.phase = Phase::Acknowledged;
    }
    pub fn reconcile<'a>(
        &mut self,
        messages: impl Iterator<Item = (usize, &'a str, String)>,
    ) -> bool {
        // The same words from another device are not this message.
        if self.unsent || matches!(self.phase, Phase::Preparing) {
            return false;
        }
        if messages.into_iter().any(|(index, role, text)| {
            index >= self.message_floor && role == "user" && text == self.text
        }) {
            self.acknowledge();
            true
        } else {
            false
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn send() -> OptimisticSend {
        OptimisticSend::new("stable-key".into(), "hello".into(), true, 2)
    }
    #[test]
    fn a_partly_held_transcript_still_acknowledges_the_send_and_not_an_older_twin() {
        let mut draft = send();
        draft.message_floor = 500;
        draft.after_row = Some(40);
        draft.phase = Phase::Sending;
        draft.rebase([Some(39), Some(40), Some(41)].into_iter());
        assert_eq!(draft.message_floor, 2);
        assert!(!draft.reconcile([(0, "user", "hello".into())].into_iter()));
        assert!(draft.reconcile([(2, "user", "hello".into())].into_iter()));
    }
    #[test]
    fn new_chat_is_visible_before_a_session_exists() {
        let draft = send();
        assert!(draft.visible());
        assert_eq!(draft.phase, Phase::Preparing);
    }
    #[test]
    fn acknowledgement_replaces_pending_and_does_not_resurrect_on_late_failure() {
        let mut draft = send();
        draft.phase = Phase::Sending;
        draft.acknowledge();
        draft.fail(true);
        assert!(!draft.visible());
    }
    #[test]
    fn failed_retry_preserves_id_text_and_attachments() {
        let mut draft = send();
        draft.attachments.push(Attachment {
            path: "/fixture/image.png".into(),
            mime: "image/png".into(),
        });
        draft.fail(false);
        let original = draft.clone();
        assert!(draft.retry());
        assert_eq!(draft.id, original.id);
        assert_eq!(draft.text, original.text);
        assert_eq!(draft.attachments, original.attachments);
        assert!(!draft.retry());
    }
    #[test]
    fn reconnect_reconciles_only_a_new_matching_user_row() {
        let mut draft = send();
        draft.phase = Phase::Sending;
        draft.fail(true);
        assert!(
            !draft.reconcile(
                [
                    (0, "user", "hello".into()),
                    (2, "assistant", "hello".into())
                ]
                .into_iter()
            )
        );
        assert!(draft.reconcile([(2, "user", "hello".into())].into_iter()));
        assert!(!draft.visible());
    }
    #[test]
    fn a_dropped_send_waits_and_goes_again_but_a_refused_one_needs_the_person() {
        let mut dropped = send();
        dropped.phase = Phase::Sending;
        dropped.hold();
        assert!(dropped.waiting() && !dropped.needs_person() && dropped.visible());
        assert!(dropped.retry() && !dropped.waiting());
        assert_eq!(dropped.id, "stable-key");

        let mut refused = send();
        refused.fail(false);
        refused.hold();
        assert!(
            refused.needs_person(),
            "a later drop must not resend a refused message"
        );
    }
    #[test]
    fn a_restored_send_goes_again_unless_its_files_never_uploaded() {
        let mut sent = send();
        sent.phase = Phase::Sending;
        sent.restore();
        assert!(sent.waiting());
        let mut lost_files = send();
        lost_files.attachment_names.push("photo.png".into());
        lost_files.restore();
        assert!(lost_files.needs_person());
    }
    #[test]
    fn persisted_delivery_can_retry_after_reconnect() {
        let mut draft = send();
        draft.phase = Phase::Sending;
        let mut restored: OptimisticSend =
            serde_json::from_slice(&serde_json::to_vec(&draft).unwrap()).unwrap();
        restored.fail(true);
        assert!(restored.retry());
        assert_eq!(restored.id, draft.id);
    }

    #[test]
    fn an_unsent_message_is_not_taken_for_the_same_words_from_elsewhere() {
        let mut send = OptimisticSend::new("one".into(), "yes".into(), true, 2);
        send.hold_unsent();
        assert!(send.waiting());
        let rows = || [(5, "user", "yes".to_owned())].into_iter();
        assert!(!send.reconcile(rows()));
        assert!(send.retry(), "it still goes once the chat is connected");
        assert_eq!((send.id.as_str(), send.unsent), ("one", false));
        send.phase = Phase::Sending;
        assert!(
            send.reconcile(rows()),
            "a sent message is matched as before"
        );
    }

    #[test]
    fn an_unsent_message_whose_files_died_with_the_window_waits_for_the_person() {
        let mut send = OptimisticSend::new("one".into(), "look".into(), true, 0);
        send.attachment_names = vec!["photo.png".into()];
        send.hold_unsent();
        send.restore();
        assert!(send.needs_person(), "never sent without its file");
    }
}
