//! What a routine needs from the person (an ask, with its buttons) and what Pantheon's self-repair
//! is doing about it. Plain words only: the subject names the action, the body says what to do.
use super::Workspace;
use crate::{
    probe,
    theme::Palette,
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::routines::{Action, Need, Repair, Routine, State, Write, display_time};

impl Workspace {
    /// The card on top of a routine that needs the person: an ask or a failure nobody is fixing.
    pub(super) fn routine_need_card(
        &self,
        job: &Routine,
        need: &Need,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut buttons = row().gap(px(8.)).flex_wrap().pt(px(4.));
        for (index, action) in need.actions.iter().enumerate() {
            let probe_id = format!("routine-ask-action-{index}");
            let button = if let Some(url) = action.link() {
                let url = url.to_owned();
                self.hub_button(
                    probe_id,
                    action.label.clone(),
                    true,
                    palette,
                    move |_, _, cx| cx.open_url(&url),
                    cx,
                )
                .when(index == 0, |button| primary(button, palette))
            } else if action.run {
                self.routine_write_button(
                    &probe_id,
                    &action.label,
                    (job, Action::Run, None),
                    index == 0,
                    palette,
                    cx,
                )
            } else {
                continue;
            };
            // The first action is the one he came for: the page's one accent.
            buttons = buttons.child(button);
        }
        if let Some(key) = need.key.as_deref().filter(|_| need.is_ask()) {
            buttons = buttons.child(self.routine_write_button(
                "routine-ask-done",
                "Done",
                (job, Action::Ask, Some(key)),
                need.actions.is_empty(),
                palette,
                cx,
            ));
        }
        let repair = job.repair.as_ref();
        if !need.is_ask()
            && repair.is_some_and(|repair| repair.enabled && !repair.active())
            && job.state == State::Error
        {
            buttons = buttons.child(self.routine_write_button(
                "routine-repair-now",
                "Let Pantheon fix it",
                (job, Action::Repair, Some("now")),
                true,
                palette,
                cx,
            ));
        }
        if let Some(session) = repair
            .and_then(|repair| repair.session_id.clone())
            .filter(|_| need.source.as_deref() == Some("repair"))
            .or_else(|| need.session_id.clone())
        {
            buttons = buttons.child(self.session_link(
                "routine-ask-session",
                if need.source.as_deref() == Some("repair") {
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
            .relative()
            .gap(px(4.))
            .p(px(16.))
            .rounded(px(10.))
            .bg(palette.elevated)
            // A hairline so the card holds its edge where `elevated` sits close to the page.
            .border_1()
            .border_color(palette.hairline)
            .children(probe::region(&self.probe, "routine-ask", None))
            .child(
                div()
                    .text_size(crate::theme::scaled(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(need.headline().to_owned()),
            )
            .when_some(need.text(), |card, text| {
                card.child(
                    div()
                        .text_size(crate::theme::scaled(13.))
                        .line_clamp(4)
                        .child(text.to_owned()),
                )
            })
            .when_some(need.note.as_ref(), |card, note| {
                card.child(
                    muted(note.clone(), palette)
                        .text_size(crate::theme::scaled(12.))
                        .line_clamp(2),
                )
            })
            .child(buttons)
    }

    /// One quiet line about self-repair: looking into it, checking a fix, fixed, or not a problem.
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
        let when = repair.at.as_deref().map(display_time);
        Some(
            column()
                .relative()
                .gap(px(4.))
                .py(px(4.))
                .children(probe::region(&self.probe, "routine-repair", None))
                .child(
                    row()
                        .gap(px(8.))
                        .items_center()
                        .child(div().size(px(6.)).flex_none().rounded_full().bg(if active {
                            palette.brand
                        } else {
                            palette.muted
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(crate::theme::scaled(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .line_clamp(1)
                                .child(headline),
                        )
                        .when_some(when, |line, when| {
                            line.child(
                                muted(when, palette)
                                    .flex_none()
                                    .text_size(crate::theme::scaled(12.)),
                            )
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
                            .text_size(crate::theme::scaled(12.))
                            .line_clamp(3)
                    }),
                )
                .when_some(repair.session_id.clone().filter(|_| !active), |line, id| {
                    line.child(row().pl(px(6.)).child(self.session_link(
                        "routine-repair-session",
                        "See what Pantheon did",
                        id,
                        palette,
                        cx,
                    )))
                }),
        )
    }

    /// Self-repair on or off for this routine (in its controls).
    pub(super) fn routine_repair_controls(
        &self,
        job: &Routine,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let repair = job.repair.as_ref()?;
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
        let option =
            |value: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
                if repair.enabled == on {
                    selected(label)
                } else {
                    self.routine_write_button(
                        &format!("routine-repair-{value}"),
                        label,
                        (job, Action::Repair, Some(value)),
                        false,
                        palette,
                        cx,
                    )
                    .into_any_element()
                }
            };
        Some(
            column()
                .gap(px(4.))
                .child(muted("Self-repair", palette).text_size(crate::theme::scaled(12.)))
                .child(
                    row()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(option("on", "On", true, cx))
                        .child(option("off", "Off", false, cx)),
                ),
        )
    }

    /// A routine action button, enabled only when the snapshot allows it; `primary` takes the accent.
    fn routine_write_button(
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
        let enabled = self.routines.writable()
            && self
                .routines
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| request.allowed(snapshot));
        self.hub_button(
            probe_id.to_owned(),
            label.to_owned(),
            enabled,
            palette,
            move |app, _, cx| {
                app.write_routine(
                    Write {
                        action: request.action,
                        id: request.id.clone(),
                        value: request.value.clone(),
                    },
                    cx,
                )
            },
            cx,
        )
        .when(enabled && primary_style, |button| primary(button, palette))
    }
}

fn primary(button: Stateful<Div>, palette: Palette) -> Stateful<Div> {
    button
        .px(px(12.))
        .rounded(px(6.))
        .bg(palette.brand)
        .text_color(palette.on_brand)
        .hover(move |style| style.bg(palette.brand.opacity(0.88)))
}
