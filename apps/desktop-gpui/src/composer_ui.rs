use crate::{
    probe::{self, Control},
    theme::{CONTENT_PAD, Palette},
    ui::{button, column, muted, row},
    workspace::{Boot, Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::wire::PromptKind;

impl Workspace {
    pub(crate) fn session_cwd_chip(&self, tile: &Tile, palette: Palette) -> Option<Div> {
        let cwd = tile.cwd.as_deref()?;
        let name = cwd
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(cwd);
        let ink = palette.ink.opacity(0.64);
        Some(
            row()
                .gap(px(4.))
                .max_w(px(160.))
                .child(crate::theme::icon(
                    "folder",
                    "▱",
                    ink,
                    12.,
                    self.portal_icons,
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(ink)
                        .child(name.to_owned()),
                ),
        )
    }

    pub(crate) fn composer_compact(&self, tile: &Tile, cx: &App) -> bool {
        let _ = (tile, cx);
        true
    }

    pub(crate) fn composer(
        &self,
        tile: &Tile,
        palette: Palette,
        landing: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let probe = if tile.key == self.active {
            self.probe.clone()
        } else {
            None
        };
        let disabled = tile.staging
            || tile
                .images
                .iter()
                .any(|image| image.uploading || image.error.is_some())
            || !self.can_send_tile(tile)
            || (tile.draft.read(cx).text.trim().is_empty() && tile.images.is_empty());
        let key = tile.key;
        let width = tile.composer_width.clone();
        let workspace = cx.entity().downgrade();
        let model = tile
            .draft_model
            .as_ref()
            .map(|choice| choice.model.clone())
            .or_else(|| {
                tile.session
                    .as_ref()
                    .and_then(|session| session.info.model.clone())
            })
            .or_else(|| self.landing_model.clone())
            .unwrap_or_default();
        column()
            .relative()
            .w_full()
            .items_center()
            .px(px(0.))
            .gap(px(8.))
            .child(self.status_stack(tile, palette, cx))
            .when_some(
                tile.notice.clone().filter(|_| {
                    !tile.optimistic.as_ref().is_some_and(|send| {
                        matches!(
                            send.phase,
                            hermes_desktop_gpui::optimistic_send::Phase::Failed { .. }
                        )
                    })
                }),
                |view, notice| view.child(muted(notice, palette).text_color(palette.error)),
            )
            .when_some(
                tile.submission
                    .recovery()
                    .filter(|_| tile.optimistic.is_none()),
                |view, recovery| {
                    view.child(
                        row()
                            .justify_between()
                            .gap(px(10.))
                            .child(muted(
                                if recovery.uncertain {
                                    "Submission outcome unknown"
                                } else {
                                    "Text recovered"
                                },
                                palette,
                            ))
                            .child(if recovery.uncertain {
                                button("copy-recovered", "Copy submitted text", palette)
                                    .on_click(cx.listener(|app, _, _, cx| app.copy_uncertain(cx)))
                            } else {
                                button("recover", "Restore draft", palette)
                                    .on_click(cx.listener(|app, _, _, cx| app.restore_text(cx)))
                            }),
                    )
                },
            )
            .when(
                self.boot != Boot::Reconnecting
                    && tile.stored.is_some()
                    && tile.session.is_none()
                    && !tile.refreshing,
                |view| {
                    view.child(
                        button("retry-session", "Reopen chat", palette)
                            .on_click(cx.listener(|app, _, _, cx| app.reopen(cx))),
                    )
                },
            )
            .children(
                tile.pending
                    .iter()
                    .filter(|pending| pending.status == "queued")
                    .map(|pending| muted(format!("Queued · {}", pending.text), palette).px(px(8.))),
            )
            .children(tile.prompts.iter().take(3).map(|prompt| {
                let label = if prompt.kind == PromptKind::Approval {
                    "Approval required"
                } else {
                    "Clarification needed"
                };
                let detail = if prompt.kind == PromptKind::Approval {
                    prompt.command.as_ref().or(prompt.description.as_ref())
                } else {
                    prompt.question.as_ref()
                }
                .cloned()
                .unwrap_or_default();
                let embedded = prompt.multi_select != Some(true) && prompt.edit.is_none();
                let can_answer = !tile.refreshing && tile.answering.is_none() && embedded;
                column()
                    .bg(palette.elevated)
                    .rounded(px(if crate::mvp::MVP { 0. } else { 6. }))
                    .p(px(12.))
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                    .child(div().child(detail))
                    .when(!embedded, |card| {
                        card.child(muted("Answer this prompt in Hermes Desktop.", palette))
                    })
                    .when(can_answer, |card| {
                        if prompt.kind == PromptKind::Clarify && prompt.choices.is_empty() {
                            let id = prompt.prompt_id.clone();
                            let answer_id = id.clone();
                            return card.child(
                                row()
                                    .gap(px(8.))
                                    .child(div().flex_1().child(tile.clarify.clone()))
                                    .child(button("answer", "Answer", palette).on_click(
                                        cx.listener(move |app, _, _, cx| {
                                            app.send_clarification(answer_id.clone(), cx)
                                        }),
                                    ))
                                    .child(button("skip-answer", "Skip", palette).on_click(
                                        cx.listener(move |app, _, _, cx| {
                                            app.answer(id.clone(), String::new(), cx)
                                        }),
                                    )),
                            );
                        }
                        card.child(row().gap(px(6.)).flex_wrap().children(
                            prompt.choices.iter().enumerate().map(|(index, choice)| {
                                let id = prompt.prompt_id.clone();
                                let choice = choice.clone();
                                let label = match (prompt.kind, choice.as_str()) {
                                    (PromptKind::Approval, "once") => "Allow once",
                                    (PromptKind::Approval, "session") => "Allow for session",
                                    (PromptKind::Approval, "always") => "Always allow",
                                    (PromptKind::Approval, "deny") => "Deny",
                                    _ => choice.as_str(),
                                }
                                .to_owned();
                                button(
                                    SharedString::from(format!("choice:{id}:{index}")),
                                    label,
                                    palette,
                                )
                                .on_click(cx.listener(
                                    move |app, _, _, cx| app.answer(id.clone(), choice.clone(), cx),
                                ))
                            }),
                        ))
                    })
            }))
            // A fixed-height footer keeps activity changes from moving the transcript.
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(32.))
                    .flex_none()
                    .child(
                        div()
                            .absolute()
                            .right(px(8.))
                            .bottom(px(2.))
                            .child(self.activity_bar(tile, palette, cx)),
                    )
                    .when(self.activity_open == Some(key), |view| {
                        view.child(self.activity_popover(tile, palette, cx))
                    }),
            )
            .child(
                column()
                    .w_full()
                    .relative()
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                let before = width.get() >= px(540.);
                                width.set(bounds.size.width);
                                if before != (bounds.size.width >= px(540.)) {
                                    let workspace = workspace.clone();
                                    window.on_next_frame(move |_, cx| {
                                        let _ = workspace.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .on_drop(cx.listener(move |app, paths: &ExternalPaths, _, cx| {
                        app.attach_paths(key, paths.paths().to_vec(), cx);
                        cx.stop_propagation();
                    }))
                    .border_t_1()
                    .border_color(palette.line.opacity(0.55))
                    .children(probe::region(&probe, "composer-input-surface", None))
                    .px(px(if !landing && self.tight_composer {
                        12.
                    } else {
                        CONTENT_PAD
                    }))
                    .py(px(12.))
                    .gap(px(10.))
                    .when(!tile.images.is_empty(), |card| {
                        card.child(self.attachment_chips(tile, palette, cx))
                    })
                    .child(tile.draft.clone())
                    .child(
                        row()
                            .gap(px(6.))
                            .flex_wrap()
                            .child(
                                button("attach-files", "", palette)
                                    .size(px(28.))
                                    .px(px(0.))
                                    .justify_center()
                                    .child(crate::theme::icon(
                                        "plus",
                                        "+",
                                        palette.muted,
                                        18.,
                                        self.portal_icons,
                                    ))
                                    .tooltip(move |_, cx| hint("Attach files", palette, cx))
                                    .relative()
                                    .children(probe::region(&probe, "composer-attach", None))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.pick_attachments(key, cx)
                                    })),
                            )
                            .child(self.dictation_button(tile, palette, cx))
                            .child(div().flex_1())
                            .child(self.model_pill(tile, model, palette, cx))
                            .when(tile.composer_width.get() >= px(540.), |footer| {
                                footer.child(
                                    div()
                                        .w(px(180.))
                                        .h(px(50.))
                                        .children(self.effort_chip(tile, palette, cx)),
                                )
                            })
                            .when(tile.running, |footer| {
                                footer.child(
                                    button(
                                        "interrupt",
                                        if tile.interrupting {
                                            "Stopping…"
                                        } else {
                                            "Stop"
                                        },
                                        palette,
                                    )
                                    // One height and type size with Send/Steer.
                                    .h(px(28.))
                                    .px(px(8.))
                                    .text_size(px(12.))
                                    .relative()
                                    .track_focus(&tile.stop_focus)
                                    .children(probe::region(
                                        &probe,
                                        "stop",
                                        Some(Control {
                                            role: "button",
                                            name: "Stop".into(),
                                            focus: tile.stop_focus.clone(),
                                            disabled: tile.interrupting,
                                        }),
                                    ))
                                    .on_click(cx.listener(
                                        move |app, _, _, cx| {
                                            app.activate_tile(key, cx);
                                            app.interrupt(cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                button(
                                    "send",
                                    if tile.running { "Steer" } else { "Send" },
                                    palette,
                                )
                                .h(px(28.))
                                .px(px(8.))
                                .text_size(px(12.))
                                .text_color(palette.ink.opacity(if disabled { 0.45 } else { 1. }))
                                .tooltip(move |_, cx| {
                                    hint("Enter to send or steer · Alt+Enter to queue", palette, cx)
                                })
                                .relative()
                                .track_focus(&tile.send_focus)
                                .children(probe::region(
                                    &probe,
                                    "send",
                                    Some(Control {
                                        role: "button",
                                        name: "Send".into(),
                                        focus: tile.send_focus.clone(),
                                        disabled,
                                    }),
                                ))
                                .when(!disabled, |button| {
                                    button.on_click(cx.listener(move |app, _, _, cx| {
                                        app.activate_tile(key, cx);
                                        app.click_send(cx);
                                    }))
                                }),
                            ),
                    ),
            )
    }
}

pub(crate) fn hint(text: impl Into<SharedString>, palette: Palette, cx: &mut App) -> AnyView {
    crate::shell_widgets::tooltip_view(text, palette, cx)
}
