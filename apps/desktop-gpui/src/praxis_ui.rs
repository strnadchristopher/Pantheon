//! Praxis in the shell: the transcript's compact run widget (status line and a
//! pill per step, after Gimme's download rows) and the right sidebar view that
//! holds the full thinking and tool rows the transcript no longer lists.
use crate::{
    probe,
    shell_widgets::tooltip,
    theme::Palette,
    ui::{column, row},
    workspace::{Workspace, right_sidebar::RightTab},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::praxis::{self, Kind, Run, State};
use std::{cell::Cell, rc::Rc};

/// Right sidebar state for the Praxis view.
#[derive(Default)]
pub(crate) struct View {
    /// What the reader last asked for: (tile, message, a single step?). A
    /// step highlights that row; a run (its widget's status) shows its header.
    pub focus: Option<(u64, usize, bool)>,
    pub scroll: ScrollHandle,
    /// Scroll to the focused step on the next paint.
    pub reveal: Cell<bool>,
    /// The pill track's last laid-out width, for wrapping.
    pub width: Rc<Cell<f32>>,
}

const PILL_HEIGHT: f32 = 6.;
const PILL_SLOT: f32 = 14.;

fn pill_color(kind: Kind, state: State, palette: Palette) -> Hsla {
    match (state, kind) {
        (State::Failed, _) => palette.error,
        (_, Kind::Thinking) => palette.brand_ink,
        (State::Active, Kind::Tool) => palette.ink.opacity(0.8),
        (_, Kind::Tool) => palette.ink.opacity(0.5),
    }
}

fn breathing<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> AnyElement {
    if crate::shell_widgets::reduced_motion() {
        element.opacity(0.7).into_any_element()
    } else {
        element
            .with_animation(
                id,
                Animation::new(std::time::Duration::from_millis(1100)).repeat(),
                |el, t| el.opacity(0.35 + 0.65 * (0.5 + 0.5 * (t * std::f32::consts::TAU).cos())),
            )
            .into_any_element()
    }
}

fn step_tip(step: &praxis::Step) -> String {
    let name = match step.kind {
        Kind::Thinking => "Thinking".to_owned(),
        Kind::Tool => praxis::tool_label(&step.name),
    };
    match (step.state, step.seconds) {
        (State::Active, _) => format!("{name} · now"),
        (State::Failed, _) => format!("{name} · failed"),
        (_, Some(s)) if s >= 1. => format!(
            "{name} · {}",
            hermes_desktop_gpui::transcript::elapsed_label(s.round() as u64)
        ),
        _ => name,
    }
}

impl Workspace {
    /// Opens the Praxis view on message `at` of tile `key`: one step when
    /// `step`, else the run that starts there.
    pub(crate) fn open_praxis(
        &mut self,
        key: u64,
        at: usize,
        step: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key != self.active {
            self.select(key, window, cx);
        }
        self.right_sidebar.praxis.focus = Some((key, at, step));
        self.right_sidebar.praxis.reveal.set(true);
        self.open_right_sidebar(RightTab::Praxis, cx);
    }

    /// The transcript's stand-in for a run of thinking and tool use.
    pub(crate) fn praxis_widget(
        &self,
        key: u64,
        run: &Run,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anchor = run.anchor;
        let failures = praxis::failures(run);
        let dot = if run.live {
            palette.brand_ink
        } else if failures > 0 {
            palette.error
        } else {
            palette.online
        };
        let dot = div().size(px(7.)).flex_none().rounded_full().bg(dot);
        let dot = if run.live {
            breathing(("praxis-dot", anchor), dot)
        } else {
            dot.into_any_element()
        };
        let width = self.right_sidebar.praxis.width.clone();
        let per_line = praxis::pills_per_line(
            match width.get() {
                w if w > 0. => w,
                _ => 560.,
            },
            run.steps.len() + usize::from(run.live),
        )
        .max(1);
        // While live, a faint trailing slot says more is coming (so one
        // active step never reads as a full, finished bar).
        let ghost = run.live;
        let mut slots: Vec<AnyElement> = run
            .steps
            .iter()
            .map(|step| {
                let message = step.message;
                let color = pill_color(step.kind, step.state, palette);
                let pill = div().h(px(PILL_HEIGHT)).w_full().rounded_full().bg(color);
                let pill = if step.state == State::Active {
                    breathing(("praxis-pill-live", message), pill)
                } else {
                    pill.into_any_element()
                };
                div()
                    .id(SharedString::from(format!("praxis-pill-{key}-{message}")))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(PILL_SLOT))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(|slot| slot.opacity(0.72))
                    .children(probe::region(
                        &self.probe,
                        format!("praxis-pill/{message}"),
                        None,
                    ))
                    .child(pill)
                    .tooltip(tooltip(step_tip(step), palette))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.open_praxis(key, message, true, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        if ghost {
            slots.push(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(PILL_SLOT))
                    .flex()
                    .items_center()
                    .child(breathing(
                        ("praxis-ghost", anchor),
                        div()
                            .h(px(PILL_HEIGHT))
                            .w_full()
                            .rounded_full()
                            .bg(palette.ink.opacity(0.14)),
                    ))
                    .into_any_element(),
            );
        }
        let count = slots.len();
        let mut lines: Vec<AnyElement> = Vec::new();
        let mut slots = slots.into_iter();
        for line in 0..count.div_ceil(per_line) {
            let mut items: Vec<AnyElement> = slots.by_ref().take(per_line).collect();
            // Pad the last line so its pills keep the others' width.
            if line > 0 {
                while items.len() < per_line {
                    items.push(div().flex_1().into_any_element());
                }
            }
            lines.push(
                row()
                    .w_full()
                    .gap(px(praxis::PILL_GAP))
                    .children(items)
                    .into_any_element(),
            );
        }
        let status = praxis::status(run);
        let meta = praxis::meta(run);
        column()
            .id(SharedString::from(format!("praxis-widget-{key}-{anchor}")))
            .relative()
            .w_full()
            .my(px(4.))
            .px(px(14.))
            .pt(px(12.))
            .pb(px(10.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(palette.ink.opacity(0.04))
            .border_1()
            .border_color(palette.ink.opacity(0.06))
            .cursor_pointer()
            .hover(move |card| card.bg(palette.ink.opacity(0.065)))
            .children(probe::region(
                &self.probe,
                format!("praxis-widget/{anchor}"),
                None,
            ))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_praxis(key, anchor, false, window, cx);
            }))
            .child(
                row()
                    .id(SharedString::from(format!("praxis-status-{key}-{anchor}")))
                    .relative()
                    .w_full()
                    .gap(px(9.))
                    .children(probe::region(
                        &self.probe,
                        format!("praxis-status/{anchor}"),
                        None,
                    ))
                    .child(dot)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.ink)
                            .child(status),
                    )
                    .when(failures > 0, |line| {
                        line.child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(palette.error)
                                .child(format!("{failures} failed")),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .font_family("JetBrains Mono")
                            .text_size(px(11.5))
                            .text_color(palette.muted)
                            .child(meta),
                    )
                    .child(crate::icons::icon("chevron-right", palette.muted, 12.)),
            )
            .child(
                column()
                    .relative()
                    .w_full()
                    .gap(px(1.))
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                let w = f32::from(bounds.size.width);
                                if (width.get() - w).abs() > 0.5 {
                                    width.set(w);
                                    window.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .children(lines),
            )
            .into_any_element()
    }

    /// The right sidebar's Praxis view: every run in the active chat, with
    /// the full thinking and tool rows.
    pub(crate) fn right_praxis(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let tile = self.tile();
        let key = tile.key;
        let runs = praxis::runs(&tile.messages, tile.running);
        let view = &self.right_sidebar.praxis;
        if runs.is_empty() && tile.live_activity.processes.is_empty() {
            return column()
                .relative()
                .p(px(20.))
                .gap(px(6.))
                .children(probe::region(&self.probe, "praxis-view", None))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(palette.ink.opacity(0.86))
                        .child("Nothing here yet"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(palette.muted)
                        .child("Thinking and tool use for this chat gather here, out of the way of the conversation."),
                )
                .into_any_element();
        }
        let focus = view.focus.filter(|(k, _, _)| *k == key);
        let step_focus = focus.filter(|f| f.2).map(|f| f.1);
        let run_focus = focus.filter(|f| !f.2).map(|f| f.1);
        let presentation = crate::activity_rows::Presentation {
            probe: self.probe.clone(),
            highlighting: self.highlighting.clone(),
        };
        let mut children: Vec<AnyElement> = Vec::new();
        let mut target = None;
        // Commands the chat started in the background live here, with their
        // Stop and output, instead of loose above the composer.
        if !tile.live_activity.processes.is_empty() {
            children.push(
                column()
                    .flex_none()
                    .w_full()
                    .px(px(4.))
                    .pb(px(6.))
                    .children(tile.live_activity.processes.iter().enumerate().map(
                        |(index, process)| self.process_row(tile, index, process, palette, cx),
                    ))
                    .into_any_element(),
            );
        }
        for (number, run) in runs.iter().enumerate() {
            let prompt = tile.messages[..run.anchor]
                .iter()
                .rev()
                .find(|m| {
                    m.role == "user"
                        && m.display_kind.as_deref() != Some("hidden")
                        && !hermes_desktop_gpui::transcript::is_machine_notice(m)
                })
                .map(|m| m.text())
                .unwrap_or_default();
            if run_focus == Some(run.anchor) {
                target = Some(children.len());
            }
            let failures = praxis::failures(run);
            children.push(
                column()
                    .flex_none()
                    .w_full()
                    .px(px(8.))
                    .pt(px(if number == 0 { 4. } else { 18. }))
                    .pb(px(6.))
                    .gap(px(3.))
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                div()
                                    .size(px(6.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(if run.live {
                                        palette.brand_ink
                                    } else if failures > 0 {
                                        palette.error
                                    } else {
                                        palette.online
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.ink)
                                    .child(praxis::status(run)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family("JetBrains Mono")
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child(praxis::meta(run)),
                            ),
                    )
                    .when(!prompt.trim().is_empty(), |header| {
                        header.child(
                            div()
                                .pl(px(14.))
                                .line_clamp(1)
                                .text_ellipsis()
                                .text_size(px(12.))
                                .text_color(palette.muted)
                                .child(prompt.trim().replace('\n', " ")),
                        )
                    })
                    .into_any_element(),
            );
            for step in &run.steps {
                let focused = step_focus == Some(step.message);
                if focused {
                    target = Some(children.len());
                }
                let body = match step.kind {
                    Kind::Thinking => crate::activity_rows::render_thinking(
                        &tile.messages[step.message],
                        &format!("praxis-thinking-{key}-{}", step.message),
                        palette,
                        &presentation,
                        cx,
                    ),
                    Kind::Tool => crate::activity_rows::render_tool_step(
                        key,
                        &tile.messages,
                        step.message,
                        palette,
                        &presentation,
                        cx,
                    ),
                };
                children.push(
                    div()
                        .relative()
                        .flex_none()
                        .w_full()
                        .px(px(4.))
                        .rounded(px(8.))
                        .when(focused, |row| row.bg(palette.brand_ink.opacity(0.09)))
                        .children(probe::region(
                            &self.probe,
                            format!("praxis-step/{}", step.message),
                            None,
                        ))
                        .child(body)
                        .into_any_element(),
                );
            }
        }
        if let Some(target) = target.filter(|_| view.reveal.replace(false)) {
            view.scroll.scroll_to_item(target);
        }
        // The probe sits on a wrapper: a child of the scroll column would
        // shift `scroll_to_item`'s indices.
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .children(probe::region(&self.probe, "praxis-view", None))
            .child(
                column()
                    .id("praxis-view")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&view.scroll)
                    .px(px(8.))
                    .py(px(8.))
                    .children(children),
            )
            .into_any_element()
    }
}
