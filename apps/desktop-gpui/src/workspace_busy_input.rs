use super::{Operation, OutboxDelivery, OutboxPrompt, PastedImage, Tile, Workspace};
use gpui::{Context, Window};
use hermes_desktop_gpui::{
    busy_attachments, drafts::BusySend, gateway::Reply, user_images, wire::*,
};

impl Workspace {
    /// A fixed composer budget, independent of queue length and model-facing payload size.
    pub(crate) fn queued_previews(
        pending: &[PendingAdmission],
        view: Option<hermes_desktop_gpui::conclave::View>,
    ) -> Vec<String> {
        const ROWS: usize = 2;
        const CHARS: usize = 160;
        let mut previews = Vec::new();
        let mut count = 0;
        for item in pending.iter().filter(|item| {
            let agent = hermes_desktop_gpui::agent_messages::queued(item).is_some();
            let audience = if agent {
                hermes_desktop_gpui::conclave::View::Conclave
            } else {
                item.audience
            };
            item.status == "queued"
                && item.is_human_input()
                && view.is_none_or(|view| view == audience)
        }) {
            count += 1;
            if previews.len() < ROWS {
                let agent = hermes_desktop_gpui::agent_messages::queued(item);
                let words = agent.map_or(item.text.as_str(), |(_, words)| words);
                let from = agent.map_or(String::new(), |(name, _)| format!("From {name} · "));
                let mut chars = words
                    .split_whitespace()
                    .flat_map(|word| std::iter::once(' ').chain(word.chars()))
                    .skip(1);
                let mut text: String = chars.by_ref().take(CHARS).collect();
                if chars.next().is_some() {
                    text.push('…');
                }
                previews.push(format!("Queued · {from}{text}"));
            }
        }
        if count > ROWS {
            previews.push(format!("+{} more queued", count - ROWS));
        }
        previews
    }

    pub fn queue_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self
            .tabs
            .iter()
            .find(|tile| tile.draft.read(cx).focus.is_focused(window))
            .map(|tile| tile.key)
        {
            self.activate_tile(key, cx);
            if self.can_send() && self.tile().running {
                self.send_busy(key, true, cx);
            } else {
                self.send_draft(window, cx);
            }
        }
    }

    pub(super) fn send_busy(&mut self, key: u64, queued: bool, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if !self.can_send_tile(tile) || !tile.running || tile.busy_input {
            return;
        }
        let draft = tile.draft.read(cx);
        if draft.is_composing() || draft.text.trim().is_empty() {
            return;
        }
        let audience = tile.transcript_view().unwrap_or_default();
        let queued = queued || !audience.is_main();
        let steer_attachments = self.has_capability(STEER_ATTACHMENTS_CAPABILITY);
        let durable = queued || self.has_capability(DURABLE_STEER_CAPABILITY);
        let chips = busy_chips(tile.own_images());
        let (text, attachments, files) =
            match busy_attachments::busy_payload(&draft.text, &chips, !queued, steer_attachments) {
                Ok(Some((text, attachments))) => (text, attachments, Vec::new()),
                // The message is sent now and its files follow: it waits for them in the outbox.
                Ok(None) => (
                    draft.text.clone(),
                    Vec::new(),
                    tile.own_images().map(|image| image.id).collect(),
                ),
                Err(reason) => {
                    if let Some(tile) = self.tile_mut(key) {
                        tile.notice = Some(reason.into());
                    }
                    cx.notify();
                    return;
                }
            };
        // Only the outbox can hold a message for its files.
        let durable = durable || !files.is_empty();
        let Some(snapshot) = &tile.session else {
            return;
        };
        let sent = durable || {
            // An older gateway keeps no id for a steer, so a retry could steer twice: one attempt.
            let session = snapshot.session_id.clone();
            self.call(
                Operation::BusyInput {
                    tile: key,
                    session: session.clone(),
                    text: text.clone(),
                    attachments: attachments.clone(),
                },
                Steer {
                    session_id: session,
                    execution_generation: tile.generation,
                    text: text.clone(),
                    voice_aside: None,
                    attachments: attachments.clone(),
                    submission_id: None,
                },
                cx,
            )
        };
        if sent && let Some(tile) = self.tile_mut(key) {
            let mut message = Message::plain("user", text.clone());
            message.display_kind = Some("composer_sending".into());
            user_images::attach(&mut message, &attachments);
            tile.busy_input = !durable;
            // In flight with the send; a refused send puts them back (busy_input_written).
            let kept: Vec<_> = tile.held_files().chain(files.iter().copied()).collect();
            tile.images.retain(|image| kept.contains(&image.id));
            if durable {
                let entry = OutboxPrompt {
                    id: uuid::Uuid::new_v4().to_string(),
                    text: text.clone(),
                    typed: false,
                    attachments,
                    busy: Some(if queued {
                        BusySend::Queue
                    } else {
                        BusySend::Steer
                    }),
                    delivery: OutboxDelivery::Queued,
                    audience,
                    files,
                    held: false,
                    settled: false,
                    tried: false,
                    kept: None,
                    skill: false,
                };
                hermes_desktop_gpui::drafts::queue_outbox(&mut tile.outbox, entry);
            }
            tile.draft.update(cx, |editor, cx| {
                editor.last_sent = text;
                editor.set_text(String::new(), cx);
            });
            tile.push_view_message(audience, message);
            tile.sync_list_tail();
            tile.scroll_to_bottom();
            tile.notice = None;
        }
        if durable {
            // On disk before it is sent, so a crash cannot lose it.
            self.persist_workspace(cx);
            self.drain_outbox(key, false, cx);
        } else {
            self.schedule_save(cx);
        }
        cx.notify();
    }

    pub(super) fn has_capability(&self, name: &str) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|capability| capability == name)
        })
    }

    /// Whether the first outbox entry has its files. Uploads what is missing; the upload's reply
    /// drains again.
    fn collect_files(&mut self, key: u64, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_mut(key) else {
            return false;
        };
        let Some(entry) = tile.outbox.first() else {
            return false;
        };
        if entry.files.is_empty() {
            return true;
        }
        let files = entry.files.clone();
        let chips = busy_chips(tile.images.iter().filter(|image| files.contains(&image.id)));
        match busy_attachments::busy_payload(&entry.text, &chips, false, true) {
            Ok(Some((text, attachments))) => {
                let audience = entry.audience;
                tile.in_transcript(audience, |tile| tile.fill_outbox(text, attachments));
                self.persist_workspace(cx);
                true
            }
            Ok(None) => {
                self.stage_attachment(key, None, cx);
                false
            }
            Err(reason) => {
                tile.notice = Some(reason.into());
                cx.notify();
                false
            }
        }
    }

    /// Send the first outbox entry, a steer or a message queued behind a turn, under its own id.
    pub(super) fn deliver_busy(&mut self, key: u64, cx: &mut Context<Self>) {
        if !self.collect_files(key, cx) {
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let (Some(entry), Some(session)) = (tile.outbox.first().cloned(), &tile.session) else {
            return;
        };
        let session_id = session.session_id.clone();
        let execution_generation = tile.generation;
        let operation = Operation::DeliverOutbox(key, entry.id.clone());
        // A gateway rolled back since the first attempt still knows the id as a queued message.
        let steer =
            entry.busy == Some(BusySend::Steer) && self.has_capability(DURABLE_STEER_CAPABILITY);
        let sent = if steer {
            self.call(
                operation,
                Steer {
                    session_id,
                    execution_generation,
                    text: entry.text,
                    voice_aside: None,
                    attachments: entry.attachments,
                    submission_id: Some(entry.id),
                },
                cx,
            )
        } else {
            self.call(
                operation,
                hermes_desktop_gpui::conclave::SubmitInView {
                    audience: entry.audience,
                    submit: Submit {
                        session_id,
                        input_id: entry.id,
                        text: entry.text,
                        typed_style: None,
                        queued: Some(true),
                        attachments: entry.attachments,
                        enhance: self.enhance_flag(),
                        voice: None,
                    },
                },
                cx,
            )
        };
        if let Some(tile) = self.tile_mut(key)
            && sent
            && let Some(entry) = tile.outbox.first_mut()
            && let Some(next) = entry.delivery.transition(OutboxDelivery::Sending)
        {
            entry.delivery = next;
            let first = !std::mem::replace(&mut entry.tried, true);
            tile.sync_list_tail();
            if first {
                self.persist_workspace(cx);
            }
        }
        cx.notify();
    }

    /// The gateway's answer for the first outbox entry. "Try again" answers never reach here.
    pub(super) fn busy_delivered(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        let owner = self
            .identity
            .as_ref()
            .map(|identity| identity.profile_id.clone());
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(snapshot) = &tile.session else {
            return;
        };
        let (session, epoch) = (snapshot.session_id.clone(), snapshot.authority_epoch);
        // Only an admission receipt names its chat; a steer receipt answers for the running turn.
        let admission = matches!(&reply, Reply::Result(value) if value.get("ref").is_some());
        let mut steer_landed_here = false;
        let result = if admission {
            reply.decode::<Submit>().and_then(|receipt| match receipt {
                SubmitReply::Admission(ack)
                    if ack.target.session_id == session
                        && Some(ack.target.profile_id.as_str()) == owner.as_deref()
                        && ack.authority_epoch == epoch
                        // "unknown" is saved too: its turn was cut off and the gateway settles it.
                        && matches!(
                            ack.status.as_str(),
                            "queued" | "started" | "terminal" | "unknown"
                        ) =>
                {
                    steer_landed_here = ack.status == "started"
                        && ack.execution_generation == Some(tile.generation);
                    Ok(Landed::NextTurn)
                }
                _ => Err("The message was not queued".into()),
            })
        } else {
            reply.decode::<Steer>().and_then(|steer| match steer {
                steer if steer.status == "queued" && steer.authority_epoch == epoch => {
                    Ok(if steer.disposition.as_deref() == Some("next_turn") {
                        Landed::NextTurn
                    } else {
                        steer_landed_here = steer.execution_generation == tile.generation;
                        Landed::Turn {
                            attachments_wait: steer.attachments_queued,
                        }
                    })
                }
                _ => Err("The turn no longer accepts steering. Send the message again.".into()),
            })
        };
        let entry = tile.outbox.remove(0);
        tile.send_attempts = 0;
        if steer_landed_here {
            tile.main_steer(entry.audience);
        }
        tile.in_home_view(entry.audience, |tile| {
            if result.is_ok() && !tile.shows_recent(&entry.text) {
                // Sent before this app restarted, so no bubble was waiting for it.
                let mut message = Message::plain("user", entry.text.clone());
                message.display_kind = Some("composer_sending".into());
                message.audience = entry.audience;
                user_images::attach(&mut message, &entry.attachments);
                tile.push_message(message);
            }
            tile.settle_busy(entry.text, &entry.attachments, result, cx);
        });
        tile.sync_list_tail();
        self.persist_workspace(cx);
        self.drain_outbox(key, false, cx);
        cx.notify();
    }

    pub(super) fn busy_input_written(
        &mut self,
        key: u64,
        session: &str,
        text: String,
        attachments: Vec<Attachment>,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key).filter(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|snapshot| snapshot.session_id == session)
        }) else {
            return;
        };
        tile.busy_input = false;
        let epoch = tile
            .session
            .as_ref()
            .map(|snapshot| snapshot.authority_epoch)
            .unwrap_or(0);
        let result = reply.decode::<Steer>().and_then(|receipt| {
            if receipt.status == "queued"
                && receipt.execution_generation == tile.generation
                && receipt.authority_epoch == epoch
            {
                Ok(Landed::Turn {
                    attachments_wait: receipt.attachments_queued,
                })
            } else {
                Err("The turn no longer accepts steering. Send the message again.".into())
            }
        });
        let view = hermes_desktop_gpui::conclave::View::Main;
        if result.is_ok() {
            tile.main_steer(view);
        }
        tile.in_home_view(view, |tile| {
            tile.settle_busy(text, &attachments, result, cx)
        });
        self.schedule_save(cx);
        cx.notify();
    }
}

/// Where the gateway put a message sent while a turn ran.
enum Landed {
    /// steer-attachments-v1: the text joined the turn, its attachments may wait for the next.
    Turn {
        attachments_wait: bool,
    },
    NextTurn,
}

fn busy_chips<'a>(
    images: impl Iterator<Item = &'a PastedImage>,
) -> Vec<busy_attachments::Chip<'a>> {
    images
        .map(|image| busy_attachments::Chip {
            staged: image.staged.as_ref(),
            reference: image.reference.as_deref(),
            failed: image.error.is_some(),
        })
        .collect()
}

impl Tile {
    /// Files already sent with a message that waits for their upload.
    pub(super) fn held_files(&self) -> impl Iterator<Item = u64> + '_ {
        self.outbox
            .iter()
            .flat_map(|entry| entry.files.iter().copied())
    }

    /// The files of the message being written, without those a sent message waits for.
    pub(crate) fn own_images(&self) -> impl Iterator<Item = &PastedImage> {
        self.images
            .iter()
            .filter(|image| !self.held_files().any(|id| id == image.id))
    }

    /// The sent message's files are done; those a held message still waits for stay.
    pub(super) fn clear_sent_images(&mut self) {
        let held: Vec<_> = self.held_files().collect();
        self.images.retain(|image| held.contains(&image.id));
    }

    /// The files on the composer: a sent message's file comes back only when it needs the person.
    pub(crate) fn shown_images(&self) -> impl Iterator<Item = &PastedImage> {
        self.images
            .iter()
            .filter(|image| image.error.is_some() || !self.held_files().any(|id| id == image.id))
    }

    /// A message taken back before it was sent leaves no bubble behind.
    pub(super) fn drop_sending_bubble(&mut self, entry: &OutboxPrompt) {
        if entry.busy.is_none() {
            return;
        }
        if let Some(index) = self.messages.iter().rposition(|message| {
            message.display_kind.as_deref() == Some("composer_sending")
                && message.text() == entry.text
        }) {
            self.messages.remove(index);
            self.parsed_messages.remove(index);
            self.reset_list();
        }
    }

    /// A file still to upload is waited for. A failed one needs the person, and an edited message
    /// is rewound at once, so it cannot wait.
    pub(crate) fn files_block_send(&self) -> bool {
        self.own_images().any(|image| image.error.is_some())
            || self.editing_message.is_some()
                && (self.staging || self.images.iter().any(|image| image.uploading))
    }

    /// The first outbox entry's files are uploaded: they leave the composer with it, and its bubble
    /// shows the text that is sent.
    fn fill_outbox(&mut self, text: String, attachments: Vec<Attachment>) {
        let Some(entry) = self.outbox.first_mut() else {
            return;
        };
        let files = std::mem::take(&mut entry.files);
        let shown = std::mem::replace(&mut entry.text, text.clone());
        entry.attachments = attachments.clone();
        self.images.retain(|image| !files.contains(&image.id));
        if self.notice.as_deref() == Some(busy_attachments::FAILED) {
            self.notice = None;
        }
        if (shown != text || !attachments.is_empty())
            && let Some(index) = self.messages.iter().position(|message| {
                message.display_kind.as_deref() == Some("composer_sending")
                    && message.text() == shown
            })
        {
            let mut message = Message::plain("user", text);
            message.display_kind = Some("composer_sending".into());
            message.audience = self.transcript_view().unwrap_or_default();
            user_images::attach(&mut message, &attachments);
            self.messages[index] = message;
            self.parsed_messages[index] = Default::default();
            self.reset_list();
        }
        self.sync_list_tail();
    }

    /// Whether one of the newest user rows already shows this text.
    pub(crate) fn shows_recent(&self, text: &str) -> bool {
        self.messages
            .iter()
            .rev()
            .filter(|message| message.role == "user")
            .take(3)
            .any(|message| user_images::same_message(&message.text(), text))
    }

    /// Mark the waiting bubble as landed, or put a refused message back on the composer.
    fn settle_busy(
        &mut self,
        text: String,
        attachments: &[Attachment],
        result: Result<Landed, String>,
        cx: &mut Context<Workspace>,
    ) {
        let row = self.messages.iter().position(|message| {
            message.display_kind.as_deref() == Some("composer_sending") && message.text() == text
        });
        match result {
            Ok(landed) => {
                let steered = matches!(landed, Landed::Turn { .. });
                if steered {
                    self.send_count += 1;
                    self.send_accepted = Some(std::time::Instant::now());
                }
                if let Some(index) = row {
                    let kind = if steered {
                        "composer_steered"
                    } else {
                        "composer_queued"
                    };
                    self.messages[index].display_kind = Some(kind.into());
                }
                if matches!(
                    landed,
                    Landed::Turn {
                        attachments_wait: true
                    }
                ) {
                    self.notice = Some(busy_attachments::QUEUED_NOTICE.into());
                }
            }
            Err(reason) => {
                if let Some(index) = row {
                    self.messages.remove(index);
                    self.parsed_messages.remove(index);
                    self.reset_list();
                }
                self.restore_message(&text, cx);
                // Nothing was queued: the images go back on the composer with the text.
                super::outbox::restore_images(self, attachments);
                self.notice = Some(reason);
            }
        }
        self.scroll_to_bottom();
    }
}

// Steers are controls, so the server snapshot need not contain a user-history row for them.
// Keep their local acknowledgement through live refreshes, until a real history row replaces it.
pub(super) fn retain_busy_inputs(previous: &[Message], next: &mut Vec<Message>) {
    for (index, message) in previous.iter().enumerate() {
        if !matches!(
            message.display_kind.as_deref(),
            Some("composer_sending" | "composer_steered" | "composer_queued")
        ) {
            continue;
        }
        if next.iter().any(|row| {
            row.role == "user" && user_images::same_message(&row.text(), &message.text())
        }) {
            continue;
        }
        let after = previous[..index].iter().rev().find_map(|prior| {
            next.iter().rposition(|row| {
                row.role == prior.role && user_images::same_message(&row.text(), &prior.text())
            })
        });
        next.insert(after.map_or(next.len(), |index| index + 1), message.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::{Workspace, retain_busy_inputs};
    use hermes_desktop_gpui::wire::{Message, PendingAdmission};
    use serde_json::json;

    fn pending(text: &str, status: &str, automation: Option<bool>) -> PendingAdmission {
        serde_json::from_value(json!({
            "input_id": "synthetic-input", "text": text, "status": status,
            "automation": automation
        }))
        .unwrap()
    }

    #[test]
    fn composer_queue_budget_bounds_many_long_multiline_human_entries_without_mutating_them() {
        let text = format!("first\r\n\tsecond\u{2028}{}\nlast", "🦀".repeat(1000));
        let items = vec![pending(&text, "queued", Some(false)); 1000];
        let previews = Workspace::queued_previews(&items, None);
        assert_eq!(previews.len(), 3);
        assert_eq!(previews[2], "+998 more queued");
        for preview in &previews[..2] {
            assert!(preview.starts_with("Queued · first second "));
            assert!(preview.ends_with('…'));
            assert_eq!(preview.chars().count(), "Queued · ".chars().count() + 161);
            assert!(
                !preview
                    .chars()
                    .any(|ch| ch == '\n' || ch == '\r' || ch == '\t' || ch == '\u{2028}')
            );
        }
        assert!(items.iter().all(|item| item.text == text
            && item.input_id == "synthetic-input"
            && item.status == "queued"));
    }

    #[test]
    fn only_queued_humans_take_preview_slots_or_count_toward_the_remainder() {
        let mut items = vec![pending("raw machine dump", "queued", Some(true)); 10];
        items.extend([
            pending("started", "started", Some(false)),
            pending("unknown", "unknown", Some(false)),
            pending("finished", "terminal", Some(false)),
            pending("[IMPORTANT: Background process proc-1 exited (exit code 0).\nCommand: synthetic\nOutput:\ndone]", "queued", None),
        ]);
        assert!(Workspace::queued_previews(&items, None).is_empty());
        items.push(pending("human one\nsecond line", "queued", None));
        items.push(pending("human two", "queued", Some(false)));
        assert_eq!(
            Workspace::queued_previews(&items, None),
            ["Queued · human one second line", "Queued · human two"]
        );
        items.push(pending("human three", "queued", Some(false)));
        assert_eq!(
            Workspace::queued_previews(&items, None)[2],
            "+1 more queued"
        );
    }

    #[test]
    fn a_message_from_another_agent_waits_under_that_agents_name() {
        let mut item = pending(
            "From Ana, another project agent:\n\nWhich port?",
            "queued",
            None,
        );
        item.display_kind = Some("agent_message".into());
        assert_eq!(
            Workspace::queued_previews(&[item], None),
            ["Queued · From Ana · Which port?"]
        );
    }

    #[test]
    fn explicit_human_notices_stay_visible_and_exact_preview_limit_is_not_ellipsized() {
        let text = "[IMPORTANT: Background process proc-1 exited (exit code 0).\nCommand: synthetic\nOutput:\ndone]";
        let items = [
            pending(text, "queued", Some(false)),
            pending(&"é".repeat(160), "queued", None),
        ];
        let previews = Workspace::queued_previews(&items, None);
        assert_eq!(previews[0], format!("Queued · {}", text.replace('\n', " ")));
        assert_eq!(previews[1], format!("Queued · {}", "é".repeat(160)));
    }

    #[test]
    fn refresh_keeps_steers_in_order_and_deduplicates_admitted_queue_messages() {
        let user = Message::plain("user", "start".into());
        let mut steer = Message::plain("user", "correction".into());
        steer.display_kind = Some("composer_steered".into());
        let mut queued = Message::plain("user", "next".into());
        queued.display_kind = Some("composer_queued".into());
        let previous = vec![user.clone(), steer, queued];
        let mut next = vec![
            user,
            Message::plain("assistant", "done".into()),
            Message::plain("user", "next".into()),
        ];
        retain_busy_inputs(&previous, &mut next);
        assert_eq!(
            next.iter().map(Message::text).collect::<Vec<_>>(),
            ["start", "correction", "done", "next"]
        );
        assert_eq!(next[1].display_kind.as_deref(), Some("composer_steered"));
        retain_busy_inputs(&previous, &mut next);
        assert_eq!(next.len(), 4);
    }
}
