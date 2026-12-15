//! The Quota tab: each subscription account's 5h and weekly rings, as on
//! Archie's Waybar card, read from `fork.subscriptions`.
use super::quota_ring::{SIZE, ring};
use super::*;
use hermes_desktop_gpui::{
    model_catalog::{ForkQuotas, QuotaAccount, QuotaStatus, ReadForkQuotas},
    quota_view::{self, Gauge, Level},
};

/// Countdowns are minutes; repaint well inside one.
const TICK: Duration = Duration::from_secs(20);
const CELL: f32 = 120.;

#[derive(Default)]
pub(super) struct Quota {
    data: Option<ForkQuotas>,
    error: Option<String>,
    loading: bool,
    revision: u64,
    ticking: bool,
}

impl Quota {
    pub(super) fn disconnect(&mut self) {
        self.revision += 1;
        if self.loading {
            self.error = Some("Connection lost. Refresh to read quota again.".into());
        }
        self.loading = false;
    }
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0., |at| at.as_secs_f64())
}

fn showing(state: &State) -> bool {
    state.prefs.open && state.prefs.tab == RightTab::Quota
}

impl Workspace {
    /// Reads `fork.subscriptions` for the tab. `force` is opening the tab or Refresh;
    /// otherwise only a tab that has never loaded reads (restored on launch).
    pub(super) fn refresh_right_quota(&mut self, force: bool, cx: &mut Context<Self>) {
        if !showing(&self.right_sidebar) {
            return;
        }
        self.tick_right_quota(cx);
        let quota = &mut self.right_sidebar.quota;
        if quota.loading || (!force && (quota.data.is_some() || quota.error.is_some())) {
            return;
        }
        quota.revision += 1;
        quota.loading = true;
        quota.error = None;
        let pending = Pending {
            key: 0,
            revision: quota.revision,
            read: Read::Quota,
        };
        if !self.call(Operation::RightSidebar(pending), ReadForkQuotas {}, cx) {
            let quota = &mut self.right_sidebar.quota;
            quota.loading = false;
            quota.error = Some("Reconnect to read subscription quota.".into());
        }
        cx.notify();
    }

    pub(super) fn right_quota_response(
        &mut self,
        revision: u64,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let quota = &mut self.right_sidebar.quota;
        if quota.revision != revision {
            return;
        }
        quota.loading = false;
        match reply.decode::<ReadForkQuotas>() {
            Ok(data) => {
                quota.data = Some(data);
                quota.error = None;
            }
            Err(reason) => quota.error = Some(reason),
        }
        cx.notify();
    }

    /// Keeps "Resets in …" current while the tab is visible; stops when it is not.
    fn tick_right_quota(&mut self, cx: &mut Context<Self>) {
        if self.right_sidebar.quota.ticking {
            return;
        }
        self.right_sidebar.quota.ticking = true;
        cx.spawn(async |app, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let visible = app.update(cx, |app, cx| {
                    let visible = showing(&app.right_sidebar);
                    if visible {
                        cx.notify();
                    } else {
                        app.right_sidebar.quota.ticking = false;
                    }
                    visible
                });
                if !matches!(visible, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn right_quota(&self, palette: Palette) -> Stateful<Div> {
        let quota = &self.right_sidebar.quota;
        let now = now();
        let message = |text: String, key: &'static str| {
            muted(text, palette)
                .text_size(crate::theme::scaled(12.5))
                .p(px(8.))
                .children(probe::region(&self.probe, key, None))
        };
        let mut body = column()
            .id("rightbar-quota-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(12.))
            .gap(px(8.))
            .children(probe::region(&self.probe, "rightbar-quota-body", None));
        if let Some(error) = &quota.error {
            body = body.child(
                message(
                    format!("Quota unavailable: {error}. Use refresh to retry."),
                    "rightbar-quota-error",
                )
                .text_color(palette.error),
            );
        }
        match &quota.data {
            None if quota.loading => body.child(message(
                "Reading subscription quota…".into(),
                "rightbar-quota-loading",
            )),
            None => body,
            Some(data) if !data.enabled => body.child(message(
                "Subscription quota is not enabled on this gateway.".into(),
                "rightbar-quota-empty",
            )),
            Some(data) if data.accounts.is_empty() => body.child(message(
                "No subscription accounts reported.".into(),
                "rightbar-quota-empty",
            )),
            Some(data) => body.children(
                data.accounts
                    .iter()
                    .enumerate()
                    .map(|(index, account)| self.quota_card(index, account, now, palette)),
            ),
        }
    }

    fn quota_card(&self, index: usize, account: &QuotaAccount, now: f64, palette: Palette) -> Div {
        let cells = quota_view::gauges(account, now, quota_view::local_clock);
        column()
            .w_full()
            .px(px(14.))
            .pt(px(12.))
            .pb(px(12.))
            .gap(px(10.))
            .rounded(px(9.))
            .bg(palette.ink.opacity(0.025))
            .relative()
            .children(probe::region(
                &self.probe,
                format!("rightbar-quota-account-{index}"),
                None,
            ))
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(crate::theme::scaled(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(account.label.clone()),
            )
            .child(
                row()
                    .w_full()
                    .justify_around()
                    .children(cells.into_iter().map(|cell| match cell {
                        Some(gauge) => self.quota_cell(index, gauge, palette).into_any_element(),
                        None => div().w(px(CELL)).into_any_element(),
                    })),
            )
    }

    fn quota_cell(&self, index: usize, gauge: Gauge, palette: Palette) -> Div {
        let key = format!(
            "rightbar-quota-ring-{index}-{}",
            gauge.span.caption().to_lowercase()
        );
        let stale = gauge.status == QuotaStatus::Stale;
        let level = match gauge.level {
            Level::Normal => palette.brand_ink,
            Level::Warning => warning(palette),
            Level::Critical => palette.error,
        };
        let fill = if stale {
            palette.muted.opacity(0.45)
        } else {
            level
        };
        let track = palette.muted.opacity(if stale { 0.14 } else { 0.22 });
        let ink = match (gauge.status, gauge.level) {
            (QuotaStatus::Known, Level::Normal) => palette.ink,
            (QuotaStatus::Known, _) => level,
            _ => palette.muted,
        };
        column()
            .w(px(CELL))
            .items_center()
            .gap(px(5.))
            .child(
                muted(gauge.span.caption(), palette)
                    .text_size(crate::theme::scaled(12.))
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                div()
                    .id(SharedString::from(key.clone()))
                    .relative()
                    .size(px(SIZE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(probe::region(&self.probe, key, None))
                    .child(ring(gauge.fill, fill, track))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .child(gauge.value),
                    )
                    .tooltip(crate::shell_widgets::tooltip(gauge.tooltip, palette)),
            )
            .child(
                muted(gauge.note, palette)
                    .text_size(crate::theme::scaled(11.))
                    .h(px(15.))
                    .line_clamp(1),
            )
    }
}

/// Waybar's warning yellow, darkened enough to read on Light.
fn warning(palette: Palette) -> Hsla {
    rgb(if palette.dark { 0xffd479 } else { 0x9a6400 }).into()
}
