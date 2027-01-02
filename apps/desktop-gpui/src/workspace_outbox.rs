use super::{Boot, Operation, OutboxDelivery, OutboxPrompt, Workspace};
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{OUTBOX_REPLAY_CAPABILITY, OutboxSubmit, Submit, SubmitReply, WRITING_STYLE_CAPABILITY},
};
use uuid::Uuid;

impl Workspace {
    /// Take the composer's message into the outbox: on disk now, delivered in order when it can be.
    pub(super) fn hold_message(&mut self, key: u64, cx: &mut Context<Self>) {
        let queued = self
            .tabs
            .iter()
            .flat_map(|tile| &tile.outbox)
            .map(|entry| entry.text.len())
            .sum();
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let editor = tile.draft.read(cx);
        if editor.is_composing()
            || tile.files_block_send()
            || (editor.text.trim().is_empty() && tile.own_images().next().is_none())
        {
            return;
        }
        let words = editor.text.clone();
        let typed = editor.has_typed_provenance() && tile.own_images().next().is_none();
        if !hermes_desktop_gpui::drafts::outbox_has_room(queued, words.len()) {
            tile.notice = Some("Too much is waiting to be sent. The message is still here.".into());
            cx.notify();
            return;
        }
        let skill = super::slash::skill_invocation(&words, &self.known_skills).is_some();
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let entry = OutboxPrompt {
            id: Uuid::new_v4().to_string(),
            text: if words.trim().is_empty() {
                super::ATTACHED_ONLY.into()
            } else {
                words.clone()
            },
            typed,
            attachments: Vec::new(),
            busy: None,
            audience: tile.transcript_view().unwrap_or_default(),
            files: tile.own_images().map(|image| image.id).collect(),
            held: tile.waits_for_usage(),
            settled: false,
            tried: false,
            kept: None,
            skill,
            delivery: OutboxDelivery::Queued,
        };
        hermes_desktop_gpui::drafts::queue_outbox(&mut tile.outbox, entry);
        tile.draft.update(cx, |editor, cx| {
            editor.last_sent = editor.text.clone();
            editor.set_text(String::new(), cx);
        });
        tile.sync_list_tail();
        tile.scroll_to_bottom();
        self.remember_prompt(&words, cx);
        // On disk before it is sent, so a crash cannot lose it.
        self.persist_workspace(cx);
        self.drain_outbox(key, false, cx);
        cx.notify();
    }

    /// What held a message back can end without a reply of its own (a dialog, a saved setting), so
    /// the head of each outbox is tried again until it leaves. Failed sends keep their own delay.
    fn watch_outbox(&mut self, cx: &mut Context<Self>) {
        if self.outbox_watched {
            return;
        }
        self.outbox_watched = true;
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(300))
                    .await;
                let watching = app.update(cx, |app, cx| {
                    let held = app.held_heads();
                    app.outbox_watched = !held.is_empty();
                    for key in held {
                        app.drain_outbox(key, false, cx);
                    }
                    app.outbox_watched
                });
                if !matches!(watching, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn held_heads(&self) -> Vec<u64> {
        if self.boot != Boot::Ready {
            return Vec::new();
        }
        self.tabs
            .iter()
            .filter(|tile| {
                // The end of a usage hold drains by itself; it can be hours away.
                !tile.waits_for_usage()
                    && tile.outbox.first().is_some_and(|entry| {
                        entry.busy.is_none()
                            && entry.kept.is_none()
                            && entry.delivery == OutboxDelivery::Queued
                    })
            })
            .map(|tile| tile.key)
            .collect()
    }

    pub(crate) fn drain_outbox(&mut self, key: u64, manual: bool, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if tile.outbox.first().is_some_and(|entry| {
            entry.busy.is_none() && entry.kept.is_none() && entry.delivery == OutboxDelivery::Queued
        }) {
            self.watch_outbox(cx);
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if tile.refreshing || tile.creating.is_some() {
            return;
        }
        let waiting = tile.optimistic.as_ref().is_some_and(|send| send.waiting());
        if tile.session.is_none() && tile.stored.is_some() && (waiting || !tile.outbox.is_empty()) {
            // The attach itself was refused. A good snapshot drains again.
            self.resume(key, cx);
            return;
        }
        if !tile.outbox.is_empty()
            && self.home_enabled()
            && self.home.saved.key == Some(key)
            && !self.home.resolved
        {
            // Home's own chat is not known yet: ask for it, never create another.
            self.resume(key, cx);
            return;
        }
        // A message that arrives ends the gateway's usage hold, and with it the work's own continuation.
        if tile.waits_for_usage() {
            self.wait_for_usage(key, cx);
            return;
        }
        if self.follow_usage_hold(key, cx) {
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        // The dropped send is older than anything in the outbox, so it goes first.
        if waiting {
            self.retry_optimistic_send(key, cx);
            return;
        }
        let Some(entry) = tile.outbox.first().filter(|entry| entry.kept.is_none()) else {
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
                .is_some_and(|send| send.in_flight() || entry.busy.is_none() && send.visible())
        {
            return;
        }
        if entry.busy.is_some() {
            self.deliver_busy(key, cx);
            return;
        }
        if tile.routing
            || tile.editing_effort
            || tile.busy_input
            || tile.staging
            || tile.model_confirm.is_some()
            || tile.model_rollback.is_some()
            || tile.turn_retry.as_ref().is_some_and(|offer| offer.pending)
            || self.chrome.saving_approval
            || Self::media_check_pending(tile)
        {
            return;
        }
        if tile
            .images
            .iter()
            .any(|image| entry.files.contains(&image.id) && image.error.is_some())
        {
            self.held_upload_failed(key, manual, cx);
            return;
        }
        // The gateway queues it behind the running turn under the same id, on that turn's route.
        if tile.running {
            self.deliver_outbox(key, false, None, cx);
            return;
        }
        let id = entry.id.clone();
        self.tile_mut(key).unwrap().routing_outbox = Some(id);
        if self.begin_routing(key, cx) {
            return;
        }
        self.tile_mut(key).unwrap().routing_outbox = None;
        self.deliver_outbox(key, false, None, cx);
    }

    /// A held message's file was refused: say so on the message, and upload it again on Retry.
    fn held_upload_failed(&mut self, key: u64, manual: bool, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(entry) = tile.outbox.first_mut() else {
            return;
        };
        entry.delivery = if manual {
            OutboxDelivery::Queued
        } else {
            OutboxDelivery::Failed {
                retry_on_attach: false,
            }
        };
        if manual {
            for image in &mut tile.images {
                if entry.files.contains(&image.id) {
                    image.error = None;
                }
            }
        }
        tile.sync_list_tail();
        self.persist_workspace(cx);
        if manual {
            self.drain_outbox(key, false, cx);
        }
        cx.notify();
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

    /// `on_subscription`: the chat's login was just read, for a message that waited for usage.
    /// `expanded`: what its `/skill` stands for; the chat keeps showing the words typed.
    pub(super) fn deliver_outbox(
        &mut self,
        key: u64,
        on_subscription: bool,
        expanded: Option<String>,
        cx: &mut Context<Self>,
    ) {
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
        let skill = entry.skill
            || super::slash::skill_invocation(&entry.text, &self.known_skills).is_some();
        let images = || {
            tile.images
                .iter()
                .filter(|image| entry.files.contains(&image.id))
        };
        if images().any(|image| image.staged.is_none() && image.reference.is_none()) {
            self.stage_attachment(key, None, cx);
            return;
        }
        let references = images()
            .filter_map(|image| image.reference.clone())
            .collect::<Vec<_>>();
        let with_references = |mut text: String| {
            for reference in &references {
                if !text.contains(reference) {
                    text.push_str("\n\n");
                    text.push_str(reference);
                }
            }
            text
        };
        let text = with_references(entry.text.clone());
        let settled = entry.settled;
        if settled && !on_subscription {
            // It stays in the outbox until it is admitted, so any interruption reads the login again.
            if !skill || !self.expand_waiting_skill(key, &text, cx) {
                self.read_usage_login(key, None, cx);
            }
            return;
        }
        let staged = images()
            .filter_map(|image| image.staged.clone())
            .collect::<Vec<_>>();
        let audience = entry.audience;
        // After a usage hold the work may be picking itself up: a held message never interrupts it.
        let queued = tile.running || settled;
        let id = entry.id.clone();
        let typed =
            entry.typed && expanded.is_none() && self.has_capability(WRITING_STYLE_CAPABILITY);
        let body = expanded.map_or_else(|| text.clone(), with_references);
        let attachments = if staged.is_empty() {
            entry.attachments.clone()
        } else {
            staged
        };
        let mut uploaded = false;
        if let Some(tile) = self.tile_mut(key) {
            if let Some(entry) = tile.outbox.first_mut() {
                entry.text = text;
                entry.attachments = attachments.clone();
                let files = std::mem::take(&mut entry.files);
                tile.images.retain(|image| !files.contains(&image.id));
                uploaded = !files.is_empty();
            }
        }
        if skill && !settled {
            self.deliver_held_skill(key, cx);
            return;
        }
        if uploaded {
            // On disk before it is sent: a crash must repeat this id, not hand the message back.
            self.persist_workspace(cx);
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
            text: body,
            typed_style: (typed && attachments.is_empty()).then_some(true),
            // Behind a running turn it waits its turn there; it never interrupts.
            queued: queued.then_some(true),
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
            // The gateway may have it from here on, so only this chat may retry it.
            if !std::mem::replace(&mut entry.tried, true) {
                self.persist_workspace(cx);
            }
            cx.notify();
        }
    }

    /// A `/skill` that waited for the connection goes as an optimistic send. It keeps its id.
    fn deliver_held_skill(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let entry = tile.outbox.remove(0);
        let mut send = hermes_desktop_gpui::optimistic_send::OptimisticSend::new(
            entry.id,
            entry.text.clone(),
            entry.typed,
            tile.messages.len(),
        );
        send.audience = entry.audience;
        send.attachments = entry.attachments;
        send.held_skill = true;
        send.after_row = tile.messages.iter().rev().find_map(|row| row.row_id);
        tile.arrivals.send(&send.text, std::time::Instant::now());
        tile.optimistic = Some(send);
        tile.sync_list_tail();
        self.persist_workspace(cx);
        self.submit_text(key, entry.text, entry.typed, cx);
        cx.notify();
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
                        hermes_desktop_gpui::user_images::attach(&mut row, &entry.attachments);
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

    pub(crate) fn send_kept(&mut self, key: u64, index: usize, cx: &mut Context<Self>) {
        if let Some(tile) = self.tile_mut(key) {
            let held = tile.waits_for_usage();
            if hermes_desktop_gpui::drafts::send_kept(&mut tile.outbox, index, held) {
                tile.sync_list_tail();
                self.persist_workspace(cx);
                self.drain_outbox(key, false, cx);
                cx.notify();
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
            tile.arrivals.send(&text, std::time::Instant::now());
            tile.optimistic = Some(hermes_desktop_gpui::optimistic_send::OptimisticSend::new(
                Uuid::new_v4().to_string(),
                text,
                typed,
                tile.messages.len(),
            ));
            let audience = tile.transcript_view().unwrap_or_default();
            let names = tile.own_images().map(|image| image.name.clone()).collect();
            if let Some(send) = &mut tile.optimistic {
                send.audience = audience;
                send.after_row = tile.messages.iter().rev().find_map(|row| row.row_id);
                send.attachment_names = names;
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
                    self.deliver_outbox(key, false, None, cx);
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
