use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::{Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::wire::{ActivityEvent, ActivityState};
use hermes_desktop_gpui::workspace_lifecycle::Boot;

pub(crate) fn activity_color(state: ActivityState, palette: Palette) -> Hsla {
    match state {
        ActivityState::Working => palette.online,
        ActivityState::WaitingOnBackground => palette.brand_ink,
        ActivityState::Idle => palette.muted,
        ActivityState::Stalled => palette.error,
    }
}

impl Workspace {
    pub(crate) fn activity_bar(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        if let Some((label, color)) = match self.boot {
            Boot::Offline => Some(("Disconnected", palette.error)),
            Boot::Reconnecting => Some(("Reconnecting", palette.brand_ink)),
            _ => None,
        } {
            return row()
                .px(px(8.))
                .py(px(4.))
                .child(muted(label, palette).text_color(color));
        }
        let sample = tile
            .session
            .as_ref()
            .and_then(|session| self.activity.get(&session.session_id));
        if sample.is_none() && !tile.running {
            return div();
        }
        let key = tile.key;
        // A turn this client is visibly running is never "Idle"; the activity
        // feed catches up on its next sample.
        let (state, label) = match sample {
            _ if tile.interrupting => (ActivityState::Working, "Stopping…".into()),
            Some((activity, observed))
                if !tile.running || activity.summary.state != ActivityState::Idle =>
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
            _ => (ActivityState::Working, "Working".into()),
        };
        row()
            .relative()
            .children(probe::region(&self.probe, "composer-activity-pill", None))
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
                    .child(label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.activity_open = (app.activity_open != Some(key)).then_some(key);
                        cx.notify();
                    })),
            )
    }

    pub(crate) fn activity_popover(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let sample = tile
            .session
            .as_ref()
            .and_then(|session| self.activity.get(&session.session_id));
        if sample.is_none() && !tile.running {
            return div();
        }
        let key = tile.key;
        let mut evidence = Vec::new();
        if let Some((activity, _)) = sample {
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
            evidence.push("No activity details yet".into());
        }

        div()
            .absolute()
            .bottom(px(32.))
            .left(px(8.))
            .right(px(8.))
            .flex()
            .justify_end()
            .children(probe::region(
                &self.probe,
                "composer-activity-popover",
                None,
            ))
            .child(
                column()
                    .id(("activity-evidence", key))
                    .occlude()
                    .w_full()
                    .max_w(px(360.))
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(palette.elevated)
                    .border_1()
                    .border_color(palette.line)
                    .child(
                        row().justify_between().child("Activity evidence").child(
                            button(("close-activity", key), "", palette)
                                .px_0()
                                .w(px(30.))
                                .justify_center()
                                .child(crate::icons::icon("close", palette.muted, 14.))
                                .tooltip(crate::shell_widgets::tooltip(
                                    "Close activity evidence",
                                    palette,
                                ))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.activity_open = None;
                                    cx.notify();
                                })),
                        ),
                    )
                    .children(evidence.into_iter().map(|line| muted(line, palette))),
            )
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
