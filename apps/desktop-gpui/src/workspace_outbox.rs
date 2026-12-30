use super::{Boot, Operation, OutboxDelivery, OutboxPrompt, Workspace};
use gpui::Context;
use hermes_desktop_gpui::{
    drafts::BusySend,
    gateway::Reply,
    wire::{
        Message, OUTBOX_REPLAY_CAPABILITY, OutboxSubmit, Submit, SubmitReply,
        WRITING_STYLE_CAPABILITY,
    },
};
use uuid::Uuid;

impl Workspace {
    pub(super) fn enqueue_offline(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let editor = tile.draft.read(cx);
        if editor.is_composing()
            || (editor.text.trim().is_empty() && tile.own_images().next().is_none())
        {
            return;
        }
        if tile.outbox.len() >= 16 || editor.text.len() > 64 * 1024 {
            tile.notice = Some("The offline queue is full or the message is too large".into());
            return;
        }
        tile.outbox.push(OutboxPrompt {
            id: Uuid::new_v4().to_string(),
            text: if editor.text.trim().is_empty() {
                super::ATTACHED_ONLY.into()
            } else {
                editor.text.clone()
            },
            typed: editor.has_typed_provenance() && tile.own_images().next().is_none(),
            attachments: Vec::new(),
            busy: None,
            audience: tile.transcript_view().unwrap_or_default(),
            files: if tile.transcript_view().is_some() {
                tile.own_images().map(|image| image.id).collect()
            } else {
                Vec::new()
            },
            delivery: OutboxDelivery::Queued,
        });
        tile.draft
            .update(cx, |editor, cx| editor.set_text(String::new(), cx));
        tile.sync_list_tail();
        tile.scroll_to_bottom();
        self.persist_workspace(cx);
        cx.notify();
    }

    pub(crate) fn drain_outbox(&mut self, key: u64, manual: bool, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if tile.refreshing {
            return;
        }
        let waiting = tile.optimistic.as_ref().is_some_and(|send| send.waiting());
        if tile.session.is_none() && tile.stored.is_some() && (waiting || !tile.outbox.is_empty()) {
            // The attach itself was refused. A good snapshot drains again.
            self.resume(key, cx);
            return;
        }
        // The dropped send is older than anything in the outbox, so it goes first.
        if waiting {
            self.retry_optimistic_send(key, cx);
            return;
        }
        let Some(entry) = tile.outbox.first() else {
            return;
        };
        if !entry.audience.is_main() && tile.transcript_view().is_none() {
            return;
        }
        let due = match entry.delivery {
            OutboxDelivery::Queued => true,
            OutboxDelivery::Failed { retry_on_attach } => retry_on_attach || manual,
            OutboxDelivery::Sending | OutboxDelivery::Sent => false,
        };
        if !due
            || tile.submission.pending().is_some()
            || tile.submission.recovery().is_some()
            || tile
                .optimistic
                .as_ref()
                .is_some_and(|send| send.in_flight())
        {
            return;
        }
        if entry.busy.is_some() {
            self.deliver_busy(key, cx);
            return;
        }
        if tile.running {
            return;
        }

        if tile.routing || tile.editing_effort {
            return;
        }
        let id = entry.id.clone();
        self.tile_mut(key).unwrap().routing_outbox = Some(id);
        if self.begin_routing(key, cx) {
            return;
        }
        self.tile_mut(key).unwrap().routing_outbox = None;
        self.deliver_outbox(key, cx);
    }

    /// Send the waiting message again after the contract's delay. A dropped connection cancels this:
    /// attaching drains by itself.
    pub(super) fn retry_delivery_later(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let delay = hermes_desktop_gpui::delivery::retry_delay(tile.send_attempts, rand::random());
        tile.send_attempts = tile.send_attempts.saturating_add(1);
        let connection = self.connection;
        let timer = cx.background_executor().timer(delay);
        cx.spawn(async move |app, cx| {
            timer.await;
            let _ = app.update(cx, |app, cx| {
                if app.connection == connection {
                    app.drain_outbox(key, false, cx);
                }
            });
        })
        .detach();
        self.schedule_save(cx);
        cx.notify();
    }

    /// Keep an unanswered send and try it again under the same id.
    pub(super) fn hold_optimistic_send(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(tile) = self.tile_mut(key) {
            if let Some(send) = &mut tile.optimistic {
                send.hold();
            }
            tile.sync_list_tail();
        }
        self.retry_delivery_later(key, cx);
    }

    fn deliver_outbox(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let Some(entry) = tile.outbox.first() else {
            return;
        };
        let Some(_) = tile.session.as_ref() else {
            if tile.stored.is_none() && tile.creating.is_none() {
                self.create_tile(key, None, cx);
            }
            return;
        };
        let split = tile.transcript_view().is_some();
        let images = || {
            tile.images
                .iter()
                .filter(|image| !split || entry.files.contains(&image.id))
        };
        if images().any(|image| image.staged.is_none() && image.reference.is_none()) {
            self.stage_attachment(key, None, cx);
            return;
        }
        let references = images()
            .filter_map(|image| image.reference.clone())
            .collect::<Vec<_>>();
        let staged = images()
            .filter_map(|image| image.staged.clone())
            .collect::<Vec<_>>();
        let audience = entry.audience;
        let id = entry.id.clone();
        let typed = entry.typed && self.has_capability(WRITING_STYLE_CAPABILITY);
        let mut text = entry.text.clone();
        for reference in references {
            if !text.contains(&reference) {
                text.push_str("\n\n");
                text.push_str(&reference);
            }
        }
        let attachments = if staged.is_empty() {
            entry.attachments.clone()
        } else {
            staged
        };
        if let Some(tile) = self.tile_mut(key) {
            if let Some(entry) = tile.outbox.first_mut() {
                entry.text = text.clone();
                entry.attachments = attachments.clone();
                if split {
                    let files = std::mem::take(&mut entry.files);
                    tile.images.retain(|image| !files.contains(&image.id));
                } else {
                    tile.images.clear();
                }
            }
        }
        let session_id = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .and_then(|tile| tile.session.as_ref())
            .map(|session| session.session_id.clone())
            .unwrap_or_default();
        let submit = Submit {
            session_id,
            input_id: id.clone(),
            text,
            typed_style: (typed && attachments.is_empty()).then_some(true),
            queued: None,
            attachments,
            enhance: self.enhance_flag(),
            voice: None,
        };
        let outbox_replay = self.has_capability(OUTBOX_REPLAY_CAPABILITY);
        let request = OutboxSubmit {
            submit,
            outbox_replay,
        };
        if self.call(
            Operation::DeliverOutbox(key, id),
            hermes_desktop_gpui::conclave::SubmitInView {
                submit: request,
                audience,
            },
            cx,
        ) && let Some(entry) = self.tile_mut(key).and_then(|tile| tile.outbox.first_mut())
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
        if reply.retryable() {
            if let Some(next) = entry.delivery.transition(OutboxDelivery::Failed {
                retry_on_attach: true,
            }) {
                entry.delivery = next;
                tile.sync_list_tail();
                self.retry_delivery_later(key, cx);
            }
            return;
        }
        if entry.busy.is_some() {
            self.busy_delivered(key, reply, cx);
            return;
        }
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
                tile.send_attempts = 0;
                let entry = tile.outbox.remove(0);
                // Keep the local user row present while the authoritative snapshot catches up.
                tile.in_transcript(entry.audience, |tile| {
                    if !tile.shows_recent(&entry.text) {
                        let mut row = hermes_desktop_gpui::wire::Message::plain("user", entry.text);
                        row.audience = entry.audience;
                        tile.push_message(row);
                        tile.animated_from = tile.messages.len();
                    }
                });
                self.persist_workspace(cx);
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
            let entry = tile.outbox.remove(index);
            tile.images.retain(|image| !entry.files.contains(&image.id));
            tile.in_transcript(entry.audience, |tile| tile.drop_sending_bubble(&entry));
            self.persist_workspace(cx);
            self.drain_outbox(key, false, cx);
            cx.notify();
        }
    }
}

impl Workspace {
    pub(super) fn begin_optimistic_send(
        &mut self,
        key: u64,
        text: String,
        typed: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(tile) = self.tile_mut(key) {
            tile.optimistic = Some(hermes_desktop_gpui::optimistic_send::OptimisticSend::new(
                Uuid::new_v4().to_string(),
                text,
                typed,
                tile.messages.len(),
            ));
            let audience = tile.transcript_view().unwrap_or_default();
            if let Some(send) = &mut tile.optimistic {
                send.audience = audience;
                send.after_row = tile.messages.iter().rev().find_map(|row| row.row_id);
                send.attachment_names =
                    tile.images.iter().map(|image| image.name.clone()).collect();
            }
            tile.draft.update(cx, |editor, cx| {
                editor.last_sent = editor.text.clone();
                editor.set_text(String::new(), cx);
            });
            tile.sync_list_tail();
            tile.scroll_to_bottom();
        }
        // On disk before it is sent, so a crash cannot lose it.
        self.persist_workspace(cx);
        cx.notify();
    }

    pub(super) fn fail_optimistic_send(
        &mut self,
        key: u64,
        uncertain: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(tile) = self.tile_mut(key) {
            if let Some(send) = &mut tile.optimistic {
                send.fail(uncertain);
            }
            tile.sync_list_tail();
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub(crate) fn retry_optimistic_send(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.refreshing || tile.creating.is_some() || tile.staging {
            return;
        }
        let scoped = tile.transcript_view().is_some();
        let Some(send) = &mut tile.optimistic else {
            return;
        };
        if !send.audience.is_main() && !scoped {
            return;
        }
        if tile.session.is_none() && tile.stored.is_some() {
            // The chat did not open, so open it again: the message belongs there, not in a new one.
            if send.retry() {
                send.hold_unsent();
                tile.notice = None;
                tile.sync_list_tail();
                self.resume(key, cx);
                cx.notify();
            }
            return;
        }
        if tile.running && send.waiting() && send.unsent {
            self.queue_unsent(key, cx);
            return;
        }
        // The running turn may be this message's own: the same id gets its receipt, not a second turn.
        if tile.running && !send.waiting() {
            return;
        }
        if !send.retry() {
            return;
        }

        let audience = send.audience;
        tile.in_home_view(audience, |tile| {
            for image in &mut tile.images {
                // A file that could not be read has nothing to upload: its chip reads it again.
                if !image.uploading && !(image.bytes.is_empty() && image.source.is_some()) {
                    image.error = None;
                }
            }
        });
        tile.take_recovery();
        tile.notice = None;
        tile.sync_list_tail();
        tile.scroll_to_bottom();
        self.settle_composer_settings(key, true, cx);
        cx.notify();
    }

    /// The chat turned out to be mid-reply when it connected. The message goes after that reply,
    /// under the same id, rather than cutting it short.
    fn queue_unsent(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(send) = tile.optimistic.take() else {
            return;
        };
        let files = tile
            .composer_images(send.audience)
            .iter()
            .map(|image| image.id)
            .collect();
        let mut message = Message::plain("user", send.text.clone());
        message.display_kind = Some("composer_sending".into());
        tile.push_view_message(send.audience, message);
        tile.outbox.insert(
            0,
            OutboxPrompt {
                id: send.id,
                text: send.text,
                typed: false,
                attachments: send.attachments,
                busy: Some(BusySend::Queue),
                audience: send.audience,
                files,
                delivery: OutboxDelivery::Queued,
            },
        );
        tile.sync_list_tail();
        tile.scroll_to_bottom();
        self.persist_workspace(cx);
        self.drain_outbox(key, false, cx);
        cx.notify();
    }

    pub(crate) fn edit_optimistic_send(
        &mut self,
        key: u64,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(send) = tile.optimistic.take().filter(|send| {
            matches!(
                send.phase,
                hermes_desktop_gpui::optimistic_send::Phase::Failed { .. }
            )
        }) else {
            return;
        };
        tile.take_recovery();
        tile.notice = None;
        restore_images(tile, &send.attachments);
        tile.restore_message(&send.text, cx);
        tile.draft.read(cx).focus.focus(window);
        tile.sync_list_tail();
        self.schedule_save(cx);
        cx.notify();
    }
}

impl Workspace {
    pub(crate) fn edit_outbox(
        &mut self,
        key: u64,
        index: usize,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile
            .outbox
            .get(index)
            .is_none_or(|entry| entry.delivery == OutboxDelivery::Sending)
        {
            return;
        }
        let entry = tile.outbox.remove(index);
        tile.in_home_view(entry.audience, |tile| {
            tile.drop_sending_bubble(&entry);
            restore_images(tile, &entry.attachments);
            tile.restore_message(&entry.text, cx);
        });
        tile.draft.read(cx).focus.focus(window);
        tile.sync_list_tail();
        self.schedule_save(cx);
        cx.notify();
    }
}
pub(super) fn restore_images(
    tile: &mut super::Tile,
    attachments: &[hermes_desktop_gpui::wire::Attachment],
) {
    for attachment in attachments {
        tile.next_image += 1;
        tile.images.push(super::PastedImage {
            id: tile.next_image,
            ext: "png",
            bytes: Vec::new(),
            staged: Some(attachment.clone()),
            name: attachment.path.rsplit('/').next().unwrap_or("Image").into(),
            reference: None,
            error: None,
            uploading: false,
            source: None,
            preview: None,
            duration_s: None,
        });
    }
}

impl Workspace {
    pub(super) fn settle_composer_settings(
        &mut self,
        key: u64,
        saved: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.editing_effort {
            return;
        }
        if let Some(id) = tile.routing_outbox.take() {
            tile.routing = false;
            if let Some(entry) = tile.outbox.first_mut().filter(|e| e.id == id) {
                if saved {
                    self.deliver_outbox(key, cx);
                } else {
                    entry.delivery = OutboxDelivery::Failed {
                        retry_on_attach: false,
                    };
                }
            } else {
                self.drain_outbox(key, false, cx);
            }
            cx.notify();
            return;
        }
        let routed = std::mem::take(&mut tile.routing);
        let Some(send) = tile
            .optimistic
            .as_mut()
            .filter(|send| send.phase == hermes_desktop_gpui::optimistic_send::Phase::Preparing)
        else {
            return;
        };
        if !saved {
            send.fail(false);
            tile.sync_list_tail();
            self.schedule_save(cx);
            cx.notify();
            return;
        }
        let text = send.text.clone();
        let typed = send.typed;
        if !routed && self.begin_routing(key, cx) {
            return;
        }
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.session.is_some() {
            self.submit_text(key, text, typed, cx);
        } else {
            self.create_tile(key, Some((text, typed)), cx);
        }
        cx.notify();
    }
}
