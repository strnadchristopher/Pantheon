//! The context ring in the message box, the optional status-bar chip, and the popup both open:
//! this chat's context use as a bar, then each subscription's 5h and weekly rings.
use super::{Operation, Workspace, quota_ring};
use crate::{
    probe,
    scrollbar::{Scrollbar, Scrolls},
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    context_usage::{ReadContext, Reading},
    gateway::Reply,
    quota_view::{self, Account, Gauge, Level},
    workspace_lifecycle::Boot,
};
use std::{collections::HashMap, time::Instant};

/// The popup's bar height, and the ring box: radius 23, stroke 4.5, a pixel to spare.
const BAR: f32 = 10.;
const RING: f32 = 52.;
/// Ink shares of the bar's and rings' track and calm fill.
const TRACK: f32 = 0.10;
const FILL: f32 = 0.80;

#[derive(Default)]
struct Entry {
    reading: Option<Reading>,
    loading: bool,
    failed: bool,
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

    pub(crate) fn disconnect(&mut self) {
        for entry in self.entries.values_mut() {
            entry.failed |= std::mem::take(&mut entry.loading);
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

    fn context_entry(&self) -> Option<&Entry> {
        self.context_use.entries.get(&self.context_session()?)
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

    fn read_context_use(&mut self, session: String, cx: &mut Context<Self>) {
        let entry = self.context_use.entries.entry(session.clone()).or_default();
        if entry.loading {
            return;
        }
        entry.requested = true;
        entry.loading = true;
        entry.failed = false;
        if !self.call(
            Operation::ContextUse(session.clone()),
            ReadContext {
                session_id: session.clone(),
            },
            cx,
        ) {
            let entry = self.context_use.entries.entry(session).or_default();
            entry.loading = false;
            entry.failed = true;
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
            Ok(breakdown) => entry.reading = Some(Reading::from_breakdown(breakdown)),
            Err(_) => entry.failed = true,
        }
        cx.notify();
    }

    /// A settled turn's own figures (`message.complete.usage`).
    pub(super) fn context_turn(&mut self, session: &str, turn: Reading) {
        self.context_use
            .entries
            .entry(session.to_owned())
            .or_default()
            .reading = Some(turn);
    }

    /// The popup's opener: the composer meter of tile `from`, or the status-bar chip.
    fn toggle_context_popup(&mut self, from: Option<u64>, cx: &mut Context<Self>) {
        self.context_use.open = self.context_use.toggle_opens(from);
        self.context_use.in_composer = from.filter(|_| self.context_use.open);
        if self.context_use.open {
            if let Some(session) = self.context_session() {
                self.read_context_use(session, cx);
            }
            self.read_fork_quotas(cx);
        }
        cx.notify();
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
        self.context_session()?;
        let reading = self.context_entry().and_then(|e| e.reading);
        let label = reading.map_or_else(|| "Context —".into(), |reading| reading.chip());
        let tight = reading
            .and_then(|r| r.percent())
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
                .tooltip(crate::shell_widgets::tooltip("Context and quota", palette))
                .on_click(cx.listener(|app, _, _, cx| app.toggle_context_popup(None, cx))),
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
        let key = tile.key;
        let reading = tile
            .session
            .as_ref()
            .and_then(|session| self.context_use.entries.get(&session.session_id))
            .and_then(|e| e.reading);
        let percent = reading.and_then(|r| r.percent());
        let tight = percent.is_some_and(|p| p >= 80);
        let label = reading.map_or_else(|| "Context and quota".into(), |reading| reading.chip());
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
        .child(div().relative().size(px(16.)).child(quota_ring::ring(
            percent.map(|p| p as f32 / 100.),
            if tight {
                palette.brand_ink
            } else {
                palette.muted
            },
            palette.ink.opacity(0.12),
            6.,
            2.,
        )))
        .when(key == self.active, |b| {
            b.children(probe::region(&self.probe, "composer-context", None))
        })
        .tooltip(crate::shell_widgets::tooltip(label, palette))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.activate_tile(key, cx);
            app.toggle_context_popup(Some(key), cx);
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

    /// The popup when the status-bar chip opened it.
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

    fn quota_accounts(&self) -> Vec<Account> {
        quota_view::accounts(&self.models.quotas, crate::status_stack_ui::epoch_seconds())
    }

    /// The popup's one line for a read that failed.
    fn context_error(&self) -> Option<&'static str> {
        match (
            self.context_entry().is_some_and(|e| e.failed),
            self.models.quota_failed,
        ) {
            (false, false) => None,
            (true, false) => Some("Context unavailable"),
            (false, true) => Some("Quota unavailable"),
            (true, true) => Some("Context and quota unavailable"),
        }
    }

    fn context_body(&self, palette: Palette, cx: &mut Context<Self>) -> Scrollbar {
        let reading = self.context_entry().and_then(|e| e.reading);
        let amount = reading.map_or_else(|| "—".into(), |reading| reading.amount());
        let accounts = self.quota_accounts();
        column()
            .id("context-popover")
            .occlude()
            .w(px(340.))
            .max_h(px(560.))
            .overflow_y_scroll()
            .p(px(16.))
            .gap(px(18.))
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
                column()
                    .flex_none()
                    .gap(px(10.))
                    .child(section("Context", amount, palette))
                    .child(self.context_bar(reading.and_then(|r| r.percent()), palette)),
            )
            .when(!accounts.is_empty(), |body| {
                body.child(section("Provider Usage", "% left".into(), palette))
                    .children(
                        accounts
                            .into_iter()
                            .enumerate()
                            .map(|(index, account)| self.quota_account(index, account, palette)),
                    )
            })
            .children(self.context_error().map(|error| {
                muted(error, palette)
                    .flex_none()
                    .text_size(px(12.))
                    .children(probe::region(&self.probe, "context-error", None))
            }))
            .scrollbar(palette)
    }

    /// How full the context window is. Unknown stays an empty track; like the composer's
    /// meter, 80% and over turns the accent.
    fn context_bar(&self, percent: Option<u64>, palette: Palette) -> Div {
        div()
            .relative()
            .w_full()
            .h(px(BAR))
            .rounded_full()
            .bg(palette.ink.opacity(TRACK))
            .children(probe::region(&self.probe, "context-bar", None))
            .children(percent.filter(|p| *p > 0).map(|percent| {
                div()
                    .h_full()
                    .min_w(px(BAR))
                    .w(relative(percent as f32 / 100.))
                    .rounded_full()
                    .bg(if percent >= 80 {
                        palette.brand_ink
                    } else {
                        palette.ink.opacity(FILL)
                    })
            }))
    }

    /// One subscription: its name, then the 5h and weekly rings in fixed columns.
    fn quota_account(&self, index: usize, account: Account, palette: Palette) -> Div {
        row()
            .flex_none()
            .w_full()
            .items_start()
            .child(
                row().flex_1().min_w_0().h(px(RING)).pr(px(8.)).child(
                    div()
                        .min_w_0()
                        .line_clamp(2)
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(account.label),
                ),
            )
            .children(
                account
                    .gauges
                    .into_iter()
                    .map(|gauge| self.quota_gauge(index, gauge, palette)),
            )
    }

    fn quota_gauge(&self, index: usize, gauge: Gauge, palette: Palette) -> Div {
        let (fill, ink) = match gauge.level {
            _ if gauge.stale || gauge.fill.is_none() => {
                (palette.muted.opacity(0.45), palette.muted)
            }
            Level::Normal => (palette.ink.opacity(FILL), palette.ink),
            Level::Warning => (palette.brand_ink, palette.brand_ink),
            Level::Critical => (palette.error, palette.error),
        };
        let key = format!("quota-ring-{index}-{}", gauge.caption.to_lowercase());
        column()
            .flex_none()
            .w(px(100.))
            .items_center()
            .child(
                row()
                    .relative()
                    .size(px(RING))
                    .justify_center()
                    .children(probe::region(&self.probe, key, None))
                    .child(quota_ring::ring(
                        gauge.fill,
                        fill,
                        palette.ink.opacity(TRACK),
                        23.,
                        4.5,
                    ))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(gauge.value),
                    ),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(gauge.caption),
            )
            .child(
                muted(gauge.note, palette)
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .h(px(15.))
                    .whitespace_nowrap(),
            )
    }

    pub(crate) fn context_observation(&self) -> serde_json::Value {
        let entry = self.context_entry();
        let reading = entry.and_then(|e| e.reading);
        serde_json::json!({
            "enabled": self.ui_settings.context_meter,
            "composerMeter": self.composer_meter_wanted(),
            "inComposer": self.context_use.in_composer,
            "open": self.context_use.open,
            "chip": reading.map(|r| r.chip()),
            "amount": reading.map(|r| r.amount()),
            "quota": self.quota_accounts().into_iter()
                .flat_map(|account| account.gauges.map(|gauge| {
                    [format!("{} · {}", account.label, gauge.caption), gauge.value, gauge.note]
                })).collect::<Vec<_>>(),
            "loading": entry.is_some_and(|e| e.loading),
            "error": self.context_error(),
        })
    }
}

/// A section's heading, with its figure or unit at the right.
fn section(label: &'static str, figure: String, palette: Palette) -> Div {
    row()
        .flex_none()
        .w_full()
        .justify_between()
        .text_size(px(13.))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
        .child(muted(figure, palette).text_size(px(12.)))
}
