use super::{
    Boot, Workspace,
    board_ui::{disabled, primary, secondary},
    page_ui,
};
use crate::{
    icons,
    pages::Page,
    probe,
    scrollbar::Scrolls,
    theme::{Palette, scaled},
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    project_board::now,
    routines::{Action, Routine, State, relative_time},
};

impl Workspace {
    pub(crate) fn routines_navigation(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let count = self.routines.needs_you_count;
        let page = Page::Routines;
        button("sidebar-routines", "", palette)
            .relative()
            .h(px(32.))
            .gap(px(12.))
            .px(px(12.))
            .children(probe::region(&self.probe, "sidebar-routines", None))
            .child(icons::icon("clock", palette.muted, 16.))
            .child(div().flex_1().child("Jobs"))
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
                // From one job, back to all of them; from the list, the page closes.
                if !app.close_routine_detail(window, cx) {
                    app.show(super::Overlay::Page(page), window, cx);
                }
            }))
    }

    /// Leave the open job for the list. `false` when the list (or another page) is showing.
    pub(super) fn close_routine_detail(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let open = self.routines.selected.is_some();
        self.routines.select(None);
        if !open || self.current_overlay() != Some(super::Overlay::Page(Page::Routines)) {
            return false;
        }
        // What had the keys went with the job.
        self.overlay_focus.focus(window);
        cx.notify();
        true
    }

    /// A page's ordinary button: outlined, and faded while it can't be used.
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
        let control = secondary(SharedString::from(id.clone()), label, palette);
        if enabled {
            control.on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                click(app, window, cx);
            }))
        } else {
            // Still its own target: a click on it is not a click on the card under it.
            disabled(control).on_click(|_, _, cx| cx.stop_propagation())
        }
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
            label.to_owned(),
            self.boot == Boot::Ready,
            palette,
            move |app, window, cx| app.open_stored(session.clone(), title.clone(), window, cx),
            cx,
        )
    }

    fn retry_routines(&mut self, cx: &mut Context<Self>) {
        if self.routines.online {
            self.refresh_routines(true, cx);
        } else if self.boot == Boot::Offline {
            self.connect(cx);
        }
    }

    /// Why the jobs can't be changed right now, if they can't.
    fn routine_trouble(&self) -> Option<&'static str> {
        if !self.routines.online {
            Some("Job updates are offline.")
        } else if let Some(error) = self.routines.error {
            Some(error)
        } else if self.routines.unsupported {
            Some("Update the gateway to manage jobs here.")
        } else {
            None
        }
    }

    fn routine_retry(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hub = &self.routines;
        (!hub.unsupported || hub.error.is_some() || !hub.online).then(|| {
            self.hub_button(
                "routine-retry",
                // What the message above asks for.
                if hub.online { "Refresh" } else { "Reconnect" },
                !hub.busy() && (hub.online || self.boot == Boot::Offline),
                palette,
                |app, _, cx| app.retry_routines(cx),
                cx,
            )
            .into_any_element()
        })
    }

    pub(super) fn routine_status(&self, palette: Palette, cx: &mut Context<Self>) -> Option<Div> {
        self.routine_trouble()
            .map(|message| page_ui::notice(message, self.routine_retry(palette, cx), palette))
    }

    pub(super) fn routines_panel(
        &self,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let hub = &self.routines;
        let page = column().flex_1().min_h_0().min_w_0();
        if let Some(job) = hub.snapshot.as_ref().and_then(|snapshot| {
            hub.selected
                .as_ref()
                .and_then(|id| snapshot.routines.iter().find(|job| &job.id == id))
        }) {
            return page
                .child(self.routine_detail_header(job, palette, cx))
                .child(
                    page_ui::page_scroll(
                        "routine-detail-scroll",
                        column()
                            .gap(px(page_ui::GAP))
                            .children(self.routine_status(palette, cx))
                            .child(self.routine_detail(job, width, palette, cx)),
                    )
                    .scrollbar(palette),
                );
        }
        let jobs = hub
            .snapshot
            .as_ref()
            .filter(|_| !hub.unsupported || hub.legacy.is_none())
            .map(|snapshot| &snapshot.routines);
        let known = jobs.is_some() || hub.legacy.is_some();
        let empty = match (jobs, &hub.legacy) {
            (Some(jobs), _) => jobs.is_empty(),
            (None, Some(legacy)) => legacy.is_empty(),
            (None, None) => true,
        };
        let body = if empty && !known && self.routine_trouble().is_some() && !hub.busy() {
            // Nothing to show under it: the trouble is the page.
            column().child(page_ui::blank(
                self.routine_trouble().unwrap_or_default(),
                None,
                self.routine_retry(palette, cx),
                palette,
            ))
        } else {
            column()
                .gap(px(40.))
                .children(self.routine_status(palette, cx))
                .map(|body| {
                    if !known {
                        body.child(page_ui::skeleton(page_ui::columns(width, 3), palette))
                    } else if empty {
                        body.child(page_ui::blank(
                            "No jobs yet",
                            None,
                            Some(self.new_job_button(true, palette, cx).into_any_element()),
                            palette,
                        ))
                    } else if let Some(jobs) = jobs {
                        body.children(self.routine_groups(jobs, width, palette, cx))
                    } else {
                        body.child(self.legacy_jobs(width, palette))
                    }
                })
        };
        page.child(page_ui::page_header(
            row()
                .gap(px(8.))
                .child(page_ui::page_title("Jobs"))
                .child(
                    self.hub_button(
                        "routine-refresh",
                        "",
                        hub.online,
                        palette,
                        |app, _, cx| app.refresh_routines(true, cx),
                        cx,
                    )
                    .w(px(32.))
                    .px_0()
                    .justify_center()
                    .border_color(transparent_black())
                    .child(icons::icon("retry", palette.muted, 16.))
                    .tooltip(crate::shell_widgets::tooltip("Refresh jobs", palette)),
                )
                // With no jobs the page itself offers it.
                .when(!empty, |header| {
                    header.child(self.new_job_button(false, palette, cx))
                }),
        ))
        .child(
            page_ui::page_scroll("routines-page-scroll", body)
                .scrollbar_on(&self.routines.scroll, palette),
        )
    }

    fn new_job_button(
        &self,
        lead: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let style = if lead { primary } else { secondary };
        let button = style("routine-new", "New job", palette).children(probe::region(
            &self.probe,
            "routine-new",
            None,
        ));
        if self.routines.can_start() {
            button.on_click(cx.listener(|app, _, window, cx| app.start_routine_form(window, cx)))
        } else {
            disabled(button)
        }
    }

    /// An older gateway names its jobs and their state, and nothing more.
    fn legacy_jobs(&self, width: f32, palette: Palette) -> Div {
        let cards = self.routines.legacy.iter().flatten().map(|(name, state)| {
            page_ui::card(palette)
                .gap(px(4.))
                .child(page_ui::card_title(name, FontWeight::SEMIBOLD))
                .child(page_ui::small(state.clone(), palette).line_clamp(1))
        });
        page_ui::grid(page_ui::columns(width, 3), cards.collect())
    }

    fn routine_groups(
        &self,
        jobs: &[Routine],
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut index = 0;
        ["Needs you", "Active", "Paused & finished"]
            .into_iter()
            .enumerate()
            .filter_map(|(group, label)| {
                let cards = jobs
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
                        index += 1;
                        if group == 0 {
                            self.routine_attention_card(job, index - 1, palette, cx)
                        } else {
                            self.routine_card(job, index - 1, palette, cx)
                        }
                    })
                    .collect::<Vec<_>>();
                let count = if group == 0 {
                    // What waits on the person gets the room: one job takes the row.
                    page_ui::columns(width, 2).min(cards.len() as u16)
                } else {
                    page_ui::columns(width, 3)
                };
                (!cards.is_empty()).then(|| {
                    column()
                        .gap(px(page_ui::GAP))
                        .child(
                            muted(label, palette)
                                .text_size(scaled(14.))
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(page_ui::grid(count, cards))
                })
            })
            .collect()
    }

    /// A card that opens its job.
    fn routine_shell(
        &self,
        job: &Routine,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = job.id.clone();
        page_ui::card_button(("routine-row", index), palette).on_click(cx.listener(
            move |app, _, window, cx| {
                app.routines.select(Some(id.clone()));
                app.overlay_focus.focus(window);
                cx.notify();
            },
        ))
    }

    /// Observed on the card's own text: its middle can be a button with another purpose.
    fn routine_regions(&self, job: &Routine, index: usize) -> impl Iterator<Item = AnyElement> {
        let first = (index == 0)
            .then(|| probe::region(&self.probe, "routine-row", None))
            .flatten();
        let row = probe::region(
            &self.probe,
            format!("routine-row-{index}"),
            Some(probe::Control {
                role: "button",
                name: job.name.clone(),
                focus: self.focus.clone(),
                disabled: false,
            }),
        );
        first.into_iter().chain(row)
    }

    /// A job that waits on the person: what it needs, with its answers right under it.
    fn routine_attention_card(
        &self,
        job: &Routine,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Whose question it is, quietly: the question leads.
        let whose = format!(
            "{} · {}",
            page_ui::brief(&job.name, 60),
            job.schedule_label()
        );
        self.routine_shell(job, index, palette, cx)
            .p(px(20.))
            .gap(px(16.))
            // The answers sit level with the ones on the card beside it.
            .justify_between()
            .child(
                column()
                    .flex_none()
                    .w_full()
                    .gap(px(8.))
                    .child(
                        row()
                            .relative()
                            .w_full()
                            .gap(px(8.))
                            .children(self.routine_regions(job, index))
                            .child(
                                page_ui::small(whose, palette)
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(2),
                            )
                            .child(icons::icon("chevron-right", palette.muted, 14.)),
                    )
                    .child(self.routine_need(job, palette)),
            )
            .child(
                self.routine_answers(job, &format!("routine-card-{index}"), palette, cx)
                    .flex_none()
                    .w_full(),
            )
    }

    fn routine_card(
        &self,
        job: &Routine,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // One line under the name: what Pantheon is doing about it, else what it does.
        let line = job
            .repair
            .as_ref()
            .filter(|repair| repair.active())
            .and_then(|repair| repair.headline.as_deref())
            .or(job.about.as_deref())
            .or(job.last_result.as_deref())
            .or_else(|| job.history.first().and_then(|run| run.summary.as_deref()));
        let next = (job.state == State::Active)
            .then(|| relative_time(job.next_at.as_deref()?, now()))
            .flatten();
        self.routine_shell(job, index, palette, cx)
            .gap(px(8.))
            .min_h(px(112.))
            .justify_between()
            .children(self.routine_regions(job, index))
            .child(
                column()
                    .flex_none()
                    .w_full()
                    .gap(px(4.))
                    .child(page_ui::card_title(&job.name, FontWeight::SEMIBOLD))
                    .children(line.map(|line| {
                        muted(page_ui::brief(line, 100), palette).text_size(scaled(13.))
                    })),
            )
            .child(
                row()
                    .flex_none()
                    .w_full()
                    .gap(px(8.))
                    .children(state_mark(job, palette))
                    .child(
                        page_ui::small(job.schedule_label().to_owned(), palette)
                            .flex_1()
                            .min_w_0()
                            .line_clamp(2),
                    )
                    .children(
                        next.map(|next| {
                            page_ui::small(format!("Next {next}"), palette).flex_none()
                        }),
                    )
                    .when(job.state == State::Paused, |foot| {
                        foot.child(self.routine_write_button(
                            &format!("routine-card-{index}-resume"),
                            "Resume",
                            (job, Action::Resume, None),
                            false,
                            palette,
                            cx,
                        ))
                    }),
            )
    }
}

/// The state in a word, in colour when something is happening. A job that simply waits for its next
/// run has nothing to say: its schedule does.
pub(super) fn state_mark(job: &Routine, palette: Palette) -> Option<Div> {
    let tone = if job.repairing() {
        palette.brand_ink
    } else {
        match job.state {
            State::Active => return None,
            State::Running => palette.online,
            State::Error => palette.error,
            State::Paused | State::Finished => palette.muted,
        }
    };
    // An ask says "Needs you" on its own card; here only the job's own state counts.
    let label = match job.state {
        _ if job.repairing() => "Being fixed",
        State::Error => "Stopped working",
        State::Running => "Running",
        State::Paused => "Paused",
        _ => "Finished",
    };
    Some(
        row()
            .flex_none()
            .gap(px(8.))
            .text_size(scaled(12.))
            .text_color(tone)
            .child(div().size(px(6.)).flex_none().rounded_full().bg(tone))
            .child(label),
    )
}
