//! The optional context-use view: a status-bar chip (off by default) and its popover.
use super::{Operation, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    context_usage::{self, ReadContext, Reading},
    gateway::Reply,
    workspace_lifecycle::Boot,
};
use std::{collections::HashMap, time::Instant};

#[derive(Default)]
struct Entry {
    reading: Option<Reading>,
    /// When the category split was read; a later turn makes it older than the totals.
    split_at: Option<Instant>,
    turn_after_split: bool,
    loading: bool,
    error: Option<String>,
    requested: bool,
}

#[derive(Default)]
pub(crate) struct ContextUse {
    pub(crate) open: bool,
    /// Opened from this tile's composer meter: the popover sits above that composer
    /// instead of above the status bar.
    pub(crate) in_composer: Option<u64>,
    entries: HashMap<String, Entry>,
    /// A press outside closed the popover (opened from that meter, or the chip for `None`):
    /// the same press landing on its opener must not open it again.
    closed_by_press: Option<(Option<u64>, Instant)>,
}

impl ContextUse {
    /// Whether the opener `from` should open the popover now: a toggle, where the press that
    /// just closed it from outside counts as the closing half.
    fn toggle_opens(&mut self, from: Option<u64>) -> bool {
        let pressed_shut = self.closed_by_press.take().is_some_and(|(by, at)| {
            by == from && at.elapsed() < std::time::Duration::from_millis(500)
        });
        !(self.open && self.in_composer == from) && !pressed_shut
    }
}

impl ContextUse {
    pub(crate) fn disconnect(&mut self) {
        for entry in self.entries.values_mut() {
            if entry.loading {
                entry.loading = false;
                entry.error = Some("Connection lost.".into());
            }
        }
    }
}

impl Workspace {
    fn context_session(&self) -> Option<String> {
        let tile = self.tile();
        if self.is_home(tile) {
            return None;
        }
        tile.session
            .as_ref()
            .map(|session| session.session_id.clone())
    }

    fn context_wanted(&self) -> bool {
        self.ui_settings.context_meter && !self.classic
    }

    /// The composer's radial meter (on by default; Settings → Chats turns it off).
    fn composer_meter_wanted(&self) -> bool {
        self.ui_settings.composer_context_meter && !self.classic
    }

    /// Reads once per chat while the chip or the meter is on; turns keep it current from then on.
    pub(crate) fn sync_context_use(&mut self, cx: &mut Context<Self>) {
        if !(self.context_wanted() || self.composer_meter_wanted()) || self.boot != Boot::Ready {
            return;
        }
        let Some(session) = self.context_session() else {
            return;
        };
        if !self
            .context_use
            .entries
            .get(&session)
            .is_some_and(|e| e.requested)
        {
            self.read_context_use(session, cx);
        }
    }

    pub(crate) fn read_context_use(&mut self, session: String, cx: &mut Context<Self>) {
        let entry = self.context_use.entries.entry(session.clone()).or_default();
        if entry.loading {
            return;
        }
        entry.requested = true;
        entry.loading = true;
        entry.error = None;
        if !self.call(
            Operation::ContextUse(session.clone()),
            ReadContext {
                session_id: session.clone(),
            },
            cx,
        ) {
            let entry = self.context_use.entries.entry(session).or_default();
            entry.loading = false;
            entry.error = Some("Reconnect to read context use.".into());
        }
        cx.notify();
    }

    pub(super) fn finish_context_use(
        &mut self,
        session: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let entry = self.context_use.entries.entry(session).or_default();
        entry.loading = false;
        match reply.decode::<ReadContext>() {
            Ok(breakdown) => {
                entry.reading = Some(Reading::from_breakdown(breakdown));
                entry.split_at = Some(Instant::now());
                entry.turn_after_split = false;
            }
            Err(reason) => {
                let line = reason.lines().next().unwrap_or(&reason).to_owned();
                entry.error = Some(if line.contains("unknown method") {
                    "This gateway doesn't report context use.".into()
                } else {
                    format!("Context use couldn't be read: {line}")
                });
            }
        }
        cx.notify();
    }

    /// A settled turn's own figures (`message.complete.usage`).
    pub(super) fn context_turn(&mut self, session: &str, turn: Reading) {
        let entry = self
            .context_use
            .entries
            .entry(session.to_owned())
            .or_default();
        entry.reading = Some(match &entry.reading {
            Some(known) => known.with_turn(turn),
            None => turn,
        });
        entry.turn_after_split = entry.split_at.is_some();
    }

    /// The status-bar chip, when the person turned it on.
    pub(crate) fn context_chip(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.context_wanted() {
            return None;
        }
        let session = self.context_session()?;
        let entry = self.context_use.entries.get(&session);
        let label = match entry.and_then(|e| e.reading.as_ref()) {
            Some(reading) => reading.chip(),
            None => "Context —".into(),
        };
        let tight = entry
            .and_then(|e| e.reading.as_ref())
            .and_then(Reading::percent)
            .is_some_and(|percent| percent >= 80);
        Some(
            button("context-chip", label, palette)
                .relative()
                .h(px(20.))
                .px(px(6.))
                .rounded(px(6.))
                .text_size(px(12.))
                .bg(palette.chip())
                .when(tight, |b| b.text_color(palette.brand_ink))
                .children(probe::region(&self.probe, "context-chip", None))
                .tooltip(crate::shell_widgets::tooltip(
                    "This chat's context window",
                    palette,
                ))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.context_use.open = app.context_use.toggle_opens(None);
                    app.context_use.in_composer = None;
                    if app.context_use.open {
                        app.read_context_use(session.clone(), cx);
                    }
                    cx.notify();
                })),
        )
    }

    /// The composer's meter, to the right of Live voice: a small ring of how full this chat's
    /// context window is. Unknown stays an empty track; 80% and over turns the accent.
    pub(crate) fn composer_context_meter(
        &self,
        tile: &super::Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.composer_meter_wanted() || self.is_home(tile) {
            return None;
        }
        let session = tile.session.as_ref()?.session_id.clone();
        let key = tile.key;
        let reading = self
            .context_use
            .entries
            .get(&session)
            .and_then(|e| e.reading.clone());
        let percent = reading.as_ref().and_then(Reading::percent);
        let tight = percent.is_some_and(|p| p >= 80);
        let label = match (&reading, percent) {
            (Some(reading), Some(p)) => format!("Context {p}% · {}", reading.amount()),
            (Some(reading), None) => format!("Context {} · window size unknown", reading.amount()),
            (None, _) => "Context use".to_owned(),
        };
        let open = self.context_use.open && self.context_use.in_composer == Some(key);
        // The detail opens above the meter it belongs to, kept inside the window.
        let popover = (open && key == self.active).then(|| {
            // Deferred: drawn above the rest of the chat (a board panel's header included).
            div().absolute().top_0().left(px(-6.)).child(deferred(
                anchored()
                    .anchor(Corner::BottomLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(div().pb(px(6.)).child(self.context_body(palette, cx))),
            ))
        });
        let meter = button(
            SharedString::from(format!("composer-context:{key}")),
            "",
            palette,
        )
        .relative()
        .flex_none()
        .size(px(28.))
        .px(px(0.))
        .justify_center()
        .when(open, |b| b.bg(palette.selected))
        .child(div().relative().size(px(16.)).child(
            crate::workspace::right_sidebar::quota_ring::ring_sized(
                percent.map(|p| p as f32 / 100.),
                if tight {
                    palette.brand_ink
                } else {
                    palette.muted
                },
                palette.ink.opacity(0.12),
                6.,
                2.,
            ),
        ))
        .when(key == self.active, |b| {
            b.children(probe::region(&self.probe, "composer-context", None))
        })
        .tooltip(crate::shell_widgets::tooltip(label, palette))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.activate_tile(key, cx);
            let reopen = app.context_use.toggle_opens(Some(key));
            app.context_use.open = reopen;
            app.context_use.in_composer = reopen.then_some(key);
            if reopen {
                app.read_context_use(session.clone(), cx);
            }
            cx.notify();
        }));
        Some(
            div()
                .relative()
                .flex_none()
                .child(meter)
                .children(popover)
                .into_any_element(),
        )
    }

    /// What fills this chat's window, where the figure comes from, and what compacting or a
    /// new chat keeps.
    pub(crate) fn context_popover(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.context_use.open
            || !self.context_wanted()
            || self.context_use.in_composer.is_some()
        {
            return None;
        }
        // Above the status bar's right end, where its chip sits.
        Some(
            div()
                .absolute()
                .bottom(px(44.))
                .right(px(24.))
                .child(self.context_body(palette, cx))
                .into_any_element(),
        )
    }

    fn context_body(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let session = self.context_session();
        let entry = session
            .as_ref()
            .and_then(|s| self.context_use.entries.get(s));
        let reading = entry.and_then(|e| e.reading.clone());
        let mut body = column()
            .id("context-popover")
            .occlude()
            .w(px(380.))
            .max_h(px(560.))
            .overflow_y_scroll()
            .p(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .text_color(palette.ink)
            .children(probe::region(&self.probe, "context-popover", None))
            .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                if app.context_use.open {
                    app.context_use.closed_by_press =
                        Some((app.context_use.in_composer, Instant::now()));
                }
                app.context_use.open = false;
                app.context_use.in_composer = None;
                cx.notify();
            }))
            .child(
                row()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Context use"),
                    )
                    .child(
                        row()
                            .gap(px(4.))
                            .when_some(session.clone(), |r, session| {
                                let loading = entry.is_some_and(|e| e.loading);
                                r.child(
                                    button(
                                        "context-refresh",
                                        if loading { "Reading…" } else { "Refresh" },
                                        palette,
                                    )
                                    .h(px(26.))
                                    .text_size(px(12.))
                                    .children(probe::region(&self.probe, "context-refresh", None))
                                    .when(
                                        !loading && self.boot == Boot::Ready,
                                        |b| {
                                            b.on_click(cx.listener(move |app, _, _, cx| {
                                                app.read_context_use(session.clone(), cx)
                                            }))
                                        },
                                    ),
                                )
                            })
                            .child(
                                button("context-close", "", palette)
                                    .px_0()
                                    .w(px(26.))
                                    .h(px(26.))
                                    .justify_center()
                                    .child(crate::icons::icon("close", palette.muted, 14.))
                                    .children(probe::region(&self.probe, "context-close", None))
                                    .tooltip(crate::shell_widgets::tooltip("Close", palette))
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.context_use.open = false;
                                        app.focus_draft(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(small(context_usage::WHAT, palette));

        match (&session, &reading, entry) {
            (None, _, _) => {
                body = body.child(small("Start this chat to see its context use.", palette));
            }
            (Some(_), None, Some(e)) if e.loading => {
                body = body.child(small("Reading context use…", palette));
            }
            (Some(_), None, _) => {
                if entry.and_then(|e| e.error.as_ref()).is_none() {
                    body = body.child(small("No reading yet.", palette));
                }
            }
            (Some(_), Some(reading), _) => {
                let percent = reading.percent();
                body = body.child(
                    column()
                        .gap(px(6.))
                        .children(probe::region(&self.probe, "context-reading", None))
                        .child(
                            row()
                                .justify_between()
                                .child(div().text_size(px(13.)).child(reading.amount()))
                                .when_some(percent, |r, p| {
                                    r.child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!("{p}%")),
                                    )
                                }),
                        )
                        .when_some(percent, |c, p| {
                            c.child(
                                div()
                                    .w_full()
                                    .h(px(4.))
                                    .rounded(px(2.))
                                    .bg(palette.ink.opacity(0.08))
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded(px(2.))
                                            .w(relative(p as f32 / 100.))
                                            .bg(if p >= 80 {
                                                palette.brand_ink
                                            } else {
                                                palette.online
                                            }),
                                    ),
                            )
                        })
                        .child(small(reading.source.label(), palette))
                        .when(!reading.model.is_empty(), |c| {
                            c.child(small(format!("Model {}", reading.model), palette))
                        }),
                );
                let split = reading.split();
                if !split.is_empty() {
                    let older = entry.is_some_and(|e| e.turn_after_split);
                    body = body.child(
                        column()
                            .gap(px(4.))
                            .children(probe::region(&self.probe, "context-split", None))
                            .child(small(
                                if older {
                                    "Estimated split, from before the last turn. Refresh to update."
                                } else {
                                    "Estimated split"
                                },
                                palette,
                            ))
                            .children(split.into_iter().map(|(label, tokens, share)| {
                                row()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.))
                                            .child(label),
                                    )
                                    .child(
                                        muted(context_usage::thousands(tokens), palette)
                                            .text_size(px(12.)),
                                    )
                                    .child(
                                        muted(format!("{share}%"), palette)
                                            .text_size(px(12.))
                                            .w(px(36.)),
                                    )
                            })),
                    );
                }
            }
        }
        if let Some(error) = entry.and_then(|e| e.error.clone()) {
            body = body.child(
                small(error, palette)
                    .text_color(palette.error)
                    .children(probe::region(&self.probe, "context-error", None)),
            );
        }
        body = body
            .child(div().h(px(1.)).bg(palette.line))
            .child(heading("When it fills up", palette))
            .child(small(context_usage::COMPACTION, palette))
            .child(heading("A new chat", palette))
            .child(small(context_usage::NEW_CHAT, palette))
            .child(small(context_usage::NOT_QUOTA, palette).text_color(palette.ink.opacity(0.7)));
        body
    }

    pub(crate) fn context_observation(&self) -> serde_json::Value {
        let session = self.context_session();
        let entry = session
            .as_ref()
            .and_then(|s| self.context_use.entries.get(s));
        serde_json::json!({
            "enabled": self.ui_settings.context_meter,
            "composerMeter": self.composer_meter_wanted(),
            "inComposer": self.context_use.in_composer,
            "open": self.context_use.open,
            "chip": entry.and_then(|e| e.reading.as_ref()).map(Reading::chip),
            "amount": entry.and_then(|e| e.reading.as_ref()).map(Reading::amount),
            "source": entry.and_then(|e| e.reading.as_ref()).map(|r| r.source.label()),
            "split": entry.and_then(|e| e.reading.as_ref()).map(|r| r.split().len()),
            "olderSplit": entry.is_some_and(|e| e.turn_after_split),
            "loading": entry.is_some_and(|e| e.loading),
            "error": entry.and_then(|e| e.error.clone()),
        })
    }
}

fn small(text: impl Into<SharedString>, palette: Palette) -> Div {
    muted(text, palette).text_size(px(12.))
}

fn heading(text: &'static str, palette: Palette) -> Div {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.ink.opacity(0.85))
        .child(text)
}
