use super::{Operation, Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    model_catalog::{ModelChoice, ReadForkQuotas},
    model_routing::{self, eligible_seats, is_seat, pick_seat},
    optimistic_send::Phase,
};

impl Workspace {
    fn seats(&self, tile: &Tile) -> Vec<String> {
        let Some(choice) = tile.draft_model.as_ref().filter(|c| is_seat(&c.provider)) else {
            return vec![];
        };
        let Some(Ok(catalog)) = &self.models.catalog else {
            return vec![];
        };
        eligible_seats(catalog, &choice.model)
    }

    // Only a manually selected Claude model enters this path. Global Auto
    // remains entirely owned by the gateway.
    pub(super) fn begin_routing(&mut self, key: u64, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_ref(key) else {
            return true;
        };
        // A lost create reply must replay the same route for the same request ID.
        if tile.create_pending && tile.session.is_none() {
            return false;
        }
        if tile.routing {
            return true;
        }
        let Some(choice) = tile.draft_model.as_ref().filter(|c| is_seat(&c.provider)) else {
            return false;
        };
        if let Some(session) = &tile.session
            && !model_routing::seat_matches(
                choice,
                session.info.model.as_deref(),
                session.info.provider.as_deref(),
            )
        {
            self.route_failed(key, "Chat route changed · choose the model again", cx);
            return true;
        }
        if tile.session.is_none() && !self.model_choice_supported() {
            self.route_failed(key, "Gateway cannot select a subscription", cx);
            return true;
        }
        let seats = self.seats(tile);
        if seats.is_empty() || (tile.subscription_pinned && !seats.contains(&choice.provider)) {
            self.route_failed(key, "Subscription unavailable · select a model again", cx);
            return true;
        }
        if tile.subscription_pinned || (seats.len() == 1 && seats.contains(&choice.provider)) {
            return false;
        }
        self.tile_mut(key).unwrap().routing = true;
        if !self.call(Operation::RouteQuotas(key), ReadForkQuotas {}, cx) {
            self.route_failed(key, "Could not check subscriptions · retry", cx);
        }
        true
    }

    fn route_failed(&mut self, key: u64, reason: &str, cx: &mut Context<Self>) {
        if let Some(tile) = self.tile_mut(key) {
            tile.routing = false;
            tile.notice = Some(reason.into());
        }
        self.settle_composer_settings(key, false, cx);
    }

    pub(super) fn routed(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        let Some(tile) = self.tabs.iter().find(|t| t.key == key && t.routing) else {
            return;
        };
        let pending = match &tile.routing_outbox {
            Some(id) => tile.outbox.first().is_some_and(|e| &e.id == id),
            None => tile
                .optimistic
                .as_ref()
                .is_some_and(|s| s.phase == Phase::Preparing),
        };
        if !pending || tile.running || tile.refreshing {
            self.route_failed(key, "Chat changed while checking subscriptions · retry", cx);
            return;
        }
        let Some(Ok(catalog)) = &self.models.catalog else {
            self.route_failed(key, "Refresh models before retrying", cx);
            return;
        };
        let Some(mut choice) = tile.draft_model.clone() else {
            self.route_failed(key, "Model changed · retry", cx);
            return;
        };
        let seats = self.seats(tile);
        let Ok(quota) = reply.decode::<ReadForkQuotas>() else {
            self.route_failed(key, "Could not check subscriptions · retry", cx);
            return;
        };
        let effort = tile.draft_effort.or_else(|| {
            tile.session
                .as_ref()?
                .info
                .reasoning_effort
                .as_ref()
                .and_then(|s| serde_json::from_value(serde_json::json!(s)).ok())
        });
        let compatible: Vec<_> = seats
            .into_iter()
            .filter(|seat| {
                effort.is_none_or(|level| {
                    seat == &choice.provider
                        || model_routing::reasoning_efforts(catalog, &choice.model, Some(seat))
                            .is_some_and(|levels| levels.contains(&level))
                })
            })
            .collect();
        let Some(seat) = pick_seat(&compatible, &quota.accounts, Some(&choice.provider))
            .filter(|_| quota.enabled)
        else {
            self.route_failed(key, "No compatible subscription · select a model again", cx);
            return;
        };
        let switch = choice.provider != seat;
        let live = tile.session.is_some();
        self.models.quotas = quota.accounts;
        self.models.quota_failed = false;
        if switch {
            choice.provider = seat;
            if live {
                if !self.send_model_for(key, Some(choice), None, cx) {
                    self.route_failed(key, "Could not switch subscriptions · retry", cx);
                }
                return;
            }
            self.tile_mut(key).unwrap().draft_model = Some(choice);
        }
        self.settle_composer_settings(key, true, cx);
    }

    pub(crate) fn close_composer_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self
            .tabs
            .iter_mut()
            .find(|t| t.subscription_open || t.effort_focus.is_focused(window))
        else {
            return false;
        };
        tile.subscription_open = false;
        tile.draft.read(cx).focus.focus(window);
        cx.notify();
        true
    }

    fn select_subscription(
        &mut self,
        key: u64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active != key {
            return;
        }
        let Some(mut choice) = self.tile().draft_model.clone() else {
            return;
        };
        let seats = self.seats(self.tile());
        if index > 0 {
            let Some(provider) = seats.get(index - 1) else {
                return;
            };
            choice.provider = provider.clone();
        }
        if self.apply_model(Some(choice), index > 0, cx) {
            self.tile_mut(key).unwrap().subscription_open = false;
            self.focus_draft(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn subscription_trigger(
        &self,
        tile: &Tile,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let seats = self.seats(tile);
        let count = seats.len() + 1;
        if count < 3 {
            return None;
        }
        let key = tile.key;
        let bounds = tile.subscription_bounds.clone();
        let catalog = self.models.catalog.as_ref()?.as_ref().ok()?;
        let observed = self.probe.clone().filter(|_| tile.key == self.active);
        let provider = &tile.draft_model.as_ref()?.provider;
        let selected = if tile.subscription_pinned {
            seats.iter().position(|s| s == provider).map(|i| i + 1)
        } else {
            Some(0)
        };
        let label = if tile.subscription_pinned {
            model_routing::seat_name(catalog, provider)
        } else {
            "Auto".into()
        };
        let enabled = self.model_change_unavailable(tile).is_none();
        Some(
            button(("subscription", key), "", p)
                .relative()
                .h(px(32.))
                .px(px(4.))
                .gap(px(4.))
                .flex_none()
                .track_focus(&tile.subscription_focus)
                .tab_stop(enabled)
                .child(
                    canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .children(probe::region(
                    &observed,
                    "subscription",
                    Some(probe::Control {
                        role: "button",
                        name: label.clone(),
                        focus: tile.subscription_focus.clone(),
                        disabled: !enabled,
                    }),
                ))
                .child(crate::icons::icon("chart", p.muted, 13.))
                .child(
                    div()
                        .text_size(crate::theme::scaled(12.))
                        .max_w(px(82.))
                        .truncate()
                        .child(label),
                )
                .child(crate::icons::icon("chevron-down", p.muted, 11.))
                .when(!tile.subscription_pinned, |b| {
                    b.tooltip(crate::shell_widgets::tooltip(
                        model_routing::AUTO_SUBSCRIPTION_HINT,
                        p,
                    ))
                })
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |app, event, window, cx| {
                        app.activate_tile(key, cx);
                        if let Some(t) = app.tile_mut(key) {
                            if t.subscription_open && matches!(event, ClickEvent::Keyboard(_)) {
                                let index = t.subscription_index;
                                app.select_subscription(key, index, window, cx);
                                return;
                            }
                            t.subscription_open = !t.subscription_open;
                            t.subscription_index = selected.unwrap_or(0);
                            t.subscription_focus.focus(window);
                        }
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(
                        move |app, event: &KeyDownEvent, w, cx| {
                            let Some(t) = app.tile_mut(key) else { return };
                            if !t.subscription_open {
                                return;
                            }
                            match event.keystroke.key.as_str() {
                                "up" => {
                                    t.subscription_index =
                                        crate::ui::step_cursor(t.subscription_index, -1, count)
                                }
                                "down" => {
                                    t.subscription_index =
                                        crate::ui::step_cursor(t.subscription_index, 1, count)
                                }
                                "enter" | "space" => {
                                    let i = t.subscription_index;
                                    app.select_subscription(key, i, w, cx);
                                }
                                _ => return,
                            }
                            cx.stop_propagation();
                            cx.notify();
                        },
                    ))
                })
                .into_any_element(),
        )
    }

    pub(crate) fn subscription_menu(
        &self,
        tile: &Tile,
        p: Palette,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !tile.subscription_open {
            return None;
        }
        let seats = self.seats(tile);
        if seats.len() < 2 {
            return None;
        }
        let catalog = self.models.catalog.as_ref()?.as_ref().ok()?;
        let key = tile.key;
        let bounds = tile.subscription_bounds.clone();
        let rows = std::iter::once("Auto".to_owned())
            .chain(seats.iter().map(|s| model_routing::seat_name(catalog, s)));
        Some(
            column()
                .id(("seat-menu", key))
                .absolute()
                .bottom(px(if compact { 92. } else { 50. }))
                .right(px(16.))
                .w(px(190.))
                .occlude()
                .p(px(6.))
                .rounded(px(12.))
                .bg(p.elevated)
                .border_1()
                .border_color(p.hairline)
                .shadow_lg()
                .on_mouse_down_out(cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                    if !bounds.get().contains(&e.position)
                        && let Some(t) = app.tile_mut(key)
                    {
                        t.subscription_open = false;
                        cx.notify();
                    }
                }))
                .children(rows.enumerate().map(|(i, label)| {
                    button(("seat-choice", i), label, p)
                        .relative()
                        .w_full()
                        .children(probe::region(
                            &self.probe,
                            format!("subscription-{i}"),
                            None,
                        ))
                        .when(i == 0, |b| {
                            b.tooltip(crate::shell_widgets::tooltip(
                                model_routing::AUTO_SUBSCRIPTION_HINT,
                                p,
                            ))
                        })
                        .when(i == tile.subscription_index, |b| b.bg(p.selected))
                        .on_click(
                            cx.listener(move |app, _, w, cx| {
                                app.select_subscription(key, i, w, cx)
                            }),
                        )
                }))
                .into_any_element(),
        )
    }
}
