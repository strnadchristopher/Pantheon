//! Session-owned effort selection, optimistic writes and pointer interaction.
use super::{Boot, Operation, Tile, Workspace};
use crate::{probe, theme::Palette, ui::row};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{gateway::Reply, wire::*};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};
pub(super) fn effort_label(effort: Effort) -> &'static str {
    match effort {
        Effort::Auto => "Auto",
        Effort::None => "Off",
        Effort::Minimal => "Minimal",
        Effort::Low => "Low",
        Effort::Medium => "Medium",
        Effort::High => "High",
        Effort::Xhigh => "Extra high",
        Effort::Max => "Max",
    }
}

impl Workspace {
    fn can_edit_effort(&self, tile: &Tile) -> bool {
        self.boot == Boot::Ready
            && !tile.create_pending
            && !tile.routing
            && !tile.running
            && !tile.refreshing
            && tile.model_confirm.is_none()
            && tile.model_rollback.is_none()
            && tile.submission.pending().is_none()
            && !tile
                .optimistic
                .as_ref()
                .is_some_and(|send| send.in_flight())
            && match &tile.session {
                Some(snapshot) => snapshot.revision.is_some(),
                None => {
                    tile.stored.is_none()
                        && self
                            .runtime
                            .as_ref()
                            .is_some_and(|runtime| runtime.session_create.allows("reasoning"))
                }
            }
    }

    pub(super) fn choose_effort(&mut self, key: u64, effort: Effort, cx: &mut Context<Self>) {
        let Some(tile) = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .filter(|tile| self.can_edit_effort(tile))
        else {
            return;
        };
        if !self.supported_efforts(tile).contains(&effort) {
            return;
        }
        if let Some(tile) = self.tile_mut(key) {
            tile.draft_effort = Some(effort);
            tile.notice = None;
        }
        self.save_effort(key, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    fn save_effort(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
            return;
        };
        if tile.editing_effort {
            return;
        }
        let (Some(snapshot), Some(effort)) = (&tile.session, tile.draft_effort) else {
            return;
        };
        let Some(revision) = snapshot.revision else {
            return;
        };
        let session = snapshot.session_id.clone();
        let generation = tile.generation;
        let sent = self.call(
            Operation::WriteEffort {
                tile: key,
                session: session.clone(),
            },
            SetReasoning {
                session_id: session,
                request_id: uuid::Uuid::new_v4().to_string(),
                operation: ReasoningKey::Reasoning,
                expected_revision: revision,
                expected_generation: generation,
                payload: ReasoningChange { effort },
            },
            cx,
        );
        if let Some(tile) = self.tile_mut(key) {
            tile.editing_effort = sent;
            tile.effort_requested = sent.then_some(effort);
            if !sent {
                tile.draft_effort = None;
                tile.notice = Some("Effort could not be saved · try again".into());
            }
        }
    }

    pub(super) fn effort_written(
        &mut self,
        key: u64,
        session: &str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key).filter(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|snapshot| snapshot.session_id == session)
        }) else {
            return;
        };
        tile.editing_effort = false;
        let requested = tile.effort_requested.take();
        let saved = match reply.decode::<SetReasoning>() {
            Ok(receipt)
                if receipt.session_id == session
                    && receipt.execution_generation >= tile.generation =>
            {
                if let Some(snapshot) = &mut tile.session {
                    snapshot.revision = Some(receipt.revision);
                    snapshot.info.reasoning_effort = Some(
                        serde_json::to_value(receipt.effort)
                            .unwrap()
                            .as_str()
                            .unwrap()
                            .to_owned(),
                    );
                }
                tile.generation = receipt.execution_generation;
                if tile.draft_effort == requested {
                    tile.draft_effort = None;
                }
                self.save_effort(key, cx);
                true
            }
            _ => {
                tile.draft_effort = None;
                tile.notice = Some("Effort was not saved · choose a level to retry".into());
                false
            }
        };
        self.settle_composer_settings(key, saved, cx);
        self.schedule_save(cx);
        cx.notify();
    }
    pub fn shown_effort(&self, tile: &Tile) -> Option<Effort> {
        tile.draft_effort
            .or_else(|| {
                tile.session
                    .as_ref()
                    .and_then(|snapshot| snapshot.info.reasoning_effort.as_ref())
                    .and_then(|value| {
                        serde_json::from_value(serde_json::Value::String(value.clone())).ok()
                    })
            })
            .or(self.chrome.default_effort)
    }

    pub(super) fn supported_efforts(&self, tile: &Tile) -> Vec<Effort> {
        let Some(Ok(catalog)) = &self.models.catalog else {
            return vec![];
        };
        let (model, provider) = if let Some(choice) = &tile.draft_model {
            (Some(choice.model.as_str()), Some(choice.provider.as_str()))
        } else if let Some(session) = &tile.session {
            (
                session.info.model.as_deref(),
                session.info.provider.as_deref(),
            )
        } else {
            let model = catalog
                .model
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(self.landing_model.as_deref());
            (model, catalog.provider.as_deref().filter(|s| !s.is_empty()))
        };
        model
            .and_then(|m| {
                hermes_desktop_gpui::model_routing::reasoning_efforts(catalog, m, provider)
            })
            .unwrap_or_default()
    }

    pub fn effort_chip(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let levels = self.supported_efforts(tile);
        if levels.is_empty() {
            return None;
        }
        let effort = self.shown_effort(tile).filter(|v| levels.contains(v));
        let current = levels
            .iter()
            .position(|level| Some(*level) == effort)
            .unwrap_or(0);
        let target = current as f32 / levels.len().saturating_sub(1).max(1) as f32;
        let dragging = tile.effort_drag;
        let shown = dragging.map(|p| levels[stop(p, levels.len())]).or(effort);
        let label = shown.map(effort_label).unwrap_or("—");
        let key = tile.key;
        let enabled = self.can_edit_effort(tile);
        let bounds = tile.effort_bounds.clone();
        let observed = self.probe.clone().filter(|_| tile.key == self.active);
        let pointer_bounds = bounds.clone();
        let move_bounds = bounds.clone();
        let keyboard = levels.clone();
        let released = levels.clone();
        let released_out = levels.clone();
        Some(
            row()
                .id(("effort-slider", key))
                .relative()
                .h(px(32.))
                .min_w(px(102.))
                .max_w(px(170.))
                .w(px(170.))
                .rounded(px(6.))
                .focus(move |s| s.bg(palette.brand_ink.opacity(0.07)))
                .track_focus(&tile.effort_focus)
                .tab_stop(enabled)
                .children(probe::region(
                    &observed,
                    "composer-effort",
                    Some(probe::Control {
                        role: "slider",
                        name: format!("Thinking effort: {}", label),
                        focus: tile.effort_focus.clone(),
                        disabled: !enabled,
                    }),
                ))
                .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                    let next = match event.keystroke.key.as_str() {
                        "left" | "down" => current.saturating_sub(1),
                        "right" | "up" => (current + 1).min(keyboard.len() - 1),
                        "home" => 0,
                        "end" => keyboard.len() - 1,
                        "escape" | "enter" => {
                            app.close_composer_menu(window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        _ => return,
                    };
                    app.choose_effort(key, keyboard[next], cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .id(("effort-track-hit", key))
                        .relative()
                        .h(px(32.))
                        .flex_1()
                        .min_w(px(36.))
                        .cursor_pointer()
                        .opacity(if enabled { 1. } else { 0.4 })
                        .children(probe::region(&observed, "composer-effort-track", None))
                        .tooltip(move |_, cx| {
                            crate::composer_ui::hint(
                                "Drag to choose effort · Arrow keys · Home / End",
                                palette,
                                cx,
                            )
                        })
                        .child(EffortTrack {
                            key,
                            target: dragging.unwrap_or(target),
                            dragging: dragging.is_some(),
                            stops: levels.len(),
                            bounds,
                            palette,
                        })
                        .when(enabled, |track| {
                            track
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                                        app.activate_tile(key, cx);
                                        if let Some(tile) = app.tile_mut(key) {
                                            tile.effort_focus.focus(window);
                                            tile.effort_pressed = Some(pointer_position(
                                                event.position.x,
                                                pointer_bounds.get(),
                                            ));
                                        }
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_mouse_move(cx.listener(
                                    move |app, event: &MouseMoveEvent, _, cx| {
                                        if let Some(tile) = app.tile_mut(key)
                                            && tile.effort_pressed.is_some()
                                        {
                                            tile.effort_drag = Some(pointer_position(
                                                event.position.x,
                                                move_bounds.get(),
                                            ));
                                            cx.notify();
                                        }
                                    },
                                ))
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |app, _, _, cx| {
                                        app.release_effort(key, &released, cx)
                                    }),
                                )
                                .on_mouse_up_out(
                                    MouseButton::Left,
                                    cx.listener(move |app, _, _, cx| {
                                        app.release_effort(key, &released_out, cx)
                                    }),
                                )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(66.))
                        .whitespace_nowrap()
                        .text_size(px(12.))
                        .text_color(palette.ink)
                        .child(label),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn drag_effort(&mut self, x: Pixels, cx: &mut Context<Self>) {
        for tile in &mut self.tabs {
            if let Some(pressed) = tile.effort_pressed {
                let pointer = pointer_position(x, tile.effort_bounds.get());
                if tile.effort_drag.is_some() || (pointer - pressed).abs() > 0.01 {
                    tile.effort_drag = Some(pointer);
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn release_effort(&mut self, key: u64, levels: &[Effort], cx: &mut Context<Self>) {
        if let Some(position) = self.tile_mut(key).and_then(|tile| {
            let pressed = tile.effort_pressed.take();
            tile.effort_drag.take().or(pressed)
        }) {
            self.choose_effort(key, levels[stop(position, levels.len())], cx);
        }
    }
}

fn stop(position: f32, count: usize) -> usize {
    (position.clamp(0., 1.) * count.saturating_sub(1) as f32).round() as usize
}
fn pointer_position(x: Pixels, bounds: Bounds<Pixels>) -> f32 {
    (f32::from(x - bounds.left() - px(14.)) / f32::from((bounds.size.width - px(28.)).max(px(1.))))
        .clamp(0., 1.)
}

#[derive(IntoElement)]
struct EffortTrack {
    key: u64,
    target: f32,
    dragging: bool,
    stops: usize,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    palette: Palette,
}
struct Motion {
    from: f32,
    target: f32,
    at: Instant,
}
impl RenderOnce for EffortTrack {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let motion = window.use_keyed_state(("effort-motion", self.key), cx, |_, _| Motion {
            from: self.target,
            target: self.target,
            at: Instant::now() - Duration::from_secs(1),
        });
        let (position, moving) = motion.update(cx, |motion, _| {
            let position = motion.position();
            if motion.target != self.target {
                motion.from = position;
                motion.target = self.target;
                motion.at = Instant::now();
            }
            if self.dragging {
                motion.from = self.target;
            }
            (
                if self.dragging || crate::shell_widgets::reduced_motion() {
                    self.target
                } else {
                    motion.position()
                },
                !self.dragging && motion.at.elapsed() < Duration::from_millis(180),
            )
        });
        if moving && !crate::shell_widgets::reduced_motion() {
            window.request_animation_frame();
        }
        let bounds = self.bounds;
        let palette = self.palette;
        let fill = palette.brand_ink;
        let stops = self.stops;
        div()
            .relative()
            .size_full()
            .child(
                canvas(move |rect, _, _| bounds.set(rect), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(14.))
                    .right(px(14.))
                    .top(px(15.))
                    .h(px(2.))
                    .rounded_full()
                    .bg(palette.ink.opacity(0.15))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .h_full()
                            .w(relative(position))
                            .rounded_full()
                            .bg(fill.opacity(0.82)),
                    )
                    .children((0..stops).map(|i| {
                        let at = i as f32 / stops.saturating_sub(1).max(1) as f32;
                        div()
                            .absolute()
                            .left(relative(at))
                            .ml(px(-2.))
                            .top(px(-1.))
                            .size(px(4.))
                            .rounded_full()
                            .bg(if at <= position { fill } else { palette.muted })
                    }))
                    .children(
                        [(18., 0.09), (12., 0.28), (10., 0.85), (8., 1.)]
                            .into_iter()
                            .map(|(d, a)| {
                                div()
                                    .absolute()
                                    .left(relative(position))
                                    .ml(px(-d / 2.))
                                    .top(px(1. - d / 2.))
                                    .size(px(d))
                                    .rounded_full()
                                    .bg(if d == 8. {
                                        gpui::white()
                                    } else {
                                        fill.opacity(a)
                                    })
                            }),
                    ),
            )
    }
}
impl Motion {
    fn position(&self) -> f32 {
        let t = (self.at.elapsed().as_secs_f32() / 0.18).min(1.);
        self.from + (self.target - self.from) * (1. - (1. - t).powi(3))
    }
}

#[cfg(test)]
mod tests {
    use super::{Motion, pointer_position, stop};
    use gpui::{Bounds, point, px, size};
    use std::time::{Duration, Instant};
    #[test]
    fn effort_stops_snap_and_clamp_to_model_support() {
        assert_eq!(stop(-1., 4), 0);
        assert_eq!(stop(0.49, 4), 1);
        assert_eq!(stop(0.51, 4), 2);
        assert_eq!(stop(2., 4), 3);
        assert_eq!(stop(0.9, 1), 0);
    }
    #[test]
    fn effort_pointer_has_comfortable_thumb_inset() {
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(180.), px(32.)));
        assert_eq!(pointer_position(px(24.), bounds), 0.);
        assert_eq!(pointer_position(px(100.), bounds), 0.5);
        assert_eq!(pointer_position(px(176.), bounds), 1.);
    }
    #[test]
    fn effort_animation_eases_and_reaches_new_stop() {
        let motion = Motion {
            from: 0.,
            target: 1.,
            at: Instant::now() - Duration::from_millis(90),
        };
        assert!((0.85..0.95).contains(&motion.position()));
        let motion = Motion {
            at: Instant::now() - Duration::from_millis(200),
            ..motion
        };
        assert_eq!(motion.position(), 1.);
    }
}
