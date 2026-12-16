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

impl Workspace {
    pub(crate) fn task_notice_card(
        &self,
        msg_ix: usize,
        task: TaskNotice,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (icon, color) = tone(task.state, palette);
        let key = format!("{}/{}", phase_key(task.state), task.session);
        let detail = task
            .recap
            .clone()
            .or_else(|| task.state.fallback().map(str::to_owned));
        let session = task.session.clone();
        let title = task.title.clone();
        let open = button(
            SharedString::from(format!("task-notice-open-{msg_ix}")),
            "Open Thrall",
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
            app.open_stored(session.clone(), title.clone(), window, cx);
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
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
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
            .border_color(palette.line)
            .bg(palette.elevated)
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
                    .child(task.state.status()),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(crate::theme::scaled(15.))
                    .line_height(crate::theme::scaled(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.ink)
                    .child(task.title),
            )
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
            .child(
                row()
                    .pt(px(5.))
                    .ml(px(-8.))
                    .gap(px(6.))
                    .flex_wrap()
                    .child(open)
                    .children(pr),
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
