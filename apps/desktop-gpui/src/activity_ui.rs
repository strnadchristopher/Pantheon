use crate::{
    probe,
    scrollbar::Scrolls,
    subagents_ui::subagent_list_height,
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::{Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::wire::{ActivityEvent, ActivityState};
use hermes_desktop_gpui::workspace_lifecycle::Boot;

#[derive(Clone, Copy)]
pub(crate) struct ActivityPanel {
    pub tile: u64,
    evidence: bool,
    /// Opened from the transcript's working row, so it stays by that row, above
    /// the textbox; the tracker's own panel hangs below its pill.
    from_row: bool,
}

/// The tracker's row at the top of a chat's message area.
const TRACKER_ROW: f32 = 32.;

impl ActivityPanel {
    pub(crate) fn evidence(tile: u64) -> Self {
        Self {
            tile,
            evidence: true,
            from_row: true,
        }
    }
}

pub(crate) fn activity_color(state: ActivityState, palette: Palette) -> Hsla {
    match state {
        ActivityState::Working => palette.online,
        ActivityState::WaitingOnBackground => palette.brand_ink,
        ActivityState::Idle => palette.muted,
        ActivityState::Stalled => palette.error,
    }
}

impl Workspace {
    /// The tracker at the top right of a chat's message area. The row keeps its
    /// height while the tracker is away, so it never covers or moves a message.
    pub(crate) fn activity_row(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        row()
            .flex_none()
            .w_full()
            .h(px(TRACKER_ROW))
            .px(px(8.))
            .justify_end()
            .child(self.activity_bar(tile, palette, cx))
    }

    fn activity_bar(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        if let Some(label) = self.connection_notice() {
            let probe = self.probe.clone().filter(|_| tile.key == self.active);
            return row()
                .relative()
                .h(px(24.))
                .px(px(8.))
                .gap(px(8.))
                .child(muted(label, palette).text_size(crate::theme::scaled(12.)))
                .when(self.outage_is_long(), |notice| {
                    notice.child(
                        button(("reconnect", tile.key), "Reconnect now", palette)
                            .h(px(24.))
                            .text_size(crate::theme::scaled(12.))
                            .on_click(cx.listener(|app, _, _, cx| app.connect(cx))),
                    )
                })
                .children(probe.map(|probe| {
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, _, _| {
                            probe.record(
                                "connection-status".into(),
                                bounds,
                                None,
                                Some(serde_json::json!({"label": label})),
                            )
                        },
                    )
                    .absolute()
                    .inset_0()
                }));
        }
        let running = self.turn_shown(tile);
        let sample = tile
            .shown_session()
            .and_then(|session| self.activity.get(&session.session_id));
        let children = self.subagent_count(tile);
        if sample.is_none() && !running && children == 0 && tile.live_activity.processes.is_empty()
        {
            return div();
        }
        // Oracle's chat has its own working row; the pill keeps to what runs behind it.
        if running
            && !tile.interrupting
            && children == 0
            && tile.live_activity.processes.is_empty()
            && self.is_home(tile)
        {
            return div();
        }
        let key = tile.key;
        // A turn this client is visibly running is never "Idle"; the activity
        // feed catches up on its next sample.
        let (state, label) = match sample {
            _ if tile.interrupting => (ActivityState::Working, "Stopping…".into()),
            Some((activity, observed))
                if !running || activity.summary.state != ActivityState::Idle =>
            {
                let mut label = activity.summary.label();
                if let Some(age) = activity.seconds_since_activity {
                    label.push_str(&format!(
                        " · last activity {}",
                        activity_age(age + observed.elapsed().as_secs_f64())
                    ));
                }
                (activity.summary.state, label)
            }
            _ if running => (ActivityState::Working, "Working".into()),
            _ if children > 0 => (
                ActivityState::WaitingOnBackground,
                "Waiting on background".into(),
            ),
            _ => (ActivityState::Idle, "Idle".into()),
        };
        let count_label = (children > 0).then(|| {
            format!(
                "{children} active subagent{}",
                if children == 1 { "" } else { "s" }
            )
        });
        let count_probe = count_label
            .clone()
            .zip(self.probe.clone())
            .map(|(label, probe)| {
                canvas(
                    |_, _, _| (),
                    move |bounds, _, _, _| {
                        probe.record(
                            format!("activity-subagent-count/{key}"),
                            bounds,
                            None,
                            Some(serde_json::json!({"label": label})),
                        )
                    },
                )
                .absolute()
                .inset_0()
            });
        let label_probe = self.probe.clone().map(|probe| {
            let label = label.clone();
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(
                        format!("session-activity/{key}"),
                        bounds,
                        None,
                        Some(serde_json::json!({"label": label})),
                    )
                },
            )
            .absolute()
            .inset_0()
        });
        row()
            .relative()
            .min_w_0()
            .max_w_full()
            .when(tile.key == self.active, |view| {
                view.children(probe::region(&self.probe, "composer-activity-pill", None))
            })
            .child({
                let bottom = tile.activity_bottom.clone();
                canvas(
                    move |bounds, _, _| bottom.set(bounds.bottom()),
                    |_, _, _, _| (),
                )
                .absolute()
                .inset_0()
            })
            .children(label_probe)
            .child(
                button(("session-activity", key), "", palette)
                    .gap(px(6.))
                    .h(px(24.))
                    .rounded_full()
                    .bg(palette.elevated)
                    .text_size(crate::theme::scaled(12.))
                    .child(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(activity_color(state, palette)),
                    )
                    .min_w_0()
                    .child(div().min_w_0().truncate().child(label))
                    .when_some(count_label, |pill, count| {
                        pill.child(
                            div()
                                .relative()
                                .flex_none()
                                .text_color(palette.brand_ink)
                                .children(count_probe)
                                .child(format!("· {count}")),
                        )
                    })
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.focus.focus(window);
                        app.activity_open = Some(ActivityPanel {
                            tile: key,
                            evidence: children == 0,
                            from_row: false,
                        });
                        app.refresh_status_stack(key, cx);
                        cx.notify();
                    })),
            )
    }

    pub(crate) fn activity_popover(
        &self,
        tile: &Tile,
        panel: ActivityPanel,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let sample = tile
            .shown_session()
            .and_then(|session| self.activity.get(&session.session_id));
        let key = tile.key;
        // In Oracle's chat this is where the turn's tool calls are, newest first.
        let home = self.is_home(tile);
        let active = self.turn_shown(tile);
        let calls = tile.steps.listed(tile.generation, active);
        let steps: Vec<AnyElement> = if home && panel.evidence {
            (0..calls.len())
                .rev()
                .filter_map(|index| hermes_desktop_gpui::praxis::step_at(calls, index, active))
                .map(|step| self.tool_line(key, &step, calls, palette, cx))
                .collect()
        } else {
            Vec::new()
        };
        let unfolded = home
            && (0..calls.len()).any(|index| {
                crate::activity_rows::expanded(
                    &crate::activity_rows::tool_details_id(key, calls, index),
                    cx,
                )
            });
        let mut evidence = Vec::new();
        if let Some((activity, _)) = sample.filter(|_| !home) {
            if !activity.summary.reason.is_empty() {
                evidence.push(activity.summary.reason.clone());
            }
            for (kind, event) in [
                ("Model", &activity.last_model_call),
                ("Tool", &activity.last_tool_call),
            ] {
                if let Some(event) = event {
                    evidence.push(format!(
                        "{kind} · {} · {}",
                        event.name,
                        local_time(event.at)
                    ));
                }
            }
            for event in &activity.background {
                evidence.extend(event_lines(event));
            }
            for event in activity
                .events
                .iter()
                .rev()
                .filter(|event| {
                    matches!(
                        event.kind.as_str(),
                        "call_stalled" | "false_continuation" | "workspace"
                    )
                })
                .take(8)
            {
                evidence.extend(event_lines(event));
            }
        }
        if evidence.is_empty() {
            if home && steps.is_empty() {
                evidence.push("No tool calls yet".into());
            } else if !home {
                evidence.push("No activity details yet".into());
            }
        }

        let children = self.subagent_count(tile);
        let has_children = children > 0;
        let height = if panel.evidence && unfolded {
            384.
        } else if panel.evidence {
            (72. + 31. * steps.len() as f32
                + 36. * tile.live_activity.processes.len() as f32
                + 23. * evidence.len() as f32)
                .clamp(140., 384.)
        } else {
            // Controls row, then 56 px cards with 7 px gaps; no panel padding.
            subagent_list_height(children)
        };
        let switch = (!panel.evidence || has_children).then(|| {
            button(
                ("switch-activity", key),
                if panel.evidence {
                    "Subagents"
                } else {
                    "Evidence"
                },
                palette,
            )
            .text_size(px(12.))
            .children(probe::region(&self.probe, "activity-switch", None))
            .on_click(cx.listener(move |app, _, window, cx| {
                // The other view replaces this button; keep Escape reachable.
                app.focus.focus(window);
                app.activity_open = Some(ActivityPanel {
                    tile: key,
                    evidence: !panel.evidence,
                    from_row: panel.from_row,
                });
                cx.notify();
            }))
        });
        let close = button(("close-activity", key), "", palette)
            .px_0()
            .w(px(28.))
            .justify_center()
            .child(crate::icons::icon("close", palette.muted, 14.))
            .tooltip(crate::shell_widgets::tooltip(
                "Close session activity",
                palette,
            ))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.close_activity_panel(key, window, cx);
            }));
        let reduced_motion = crate::shell_widgets::reduced_motion();
        let content = if panel.evidence {
            column()
                .id(("activity-panel", key))
                .relative()
                .occlude()
                .w_full()
                .max_w(px(380.))
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .rounded(px(18.))
                .bg(palette.elevated)
                .border_1()
                .border_color(palette.line)
                .children(probe::region(
                    &self.probe,
                    "composer-activity-popover",
                    None,
                ))
                .child(
                    row()
                        .flex_none()
                        .min_w_0()
                        .gap(px(4.))
                        .px(px(12.))
                        .h(px(44.))
                        .border_b_1()
                        .border_color(palette.hairline)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if home {
                                    "Tool calls"
                                } else {
                                    "Activity evidence"
                                }),
                        )
                        .children(switch)
                        .child(close),
                )
                .child(
                    column()
                        .id(("activity-scroll", 1usize))
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap(px(7.))
                        .px(px(10.))
                        .py(px(10.))
                        .children(probe::region(&self.probe, "activity-scroll", None))
                        .children(tile.live_activity.processes.iter().enumerate().map(
                            |(index, process)| {
                                self.process_row(tile, process, index > 0, palette, cx)
                            },
                        ))
                        .children(steps)
                        .children(evidence.into_iter().map(|line| muted(line, palette)))
                        .scrollbar(palette),
                )
                .into_any_element()
        } else {
            self.subagent_list(
                tile,
                palette,
                height,
                has_children,
                reduced_motion,
                switch,
                close,
                cx,
            )
        };
        let input_top = tile.composer_top.clone();
        let pill_bottom = tile.activity_bottom.clone();
        let from_row = panel.from_row;
        let subagents = !panel.evidence;
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id(("activity-dismiss", key))
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.close_activity_panel(key, window, cx);
                    })),
            )
            .child(
                canvas(
                    move |pane, window, cx| {
                        // The input and the pill are prepainted first, so this follows
                        // their actual layout even during composer growth and in
                        // independently sized panes.
                        let bottom = input_top.get() - px(8.);
                        let pill = pill_bottom.get();
                        let top = if !from_row && pill > pane.top() && pill < bottom {
                            pill + px(8.)
                        } else {
                            pane.top() + px(8.)
                        };
                        let height = px(height).min(bottom - top);
                        let width = px(380.).min(pane.size.width - px(16.));
                        if height <= px(0.) || width <= px(0.) {
                            return None;
                        }
                        // Evidence is a card that slides in whole; subagents slide in
                        // card by card.
                        let content = if reduced_motion || subagents {
                            content
                        } else {
                            div()
                                .size_full()
                                .child(content)
                                .with_animation(
                                    ("activity-panel-enter", key),
                                    Animation::new(std::time::Duration::from_millis(220))
                                        .with_easing(ease_out_quint()),
                                    |panel, t| panel.relative().left(px(380. * (1. - t))),
                                )
                                .into_any_element()
                        };
                        let mut frame = row()
                            .w(width)
                            .h(height)
                            .overflow_hidden()
                            .child(content)
                            .into_any_element();
                        frame.prepaint_as_root(
                            point(
                                pane.right() - px(8.) - width,
                                if from_row { bottom - height } else { top },
                            ),
                            size(
                                AvailableSpace::Definite(width),
                                AvailableSpace::Definite(height),
                            ),
                            window,
                            cx,
                        );
                        Some(frame)
                    },
                    |_, content, window, cx| {
                        if let Some(mut content) = content {
                            content.paint(window, cx);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    fn close_activity_panel(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.activity_open = None;
        if let Some(tile) = self.tile_ref(key) {
            tile.draft.read(cx).focus.focus(window);
        }
        cx.notify();
    }
}

fn local_time(at: f64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(at, |value| value.as_secs_f64());
    activity_age(now - at)
}

fn activity_age(seconds: f64) -> String {
    let minutes = seconds as u64 / 60;
    let (count, unit) = match minutes {
        0 => return "just now".into(),
        1..=59 => (minutes, "minute"),
        60..=1_439 => (minutes / 60, "hour"),
        _ => (minutes / 1_440, "day"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

fn event_lines(event: &ActivityEvent) -> Vec<String> {
    let mut lines = vec![format!("{} · {}", event.name, local_time(event.at))];
    if !event.detail.is_empty() {
        lines.push(event.detail.clone());
    }
    if let Some(at) = event.last_output_at {
        lines.push(format!("Last output · {}", local_time(at)));
    }
    if let Some(cpu) = event.cpu_seconds_delta {
        lines.push(format!("CPU delta · {cpu:.2}s"));
    }
    if let Some(bytes) = event.bytes_written {
        lines.push(format!("Bytes written · {bytes}"));
    }
    if !event.files_changed.is_empty() {
        lines.push(format!(
            "Files changed · {}",
            event.files_changed.join(", ")
        ));
    }
    if !event.commits.is_empty() {
        lines.push(format!("Commits · {}", event.commits.join(", ")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::activity_age;

    #[test]
    fn activity_age_uses_one_whole_unit_and_stops_at_days() {
        for (seconds, expected) in [
            (-1.0, "just now"),
            (59.9, "just now"),
            (60.0, "1 minute ago"),
            (3_599.9, "59 minutes ago"),
            (3_600.0, "1 hour ago"),
            (54_345.0, "15 hours ago"),
            (86_399.0, "23 hours ago"),
            (86_400.0, "1 day ago"),
            (1_296_123.0, "15 days ago"),
        ] {
            assert_eq!(activity_age(seconds), expected, "{seconds}");
        }
    }
}
