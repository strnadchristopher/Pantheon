//! The Results page: days, newest first, and what came of them (`daily_results.rs`).
use super::{Operation, Workspace};
use crate::{
    icons,
    pages::Page,
    probe,
    theme::{Palette, scaled},
    ui::{button, column, muted},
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
    pub(crate) fn results_navigation(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        button("sidebar-results", "", palette)
            .relative()
            .h(px(32.))
            .gap(px(12.))
            .px(px(12.))
            .children(probe::region(&self.probe, "sidebar-results", None))
            .child(icons::icon("circle-check", palette.muted, 16.))
            .child(div().flex_1().child("Results"))
            .when(self.visible_page() == Some(Page::Results), |row| {
                row.bg(palette.selected)
            })
            .on_click(cx.listener(|app, _, window, cx| {
                app.show(super::Overlay::Page(Page::Results), window, cx);
            }))
    }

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

    pub(super) fn results_panel(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.results.state;
        let mut index = 0;
        let days = state
            .days()
            .map(|day| self.results_day(day, &mut index, palette, cx))
            .collect::<Vec<_>>();
        let note = if state.failed {
            Some("Could not load results.")
        } else if !days.is_empty() {
            None
        } else if state.settling() {
            Some("Loading results…")
        } else {
            Some("No results yet")
        };
        column().flex_1().min_h_0().min_w_0().items_center().child(
            column()
                .id("results-page-scroll")
                .w_full()
                .max_w(px(640.))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.results.scroll)
                .on_scroll_wheel(cx.listener(|app, _, _, cx| app.read_older_results(cx)))
                .px(px(16.))
                .pb(px(16.))
                .gap(px(32.))
                .child(
                    div()
                        .flex_none()
                        .text_size(scaled(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Results"),
                )
                .children(days)
                .children(note.map(|note| muted(note, palette).text_size(scaled(12.)))),
        )
    }

    fn results_day(
        &self,
        day: &Day,
        index: &mut usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut body = column().flex_none().min_w_0().gap(px(12.)).child(
            column()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(scaled(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(day.label.clone()),
                )
                .when(!day.summary.is_empty(), |head| {
                    head.child(div().text_size(scaled(14.)).child(day.summary.clone()))
                }),
        );
        for project in &day.projects {
            let mut group = column().gap(px(2.)).child(
                muted(project.name.clone(), palette)
                    .text_size(scaled(12.))
                    .pb(px(4.)),
            );
            for result in &project.results {
                group = group.child(self.result_row(result, *index, palette, cx));
                *index += 1;
            }
            body = body.child(group);
        }
        body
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
            .py(px(8.))
            .px(px(8.))
            .gap(px(8.))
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
                    .child(
                        div()
                            .text_size(scaled(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .w_full()
                            .truncate()
                            .child(title.clone()),
                    )
                    .when(!result.outcome.is_empty(), |content| {
                        content.child(
                            muted(result.outcome.clone(), palette)
                                .text_size(scaled(12.))
                                .line_clamp(1),
                        )
                    }),
            )
            .children(result.pr.map(|pr| {
                muted(format!("#{pr}"), palette)
                    .flex_none()
                    .text_size(scaled(12.))
            }))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_stored(session.clone(), title.clone(), window, cx);
            }))
    }
}
