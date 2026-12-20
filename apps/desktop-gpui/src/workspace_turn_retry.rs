use super::{Boot, Operation, Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{Event, Message, RetryPrompt, RetryRoute, TurnFailure},
};
use uuid::Uuid;

pub(super) struct Offer {
    route: RetryRoute,
    request_id: String,
    pub(super) pending: bool,
    error: Option<&'static str>,
}

fn completion_failure(event: &Event) -> Option<(bool, Option<TurnFailure>)> {
    let surface =
        serde_json::from_value::<TurnFailure>(event.payload["error_surface"].clone()).ok();
    match event.text("status") {
        Some("error") => Some((false, surface)),
        Some("interrupted") if surface.is_some() => Some((true, surface)),
        _ => None,
    }
}

impl Tile {
    pub(super) fn turn_failure(&mut self, event: &Event, can_retry: bool) -> Option<Message> {
        let (interrupted, failure) = completion_failure(event)?;
        let short_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let sentence = failure
            .as_ref()
            .map(|failure| short_line(&failure.sentence))
            .filter(|text| !text.is_empty())
            .or_else(|| event.text("error").map(short_line))
            .unwrap_or_else(|| {
                if interrupted {
                    "The gateway restarted before this turn finished.".into()
                } else {
                    "The gateway ended this turn without a reply.".into()
                }
            });
        if can_retry
            && let Some(failure) = failure.as_ref()
            && matches!(
                failure.kind.as_str(),
                "subscription_exhausted" | "auth_expired"
            )
            && let Some(route) = failure.alternatives.first()
        {
            self.turn_retry = Some(Offer {
                route: route.clone(),
                request_id: Uuid::new_v4().to_string(),
                pending: false,
                error: None,
            });
        }
        let mut message = Message::plain("assistant", sentence.clone());
        message.display_kind = Some("failed_turn".into());
        message.display_metadata = serde_json::json!({
            "live_failure": true,
            "error_surface": {"sentence": sentence}
        });
        Some(message)
    }
}

impl Workspace {
    fn retry_turn(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready || !self.can_send_tile(self.tile()) {
            return;
        }
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let (Some(session), Some(offer)) = (&tile.session, &mut tile.turn_retry) else {
            return;
        };
        if tile.running || offer.pending {
            return;
        }
        let request = RetryPrompt {
            session_id: session.session_id.clone(),
            request_id: offer.request_id.clone(),
            route: offer.route.route.clone(),
            model: offer.route.model.clone(),
        };
        let request_id = request.request_id.clone();
        let queued = self.call(Operation::RetryTurn(key, request_id), request, cx);
        if let Some(offer) = self.tile_mut(key).and_then(|tile| tile.turn_retry.as_mut()) {
            offer.pending = queued;
            offer.error = (!queued).then_some("Reconnect before trying the turn again.");
        }
        cx.notify();
    }

    pub(super) fn retry_turn_reply(
        &mut self,
        key: u64,
        request_id: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(offer) = tile
            .turn_retry
            .as_mut()
            .filter(|offer| offer.request_id == request_id)
        else {
            return;
        };
        match reply.decode::<RetryPrompt>() {
            Ok(receipt) if !receipt.admission_id.is_empty() => {
                tile.turn_retry = None;
                self.resume(key, cx);
            }
            Err(reason) if reason == "stale generation" => {
                tile.turn_retry = None;
                tile.notice = Some("The chat changed before the retry could start.".into());
                self.resume(key, cx);
            }
            Err(reason) if reason == "invalid params" => {
                offer.pending = false;
                offer.error = Some(
                    "This turn could not be retried automatically. Resend the message from the composer.",
                );
            }
            _ => {
                offer.pending = false;
                offer.error = Some("The retry could not be confirmed. You can try again.");
            }
        }
        cx.notify();
    }

    pub(crate) fn turn_retry_panel(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let offer = tile.turn_retry.as_ref()?;
        let key = tile.key;
        let enabled =
            !offer.pending && !tile.running && self.boot == Boot::Ready && self.can_send_tile(tile);
        Some(
            column()
                .relative()
                .w_full()
                .gap(px(4.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(palette.ink.opacity(0.06))
                .children(probe::region(&self.probe, "turn-retry-offer", None))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            muted(format!("Try again with {}?", offer.route.label), palette)
                                .flex_1()
                                .min_w_0()
                                .text_size(crate::theme::scaled(13.)),
                        )
                        .child(
                            button(
                                "turn-retry-yes",
                                if offer.pending { "Retrying…" } else { "Yes" },
                                palette,
                            )
                            .relative()
                            .flex_none()
                            .children(probe::region(&self.probe, "turn-retry-yes", None))
                            .when(enabled, |button| {
                                button.on_click(
                                    cx.listener(move |app, _, _, cx| app.retry_turn(key, cx)),
                                )
                            })
                            .when(!enabled, |button| button.opacity(0.5).tab_stop(false)),
                        )
                        .child(
                            button("turn-retry-no", "No", palette)
                                .relative()
                                .flex_none()
                                .children(probe::region(&self.probe, "turn-retry-no", None))
                                .when(!offer.pending, |button| {
                                    button.on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(tile) = app.tile_mut(key) {
                                            tile.turn_retry = None;
                                        }
                                        cx.notify();
                                    }))
                                })
                                .when(offer.pending, |button| button.opacity(0.5).tab_stop(false)),
                        ),
                )
                .children(
                    offer
                        .error
                        .map(|text| muted(text, palette).text_size(crate::theme::scaled(12.))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::completion_failure;
    use hermes_desktop_gpui::wire::Event;
    use serde_json::json;

    fn completion(status: &str, surface: serde_json::Value) -> Event {
        serde_json::from_value(json!({
            "type":"message.complete", "session_id":"fixture",
            "payload": {"status":status,"error_surface":surface}
        }))
        .unwrap()
    }

    #[test]
    fn manually_stopping_a_turn_preserves_its_normal_transcript() {
        assert!(completion_failure(&completion("interrupted", json!(null))).is_none());
        assert!(completion_failure(&completion("complete", json!(null))).is_none());
        let restarted = completion(
            "interrupted",
            json!({
                "kind":"gateway_restarting", "sentence":"The gateway restarted during this turn."
            }),
        );
        assert!(matches!(
            completion_failure(&restarted),
            Some((true, Some(_)))
        ));
        assert!(matches!(
            completion_failure(&completion("error", json!(null))),
            Some((false, None))
        ));
    }
}
