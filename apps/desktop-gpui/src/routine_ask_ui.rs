//! What a routine needs from the person (an ask, with its buttons) and what Pantheon's self-repair
//! is doing about it. Plain words only: the subject names the action, the body says what to do.
use super::{Workspace, page_ui};
use crate::{
    icons, probe,
    theme::{Palette, scaled},
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    project_board::now,
    routines::{Action, Need, Repair, Routine, State, Write, display_time, relative_time},
};

impl Workspace {
    /// What the job needs, in the words the gateway chose for it.
    pub(super) fn routine_need(&self, job: &Routine, palette: Palette) -> Div {
        let review = job.review.as_deref();
        let (headline, text, note) = if let Some(need) = &job.needs_you {
            (
                need.headline(),
                need.text().or(review),
                need.note.as_deref(),
            )
        } else if let Some(review) = review {
            (review, None, None)
        } else {
            ("Stopped working", job.why.as_deref(), None)
        };
        column()
            .min_w_0()
            .gap(px(4.))
            .child(
                div()
                    .text_size(scaled(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(headline.to_owned()),
            )
            .children(text.map(|text| {
                div()
                    .text_size(scaled(14.))
                    .line_clamp(4)
                    .child(text.to_owned())
            }))
            .children(note.map(|note| page_ui::small(note.to_owned(), palette).line_clamp(2)))
    }

    /// The answers to it. The first one a stopped or asking job offers takes the accent; a review
    /// can wait, so its answers stay plain.
    pub(super) fn routine_answers(
        &self,
        job: &Routine,
        prefix: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        if let Some(answer) = self.routines.answered.get(&job.id) {
            return row()
                .relative()
                .gap(px(8.))
                .text_size(scaled(13.))
                .children(probe::region(
                    &self.probe,
                    format!("{prefix}-answered"),
                    None,
                ))
                .child(icons::icon("circle-check", palette.online, 14.))
                .child(answer.clone());
        }
        let mut buttons: Vec<Stateful<Div>> = Vec::new();
        let need = job.needs_you.as_ref();
        let repair = job.repair.as_ref();
        let from_repair = need.is_some_and(|need| need.source.as_deref() == Some("repair"));
        for (index, action) in need.iter().flat_map(|need| &need.actions).enumerate() {
            let probe_id = format!("{prefix}-action-{index}");
            if let Some(url) = action.link() {
                let url = url.to_owned();
                let button = self.hub_button(
                    probe_id,
                    action.label.clone(),
                    true,
                    palette,
                    move |_, _, cx| cx.open_url(&url),
                    cx,
                );
                buttons.push(if buttons.is_empty() {
                    lead(button, palette)
                } else {
                    button
                });
            } else if action.run {
                buttons.push(self.routine_write_button(
                    &probe_id,
                    &action.label,
                    (job, Action::Run, None),
                    buttons.is_empty(),
                    palette,
                    cx,
                ));
            }
        }
        if let Some(key) = need
            .filter(|need| need.is_ask())
            .and_then(|need| need.key.as_deref())
        {
            buttons.push(self.routine_write_button(
                &format!("{prefix}-done"),
                "Done",
                (job, Action::Ask, Some(key)),
                buttons.is_empty(),
                palette,
                cx,
            ));
        }
        let stopped = job.state == State::Error && !job.repairing();
        if stopped && !need.is_some_and(Need::is_ask) {
            if repair.is_some_and(|repair| repair.enabled) {
                buttons.push(self.routine_write_button(
                    &format!("{prefix}-repair"),
                    "Let Pantheon fix it",
                    (job, Action::Repair, Some("now")),
                    buttons.is_empty(),
                    palette,
                    cx,
                ));
            } else if need.is_none() && self.gateway_features.contains("routines_needs_you") {
                buttons.push(self.routine_write_button(
                    &format!("{prefix}-run"),
                    "Run again",
                    (job, Action::Run, None),
                    buttons.is_empty(),
                    palette,
                    cx,
                ));
            }
        }
        if job.review.is_some() {
            for (id, label, action) in [
                ("keep", "Keep running", Action::Keep),
                ("pause", "Pause", Action::Pause),
            ] {
                buttons.push(self.routine_write_button(
                    &format!("{prefix}-{id}"),
                    label,
                    (job, action, None),
                    false,
                    palette,
                    cx,
                ));
            }
        }
        if let Some(session) = repair
            .and_then(|repair| repair.session_id.clone())
            .filter(|_| from_repair)
            .or_else(|| need.and_then(|need| need.session_id.clone()))
        {
            buttons.push(self.session_link(
                &format!("{prefix}-session"),
                if from_repair {
                    "See what Pantheon tried"
                } else {
                    "Open run"
                },
                session,
                palette,
                cx,
            ));
        }
        column()
            .gap(px(8.))
            .children(self.routines.unsent.get(&job.id).map(|answer| {
                page_ui::small(
                    format!("“{answer}” did not go through. Try again."),
                    palette,
                )
                .text_color(palette.error)
            }))
            .child(row().gap(px(8.)).flex_wrap().children(buttons))
    }

    /// The card on top of a job that needs the person.
    pub(super) fn routine_need_card(
        &self,
        job: &Routine,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        page_ui::card(palette)
            .p(px(20.))
            .gap(px(12.))
            .children(probe::region(&self.probe, "routine-ask", None))
            .child(self.routine_need(job, palette))
            .child(self.routine_answers(job, "routine-ask", palette, cx))
    }

    /// One quiet card about self-repair: looking into it, checking a fix, fixed, or not a problem.
    pub(super) fn routine_repair_line(
        &self,
        repair: &Repair,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let headline = repair.headline.clone()?;
        if repair.status.as_deref() == Some("needs_you") {
            return None; // the ask card says it
        }
        let active = repair.active();
        let when = repair.at.as_deref().map(when_label);
        Some(
            page_ui::card(palette)
                .gap(px(4.))
                .children(probe::region(&self.probe, "routine-repair", None))
                .child(
                    row()
                        .gap(px(8.))
                        .items_center()
                        .child(div().size(px(6.)).flex_none().rounded_full().bg(if active {
                            palette.brand_ink
                        } else {
                            palette.muted
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .text_size(scaled(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .line_clamp(1)
                                .child(headline),
                        )
                        .when_some(when, |line, when| {
                            line.child(page_ui::small(when, palette).flex_none())
                        }),
                )
                .children(
                    [
                        repair.cause.as_ref(),
                        repair.changed.as_ref(),
                        repair.detail.as_ref(),
                    ]
                    .into_iter()
                    .flatten()
                    .map(|text| {
                        muted(text.clone(), palette)
                            .pl(px(14.))
                            .text_size(scaled(13.))
                            .line_clamp(3)
                    }),
                )
                .when_some(repair.session_id.clone().filter(|_| !active), |line, id| {
                    line.child(row().pl(px(14.)).pt(px(4.)).child(self.session_link(
                        "routine-repair-session",
                        "See what Pantheon did",
                        id,
                        palette,
                        cx,
                    )))
                }),
        )
    }

    /// A routine action button, enabled only when the snapshot allows it; `primary` takes the accent.
    pub(super) fn routine_write_button(
        &self,
        probe_id: &str,
        label: &str,
        (job, action, value): (&Routine, Action, Option<&str>),
        primary_style: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let request = Write {
            action,
            id: job.id.clone(),
            value: value.map(str::to_owned),
        };
        let enabled = self.routines.manageable()
            && self
                .routines
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| request.allowed(snapshot));
        let answers = job.attention()
            && matches!(
                action,
                Action::Ask | Action::Keep | Action::Pause | Action::Run | Action::Repair
            );
        let words = label.to_owned();
        self.hub_button(
            probe_id.to_owned(),
            label.to_owned(),
            enabled,
            palette,
            move |app, window, cx| {
                // The button may go with its card: the page keeps the keys.
                if app.visible_page().is_some() {
                    app.overlay_focus.focus(window);
                }
                let request = Write {
                    action: request.action,
                    id: request.id.clone(),
                    value: request.value.clone(),
                };
                if answers {
                    app.answer_routine(request, words.clone(), cx)
                } else {
                    app.write_routine(request, cx)
                }
            },
            cx,
        )
        .when(enabled && primary_style, |button| lead(button, palette))
    }
}

/// The one action the card is for.
pub(super) fn lead(button: Stateful<Div>, palette: Palette) -> Stateful<Div> {
    button
        .border_color(transparent_black())
        .bg(palette.brand)
        .text_color(palette.on_brand)
        .hover(move |style| style.bg(palette.brand.opacity(0.88)))
}

/// `5h ago`, or the date when the clock it was read on is unknown.
pub(super) fn when_label(iso: &str) -> String {
    relative_time(iso, now()).unwrap_or_else(|| display_time(iso))
}
