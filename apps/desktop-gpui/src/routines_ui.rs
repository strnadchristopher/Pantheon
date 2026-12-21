use super::{Boot, Workspace};
use crate::{
    icons, probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::routines::{Routine, State};

impl Workspace {
    pub(crate) fn routines_navigation(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let count = self.routines.needs_you_count;
        let page = crate::pages::Page::Routines;
        button("sidebar-routines", "", palette)
            .relative()
            .h(px(32.))
            .gap(px(12.))
            .px(px(12.))
            .children(probe::region(&self.probe, "sidebar-routines", None))
            .child(icons::icon("clock", palette.muted, 16.))
            .child(div().flex_1().child("Routines"))
            .when(count > 0, |row| {
                row.child(
                    div()
                        .px(px(6.))
                        .rounded_full()
                        .bg(palette.error.opacity(0.12))
                        .text_color(palette.error)
                        .child(count.to_string()),
                )
            })
            .when(self.visible_page() == Some(page), |row| {
                row.bg(palette.selected)
            })
            .on_click(cx.listener(move |app, _, window, cx| {
                app.routines.select(None);
                app.show(super::Overlay::Page(page), window, cx);
            }))
    }

    pub(super) fn hub_button(
        &self,
        id: impl Into<String>,
        label: impl Into<SharedString>,
        enabled: bool,
        palette: Palette,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = id.into();
        let label = label.into();
        let control = if enabled {
            button(SharedString::from(id.clone()), label, palette).on_click(cx.listener(
                move |app, _, window, cx| {
                    cx.stop_propagation();
                    click(app, window, cx);
                },
            ))
        } else {
            row()
                .id(SharedString::from(id.clone()))
                .px(px(10.))
                .text_color(palette.muted.opacity(0.55))
                .when(!label.is_empty(), |control| control.child(label))
        };
        control
            .relative()
            .min_w_0()
            .flex_none()
            .h(px(28.))
            .text_size(crate::theme::scaled(12.))
            .children(probe::region(&self.probe, id, None))
    }

    pub(super) fn session_link(
        &self,
        id: &str,
        label: &str,
        session: String,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let title = label.to_owned();
        self.hub_button(
            id,
            "",
            self.boot == Boot::Ready,
            palette,
            move |app, window, cx| app.open_stored(session.clone(), title.clone(), window, cx),
            cx,
        )
        .max_w_full()
        .child(div().min_w_0().line_clamp(1).child(label.to_owned()))
    }

    fn retry_routines(&mut self, cx: &mut Context<Self>) {
        if self.routines.online {
            self.refresh_routines(true, cx);
        } else if self.boot == Boot::Offline {
            self.connect(cx);
        }
    }

    pub(super) fn routine_status(
        &self,
        home: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let message = if !self.routines.online {
            Some("Routine updates are offline.")
        } else if let Some(error) = self.routines.error {
            Some(error)
        } else if self.routines.unsupported {
            Some(if home {
                "Update the gateway to see routine updates here."
            } else {
                "Update the gateway to manage routines here."
            })
        } else {
            None
        };
        row()
            .w_full()
            .min_w_0()
            .flex_none()
            .gap(px(8.))
            .when_some(message, |row, message| {
                row.child(
                    muted(message, palette)
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::theme::scaled(12.))
                        .line_clamp(3),
                )
                .when(
                    !self.routines.unsupported
                        || self.routines.error.is_some()
                        || !self.routines.online,
                    |row| {
                        row.child(self.hub_button(
                            if home { "noah-retry" } else { "routine-retry" },
                            "Retry",
                            !self.routines.busy()
                                && (self.routines.online || self.boot == Boot::Offline),
                            palette,
                            |app, _, cx| app.retry_routines(cx),
                            cx,
                        ))
                    },
                )
            })
    }

    pub(super) fn routines_panel(
        &self,
        page: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ready = self.routines.online;
        let hub = &self.routines;
        let detail = hub.snapshot.as_ref().and_then(|snapshot| {
            hub.selected
                .as_ref()
                .and_then(|id| snapshot.routines.iter().find(|job| &job.id == id))
        });
        let inventory = if let Some(job) = detail {
            self.routine_detail(job, palette, cx)
        } else if !hub.unsupported
            && let Some(snapshot) = &hub.snapshot
        {
            self.routine_groups(&snapshot.routines, palette, cx)
        } else if let Some(legacy) = &hub.legacy {
            column()
                .gap(px(8.))
                .children(legacy.iter().map(|(name, state)| {
                    column()
                        .child(
                            div()
                                .text_size(crate::theme::scaled(14.))
                                .line_clamp(1)
                                .child(name.clone()),
                        )
                        .child(
                            muted(state.clone(), palette)
                                .text_size(crate::theme::scaled(12.))
                                .line_clamp(1),
                        )
                }))
                .when(legacy.is_empty(), |body| {
                    body.child(muted("No routines yet", palette))
                })
        } else if let Some(snapshot) = &hub.snapshot {
            self.routine_groups(&snapshot.routines, palette, cx)
        } else {
            column().when(hub.busy(), |body| {
                body.child(muted("Loading routines…", palette).text_size(crate::theme::scaled(12.)))
            })
        };
        column()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .items_center()
            .child(
                column()
                    .w_full()
                    .max_w(px(640.))
                    .px(px(16.))
                    .gap(px(4.))
                    .flex_none()
                    .when(detail.is_none(), |header| {
                        header.child(
                            div()
                                .text_size(crate::theme::scaled(24.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Routines"),
                        )
                    })
                    .when(!page || detail.is_none(), |body| {
                        body.child(
                            row()
                                .w_full()
                                .justify_between()
                                .h(px(40.))
                                .child(
                                    self.hub_button(
                                        "routine-new",
                                        "New routine",
                                        ready && hub.can_create(),
                                        palette,
                                        move |app, window, cx| {
                                            app.start_routine_form(window, cx);
                                        },
                                        cx,
                                    )
                                    .children(
                                        page.then(|| {
                                            probe::region(&self.probe, "new-routine", None)
                                        })
                                        .flatten(),
                                    ),
                                )
                                .child(
                                    self.hub_button(
                                        "routine-refresh",
                                        "",
                                        ready && !hub.busy(),
                                        palette,
                                        |app, _, cx| app.refresh_routines(true, cx),
                                        cx,
                                    )
                                    .w(px(28.))
                                    .px_0()
                                    .justify_center()
                                    .child(icons::icon("retry", palette.muted, 16.))
                                    .tooltip(
                                        crate::shell_widgets::tooltip("Refresh routines", palette),
                                    ),
                                ),
                        )
                    })
                    .when(!ready || hub.error.is_some() || hub.unsupported, |body| {
                        body.child(self.routine_status(false, palette, cx))
                    }),
            )
            .child(
                column()
                    .id(if page {
                        "routines-page-scroll"
                    } else {
                        "routines-side-scroll"
                    })
                    .w_full()
                    .max_w(px(640.))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.))
                    .pt(px(4.))
                    .pb(px(16.))
                    .child(inventory),
            )
    }

    fn routine_groups(&self, jobs: &[Routine], palette: Palette, cx: &mut Context<Self>) -> Div {
        let mut index = 0;
        let mut body = column().gap(px(16.)).min_w_0();
        for (group, label) in ["Needs you", "Active", "Paused & finished"]
            .into_iter()
            .enumerate()
        {
            let rows = jobs
                .iter()
                .filter(|job| {
                    group
                        == if job.attention() {
                            0
                        } else if matches!(job.state, State::Paused | State::Finished) {
                            2
                        } else {
                            1
                        }
                })
                .map(|job| {
                    let row = self.routine_row(job, index, palette, cx);
                    index += 1;
                    row
                })
                .collect::<Vec<_>>();
            if !rows.is_empty() {
                body = body.child(
                    column()
                        .gap(px(2.))
                        .child(
                            muted(label, palette)
                                .text_size(crate::theme::scaled(12.))
                                .pb(px(4.)),
                        )
                        .children(rows),
                );
            }
        }
        body.when(jobs.is_empty(), |body| {
            body.child(column().gap(px(6.)).py(px(22.))
                .child(div().font_weight(FontWeight::MEDIUM).child("No routines yet"))
                .child(muted("Create a routine for a recurring task, such as checking a build every morning.", palette)))
        })
    }

    fn routine_row(
        &self,
        job: &Routine,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = job.id.clone();
        let schedule = format!("{} · {}", job.state_label(), job.schedule_label());
        // One line under the schedule: what it needs, what Pantheon is doing, else what it does.
        let repair = job
            .repair
            .as_ref()
            .filter(|repair| repair.active())
            .and_then(|repair| repair.headline.as_ref());
        let outcome = job
            .needs_you
            .as_ref()
            .map(|need| need.headline())
            .or(repair.map(String::as_str))
            .or(job.review.as_deref())
            .or(job.about.as_deref())
            .or(job.last_result.as_deref())
            .or_else(|| job.history.first().and_then(|run| run.summary.as_deref()));
        let ask = job.needs_you.as_ref().is_some_and(|need| need.is_ask());
        let tone = if ask {
            palette.brand_ink
        } else if job.attention() {
            palette.error
        } else {
            palette.muted
        };
        button(("routine-row", index), "", palette)
            .relative()
            .w_full()
            .h_auto()
            .min_h(px(66.))
            .py(px(8.))
            .px(px(8.))
            .gap(px(8.))
            .children(
                (index == 0)
                    .then(|| probe::region(&self.probe, "routine-row", None))
                    .flatten(),
            )
            .children(probe::region(
                &self.probe,
                format!("routine-row-{index}"),
                Some(probe::Control {
                    role: "button",
                    name: job.name.clone(),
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
                            .text_size(crate::theme::scaled(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .w_full()
                            .truncate()
                            .child(job.name.clone()),
                    )
                    .child(
                        muted(schedule, palette)
                            .text_size(crate::theme::scaled(12.))
                            .line_clamp(1),
                    )
                    .when_some(outcome, |content, summary| {
                        content.child(
                            muted(summary.to_owned(), palette)
                                .text_color(tone)
                                .text_size(crate::theme::scaled(12.))
                                .line_clamp(2),
                        )
                    }),
            )
            .when(job.attention() || job.repairing(), |row| {
                row.child(div().size(px(6.)).flex_none().rounded_full().bg(
                    if job.attention() && !ask {
                        palette.error
                    } else {
                        palette.brand
                    },
                ))
            })
            .child(
                div()
                    .flex_none()
                    .child(icons::icon("chevron-right", palette.muted, 14.)),
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                app.routines.select(Some(id.clone()));
                cx.notify();
            }))
    }
}
