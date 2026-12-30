//! The card a dispatched task's notice paints in the delegating conversation: its status, the
//! task's name, a one-line recap, then its actions. The full report stays in the task's session.
use crate::{
    icons, probe,
    shell_widgets::tooltip,
    theme::Palette,
    ui::{button, column, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::transcript::{TaskNotice, TaskState};

/// Wide enough for a task name on one line, narrow enough to read as a notice, not a reply.
const CARD_MAX_WIDTH: f32 = 460.;

fn tone(state: TaskState, palette: Palette) -> (&'static str, Hsla) {
    match state {
        TaskState::Completed => ("circle-check", palette.online),
        TaskState::Started => ("pending", palette.muted),
        TaskState::Blocked => ("bell", palette.brand_ink),
        TaskState::Attention | TaskState::NotStarted => ("circle-cross", palette.error),
        TaskState::Unconfirmed => ("stop", palette.error),
        TaskState::Finished => ("circle", palette.muted),
    }
}

/// A Project Manager note names a thread, not a subagent: its status in the board's words.
fn thread_status(state: TaskState) -> &'static str {
    match state {
        TaskState::Started => "Working",
        TaskState::Blocked => "Needs your input",
        TaskState::Completed => "Finished",
        other => other.status(),
    }
}

impl Workspace {
    /// A dispatched task's notice. In a Project Manager conversation (`manager`) it is a thread
    /// note: a thread's question is its body, and the whole card opens the thread in the pane.
    pub(crate) fn task_notice_card(
        &self,
        msg_ix: usize,
        task: TaskNotice,
        manager: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon, color) = tone(task.state, palette);
        let key = format!("{}/{}", phase_key(task.state), task.session);
        let question = task.question.clone().filter(|_| manager);
        let detail = task
            .recap
            .clone()
            .or_else(|| task.state.fallback().map(str::to_owned))
            .filter(|_| question.is_none());
        let session = task.session.clone();
        let title = task.title.clone();
        let card = task.card.clone();
        let opens = move |app: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if manager {
                app.open_thread_note(session.clone(), card.clone(), title.clone(), window, cx);
            } else {
                // In Oracle's view the subagent opens in its pane; elsewhere, as a chat.
                let from = app.home_name().to_owned();
                app.open_oracle_thread(session.clone(), title.clone(), from, window, cx);
            }
        };
        let open_click = opens.clone();
        let open = button(
            SharedString::from(format!("task-notice-open-{msg_ix}")),
            if manager {
                "Open thread"
            } else {
                "Open subagent"
            },
            palette,
        )
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .text_size(crate::theme::scaled(13.))
        .text_color(palette.ink)
        .children(probe::region(
            &self.probe,
            format!("task-notice-open/{key}"),
            None,
        ))
        .on_click(cx.listener(move |app, _, window, cx| {
            cx.stop_propagation();
            open_click(app, window, cx);
        }));
        // "PR #86 opened" only when the gateway saw the task create it; an older notice's link is
        // just "PR #86".
        let pr = task.pr.clone().map(|pr| {
            let url = pr.url.clone();
            let label = if pr.opened {
                format!("PR #{} opened", pr.number)
            } else {
                format!("PR #{}", pr.number)
            };
            row()
                .id(SharedString::from(format!("task-notice-pr-{msg_ix}")))
                .flex_none()
                .h(px(26.))
                .gap(px(5.))
                .cursor_pointer()
                .text_size(crate::theme::scaled(13.))
                .text_color(palette.brand_ink)
                .hover(|style| style.underline())
                .child(icons::icon("branch", palette.brand_ink, 13.))
                .child(label)
                .tooltip(tooltip(pr.url.clone(), palette))
                .children(probe::region(
                    &self.probe,
                    format!("task-notice-pr/{key}"),
                    None,
                ))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url)
                })
        });
        let asks = question.is_some();
        column()
            .id(SharedString::from(format!("task-notice-{msg_ix}")))
            .w_full()
            .max_w(px(CARD_MAX_WIDTH))
            .min_w_0()
            .px(px(14.))
            .pt(px(11.))
            .pb(px(8.))
            .gap(px(3.))
            .rounded(px(10.))
            .border_1()
            .border_color(if asks {
                palette.brand_ink.opacity(0.4)
            } else {
                palette.line
            })
            .bg(palette.elevated)
            .when(manager, |card| {
                let opens = opens.clone();
                card.w(px(self.boards.pm.note_width(CARD_MAX_WIDTH)))
                    .cursor_pointer()
                    .hover(move |style| style.border_color(palette.ink.opacity(0.24)))
                    .on_click(cx.listener(move |app, _, window, cx| opens(app, window, cx)))
                    .children(probe::region(&self.probe, format!("pm-note/{key}"), None))
            })
            .children(probe::region(
                &self.probe,
                format!("task-notice/{key}"),
                None,
            ))
            .child(
                row()
                    .gap(px(6.))
                    .text_size(crate::theme::scaled(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(icons::icon(icon, color, 13.))
                    .child(if manager {
                        thread_status(task.state)
                    } else {
                        task.state.status()
                    }),
            )
            .child(crate::agent_avatar_ui::beside(
                task.agent.as_deref(),
                18.,
                div()
                    .w_full()
                    .min_w_0()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(crate::theme::scaled(15.))
                    .line_height(crate::theme::scaled(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.ink)
                    .child(hermes_desktop_gpui::wire::thread_label(
                        task.agent.as_deref(),
                        &task.title,
                    )),
            ))
            // The recap: one short sentence (gateway/session_home_dispatch.py `recap`), full width
            // so it wraps on a narrow card. GPUI text sized as a flex item beside a link collapses,
            // so the PR link sits with the actions instead of trailing the recap.
            .when_some(detail, |card, detail| {
                card.child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .line_clamp(2)
                        .text_ellipsis()
                        .text_size(crate::theme::scaled(13.))
                        .line_height(crate::theme::scaled(18.))
                        .text_color(palette.muted)
                        .child(detail)
                        .children(probe::region(
                            &self.probe,
                            format!("task-notice-recap/{key}"),
                            None,
                        )),
                )
            })
            // What the thread asks the person, in full: the Project Manager forwards a reply.
            .when_some(question, |card, question| {
                card.child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .pt(px(2.))
                        .line_clamp(6)
                        .text_ellipsis()
                        .text_size(crate::theme::scaled(14.))
                        .line_height(crate::theme::scaled(20.))
                        .text_color(palette.ink.opacity(0.92))
                        .children(probe::region(
                            &self.probe,
                            format!("pm-note-question/{key}"),
                            None,
                        ))
                        .child(question),
                )
            })
            .child(
                row()
                    .pt(px(5.))
                    .ml(px(-8.))
                    .gap(px(6.))
                    .flex_wrap()
                    .child(open)
                    .children(pr)
                    .when(asks, |actions| {
                        actions.child(
                            div()
                                .relative()
                                .ml_auto()
                                .text_size(crate::theme::scaled(12.))
                                .text_color(palette.muted)
                                .children(probe::region(
                                    &self.probe,
                                    format!("pm-note-hint/{key}"),
                                    None,
                                ))
                                .child("Reply here or open the thread"),
                        )
                    }),
            )
            .into_any_element()
    }
}

fn phase_key(state: TaskState) -> &'static str {
    match state {
        TaskState::Started => "started",
        TaskState::Blocked => "blocked",
        _ => "finished",
    }
}
