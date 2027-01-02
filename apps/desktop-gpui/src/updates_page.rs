//! Settings → Updates: the release channels and updater cards on the left, What's New on the right: what the
//! next update brings, then everything that has changed, a day at a time (`whats_new.rs`).
use super::{Operation, Workspace, work_ui::kind_chip};
use crate::{
    probe,
    shell_widgets::section,
    theme::{Palette, scaled},
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    whats_new::{self, Change, ReadChanges, WhatsNew},
    work,
};

/// What changed in Pantheon, as the gateway last told it.
pub(crate) struct Changes {
    reading: bool,
    result: Option<Result<WhatsNew, String>>,
    /// How many days of history are open.
    days: usize,
}

impl Default for Changes {
    fn default() -> Self {
        Self {
            reading: false,
            result: None,
            days: whats_new::DAYS,
        }
    }
}

impl Workspace {
    /// Read when the page is shown, and when an update is offered or installed.
    pub(crate) fn load_changes(&mut self, cx: &mut Context<Self>) {
        if self.whats_new.reading || !self.gateway_features.contains(whats_new::FEATURE) {
            return;
        }
        self.whats_new.reading = self.call(Operation::Changes, ReadChanges {}, cx);
        cx.notify();
    }

    pub(super) fn changes_response(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.whats_new.reading = false;
        let read = reply.decode::<ReadChanges>();
        // A failed read keeps the history it had.
        if read.is_ok() || !matches!(self.whats_new.result, Some(Ok(_))) {
            self.whats_new.result = Some(read);
        }
        cx.notify();
    }

    /// Pantheon is changed from inside Pantheon: the main agent's chat, with the request begun.
    fn ask_for_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay();
        self.open_home(window, cx);
        let Some(tile) = (self.tabs.iter()).find(|tile| self.is_home(tile)) else {
            return;
        };
        tile.draft.clone().update(cx, |editor, cx| {
            if editor.text.trim().is_empty() {
                editor.set_text("Change Pantheon: ".into(), cx);
            }
        });
        self.focus_draft(window, cx);
    }

    /// The whole page: controls left, notes right. Narrow windows stack them.
    pub(crate) fn updates_page(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut controls = vec![
            section("Release channel", palette)
                .px_0()
                .pt(px(4.))
                .into_any_element(),
            muted(
                "Stable follows tested releases. Beta follows the latest commits.",
                palette,
            )
            .pb(px(6.))
            .text_size(crate::theme::scaled(12.))
            .into_any_element(),
            self.channel_row(
                "Desktop app",
                "update-channel",
                self.update_channel(),
                palette,
                cx,
                |app, channel, cx| app.set_update_channel(channel, cx),
            ),
            self.channel_row(
                "Backend",
                "backend-update-channel",
                self.backend_update_channel(),
                palette,
                cx,
                |app, channel, cx| app.set_backend_update_channel(channel, cx),
            ),
            section("Updates", palette).px_0().into_any_element(),
        ];
        controls.extend(self.update_rows(palette, cx));
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(28.))
            .children(crate::probe::region(&self.probe, "updates-page", None))
            .child(
                column()
                    .flex_1()
                    .min_w(px(320.))
                    .gap(px(10.))
                    .children(controls),
            )
            .child(self.whats_new_column(palette, cx))
            .into_any_element()
    }

    fn whats_new_column(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let body = match &self.whats_new.result {
            _ if !self.gateway_features.contains(whats_new::FEATURE) => {
                muted("Update the backend to see what changed.", palette).into_any_element()
            }
            None => muted("Loading what changed…", palette).into_any_element(),
            Some(Err(_)) => muted("Could not load what changed.", palette).into_any_element(),
            Some(Ok(read)) => self.whats_new_list(read, palette, cx),
        };
        column()
            .flex_1()
            .flex_basis(px(440.))
            .min_w(px(300.))
            .gap(px(18.))
            .children(probe::region(&self.probe, "whats-new", None))
            .child(
                row()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(scaled(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("What’s New"),
                    )
                    .children(self.home_enabled().then(|| {
                        self.hub_button(
                            "ask-for-change",
                            "Ask for a change",
                            true,
                            palette,
                            |app, window, cx| app.ask_for_change(window, cx),
                            cx,
                        )
                    })),
            )
            .child(body)
    }

    fn whats_new_list(
        &self,
        read: &WhatsNew,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let days = whats_new::days(&read.changes);
        let older: usize = (days.iter().skip(self.whats_new.days))
            .map(|(_, changes)| changes.len())
            .sum();
        column()
            .gap(px(26.))
            .when(!read.pending.is_empty(), |list| {
                list.child(self.change_group("In the next update", &read.pending, palette))
            })
            .children(
                (days.into_iter().take(self.whats_new.days))
                    .map(|(label, changes)| self.change_group(label, changes, palette)),
            )
            .when(older > 0, |list| {
                list.child(
                    row().child(
                        button(
                            "older-changes",
                            format!("Show {older} older changes"),
                            palette,
                        )
                        .relative()
                        .children(probe::region(&self.probe, "older-changes", None))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.whats_new.days += 4 * whats_new::DAYS;
                            cx.notify();
                        })),
                    ),
                )
            })
            .into_any_element()
    }

    /// A day: a card for each new feature, then a line for everything else.
    fn change_group(&self, label: &str, changes: &[Change], palette: Palette) -> Div {
        column()
            .gap(px(10.))
            .child(muted(label.to_owned(), palette).text_size(scaled(13.)))
            .children(changes.iter().map(|change| {
                let new = change.kind == "new";
                let said = |text: &str| {
                    div()
                        .text_size(scaled(13.))
                        .line_height(scaled(19.))
                        .text_color(palette.ink.opacity(0.8))
                        .child(text.to_owned())
                };
                column()
                    .relative()
                    .gap(px(6.))
                    .when(new, |card| {
                        card.p(px(14.))
                            .rounded(px(12.))
                            .bg(palette.brand_ink.opacity(0.08))
                    })
                    .when(!new, |line| line.px(px(14.)).py(px(4.)))
                    .children(probe::region(
                        &self.probe,
                        format!("change:{}", change.id),
                        None,
                    ))
                    .child(
                        row()
                            .gap(px(8.))
                            .children(
                                work::kind_label(&change.kind).map(|kind| kind_chip(kind, palette)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(scaled(if new { 15. } else { 14. }))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(change.title.clone()),
                            )
                            .children(change.only().map(|place| {
                                muted(place.to_owned(), palette)
                                    .flex_none()
                                    .text_size(scaled(12.))
                            })),
                    )
                    .child(said(&change.what))
                    .when(!change.how.is_empty(), |card| {
                        card.child(said(&format!("Try it: {}", change.how)))
                    })
            }))
    }
}
