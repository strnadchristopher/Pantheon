//! A turn's activity in the shell: the composer's top-border progress meter
//! and the transcript's one quiet line per tool call, whose click unfolds the
//! call's details right under it.
use crate::{
    probe,
    shell_widgets::tooltip,
    theme::Palette,
    ui::{column, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::praxis::{self, State};

fn step_arrival<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> AnyElement {
    if crate::shell_widgets::reduced_motion() {
        element.opacity(0.7).into_any_element()
    } else {
        element
            .with_animation(
                id,
                Animation::new(std::time::Duration::from_millis(240)),
                |el, t| el.opacity(0.45 + 0.55 * t),
            )
            .into_any_element()
    }
}

/// The live turn's meter, drawn over the composer's top border: an estimate
/// fills from the left (never to the end while live); without one, a soft
/// segment settles in the center. A waiting tool must not drive the frame clock.
pub(crate) fn progress_meter(
    key: u64,
    progress: praxis::Progress,
    palette: Palette,
    probe: &Option<probe::Probe>,
) -> AnyElement {
    let track = div()
        .absolute()
        .top(px(-1.))
        .left_0()
        .right_0()
        .h(px(2.))
        .overflow_hidden()
        .bg(palette.brand_ink.opacity(0.10))
        .children(probe::region(probe, "turn-progress", None));
    match progress {
        praxis::Progress::Complete => div().into_any_element(),
        praxis::Progress::Estimate(fraction) => track
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(relative(fraction.clamp(0., praxis::LIVE_CEILING)))
                    .children(probe::region(probe, "turn-progress-estimate", None))
                    .rounded_r(px(1.))
                    .bg(palette.brand_ink.opacity(0.9)),
            )
            .into_any_element(),
        praxis::Progress::Unknown if crate::shell_widgets::reduced_motion() => track
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(0.36))
                    .w(relative(0.28))
                    .h_full()
                    .bg(palette.brand_ink.opacity(0.45)),
            )
            .into_any_element(),
        praxis::Progress::Unknown => {
            let ink = palette.brand_ink;
            track
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .w(relative(0.28))
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(ink.opacity(0.), 0.),
                            linear_color_stop(ink.opacity(0.85), 1.),
                        ))
                        .with_animation(
                            ("turn-sweep", key as usize),
                            Animation::new(std::time::Duration::from_millis(360))
                                .with_easing(ease_in_out),
                            |bar, t| bar.left(relative(-0.28 + 0.64 * t)),
                        ),
                )
                .into_any_element()
        }
    }
}

impl Workspace {
    /// A message's thinking row, open per the Expand thinking setting unless
    /// the reader flipped it.
    pub(crate) fn thinking_row(
        &self,
        key: u64,
        msg_ix: usize,
        message: &hermes_desktop_gpui::wire::Message,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let presentation = crate::activity_rows::Presentation {
            probe: self.probe.clone().filter(|_| key == self.active),
            highlighting: self.highlighting.clone(),
        };
        crate::activity_rows::render_thinking(
            message,
            &format!("{}{key}-{msg_ix}", crate::activity_rows::THINKING_PREFIX),
            self.ui_settings.expand_thinking,
            palette,
            &presentation,
            cx,
        )
    }

    /// Turns "Expand thinking" on or off: every thinking row follows at once.
    pub(crate) fn set_expand_thinking(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ui_settings.expand_thinking = on;
        crate::activity_rows::clear_thinking_flips(cx);
        for tile in &mut self.tabs {
            tile.reset_activity_list();
        }
        self.save_ui_settings(cx);
        cx.notify();
    }

    /// One tool call in the transcript: a quiet, readable line in public
    /// words ("Read the Home directory"), never the raw command. A click
    /// unfolds the call's details (its arguments and output) under the line;
    /// a second click folds them.
    pub(crate) fn tool_line(
        &self,
        key: u64,
        step: &praxis::Step,
        messages: &[hermes_desktop_gpui::wire::Message],
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let message = step.message;
        let active = step.state == State::Active;
        let failed = step.state == State::Failed;
        let details_id = crate::activity_rows::tool_details_id(key, messages, message);
        let open = crate::activity_rows::is_open(&details_id, cx);
        let glyph = div().size(px(5.)).rounded_full().bg(if failed {
            palette.error
        } else if active {
            palette.brand_ink
        } else {
            palette.muted.opacity(0.7)
        });
        let glyph = if active {
            step_arrival(("tool-line-dot", message), glyph)
        } else {
            glyph.into_any_element()
        };
        let seconds = step
            .seconds
            .filter(|s| *s >= 1. && !active)
            .map(|s| hermes_desktop_gpui::transcript::elapsed_label(s.round() as u64));
        let text = if active {
            format!("{}…", step.line())
        } else {
            step.line()
        };
        let observed = self.probe.clone().map(|probe| {
            let body = text.clone();
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(
                        format!("tool-line/{message}"),
                        bounds,
                        None,
                        Some(serde_json::json!({"summary": body, "open": open})),
                    )
                },
            )
            .absolute()
            .inset_0()
        });
        let presentation = crate::activity_rows::Presentation {
            probe: self.probe.clone(),
            highlighting: self.highlighting.clone(),
        };
        let details =
            crate::activity_rows::tool_details(key, messages, message, palette, &presentation, cx);
        let ink = if failed { palette.error } else { palette.muted };
        let line = row()
            .id(SharedString::from(format!("tool-line-{key}-{message}")))
            .group("tool-line")
            .relative()
            .w_full()
            .min_h(px(24.))
            .gap(px(8.))
            .px(px(2.))
            .rounded(px(6.))
            .cursor_pointer()
            .children(observed)
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::scaled(13.))
                    .line_height(crate::theme::scaled(20.))
                    .text_color(ink)
                    .when(!failed, |text| {
                        text.group_hover("tool-line", |s| s.text_color(palette.ink.opacity(0.82)))
                    })
                    .child(text),
            )
            .children(seconds.map(|label| {
                div()
                    .flex_none()
                    .font_family("JetBrains Mono")
                    .text_size(crate::theme::scaled(11.))
                    .text_color(palette.muted.opacity(0.8))
                    .child(label)
            }))
            .child(
                div()
                    .flex_none()
                    .when(!open, |chevron| {
                        chevron.opacity(0.).group_hover("tool-line", |s| s.opacity(1.))
                    })
                    .child(crate::activity_rows::disclosure(open, palette)),
            )
            .tooltip(tooltip(
                if open { "Hide details" } else { "Show details" },
                palette,
            ))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.toggle_transcript_row(details_id.clone(), cx);
            }));
        column()
            .w_full()
            .min_w_0()
            .child(line)
            .children(details)
            .into_any_element()
    }

    /// The live turn's progress for the composer's top-border meter, from
    /// send until the turn ends; `None` once it has.
    pub(crate) fn turn_progress(&self, tile: &crate::workspace::Tile) -> Option<praxis::Progress> {
        let failed_send = tile.optimistic.as_ref().is_some_and(|send| {
            matches!(
                send.phase,
                hermes_desktop_gpui::optimistic_send::Phase::Failed { .. }
            )
        });
        if !tile.running && (failed_send || !tile.has_pending_submission()) {
            return None;
        }
        let todos = &tile.live_activity.todos;
        let done = todos
            .iter()
            .filter(|todo| {
                matches!(
                    todo.status.as_str(),
                    "completed" | "done" | "cancelled" | "canceled" | "skipped"
                )
            })
            .count();
        Some(praxis::progress(true, done, todos.len()))
    }
}
