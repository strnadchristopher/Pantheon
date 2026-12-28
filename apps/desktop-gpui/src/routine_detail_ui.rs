use super::{
    Workspace, page_ui,
    routine_ask_ui::{lead, when_label},
    routine_hub::Input,
    routines_ui::state_mark,
};
use crate::{
    icons,
    pages::Page,
    probe,
    shell_widgets::{segmented, switch, tooltip},
    theme::{Palette, scaled},
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    project_board::now,
    routines::{
        Action, Lifetime, Mode, Notify, Routine, Source, State, Write, display_time, relative_time,
    },
};

impl Workspace {
    /// The way back, the job's name, and what can be done to it from anywhere on the page.
    pub(super) fn routine_detail_header(
        &self,
        job: &Routine,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let toggle = match (job.source, job.state) {
            (Source::Cron, State::Paused) => Some((Action::Resume, "Resume")),
            (Source::Cron, State::Active | State::Running | State::Error) => {
                Some((Action::Pause, "Pause"))
            }
            _ => None,
        };
        let run = job.source == Source::Cron
            && job.state != State::Finished
            && self.gateway_features.contains("routines_needs_you");
        page_ui::page_header(
            column()
                .relative()
                .gap(px(8.))
                .children(probe::region(&self.probe, "routine-detail", None))
                .child(
                    row().child(
                        self.hub_button(
                            "routine-back",
                            "",
                            true,
                            palette,
                            |app, window, cx| {
                                app.close_routine_detail(window, cx);
                            },
                            cx,
                        )
                        .h(px(28.))
                        .px(px(4.))
                        // The label lines up with the name under it.
                        .ml(px(-5.))
                        .gap(px(4.))
                        .border_color(transparent_black())
                        .text_color(palette.muted)
                        .child(icons::icon("chevron-left", palette.muted, 14.))
                        .child("All jobs"),
                    ),
                )
                .child(
                    row()
                        .items_start()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(scaled(24.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_clamp(3)
                                .child(job.name.clone()),
                        )
                        .when(run, |row| {
                            row.child(self.routine_write_button(
                                "routine-run",
                                "Run now",
                                (job, Action::Run, None),
                                false,
                                palette,
                                cx,
                            ))
                        })
                        .when_some(toggle, |row, (action, label)| {
                            row.child(self.routine_write_button(
                                "routine-toggle",
                                label,
                                (job, action, None),
                                false,
                                palette,
                                cx,
                            ))
                        }),
                )
                .child(
                    row()
                        .gap(px(8.))
                        .children(state_mark(job, palette))
                        .children(job.about.as_ref().map(|about| {
                            muted(about.clone(), palette)
                                .min_w_0()
                                .text_size(scaled(14.))
                                .line_clamp(2)
                        })),
                ),
        )
    }

    /// What needs an answer and what happened, beside how the job is set up. A narrow page puts
    /// the setup between them.
    pub(super) fn routine_detail(
        &self,
        job: &Routine,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        // A failed run's raw output is a detail, not the message: quiet and labelled. When nothing
        // else explains the failure, the card on top already says it.
        let raw = job.state == State::Error;
        let why = job
            .why
            .as_ref()
            .filter(|_| !raw || job.needs_you.is_some() || job.repairing());
        let mut news = column().min_w_0().gap(px(page_ui::GAP));
        let quiet = !job.attention() && why.is_none() && job.history.is_empty();
        if job.attention() {
            news = news.child(self.routine_need_card(job, palette, cx));
        }
        news = news
            .children(
                job.repair
                    .as_ref()
                    .and_then(|repair| self.routine_repair_line(repair, palette, cx)),
            )
            .children(why.map(|why| {
                page_ui::card(palette)
                    .gap(px(4.))
                    .when(raw, |card| {
                        card.child(page_ui::small("What the last run said", palette))
                    })
                    .child(
                        div()
                            .text_size(scaled(13.))
                            .when(raw, |text| text.text_color(palette.muted))
                            .line_clamp(4)
                            .child(why.clone()),
                    )
            }));
        let setup = column()
            .min_w_0()
            .gap(px(page_ui::GAP))
            .child(self.routine_facts(job, palette, cx))
            .child(self.routine_settings(job, palette, cx));
        let history = self.routine_history(job, palette, cx);
        if page_ui::columns(width, 3) > 2 && !quiet {
            row()
                .items_start()
                .gap(px(page_ui::GAP))
                .child(news.flex_1().children(history))
                .child(setup.flex_none().w(relative(0.38)))
        } else {
            news.child(setup).children(history)
        }
    }

    fn routine_facts(&self, job: &Routine, palette: Palette, cx: &mut Context<Self>) -> Div {
        let source = match job.source {
            Source::Cron => "Scheduled job",
            Source::Webhook => "Webhook",
        };
        let mode = match job.mode {
            Mode::Script => "Script only",
            Mode::Gated => "Script gated",
            Mode::Agent => "Agent",
            Mode::Event => "Event",
        };
        let care = job.care.as_ref();
        let usage = match (
            care.and_then(|care| care.tokens),
            care.and_then(|care| care.calls),
        ) {
            (Some(tokens), Some(calls)) => Some(format!("{tokens} tokens · {calls} calls")),
            (Some(tokens), _) => Some(format!("{tokens} tokens")),
            (_, Some(calls)) => Some(format!("{calls} calls · tokens unknown")),
            _ => None,
        };
        let fact = |label: &'static str, value: String| {
            row()
                .items_start()
                .gap(px(16.))
                .text_size(scaled(13.))
                .child(muted(label, palette).flex_none().w(px(88.)))
                .child(div().flex_1().min_w_0().line_clamp(3).child(value))
        };
        let editable = job.source == Source::Cron && job.state != State::Finished;
        let time = |at: &str| match relative_time(at, now()) {
            Some(when) => format!("{when} · {}", display_time(at)),
            None => display_time(at),
        };
        page_ui::card(palette)
            .gap(px(12.))
            .child(
                fact("Schedule", job.schedule_label().to_owned())
                    .items_center()
                    .when(
                        editable && self.routines.input != Some(Input::Schedule),
                        |row| {
                            row.child(self.routine_edit(
                                Input::Schedule,
                                job,
                                &job.schedule,
                                palette,
                                cx,
                            ))
                        },
                    ),
            )
            .when(
                editable && self.routines.input == Some(Input::Schedule),
                |card| {
                    card.child(self.routine_edit(Input::Schedule, job, &job.schedule, palette, cx))
                },
            )
            .children(job.next_at.as_deref().map(|at| fact("Next run", time(at))))
            .children(job.last_at.as_deref().map(|at| fact("Last run", time(at))))
            .children(
                job.last_result
                    .as_ref()
                    .filter(|_| job.history.is_empty())
                    .map(|result| fact("Last result", result.clone())),
            )
            .child(fact("Type", format!("{source} · {mode}")))
            .children(usage.map(|usage| fact("This month", usage)))
            .children(
                job.internal_name()
                    .map(|slug| fact("Internal name", slug.to_owned())),
            )
            .children(job.origin_session_id.clone().map(|id| {
                row().child(self.session_link(
                    "routine-origin",
                    "Open source session",
                    id,
                    palette,
                    cx,
                ))
            }))
    }

    fn routine_history(
        &self,
        job: &Routine,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        (!job.history.is_empty()).then(|| {
            page_ui::card(palette)
                .gap(px(16.))
                .child(page_ui::small("Recent outcomes", palette))
                .children(job.history.iter().take(12).enumerate().map(|(index, run)| {
                    column()
                        .gap(px(4.))
                        .child(
                            row()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(scaled(14.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .line_clamp(1)
                                        .child(run.label().to_owned()),
                                )
                                .child(
                                    page_ui::small(when_label(&run.at), palette)
                                        .id(("routine-outcome-at", index))
                                        .flex_none()
                                        .tooltip(tooltip(display_time(&run.at), palette)),
                                ),
                        )
                        .children(run.summary.as_ref().map(|text| {
                            muted(text.clone(), palette)
                                .text_size(scaled(13.))
                                .line_clamp(3)
                        }))
                        .children(run.session_id.clone().map(|id| {
                            row().pt(px(4.)).child(self.session_link(
                                &format!("routine-outcome-{index}"),
                                "Open session",
                                id,
                                palette,
                                cx,
                            ))
                        }))
                }))
        })
    }

    /// Everything that is set once and left alone, folded away until asked for.
    fn routine_settings(&self, job: &Routine, palette: Palette, cx: &mut Context<Self>) -> Div {
        let open = self.routines.controls;
        page_ui::card(palette)
            .p(px(8.))
            .gap(px(8.))
            .child(
                button("routine-controls", "", palette)
                    .relative()
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .children(probe::region(&self.probe, "routine-controls", None))
                    .child(div().flex_1().child("Job controls"))
                    .child(icons::icon(
                        if open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        palette.muted,
                        14.,
                    ))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.routines.controls = !app.routines.controls;
                        app.routines.input = None;
                        cx.notify();
                    })),
            )
            .when(open, |card| {
                card.child(
                    self.routine_controls(job, palette, cx)
                        .px(px(8.))
                        .pb(px(8.)),
                )
            })
    }

    /// One of a few settings, written as soon as it is picked.
    fn routine_choice<T: Copy + PartialEq + 'static>(
        &self,
        (title, id): (SharedString, &'static str),
        job: &Routine,
        action: Action,
        choices: [(T, &'static str, &'static str); 3],
        chosen: T,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let (job, this) = (job.id.clone(), cx.entity().downgrade());
        column()
            .gap(px(8.))
            .child(page_ui::small(title, palette))
            .child(segmented(
                id,
                &choices.map(|(value, label, _)| (value, label)),
                chosen,
                palette,
                |label| {
                    let (_, _, wire) = choices.iter().find(|choice| choice.1 == label)?;
                    probe::region(&self.probe, format!("{id}-{wire}"), None)
                },
                move |value, _, cx| {
                    let Some((_, _, wire)) = choices.iter().find(|choice| choice.0 == value) else {
                        return;
                    };
                    if value == chosen {
                        return;
                    }
                    let _ = this.update(cx, |app, cx| {
                        app.write_routine(
                            Write {
                                action,
                                id: job.clone(),
                                value: Some((*wire).into()),
                            },
                            cx,
                        )
                    });
                },
            ))
    }

    fn routine_switch(
        &self,
        id: &'static str,
        label: &'static str,
        job: &Routine,
        action: Action,
        on: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let job = job.id.clone();
        let switch = switch(id, label, on, palette)
            .disabled(!self.routines.manageable())
            .probe(probe::region(&self.probe, id, None))
            .on_toggle(self.act(cx, move |app, _, cx| {
                app.write_routine(
                    Write {
                        action,
                        id: job.clone(),
                        value: Some(if on { "off" } else { "on" }.into()),
                    },
                    cx,
                )
            }));
        // Its label on the edge the other settings keep.
        div().mx(px(-page_ui::SWITCH_INSET)).child(switch)
    }

    fn routine_controls(&self, job: &Routine, palette: Palette, cx: &mut Context<Self>) -> Div {
        let body = column().gap(px(16.)).min_w_0().child(self.routine_choice(
            (
                format!("{} updates", self.home_name()).into(),
                "routine-notify",
            ),
            job,
            Action::Notify,
            [
                (Notify::Changes, "Changes", "changes"),
                (Notify::Failures, "Failures", "failures"),
                (Notify::Off, "Off", "off"),
            ],
            job.notify,
            palette,
            cx,
        ));
        if job.source == Source::Webhook {
            return body;
        }
        let body = body
            .when(job.lifetime != Lifetime::Once, |body| {
                body.child(self.routine_choice(
                    ("Review policy".into(), "routine-lifetime"),
                    job,
                    Action::Lifetime,
                    [
                        (Lifetime::Ongoing, "Ongoing", "ongoing"),
                        (Lifetime::Review, "30 days", "review"),
                        (Lifetime::Briefing, "Briefing", "briefing"),
                    ],
                    job.lifetime,
                    palette,
                    cx,
                ))
            })
            .children(
                job.review_at
                    .as_deref()
                    .map(|at| page_ui::small(format!("Review · {}", display_time(at)), palette)),
            )
            .when(
                job.review.is_none() && job.lifetime == Lifetime::Review,
                |body| {
                    body.child(row().child(self.routine_write_button(
                        "routine-keep",
                        "Renew for 30 days",
                        (job, Action::Keep, None),
                        false,
                        palette,
                        cx,
                    )))
                },
            )
            // A finished job has nothing left to repair, and the gateway refuses the change.
            .children(
                job.repair
                    .as_ref()
                    .filter(|_| job.state != State::Finished)
                    .map(|repair| {
                        self.routine_switch(
                            "routine-self-repair",
                            "Self-repair",
                            job,
                            Action::Repair,
                            repair.enabled,
                            palette,
                            cx,
                        )
                    }),
            );
        let Some(care) = &job.care else {
            return body;
        };
        let budget = care
            .budget
            .filter(|limit| *limit > 0)
            .map(|limit| limit.to_string());
        body.child(self.routine_switch(
            "routine-care",
            if job.mode == Mode::Script {
                "Timeout repair"
            } else {
                "Failure review"
            },
            job,
            Action::Care,
            care.enabled,
            palette,
            cx,
        ))
        .children(
            care.status
                .as_ref()
                .map(|status| page_ui::small(status.clone(), palette).line_clamp(2)),
        )
        .children(
            care.detail
                .as_ref()
                .map(|detail| page_ui::small(detail.clone(), palette).line_clamp(4)),
        )
        .when(care.can_undo, |body| {
            body.child(row().child(self.routine_write_button(
                "routine-undo",
                "Undo repair",
                (job, Action::Undo, None),
                false,
                palette,
                cx,
            )))
        })
        .child(
            column()
                .gap(px(8.))
                .child(page_ui::small(
                    budget.as_ref().map_or_else(
                        || "Monthly token limit unset".into(),
                        |limit| format!("{limit} token monthly limit"),
                    ),
                    palette,
                ))
                .child(self.routine_edit(
                    Input::Budget,
                    job,
                    budget.as_deref().unwrap_or("0"),
                    palette,
                    cx,
                )),
        )
    }

    fn routine_edit(
        &self,
        input: Input,
        job: &Routine,
        initial: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let (probe, label, action) = match input {
            Input::Schedule => ("routine-edit", "Edit", Action::Edit),
            Input::Budget => ("routine-budget", "Edit monthly token limit", Action::Budget),
        };
        if self.routines.input != Some(input) {
            let initial = initial.to_owned();
            return row().child(self.hub_button(
                probe,
                label,
                self.routines.manageable(),
                palette,
                move |app, window, cx| {
                    app.routines.input = Some(input);
                    let focus = app.routines.editor.update(cx, |editor, cx| {
                        editor.set_text(initial.clone(), cx);
                        editor.select_all(cx);
                        editor.focus.clone()
                    });
                    window.on_next_frame(move |window, _| focus.focus(window));
                    cx.notify();
                },
                cx,
            ));
        }
        let request = Write {
            action,
            id: job.id.clone(),
            value: Some(self.routines.editor.read(cx).text.trim().to_owned()),
        };
        let can_save = self.routines.manageable() && request.valid();
        let id = request.id;
        column()
            .gap(px(8.))
            .min_w_0()
            .child(
                muted(
                    if input == Input::Budget {
                        "Monthly tokens · 0 removes the limit"
                    } else {
                        "New schedule"
                    },
                    palette,
                )
                .text_size(scaled(12.)),
            )
            .child(
                div()
                    .relative()
                    .px(px(12.))
                    .py(px(8.))
                    .bg(palette.ink.opacity(if palette.dark { 0.06 } else { 0.05 }))
                    .rounded(px(8.))
                    .children(crate::probe::region(
                        &self.probe,
                        format!("{probe}-field"),
                        None,
                    ))
                    .child(self.routines.editor.clone()),
            )
            .when_some(self.routines.input_error, |field, sentence| {
                field.child(
                    muted(sentence, palette)
                        .relative()
                        .text_size(scaled(12.))
                        .text_color(palette.error)
                        .children(crate::probe::region(
                            &self.probe,
                            "routine-input-error",
                            None,
                        )),
                )
            })
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        self.hub_button(
                            format!("{probe}-save"),
                            "Save",
                            can_save,
                            palette,
                            move |app, _, cx| {
                                let value = app.routines.editor.read(cx).text.trim().to_owned();
                                app.write_routine(
                                    Write {
                                        action,
                                        id: id.clone(),
                                        value: Some(value),
                                    },
                                    cx,
                                );
                            },
                            cx,
                        )
                        .when(can_save, |button| lead(button, palette)),
                    )
                    .child(self.hub_button(
                        format!("{probe}-cancel"),
                        "Cancel",
                        !self.routines.busy(),
                        palette,
                        |app, window, cx| {
                            app.routines.input = None;
                            if app.visible_page() == Some(Page::Routines) {
                                app.overlay_focus.focus(window);
                            } else {
                                app.focus.focus(window);
                            }
                            cx.notify();
                        },
                        cx,
                    )),
            )
    }

    pub(crate) fn cancel_routine_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.job_chat_escape(window, cx) {
            return true;
        }
        if self.routines.input.is_none() || !self.routines.editor.read(cx).focus.is_focused(window)
        {
            // Escape leaves the job for the list, and the list for the chats.
            return self.management_form_closed() && self.close_routine_detail(window, cx);
        }
        self.routines.input = None;
        if self.visible_page() == Some(Page::Routines) {
            self.overlay_focus.focus(window);
        } else {
            self.focus.focus(window);
        }
        cx.notify();
        true
    }
}
