use super::{Operation, Workspace};
use gpui::{Context, Window};
use hermes_desktop_gpui::{busy_attachments, gateway::Reply, wire::*};

impl Workspace {
    /// A fixed composer budget, independent of queue length and model-facing payload size.
    pub(crate) fn queued_previews(pending: &[PendingAdmission]) -> Vec<String> {
        const ROWS: usize = 2;
        const CHARS: usize = 160;
        let mut previews = Vec::new();
        let mut count = 0;
        for item in pending
            .iter()
            .filter(|item| item.status == "queued" && item.is_human_input())
        {
            count += 1;
            if previews.len() < ROWS {
                let mut chars = item
                    .text
                    .split_whitespace()
                    .flat_map(|word| std::iter::once(' ').chain(word.chars()))
                    .skip(1);
                let mut text: String = chars.by_ref().take(CHARS).collect();
                if chars.next().is_some() {
                    text.push('…');
                }
                previews.push(format!("Queued · {text}"));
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
        let steer_attachments = self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|capability| capability == STEER_ATTACHMENTS_CAPABILITY)
        });
        let chips: Vec<_> = tile
            .images
            .iter()
            .map(|image| busy_attachments::Chip {
                staged: image.staged.as_ref(),
                reference: image.reference.as_deref(),
            })
            .collect();
        let (text, attachments) =
            match busy_attachments::busy_payload(&draft.text, &chips, !queued, steer_attachments) {
                Ok(payload) => payload,
                Err(reason) => {
                    if let Some(tile) = self.tile_mut(key) {
                        tile.notice = Some(reason.into());
                    }
                    cx.notify();
                    return;
                }
            };
        let Some(snapshot) = &tile.session else {
            return;
        };
        let session = snapshot.session_id.clone();
        let operation = Operation::BusyInput {
            tile: key,
            session: session.clone(),
            text: text.clone(),
            queued,
            attachments: attachments.clone(),
        };
        let sent = if queued {
            self.call(
                operation,
                Submit {
                    session_id: session,
                    input_id: uuid::Uuid::new_v4().to_string(),
                    text: text.clone(),
                    typed_style: None,
                    queued: Some(true),
                    attachments,
                    enhance: self.enhance_flag(),
                    voice: None,
                },
                cx,
            )
        } else {
            self.call(
                operation,
                Steer {
                    session_id: session,
                    execution_generation: tile.generation,
                    text: text.clone(),
                    voice_aside: None,
                    attachments,
                },
                cx,
            )
        };
        if sent && let Some(tile) = self.tile_mut(key) {
            tile.busy_input = true;
            // In flight with the send; a refused send puts them back (busy_input_written).
            tile.images.clear();
            tile.draft.update(cx, |editor, cx| {
                editor.last_sent = text.clone();
                editor.set_text(String::new(), cx);
            });
            let mut message = Message::plain("user", text);
            message.display_kind = Some("composer_sending".into());
            tile.push_message(message);
            tile.scroll_to_bottom();
            tile.notice = None;
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn busy_input_written(
        &mut self,
        key: u64,
        session: &str,
        text: String,
        queued: bool,
        attachments: Vec<Attachment>,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let owner = self
            .identity
            .as_ref()
            .map(|identity| identity.profile_id.clone());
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
        let result = if queued {
            reply.decode::<Submit>().and_then(|receipt| match receipt {
                SubmitReply::Admission(ack)
                    if ack.target.session_id == session
                        && Some(ack.target.profile_id.as_str()) == owner.as_deref()
                        && ack.authority_epoch == epoch
                        && matches!(ack.status.as_str(), "queued" | "started" | "terminal") =>
                {
                    Ok(false)
                }
                _ => Err("The message was not queued".into()),
            })
        } else {
            reply.decode::<Steer>().and_then(|receipt| {
                if receipt.status == "queued"
                    && receipt.execution_generation == tile.generation
                    && receipt.authority_epoch == epoch
                {
                    // steer-attachments-v1: the text joined the turn, the attachments wait for the next.
                    Ok(receipt.attachments_queued)
                } else {
                    Err("The turn no longer accepts steering. Send the message again.".into())
                }
            })
        };
        if result.is_ok() && !queued {
            tile.send_count += 1;
            tile.send_accepted = Some(std::time::Instant::now());
        }
        if let Some(index) = tile.messages.iter().position(|message| {
            message.display_kind.as_deref() == Some("composer_sending") && message.text() == text
        }) {
            if result.is_ok() {
                tile.messages[index].display_kind = Some(
                    if queued {
                        "composer_queued"
                    } else {
                        "composer_steered"
                    }
                    .into(),
                );
            } else {
                tile.messages.remove(index);
                tile.parsed_messages.remove(index);
                tile.reset_list();
            }
        }
        if result == Ok(true) {
            tile.notice = Some(busy_attachments::QUEUED_NOTICE.into());
        }
        if let Err(reason) = result {
            tile.draft.update(cx, |editor, cx| {
                let recovered = if editor.text.is_empty() {
                    text
                } else {
                    format!("{text}\n\n{}", editor.text)
                };
                editor.set_text(recovered, cx);
            });
            // Nothing was queued: the images go back on the composer with the text.
            super::outbox::restore_images(tile, &attachments);
            tile.notice = Some(reason);
        }
        tile.scroll_to_bottom();
        self.schedule_save(cx);
        cx.notify();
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
        if next
            .iter()
            .any(|row| row.role == "user" && row.text() == message.text())
        {
            continue;
        }
        let after = previous[..index].iter().rev().find_map(|prior| {
            next.iter()
                .rposition(|row| row.role == prior.role && row.text() == prior.text())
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
        let previews = Workspace::queued_previews(&items);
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
        assert!(Workspace::queued_previews(&items).is_empty());
        items.push(pending("human one\nsecond line", "queued", None));
        items.push(pending("human two", "queued", Some(false)));
        assert_eq!(
            Workspace::queued_previews(&items),
            ["Queued · human one second line", "Queued · human two"]
        );
        items.push(pending("human three", "queued", Some(false)));
        assert_eq!(Workspace::queued_previews(&items)[2], "+1 more queued");
    }

    #[test]
    fn explicit_human_notices_stay_visible_and_exact_preview_limit_is_not_ellipsized() {
        let text = "[IMPORTANT: Background process proc-1 exited (exit code 0).\nCommand: synthetic\nOutput:\ndone]";
        let items = [
            pending(text, "queued", Some(false)),
            pending(&"é".repeat(160), "queued", None),
        ];
        let previews = Workspace::queued_previews(&items);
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
