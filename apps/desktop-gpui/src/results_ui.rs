//! The Daily recap page, reached from Artifacts: days, newest first, and what came of them (`daily_results.rs`).
use super::{Boot, Operation, Workspace, page_ui};
use crate::{
    pages::Page,
    probe,
    scrollbar::Scrolls,
    theme::{Palette, scaled},
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    daily_results::{Day, Outcome, ReadDays, Results},
    gateway::Reply,
};

/// Older days are read when less than this is left to scroll.
const NEAR_END: f32 = 600.;

#[derive(Default)]
pub(crate) struct ResultsPage {
    state: Results,
    scroll: ScrollHandle,
}

impl ResultsPage {
    pub(super) fn disconnect(&mut self) {
        self.state.disconnect();
    }
}

impl Workspace {
    pub(crate) fn results_loaded(&self) -> bool {
        self.results.state.loaded()
    }

    pub(super) fn open_results(&mut self, cx: &mut Context<Self>) {
        self.read_results(ReadDays { before: None }, cx);
    }

    fn read_results(&mut self, read: ReadDays, cx: &mut Context<Self>) {
        if self.results.state.begin(&read) {
            if !self.call(Operation::Results, read, cx) {
                self.results.state.finish(Err("offline".into()));
            }
            cx.notify();
        }
    }

    pub(super) fn results_response(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.results.state.finish(reply.decode::<ReadDays>());
        cx.notify();
    }

    /// While the page is open: read days still being written, and older ones near the end.
    pub(super) fn results_poll(&mut self, cx: &mut Context<Self>) {
        if self.visible_page() != Some(Page::Results) || self.results.state.failed {
            return;
        }
        if let Some(read) = self.results.state.stale() {
            self.read_results(read, cx);
        }
        self.read_older_results(cx);
    }

    fn read_older_results(&mut self, cx: &mut Context<Self>) {
        let scroll = &self.results.scroll;
        if !self.results.state.failed
            && scroll.max_offset().height + scroll.offset().y < px(NEAR_END)
            && let Some(read) = self.results.state.older()
        {
            self.read_results(read, cx);
        }
    }

    pub(super) fn results_panel(
        &self,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &self.results.state;
        let grid = page_ui::columns(width, 2);
        let mut index = 0;
        let days = state
            .days()
            .map(|day| self.results_day(day, grid, &mut index, palette, cx))
            .collect::<Vec<_>>();
        let empty = days.is_empty();
        let retry = |cx: &mut Context<Self>| {
            self.hub_button(
                "results-retry",
                "Try again",
                self.boot == Boot::Ready,
                palette,
                |app, _, cx| app.open_results(cx),
                cx,
            )
            .into_any_element()
        };
        let body = column().gap(px(40.)).when(state.failed && !empty, |body| {
            body.child(page_ui::notice(
                "Could not load newer days.",
                Some(retry(cx)),
                palette,
            ))
        });
        let body = if !empty {
            body.children(days)
                // Older days are on their way: the page goes on.
                .when(state.settling(), |body| {
                    body.child(page_ui::skeleton(grid, palette))
                })
        } else if state.failed {
            body.child(page_ui::blank(
                "Could not load the recap",
                None,
                Some(retry(cx)),
                palette,
            ))
        } else if state.settling() {
            body.child(page_ui::skeleton(grid, palette))
        } else {
            body.child(page_ui::blank(
                "Nothing to recap yet",
                Some("Work finished in your chats shows up here, day by day."),
                None,
                palette,
            ))
        };
        column()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(page_ui::page_header(
                row()
                    .child(page_ui::page_title("Daily recap"))
                    .child(self.hub_button(
                        "results-artifacts",
                        "Artifacts",
                        true,
                        palette,
                        |app, window, cx| {
                            app.show(super::Overlay::Page(Page::Artifacts), window, cx)
                        },
                        cx,
                    )),
            ))
            .child(
                page_ui::page_scroll("results-page-scroll", body)
                    .on_scroll_wheel(cx.listener(|app, _, _, cx| app.read_older_results(cx)))
                    .scrollbar_on(&self.results.scroll, palette)
                    .on_moved({
                        let app = cx.weak_entity();
                        move |_, cx| {
                            let _ = app.update(cx, |app, cx| app.read_older_results(cx));
                        }
                    }),
            )
    }

    /// A day: its name, what it amounted to, then a card for each project.
    fn results_day(
        &self,
        day: &Day,
        grid: u16,
        index: &mut usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let projects = day
            .projects
            .iter()
            .map(|project| {
                page_ui::card(palette)
                    .px(px(8.))
                    .gap(px(4.))
                    .child(page_ui::small(project.name.clone(), palette).px(px(8.)))
                    .children(project.results.iter().map(|result| {
                        *index += 1;
                        self.result_row(result, *index - 1, palette, cx)
                    }))
            })
            .collect::<Vec<_>>();
        column()
            .min_w_0()
            .gap(px(page_ui::GAP))
            .child(
                column()
                    .gap(px(4.))
                    .child(page_ui::group_title(day.label.clone()))
                    .when(!day.summary.is_empty(), |head| {
                        head.child(
                            div()
                                .max_w(px(720.))
                                .text_size(scaled(14.))
                                .text_color(palette.ink.opacity(0.85))
                                .child(day.summary.clone()),
                        )
                    }),
            )
            // One project takes the row; an odd card out would leave a hole beside it.
            .child(page_ui::grid(
                grid.min(projects.len().max(1) as u16),
                projects,
            ))
    }

    fn result_row(
        &self,
        result: &Outcome,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (session, title) = (result.session_id.clone(), result.title.clone());
        button(("result-row", index), "", palette)
            .relative()
            .w_full()
            .h_auto()
            .items_start()
            .p(px(8.))
            .gap(px(16.))
            .rounded(px(8.))
            .children(probe::region(
                &self.probe,
                format!("result-row-{index}"),
                Some(probe::Control {
                    role: "button",
                    name: title.clone(),
                    focus: self.focus.clone(),
                    disabled: false,
                }),
            ))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(crate::agent_avatar_ui::beside(
                        result.agent_name.as_deref(),
                        16.,
                        page_ui::card_title(
                            &hermes_desktop_gpui::wire::thread_label(
                                result.agent_name.as_deref(),
                                &title,
                            ),
                            FontWeight::MEDIUM,
                        ),
                    ))
                    .when(!result.outcome.is_empty(), |content| {
                        content.child(
                            muted(page_ui::brief(&result.outcome, 160), palette)
                                .text_size(scaled(13.)),
                        )
                    }),
            )
            .children(
                result
                    .pr
                    .map(|pr| page_ui::small(format!("#{pr}"), palette).flex_none()),
            )
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_stored(session.clone(), title.clone(), window, cx);
            }))
    }
}
