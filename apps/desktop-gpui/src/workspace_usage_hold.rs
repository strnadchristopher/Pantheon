//! The out-of-usage card, in place of the text box while the gateway holds the chat.
use super::{Boot, Operation, Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    clock,
    gateway::Reply,
    usage_hold::{DISMISS, FEATURE, HoldOption, UsageHold, remaining},
    wire::{ChooseUsageHold, ReadUsageHold},
};

impl Workspace {
    /// After a resume: send a press the last connection never answered, or read how a hold ended.
    pub(super) fn usage_hold_resumed(&mut self, key: u64, cx: &mut Context<Self>) {
        let offered = self.gateway_features.contains(FEATURE);
        let Some(tile) = self.tile_mut(key).filter(|_| offered) else {
            return;
        };
        if let Some(option) = tile.usage_hold.unanswered() {
            self.choose_usage_hold(key, &option, cx);
        } else if tile.usage_hold.ask() {
            self.read_usage_hold(key, cx);
        }
    }

    fn read_usage_hold(&mut self, key: u64, cx: &mut Context<Self>) {
        if let Some(session_id) = self
            .tile_ref(key)
            .and_then(|tile| tile.session.as_ref())
            .map(|session| session.session_id.clone())
        {
            self.call(
                Operation::ReadUsageHold(key, session_id.clone()),
                ReadUsageHold { session_id },
                cx,
            );
        }
    }

    pub(super) fn usage_hold_read(
        &mut self,
        key: u64,
        session_id: &str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Ok(read) = reply.decode::<ReadUsageHold>() else {
            return;
        };
        if let Some(tile) = self.held_tile(key, session_id) {
            tile.usage_hold.apply_value(&read.hold);
            cx.notify();
        }
    }

    /// The tile while it still shows the chat a request was about.
    fn held_tile(&mut self, key: u64, session_id: &str) -> Option<&mut Tile> {
        self.tile_mut(key).filter(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|session| session.session_id == session_id)
        })
    }

    fn choose_usage_hold(&mut self, key: u64, option_id: &str, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(session_id) = tile.session.as_ref().map(|s| s.session_id.clone()) else {
            return;
        };
        let Some(tap) = tile.usage_hold.press(option_id) else {
            return;
        };
        let operation = Operation::ChooseUsageHold {
            tile: key,
            session_id: session_id.clone(),
            request_id: tap.request_id.clone(),
        };
        let request = ChooseUsageHold {
            session_id,
            hold_id: tap.hold_id,
            option_id: tap.option_id,
            expected_state: tap.expected_state,
            request_id: tap.request_id,
        };
        let sent = self.call(operation, request, cx);
        if let Some(tile) = self.tile_mut(key) {
            tile.usage_hold.sending = sent;
            tile.usage_hold.error = (!sent).then_some("Not connected. Try again in a moment.");
        }
        cx.notify();
    }

    pub(super) fn usage_hold_chosen(
        &mut self,
        key: u64,
        session_id: &str,
        request_id: &str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let unknown = reply.retryable();
        let Some(tile) = self.held_tile(key, session_id) else {
            return;
        };
        match reply.decode::<ChooseUsageHold>() {
            // Whoever won, the reply is the hold as it is now.
            Ok(chosen) => {
                tile.usage_hold.answered(request_id, true);
                tile.usage_hold.apply_value(&chosen.hold);
                if chosen.outcome == "option_unavailable" {
                    tile.usage_hold.error = Some("That one is no longer available.");
                }
            }
            Err(reason) => {
                if tile.usage_hold.answered(request_id, !unknown) {
                    tile.usage_hold.error = Some("That choice did not go through. Try again.");
                }
                if reason == "not found" {
                    self.read_usage_hold(key, cx);
                }
            }
        }
        cx.notify();
    }

    /// The composer area while the chat is held; None leaves the text box. The draft is untouched.
    pub(crate) fn held_composer(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let hold = tile.usage_hold.open()?;
        Some(
            column()
                .relative()
                .w_full()
                .gap(px(8.))
                .when(!self.is_home(tile), |view| {
                    view.children(self.status_stack(tile, palette, cx))
                })
                .children(self.voice_panel(tile, palette, cx))
                .when_some(tile.notice.clone(), |view, notice| {
                    view.child(muted(notice, palette))
                })
                .children(
                    Self::queued_previews(&tile.pending)
                        .into_iter()
                        .map(|preview| muted(preview, palette).px(px(8.)).truncate()),
                )
                .children(self.prompt_cards(tile, palette, cx))
                .child(self.composer_dock(
                    tile,
                    None,
                    self.usage_hold_card(tile, hold, palette, cx),
                    palette,
                    cx,
                )),
        )
    }

    fn usage_hold_card(
        &self,
        tile: &Tile,
        hold: &UsageHold,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let reset = hold.resets_at.and_then(clock::came_through);
        let waiting = hold.state == "waiting";
        let switching = hold.state == "switching";
        let title = if switching {
            hold.progress()
        } else if waiting {
            match &reset {
                Some(at) => format!("Waiting for {} to reset at {at}", hold.exhausted.label),
                None => format!("Waiting for {} to reset", hold.exhausted.label),
            }
        } else {
            hold.sentence.clone()
        };
        let detail = match (&reset, waiting, switching) {
            (_, _, true) => None,
            (_, true, _) => Some("The work picks up by itself, even with the app closed.".into()),
            (Some(at), ..) => Some(format!("Usage resets at {at}.")),
            (None, ..) => Some("The reset time is unknown.".into()),
        };
        let error = tile.usage_hold.error.or(hold.error.as_deref());
        let switches: Vec<_> = hold
            .options
            .iter()
            .filter(|option| option.kind == "switch")
            .map(|option| self.usage_hold_switch(tile, hold, option, palette, cx))
            .collect();
        let wait = hold.options.iter().find(|option| option.kind == "wait");
        column()
            .relative()
            .w_full()
            .gap(px(12.))
            .p(px(16.))
            .border_t_1()
            .border_color(palette.line.opacity(0.55))
            .when(palette.glass, |card| {
                card.bg(palette.elevated.opacity(0.28))
            })
            .children(probe::region(&self.probe, "usage-hold", None))
            .child(
                column()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.ink)
                            .child(title),
                    )
                    .children(detail.map(|text: String| {
                        muted(text, palette).text_size(crate::theme::scaled(12.5))
                    }))
                    .children(error.map(|text| {
                        muted(text.to_owned(), palette)
                            .text_size(crate::theme::scaled(12.5))
                            .text_color(palette.error)
                    })),
            )
            .when(!switches.is_empty(), |card| {
                card.child(row().flex_wrap().gap(px(8.)).children(switches))
            })
            .when(!switching, |card| {
                card.child(
                    row()
                        .flex_wrap()
                        .gap(px(4.))
                        .ml(px(-9.))
                        .children(wait.map(|option| {
                            self.usage_hold_button(tile, &option.id, &option.label, palette, cx)
                        }))
                        .child(self.usage_hold_button(
                            tile,
                            DISMISS,
                            if waiting { "Stop waiting" } else { "Dismiss" },
                            palette,
                            cx,
                        )),
                )
            })
    }

    fn usage_hold_switch(
        &self,
        tile: &Tile,
        hold: &UsageHold,
        option: &HoldOption,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.usage_hold_button(tile, &option.id, &hold.option_label(option), palette, cx)
            .h(px(34.))
            .px(px(12.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(palette.ink.opacity(0.07))
            .child(muted(remaining(option), palette).text_size(crate::theme::scaled(12.5)))
    }

    fn usage_hold_button(
        &self,
        tile: &Tile,
        option_id: &str,
        label: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = tile.key;
        let enabled = self.boot == Boot::Ready && !tile.usage_hold.sending;
        let chosen = tile.usage_hold.chosen() == Some(option_id);
        let id = format!("usage-hold/{option_id}");
        let option_id = option_id.to_owned();
        button(SharedString::from(id.clone()), label.to_owned(), palette)
            .relative()
            .flex_none()
            .rounded(px(8.))
            .children(probe::region(&self.probe, &id, None))
            .when(enabled, |button| {
                button.on_click(cx.listener(move |app, _, _, cx| {
                    app.choose_usage_hold(key, &option_id, cx);
                }))
            })
            .when(!enabled, |button| {
                button
                    .opacity(if chosen { 0.8 } else { 0.5 })
                    .tab_stop(false)
            })
    }

    /// Where the work went when the chat could not be compacted.
    pub(crate) fn usage_hold_link(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let last_typed = tile
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user")
            .and_then(|message| message.timestamp);
        let (id, resolution) = tile.usage_hold.hold()?.moved_to(last_typed)?;
        let id = id.to_owned();
        let text = match &resolution.model_label {
            Some(model) => format!("The work continued in a new chat on {model}."),
            None => "The work continued in a new chat.".into(),
        };
        Some(
            row()
                .w_full()
                .flex_wrap()
                .gap(px(4.))
                .px(px(10.))
                .child(muted(text, palette).text_size(crate::theme::scaled(13.)))
                .child(
                    button("usage-hold-open-chat", "Open it", palette)
                        .relative()
                        .rounded(px(8.))
                        .children(probe::region(&self.probe, "usage-hold-open-chat", None))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.open_session_link(id.clone(), window, cx);
                        })),
                ),
        )
    }
}
