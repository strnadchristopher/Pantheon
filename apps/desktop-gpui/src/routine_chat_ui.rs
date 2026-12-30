//! The chat on a job's page: the ordinary chat surface, beside the details or in their place.
use super::{Workspace, board_ui::secondary, page_ui};
use crate::{
    probe,
    scrollbar::Scrolls,
    shell_widgets::segmented,
    theme::{Palette, scaled},
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::routines::{Routine, State};

/// The page width from which the details and the chat fit side by side.
const BESIDE: f32 = 860.;
const CHAT_MIN: f32 = 400.;
const CHAT_MAX: f32 = 640.;

/// The chat's width beside the details; `None` when only one of them fits.
pub(super) fn beside(width: f32) -> Option<f32> {
    (width >= BESIDE).then(|| (width * 0.46).clamp(CHAT_MIN, CHAT_MAX))
}

impl Workspace {
    pub(super) fn job_page(
        &self,
        job: &Routine,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = column().flex_1().min_h_0().min_w_0();
        let chat = beside(width);
        self.job_chat
            .drawn
            .set(chat.is_some() || self.job_chat.in_front);
        let details = |width: f32, cx: &mut Context<Self>| {
            page_ui::page_scroll(
                "routine-detail-scroll",
                column()
                    .gap(px(page_ui::GAP))
                    .children(self.routine_status(palette, cx))
                    .child(self.routine_detail(job, width, palette, cx)),
            )
            .scrollbar(palette)
        };
        if !self.job_chat_supported(job.source) {
            return page
                .child(self.routine_detail_header(job, palette, cx))
                .child(details(width, cx));
        }
        if let Some(chat) = chat {
            return page
                .flex_row()
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(self.routine_detail_header(job, palette, cx))
                        .child(details(width - chat, cx)),
                )
                .child(
                    self.job_chat_stage(job, palette, cx)
                        .flex_none()
                        .w(px(chat))
                        .border_l_1()
                        .border_color(palette.line),
                );
        }
        let app = cx.entity();
        let in_front = self.job_chat.in_front;
        let switch = segmented(
            "job-page-view",
            &[(false, "Details"), (true, "Chat")],
            in_front,
            palette,
            |label| {
                probe::region(
                    &self.probe,
                    if label == "Chat" {
                        "job-view-chat"
                    } else {
                        "job-view-details"
                    },
                    None,
                )
            },
            move |chat, window, cx| {
                app.update(cx, |app, cx| {
                    app.job_chat.in_front = chat;
                    if chat && app.job_chat_key().is_some() {
                        app.focus_draft(window, cx);
                    } else {
                        app.overlay_focus.focus(window);
                    }
                    cx.notify();
                });
            },
        );
        page.child(self.routine_detail_header(job, palette, cx))
            .child(
                row()
                    .flex_none()
                    .px(px(24.))
                    .pb(px(12.))
                    .child(switch.w(px(220.))),
            )
            .child(if in_front {
                self.job_chat_stage(job, palette, cx)
                    .flex_1()
                    .into_any_element()
            } else {
                details(width, cx).into_any_element()
            })
    }

    fn job_chat_stage(
        &self,
        job: &Routine,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tile = self.job_chat_key().and_then(|key| self.tile_ref(key));
        let fresh = tile
            .is_some_and(|tile| !tile.refreshing && tile.session.is_some() && !tile.has_thread());
        column()
            .id("job-chat")
            .relative()
            .min_w_0()
            .min_h_0()
            .children(probe::region(&self.probe, "job-chat", None))
            .child(match tile {
                Some(tile) => self
                    .chat_surface(tile, palette, None, false, cx)
                    .into_any_element(),
                None => self.job_chat_waiting(job, palette, cx),
            })
            .when(fresh, |stage| {
                stage.child(self.job_chat_intro(job, palette, cx))
            })
    }

    /// A chat with nothing said yet offers a few ways to start; each only fills the composer.
    fn job_chat_intro(&self, job: &Routine, palette: Palette, cx: &mut Context<Self>) -> Div {
        let first = if job.state == State::Error {
            "Find out why the last run failed and fix it."
        } else {
            "Explain what this job does and how its last runs went."
        };
        let starts = [
            first,
            "Improve this job's instructions.",
            "Change when this job runs.",
        ];
        column()
            .absolute()
            .top(px(72.))
            .left_0()
            .right_0()
            .px(px(32.))
            .items_center()
            .gap(px(8.))
            .children(probe::region(&self.probe, "job-chat-intro", None))
            .child(
                div()
                    .mb(px(8.))
                    .text_size(scaled(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .child("Work on this job"),
            )
            .children(starts.into_iter().enumerate().map(|(index, text)| {
                secondary(("job-chat-start", index), text, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("job-chat-start{index}"),
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.suggest_job_chat(text, window, cx);
                    }))
            }))
    }

    /// Before the conversation is there: opening it, or why it could not be opened.
    fn job_chat_waiting(
        &self,
        job: &Routine,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let center = column()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(32.))
            .gap(px(10.));
        match self.job_chat.error(&job.id) {
            Some(why) => center
                .children(probe::region(&self.probe, "job-chat-error", None))
                .child(
                    div()
                        .text_size(scaled(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .child("This job's chat couldn't open"),
                )
                .child(muted(why.to_owned(), palette).text_size(scaled(13.)))
                .child(
                    secondary("job-chat-retry", "Try again", palette)
                        .children(probe::region(&self.probe, "job-chat-retry", None))
                        .on_click(cx.listener(|app, _, _, cx| app.retry_job_chat(cx))),
                ),
            None => center.child(muted("Opening chat…", palette).text_size(scaled(13.))),
        }
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::beside;

    #[test]
    fn the_chat_sits_beside_the_details_only_where_both_are_readable() {
        assert_eq!(beside(859.), None);
        assert_eq!(beside(860.), Some(400.));
        assert_eq!(beside(1000.), Some(460.));
        assert_eq!(beside(2000.), Some(640.));
    }
}
