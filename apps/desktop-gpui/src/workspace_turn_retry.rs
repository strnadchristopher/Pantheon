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
    retry: Retry,
    request_id: String,
    pub(super) pending: bool,
    error: Option<&'static str>,
}

/// What the offer sends again: the failed turn on another subscription, or a message held because a
/// cold long chat could not be compacted (`compaction_held`), sent as it is or compacted once more.
enum Retry {
    Route(RetryRoute),
    Held {
        route: String,
        tokens: Option<u64>,
        choice: Option<&'static str>,
    },
}

impl Offer {
    fn new(retry: Retry) -> Self {
        Self {
            retry,
            request_id: Uuid::new_v4().to_string(),
            pending: false,
            error: None,
        }
    }
}

/// `Send anyway (about 412k tokens)`: the held send's size, rounded like the transcript marker.
fn send_anyway_label(tokens: Option<u64>) -> String {
    match tokens.filter(|&tokens| tokens >= 1_000) {
        Some(tokens) => format!(
            "Send anyway (about {} tokens)",
            hermes_desktop_gpui::transcript::token_count(tokens)
        ),
        None => "Send anyway".into(),
    }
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
        let route = self
            .session
            .as_ref()
            .and_then(|session| session.info.provider.clone())
            .filter(|route| !route.is_empty())
            .unwrap_or_else(|| "current".into());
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
        if can_retry && let Some(failure) = failure.as_ref().filter(|f| f.usage_hold_id.is_none()) {
            self.turn_retry = match failure.kind.as_str() {
                "subscription_exhausted" | "auth_expired" => failure
                    .alternatives
                    .first()
                    .map(|route| Offer::new(Retry::Route(route.clone()))),
                "compaction_held" => Some(Offer::new(Retry::Held {
                    route,
                    tokens: failure.tokens,
                    choice: None,
                })),
                _ => None,
            };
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
    fn retry_turn(&mut self, key: u64, choice: Option<&'static str>, cx: &mut Context<Self>) {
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
        let (route, model, cold_compaction) = match &mut offer.retry {
            Retry::Route(route) => (route.route.clone(), route.model.clone(), None),
            Retry::Held {
                route,
                choice: chosen,
                ..
            } => {
                *chosen = choice;
                (route.clone(), None, choice)
            }
        };
        let request = RetryPrompt {
            session_id: session.session_id.clone(),
            request_id: offer.request_id.clone(),
            route,
            model,
            cold_compaction,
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
        let action = |id: &'static str, label: String, choice: Option<&'static str>| {
            button(id, label, palette)
                .relative()
                .flex_none()
                .children(probe::region(&self.probe, id, None))
                .when(enabled, |button| {
                    button
                        .on_click(cx.listener(move |app, _, _, cx| app.retry_turn(key, choice, cx)))
                })
                .when(!enabled, |button| button.opacity(0.5).tab_stop(false))
        };
        let (question, actions) = match &offer.retry {
            Retry::Route(route) => (
                format!("Try again with {}?", route.label),
                vec![
                    action(
                        "turn-retry-yes",
                        if offer.pending { "Retrying…" } else { "Yes" }.into(),
                        None,
                    ),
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
                ],
            ),
            Retry::Held { tokens, choice, .. } => {
                let pending = |which| offer.pending && *choice == Some(which);
                (
                    // The failure line above already says the message is waiting.
                    String::new(),
                    vec![
                        action(
                            "turn-retry-compact",
                            if pending("compact") {
                                "Compacting…".into()
                            } else {
                                "Try compacting again".into()
                            },
                            Some("compact"),
                        ),
                        action(
                            "turn-retry-send",
                            if pending("send") {
                                "Sending…".into()
                            } else {
                                send_anyway_label(*tokens)
                            },
                            Some("send"),
                        ),
                    ],
                )
            }
        };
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
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            muted(question, palette)
                                .flex_1()
                                .min_w(px(160.))
                                .text_size(crate::theme::scaled(13.)),
                        )
                        .children(actions),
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
    use super::{completion_failure, send_anyway_label};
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

    #[test]
    fn a_held_send_names_its_size() {
        assert_eq!(
            send_anyway_label(Some(412_300)),
            "Send anyway (about 412k tokens)"
        );
        assert_eq!(send_anyway_label(None), "Send anyway");
        assert_eq!(
            send_anyway_label(Some(1_240_000)),
            "Send anyway (about 1.2M tokens)"
        );
        assert_eq!(send_anyway_label(Some(900)), "Send anyway");
    }
}
