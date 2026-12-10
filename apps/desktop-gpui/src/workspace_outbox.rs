use super::{Boot, Operation, OutboxDelivery, OutboxPrompt, Workspace};
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{Submit, SubmitReply, WRITING_STYLE_CAPABILITY},
};
use uuid::Uuid;

impl Workspace {
    pub(super) fn enqueue_offline(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let editor = tile.draft.read(cx);
        if editor.is_composing() || editor.text.trim().is_empty() {
            return;
        }
        if tile.outbox.len() >= 16 || editor.text.len() > 64 * 1024 {
            tile.notice = Some("The offline queue is full or the message is too large".into());
            return;
        }
        tile.outbox.push(OutboxPrompt {
            id: Uuid::new_v4().to_string(),
            text: editor.text.clone(),
            typed: editor.has_typed_provenance(),
            delivery: OutboxDelivery::Queued,
        });
        tile.draft
            .update(cx, |editor, cx| editor.set_text(String::new(), cx));
        self.flush_workspace(cx);
    }

    pub(crate) fn drain_outbox(&mut self, key: u64, manual: bool, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
            return;
        };
        let Some(entry) = tile.outbox.first() else {
            return;
        };
        if tile.running
            || tile.refreshing
            || tile.submission.pending().is_some()
            || tile.submission.recovery().is_some()
            || !matches!(
                entry.delivery,
                OutboxDelivery::Queued
                    | OutboxDelivery::Failed {
                        retry_on_attach: true
                    }
            ) && !(manual && matches!(entry.delivery, OutboxDelivery::Failed { .. }))
        {
            return;
        }

        let Some(session) = tile.session.as_ref() else {
            if tile.stored.is_none() && tile.creating.is_none() {
                self.create_tile(key, None, cx);
            }
            return;
        };
        let id = entry.id.clone();
        let typed = entry.typed
            && self.runtime.as_ref().is_some_and(|runtime| {
                runtime
                    .capabilities
                    .iter()
                    .any(|capability| capability == WRITING_STYLE_CAPABILITY)
            });
        let submit = Submit {
            session_id: session.session_id.clone(),
            input_id: id.clone(),
            text: entry.text.clone(),
            typed_style: typed.then_some(true),
            queued: None,
            attachments: Vec::new(),
        };
        if self.call(Operation::DeliverOutbox(key, id), submit, cx)
            && let Some(entry) = self.tile_mut(key).and_then(|tile| tile.outbox.first_mut())
            && let Some(next) = entry.delivery.transition(OutboxDelivery::Sending)
        {
            entry.delivery = next;
            cx.notify();
        }
    }

    pub(super) fn outbox_reply(
        &mut self,
        key: u64,
        id: &str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let profile = self
            .identity
            .as_ref()
            .map(|identity| identity.profile_id.clone());
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(entry) = tile.outbox.first_mut().filter(|entry| entry.id == id) else {
            return;
        };
        let accepted = match reply.decode::<Submit>() {
            Ok(SubmitReply::Admission(ack)) => tile.session.as_ref().is_some_and(|session| {
                profile.as_ref() == Some(&ack.target.profile_id)
                    && ack.target.session_id == session.session_id
                    && ack.authority_epoch == session.authority_epoch
                    && matches!(ack.status.as_str(), "started" | "queued" | "terminal")
            }),
            Ok(SubmitReply::VoiceStopped { voice_stopped }) => voice_stopped,
            Err(_) => false,
        };
        let next = if accepted {
            OutboxDelivery::Sent
        } else {
            OutboxDelivery::Failed {
                retry_on_attach: false,
            }
        };
        if let Some(delivery) = entry.delivery.transition(next) {
            entry.delivery = delivery;
            if delivery == OutboxDelivery::Sent {
                tile.outbox.remove(0);
                self.flush_workspace(cx);
                // Use the owner's snapshot to display the admitted user row, including
                // when the acknowledgement is a replay of an earlier admission.
                self.resume(key, cx);
            }
        }
    }

    pub(crate) fn cancel_outbox(&mut self, key: u64, index: usize, cx: &mut Context<Self>) {
        if let Some(tile) = self.tile_mut(key)
            && tile
                .outbox
                .get(index)
                .is_some_and(|entry| entry.delivery != OutboxDelivery::Sending)
        {
            tile.outbox.remove(index);
            self.flush_workspace(cx);
            self.drain_outbox(key, false, cx);
            cx.notify();
        }
    }
}
