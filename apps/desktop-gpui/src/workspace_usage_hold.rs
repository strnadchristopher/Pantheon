//! The out-of-usage card, above the text box while the gateway holds the chat.
use super::{Boot, Operation, Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    clock,
    drafts::{Kept, OutboxDelivery, OutboxPrompt, Settled, keep_first, queue_outbox, settle_held},
    gateway::Reply,
    model_routing::is_subscription,
    usage_hold::{DISMISS, FEATURE, HoldOption, UsageHold, remaining, settled},
    wire::{ChooseUsageHold, DispatchSkill, ReadLogin, ReadUsageHold},
};

/// Marks a file id already renumbered for the chat it moves to.
const MOVED: u64 = 1 << 63;

impl Tile {
    /// Out of usage: messages wait here until the gateway's hold ends.
    pub(crate) fn waits_for_usage(&self) -> bool {
        self.usage_hold.open().is_some()
    }

    /// The message a request was about, while it may still go out.
    fn still_first(&mut self, session_id: &str, input_id: &str) -> Option<&mut OutboxPrompt> {
        let current = !self.waits_for_usage()
            && !self.refreshing
            && self.submission.pending().is_none()
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.session_id == session_id);
        self.outbox
            .first_mut()
            .filter(|entry| current && entry.id == input_id && entry.settled)
    }

    /// The gateway may already have it, so it keeps its id and only this chat sends it again.
    fn take_interrupted_send(&mut self, skill: bool) -> Option<OutboxPrompt> {
        let send = self.optimistic.as_ref().filter(|send| send.waiting())?;
        let audience = send.audience;
        let files: Vec<_> = self
            .composer_images(audience)
            .into_iter()
            .filter(|image| {
                send.attachments.is_empty() && send.attachment_names.contains(&image.name)
            })
            .map(|image| image.id)
            .collect();
        // Files of the view that is not on screen cannot be uploaded from here: the person resends.
        if !files.is_empty() && self.transcript_view().is_some_and(|view| view != audience) {
            self.optimistic.as_mut()?.fail(true);
            return None;
        }
        let send = self.optimistic.take()?;
        Some(OutboxPrompt {
            id: send.id,
            text: send.text,
            typed: send.typed,
            attachments: send.attachments,
            delivery: OutboxDelivery::Queued,
            busy: None,
            audience: send.audience,
            files,
            held: false,
            settled: false,
            tried: true,
            kept: None,
            skill,
        })
    }
}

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
            let sent = self.call(
                Operation::ReadUsageHold(key, session_id.clone()),
                ReadUsageHold { session_id },
                cx,
            );
            if let Some(tile) = self.tile_mut(key) {
                if sent {
                    tile.usage_hold.reading = true;
                } else {
                    tile.usage_hold.unread();
                }
            }
        }
    }

    /// The hold is open: everything still to send waits for how it ends.
    pub(super) fn wait_for_usage(&mut self, key: u64, cx: &mut Context<Self>) {
        let skill = self
            .tile_ref(key)
            .and_then(|tile| tile.optimistic.as_ref())
            .is_some_and(|send| {
                send.held_skill
                    || super::slash::skill_invocation(&send.text, &self.known_skills).is_some()
            });
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        // A send the connection dropped waits with the rest, and ahead of them.
        if let Some(entry) = tile.take_interrupted_send(skill) {
            tile.outbox.insert(0, entry);
        }
        let mut waiting = Vec::new();
        for entry in &mut tile.outbox {
            if entry.held || entry.kept.is_some() || entry.delivery == OutboxDelivery::Sending {
                continue;
            }
            entry.held = true;
            entry.settled = false;
            entry.delivery = OutboxDelivery::Queued;
            waiting.push(entry.clone());
            // The turn it was steering or queued behind is over.
            entry.busy = None;
        }
        if waiting.is_empty() {
            return;
        }
        for entry in &waiting {
            tile.in_transcript(entry.audience, |tile| tile.drop_sending_bubble(entry));
        }
        tile.sync_list_tail();
        self.persist_workspace(cx);
        cx.notify();
    }

    /// The hold ended: decide what becomes of the messages that waited, and save that before any is
    /// sent. True while how it ended is not known yet, or a login is being read.
    pub(super) fn follow_usage_hold(&mut self, key: u64, cx: &mut Context<Self>) -> bool {
        let offered = self.gateway_features.contains(FEATURE);
        let Some(tile) = self.tile_mut(key) else {
            return false;
        };
        if !tile.outbox.iter().any(|entry| entry.held) {
            return tile.usage_hold.login;
        }
        if offered && tile.usage_hold.reading {
            return true;
        }
        if offered && tile.usage_hold.ask() {
            self.read_usage_hold(key, cx);
            return true;
        }
        let mut end = settled(tile.usage_hold.hold().filter(|_| offered));
        if matches!(&end, Settled::Move(id) if tile.stored.as_ref() == Some(id)) {
            end = Settled::Send;
        }
        let mut moving = settle_held(&mut tile.outbox, &end);
        let Some(id) = (match end {
            Settled::Move(id) if !moving.is_empty() => Some(id),
            _ => None,
        }) else {
            tile.sync_list_tail();
            self.persist_workspace(cx);
            cx.notify();
            return false;
        };
        let (mut files, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut tile.images)
            .into_iter()
            .partition(|image| moving.iter().any(|entry| entry.files.contains(&image.id)));
        tile.images = kept;
        tile.sync_list_tail();
        let title = self
            .known_session_title(&id)
            .unwrap_or(hermes_desktop_gpui::session_ref::PENDING_LABEL)
            .to_owned();
        let to = self.stored_tile(id, title, cx);
        if let Some(tile) = self.tile_mut(to) {
            for image in &mut files {
                tile.next_image += 1;
                let old = std::mem::replace(&mut image.id, tile.next_image);
                for entry in &mut moving {
                    for file in &mut entry.files {
                        // Ids of the two chats can overlap; a moved one is marked by its high bit.
                        if *file == old {
                            *file = tile.next_image | MOVED;
                        }
                    }
                }
                // An upload belongs to the chat it was made in.
                if !image.bytes.is_empty() {
                    image.staged = None;
                    image.reference = None;
                    image.uploading = false;
                    image.error = None;
                }
            }
            for file in moving.iter_mut().flat_map(|entry| &mut entry.files) {
                *file &= !MOVED;
            }
            tile.images.extend(files);
            for entry in moving {
                queue_outbox(&mut tile.outbox, entry);
            }
            tile.sync_list_tail();
        }
        self.persist_workspace(cx);
        self.drain_outbox(to, false, cx);
        cx.notify();
        false
    }

    pub(super) fn usage_hold_read(
        &mut self,
        key: u64,
        session_id: &str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let unknown = reply.retryable();
        let read = reply.decode::<ReadUsageHold>();
        if let Some(tile) = self.held_tile(key, session_id) {
            tile.usage_hold.reading = false;
            match read {
                Ok(read) => tile.usage_hold.apply_value(&read.hold),
                Err(_) if unknown => {
                    tile.usage_hold.unread();
                    // Asking again at once would repeat for as long as the gateway refuses.
                    self.retry_delivery_later(key, cx);
                    return;
                }
                Err(_) => {}
            }
            self.drain_outbox(key, false, cx);
            cx.notify();
        }
    }

    /// Ask what the first message's `/skill` stands for. False when it is not one.
    pub(super) fn expand_waiting_skill(
        &mut self,
        key: u64,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((name, arg)) = super::slash::invocation(text) else {
            return false;
        };
        let Some((session_id, input_id)) = self.first_waiting(key) else {
            return false;
        };
        let operation = Operation::ExpandWaiting {
            tile: key,
            session_id: session_id.clone(),
            input_id,
        };
        let request = DispatchSkill {
            name: name.to_owned(),
            arg: arg.to_owned(),
            session_id: Some(session_id),
        };
        let sent = self.call(operation, request, cx);
        if let Some(tile) = self.tile_mut(key) {
            tile.usage_hold.login = sent;
        }
        true
    }

    /// The login is read only now: it can change while the skill is being expanded.
    pub(super) fn waiting_skill_expanded(
        &mut self,
        key: u64,
        session_id: &str,
        input_id: &str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        tile.usage_hold.login = false;
        let Some(entry) = tile.still_first(session_id, input_id) else {
            self.drain_outbox(key, false, cx);
            return;
        };
        let unknown = reply.retryable();
        match super::slash::skill_message(reply) {
            Ok(message) => self.read_usage_login(key, Some(message), cx),
            Err(reason) => {
                entry.delivery = OutboxDelivery::Failed {
                    retry_on_attach: unknown,
                };
                tile.sync_list_tail();
                if unknown {
                    self.retry_delivery_later(key, cx);
                } else {
                    tile.notice = Some(format!("{reason} · try again"));
                    cx.notify();
                }
            }
        }
    }

    fn first_waiting(&self, key: u64) -> Option<(String, String)> {
        let tile = self.tile_ref(key)?;
        Some((
            tile.session.as_ref()?.session_id.clone(),
            tile.outbox.first()?.id.clone(),
        ))
    }

    /// Read which login the chat is on, right before a message that waited goes out.
    pub(super) fn read_usage_login(
        &mut self,
        key: u64,
        expanded: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some((session_id, input_id)) = self.first_waiting(key) else {
            return;
        };
        let operation = Operation::ReadLogin {
            tile: key,
            session_id: session_id.clone(),
            input_id,
            expanded,
        };
        let sent = self.call(operation, ReadLogin { session_id }, cx);
        if let Some(tile) = self.tile_mut(key) {
            tile.usage_hold.login = sent;
        }
    }

    /// No answer: it keeps waiting. Not a subscription: it stays for the person.
    pub(super) fn usage_login_read(
        &mut self,
        key: u64,
        session_id: &str,
        input_id: &str,
        expanded: Option<String>,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        tile.usage_hold.login = false;
        let Some(entry) = tile.still_first(session_id, input_id) else {
            self.drain_outbox(key, false, cx);
            return;
        };
        let login = reply
            .decode::<ReadLogin>()
            .ok()
            .and_then(|info| info.provider)
            .filter(|provider| !provider.is_empty());
        match login {
            Some(login) if is_subscription(&login) => self.deliver_outbox(key, true, expanded, cx),
            Some(_) => {
                keep_first(&mut tile.outbox, Kept::Paid);
                tile.sync_list_tail();
                self.persist_workspace(cx);
                self.drain_outbox(key, false, cx);
                cx.notify();
            }
            None => {
                entry.delivery = OutboxDelivery::Failed {
                    retry_on_attach: true,
                };
                tile.sync_list_tail();
                self.retry_delivery_later(key, cx);
            }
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
        self.drain_outbox(key, false, cx);
        cx.notify();
    }

    /// The card above the text box while the chat is held. Messages sent meanwhile wait in the outbox.
    pub(crate) fn usage_hold_panel(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let hold = tile.usage_hold.open()?;
        Some(self.usage_hold_card(tile, hold, palette, cx))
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
