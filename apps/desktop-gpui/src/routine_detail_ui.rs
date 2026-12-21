use super::{Workspace, routine_hub::Input};
use crate::{
    pages::Page,
    probe,
    theme::Palette,
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::routines::{
    Action, Lifetime, Mode, Notify, Routine, Source, State, Write, display_time,
};

impl Workspace {
    pub(super) fn routine_detail(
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
        let source = match job.source {
            Source::Cron => "Scheduled routine",
            Source::Webhook => "Webhook",
        };
        let state = match job.state {
            _ if job.repairing() => "Being fixed",
            State::Active => "Active",
            State::Running => "Running",
            State::Paused => "Paused",
            State::Finished => "Finished",
            State::Error => "Needs attention",
        };
        let mode = match job.mode {
            Mode::Script => "Script only",
            Mode::Gated => "Script gated",
            Mode::Agent => "Agent",
            Mode::Event => "Event",
        };
        let tokens = job.care.as_ref().and_then(|care| care.tokens);
        let calls = job.care.as_ref().and_then(|care| care.calls);
        let cost = match (tokens, calls) {
            (Some(tokens), Some(calls)) => format!("{tokens} tokens · {calls} calls this month"),
            (Some(tokens), _) => format!("{tokens} tokens this month"),
            (_, Some(calls)) => format!("{calls} calls this month · tokens unknown"),
            _ => "Monthly usage unknown".into(),
        };
        column()
            .relative()
            .gap(px(8.))
            .min_w_0()
            .children(probe::region(&self.probe, "routine-detail", None))
            .child(self.hub_button(
                "routine-back",
                "‹ All routines",
                true,
                palette,
                |app, _, cx| {
                    app.routines.select(None);
                    cx.notify();
                },
                cx,
            ))
            .child(
                row()
                    .gap(px(4.))
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::theme::scaled(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .line_clamp(3)
                            .child(job.name.clone()),
                    )
                    .when_some(toggle, |row, (action, label)| {
                        row.child(self.routine_action(
                            "routine-toggle",
                            label,
                            job,
                            action,
                            None,
                            palette,
                            cx,
                        ))
                    }),
            )
            .when_some(job.about.as_ref(), |body, about| {
                body.child(
                    div()
                        .text_size(crate::theme::scaled(13.))
                        .line_clamp(2)
                        .child(about.clone()),
                )
            })
            .child(
                muted(
                    format!("{source} · {state} · {}", job.schedule_label()),
                    palette,
                )
                .text_size(crate::theme::scaled(12.))
                .line_clamp(3),
            )
            .when_some(job.needs_you.as_ref(), |body, need| {
                body.child(
                    div()
                        .pt(px(8.))
                        .child(self.routine_need_card(job, need, palette, cx)),
                )
            })
            .children(
                job.repair
                    .as_ref()
                    .and_then(|repair| self.routine_repair_line(repair, palette, cx)),
            )
            .when(
                job.source == Source::Cron && job.state != State::Finished,
                |body| {
                    body.child(
                        row()
                            .gap(px(8.))
                            .flex_wrap()
                            .when(
                                self.gateway_features.contains("routines_needs_you"),
                                |actions| {
                                    actions.child(self.routine_action(
                                        "routine-run",
                                        "Run now",
                                        job,
                                        Action::Run,
                                        None,
                                        palette,
                                        cx,
                                    ))
                                },
                            )
                            .child(self.routine_edit(
                                Input::Schedule,
                                job,
                                &job.schedule,
                                self.routines.writable(),
                                palette,
                                cx,
                            )),
                    )
                },
            )
            .when_some(job.why.as_ref(), |body, why| {
                // A failed run's raw output is a detail, not the message: quiet and labelled.
                let raw = job.state == State::Error;
                body.child(
                    column()
                        .gap(px(2.))
                        .when(raw, |details| {
                            details.child(
                                muted("What the last run said", palette)
                                    .text_size(crate::theme::scaled(12.)),
                            )
                        })
                        .child(if raw {
                            muted(why.clone(), palette)
                                .text_size(crate::theme::scaled(12.))
                                .line_clamp(3)
                        } else {
                            div()
                                .text_size(crate::theme::scaled(13.))
                                .line_clamp(4)
                                .child(why.clone())
                        }),
                )
            })
            .when_some(job.review.as_ref(), |body, review| {
                body.child(
                    column()
                        .gap(px(4.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .bg(palette.elevated)
                        .child(
                            div()
                                .text_size(crate::theme::scaled(13.))
                                .line_clamp(3)
                                .child(review.clone()),
                        )
                        .child(
                            row().child(
                                self.routine_action(
                                    "routine-review-keep",
                                    "Keep running",
                                    job,
                                    Action::Keep,
                                    None,
                                    palette,
                                    cx,
                                )
                                .bg(palette.selected),
                            ),
                        ),
                )
            })
            .when_some(job.origin_session_id.clone(), |body, id| {
                body.child(self.session_link(
                    "routine-origin",
                    "Open source session",
                    id,
                    palette,
                    cx,
                ))
            })
            .child(
                column()
                    .gap(px(4.))
                    .child(muted(mode, palette).text_size(crate::theme::scaled(12.)))
                    .child(muted(cost, palette).text_size(crate::theme::scaled(12.)))
                    .when_some(job.last_at.as_deref(), |body, at| {
                        body.child(
                            muted(format!("Last run · {}", display_time(at)), palette)
                                .text_size(crate::theme::scaled(12.)),
                        )
                    })
                    .when_some(job.next_at.as_deref(), |body, at| {
                        body.child(
                            muted(format!("Next run · {}", display_time(at)), palette)
                                .text_size(crate::theme::scaled(12.)),
                        )
                    })
                    .when_some(job.internal_name(), |body, slug| {
                        body.child(
                            muted(format!("Internal name · {slug}"), palette)
                                .text_size(crate::theme::scaled(12.))
                                .line_clamp(1),
                        )
                    })
                    .when_some(
                        job.last_result.as_ref().filter(|_| job.history.is_empty()),
                        |body, result| {
                            body.child(
                                muted(result.clone(), palette)
                                    .text_size(crate::theme::scaled(12.))
                                    .line_clamp(3),
                            )
                        },
                    ),
            )
            .child(self.hub_button(
                "routine-controls",
                if self.routines.controls {
                    "Hide routine controls"
                } else {
                    "Routine controls"
                },
                true,
                palette,
                |app, _, cx| {
                    app.routines.controls = !app.routines.controls;
                    app.routines.input = None;
                    cx.notify();
                },
                cx,
            ))
            .when(self.routines.controls, |body| {
                body.child(self.routine_controls(job, palette, cx))
            })
            .when(!job.history.is_empty(), |body| {
                body.child(
                    column()
                        .pt(px(8.))
                        .gap(px(8.))
                        .child(
                            muted("Recent outcomes", palette).text_size(crate::theme::scaled(12.)),
                        )
                        .children(job.history.iter().take(12).enumerate().map(
                            |(index, outcome)| {
                                column()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(crate::theme::scaled(13.))
                                            .line_clamp(1)
                                            .child(outcome.label().to_owned()),
                                    )
                                    .when_some(outcome.summary.as_ref(), |body, text| {
                                        body.child(
                                            muted(text.clone(), palette)
                                                .text_size(crate::theme::scaled(12.))
                                                .line_clamp(3),
                                        )
                                    })
                                    .child(
                                        muted(display_time(&outcome.at), palette)
                                            .text_size(crate::theme::scaled(12.)),
                                    )
                                    .when_some(outcome.session_id.clone(), |body, id| {
                                        body.child(self.session_link(
                                            &format!("routine-outcome-{index}"),
                                            "Open session",
                                            id,
                                            palette,
                                            cx,
                                        ))
                                    })
                            },
                        )),
                )
            })
    }

    fn routine_controls(&self, job: &Routine, palette: Palette, cx: &mut Context<Self>) -> Div {
        let writable = self.routines.writable();
        let selected = |label: &'static str| {
            row()
                .h(px(28.))
                .px(px(10.))
                .items_center()
                .rounded(px(6.))
                .bg(palette.selected)
                .text_color(palette.brand_ink)
                .text_size(crate::theme::scaled(12.))
                .child(label)
                .into_any_element()
        };
        let mut body = column()
            .gap(px(8.))
            .min_w_0()
            .child(muted("Oracle updates", palette).text_size(crate::theme::scaled(12.)))
            .child(
                row().flex_wrap().gap(px(4.)).children(
                    [
                        (Notify::Changes, "Changes", "changes"),
                        (Notify::Failures, "Failures only", "failures"),
                        (Notify::Off, "Off", "off"),
                    ]
                    .into_iter()
                    .map(|(value, label, wire)| {
                        if job.notify == value {
                            return selected(label);
                        }
                        self.routine_action(
                            &format!("routine-notify-{wire}"),
                            label,
                            job,
                            Action::Notify,
                            Some(wire),
                            palette,
                            cx,
                        )
                        .into_any_element()
                    }),
                ),
            );
        if job.source == Source::Webhook {
            return body;
        }
        body = body
            .children(self.routine_repair_controls(job, palette, cx))
            .when(job.lifetime != Lifetime::Once, |body| {
                body.child(muted("Review policy", palette).text_size(crate::theme::scaled(12.)))
                    .child(
                        row().flex_wrap().gap(px(4.)).children(
                            [
                                (Lifetime::Ongoing, "Ongoing", "ongoing"),
                                (Lifetime::Review, "30 days", "review"),
                                (Lifetime::Briefing, "Briefing", "briefing"),
                            ]
                            .into_iter()
                            .map(|(value, label, wire)| {
                                if job.lifetime == value {
                                    return selected(label);
                                }
                                self.routine_action(
                                    &format!("routine-lifetime-{wire}"),
                                    label,
                                    job,
                                    Action::Lifetime,
                                    Some(wire),
                                    palette,
                                    cx,
                                )
                                .into_any_element()
                            }),
                        ),
                    )
            })
            .when_some(job.review_at.as_deref(), |body, at| {
                body.child(
                    muted(format!("Review · {}", display_time(at)), palette)
                        .text_size(crate::theme::scaled(12.)),
                )
            })
            .when(
                job.review.is_none() && job.lifetime == Lifetime::Review,
                |body| {
                    body.child(self.routine_action(
                        "routine-keep",
                        "Renew for 30 days",
                        job,
                        Action::Keep,
                        None,
                        palette,
                        cx,
                    ))
                },
            );
        if let Some(care) = &job.care {
            let budget = care
                .budget
                .filter(|limit| *limit > 0)
                .map(|limit| limit.to_string());
            body = body.child(
                column()
                    .gap(px(4.))
                    .child(self.routine_action(
                        "routine-care",
                        match (job.mode, care.enabled) {
                            (Mode::Script, true) => "Disable timeout repair",
                            (Mode::Script, false) => "Enable timeout repair",
                            (_, true) => "Disable failure review",
                            (_, false) => "Enable failure review",
                        },
                        job,
                        Action::Care,
                        Some(if care.enabled { "off" } else { "on" }),
                        palette,
                        cx,
                    ))
                    .child(
                        muted(
                            budget.as_ref().map_or_else(
                                || "Monthly token limit unset".into(),
                                |limit| format!("{limit} token monthly limit"),
                            ),
                            palette,
                        )
                        .text_size(crate::theme::scaled(12.)),
                    )
                    .child(self.routine_edit(
                        Input::Budget,
                        job,
                        budget.as_deref().unwrap_or("0"),
                        writable,
                        palette,
                        cx,
                    ))
                    .when_some(care.status.as_ref(), |body, status| {
                        body.child(
                            muted(status.clone(), palette)
                                .text_size(crate::theme::scaled(12.))
                                .line_clamp(2),
                        )
                    })
                    .when_some(care.detail.as_ref(), |body, detail| {
                        body.child(
                            muted(detail.clone(), palette)
                                .text_size(crate::theme::scaled(12.))
                                .line_clamp(4),
                        )
                    })
                    .when(care.can_undo, |body| {
                        body.child(self.routine_action(
                            "routine-undo",
                            "Undo repair",
                            job,
                            Action::Undo,
                            None,
                            palette,
                            cx,
                        ))
                    }),
            );
        }
        body
    }

    #[allow(clippy::too_many_arguments)]
    fn routine_action(
        &self,
        probe_id: &str,
        label: &str,
        job: &Routine,
        action: Action,
        value: Option<&str>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = job.id.clone();
        let value = value.map(str::to_owned);
        self.hub_button(
            probe_id,
            label.to_owned(),
            self.routines.writable(),
            palette,
            move |app, _, cx| {
                app.write_routine(
                    Write {
                        action,
                        id: id.clone(),
                        value: value.clone(),
                    },
                    cx,
                )
            },
            cx,
        )
    }

    fn routine_edit(
        &self,
        input: Input,
        job: &Routine,
        initial: &str,
        writable: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let (probe, label, action) = match input {
            Input::Schedule => ("routine-edit", "Edit schedule", Action::Edit),
            Input::Budget => ("routine-budget", "Edit monthly token limit", Action::Budget),
        };
        if self.routines.input != Some(input) {
            let initial = initial.to_owned();
            return row().child(self.hub_button(
                probe,
                label,
                writable,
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
        let can_save = writable && request.valid();
        let id = request.id;
        column()
            .gap(px(4.))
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
                .text_size(crate::theme::scaled(12.)),
            )
            .child(
                div()
                    .relative()
                    .px(px(8.))
                    .py(px(4.))
                    .bg(palette.composer)
                    .rounded(px(4.))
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
                    .gap(px(4.))
                    .child(self.hub_button(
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
                    ))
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
        if self.routines.input.is_none() || !self.routines.editor.read(cx).focus.is_focused(window)
        {
            return false;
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
