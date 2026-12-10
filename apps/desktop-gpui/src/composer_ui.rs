use crate::{
    probe::{self, Control},
    theme::{CONTENT_PAD, Palette},
    ui::{button, column, muted, row},
    workspace::{Boot, Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{landing, wire::PromptKind};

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
        let editor = tile.draft.read(cx);
        !editor.expanded && editor.text.is_empty() && !(tile.has_thread() && tile.pane_focused)
    }

    pub(crate) fn composer(
        &self,
        tile: &Tile,
        palette: Palette,
        landing: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let compact = self.composer_compact(tile, cx);
        let probe = if tile.key == self.active {
            self.probe.clone()
        } else {
            None
        };
        let disabled = !self.can_send_tile(tile) || (tile.draft.read(cx).text.trim().is_empty() && tile.images.is_empty());
        let key = tile.key;
        let model = tile
            .session
            .as_ref()
            .and_then(|session| session.info.model.clone())
            .or_else(|| tile.draft_model.as_ref().map(|choice| choice.model.clone()))
            .or_else(|| self.landing_model.clone());
        let compact_landing = compact && landing;
        let edge = if crate::mvp::MVP {
            0.
        } else {
            landing::COMPOSER_EDGE
        };
        // The spectrum edge blends with the stage below the opaque card.
        let mut fill = div()
            .absolute()
            .inset_0()
            .bottom(px(edge))
            .bg(palette.composer);
        if crate::mvp::MVP {
            fill = fill.border_t_1().border_color(palette.line);
        } else {
            if self.archie.is_some() {
                fill = fill
                    .bottom_0()
                    .rounded(px(9.))
                    .border_1()
                    .border_color(palette.line);
            }
            fill.style().corner_radii.top_left = Some(px(9.).into());
            fill.style().corner_radii.top_right = Some(px(9.).into());
        }
        column()
            .relative()
            .w_full()
            .gap(px(8.))
            .child(self.status_stack(tile, palette, cx))
            .when_some(tile.notice.clone(), |view, notice| {
                view.child(muted(notice, palette).text_color(palette.error))
            })
            .when_some(tile.submission.recovery(), |view, recovery| {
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
            })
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
            .child(
                column()
                    .relative()
                    .when(!compact && !self.tight_composer, |card| {
                        card.min_h(px(landing::COMPOSER_CARD_MIN + edge))
                    })
                    .child(fill)
                    .px(px(if !landing && self.tight_composer {
                        12.
                    } else {
                        CONTENT_PAD
                    }))
                    .pt(px(if compact {
                        6.
                    } else {
                        landing::COMPOSER_PADDING
                    }))
                    .pb(px(if compact_landing {
                        6.
                    } else if compact {
                        6. + edge
                    } else {
                        landing::COMPOSER_PADDING + edge
                    }))
                    .gap(px(landing::COMPOSER_GAP))
                    .child(
                        row()
                            .h(px(landing::COMPOSER_ROW))
                            .gap(px(5.))
                            .children(self.session_cwd_chip(tile, palette))
                            .when(tile.key == self.active, |header| {
                                header.children(self.approval_chip(false, palette, cx))
                            })
                            .child(div().min_w_0().flex_1())
                            .when_some(model.clone(), |header, model| {
                                header.child(self.model_pill(tile, model, palette, cx))
                            })
                            .children(self.effort_chip(tile, palette, cx)),
                    )
                    .when(self.archie.is_none() && !crate::mvp::MVP, |card| {
                        card.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(landing::COMPOSER_EDGE))
                                .flex()
                                .opacity(if self.landing_focus { 0.8 } else { 0.4 })
                                .child(div().w(relative(0.84135)).h_full().bg(linear_gradient(
                                    90.,
                                    linear_color_stop(palette.brand, 0.),
                                    linear_color_stop(gpui::rgb(0xaa1515), 1.),
                                )))
                                .child(div().flex_1().h_full().bg(linear_gradient(
                                    90.,
                                    linear_color_stop(gpui::rgb(0xaa1515), 0.),
                                    linear_color_stop(gpui::rgb(0xddd61c), 1.),
                                ))),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .when(compact, |lane| lane.items_center())
                            .when(compact_landing, |lane| {
                                lane.relative().items_center().children(probe::region(
                                    &probe,
                                    "compact-input-row",
                                    None,
                                ))
                            })
                            .when(!compact, |lane| lane.flex_col())
                            .gap(px(if compact { 4. } else { landing::COMPOSER_GAP }))
                            .when(compact, |lane| {
                                lane.child(div().flex_none().w(px(24.)).child(crate::theme::icon(
                                    "plus",
                                    "+",
                                    palette.ink.opacity(0.70),
                                    20.,
                                    self.portal_icons,
                                )))
                            })
                            .when(!tile.images.is_empty(), |lane| {
                                lane.child(
                                    row().flex_wrap().gap(px(6.)).children(
                                        tile.images.iter().enumerate().map(|(index, image)| {
                                            let id = image.id;
                                            let ready = image.staged.is_some();
                                            button(
                                                ("remove-image", id as usize),
                                                if ready {
                                                    format!("Image {} ✓  ×", index + 1)
                                                } else {
                                                    format!("Image {}  ×", index + 1)
                                                },
                                                palette,
                                            )
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if let Some(tile) = app.tile_mut(key) {
                                                    tile.images.retain(|image| image.id != id);
                                                }
                                                cx.notify();
                                            }))
                                        }),
                                    ),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .when(compact, |editor| editor.flex_1())
                                    .child(tile.draft.clone())
                                    .when(
                                        tile.running
                                            && !compact
                                            && !tile.draft.read(cx).expanded
                                            && tile.draft.read(cx).text.is_empty(),
                                        |editor| editor.child(div().h(px(24.))),
                                    ),
                            )
                            .child(
                                row()
                                    .gap(px(6.))
                                    .when(compact, |footer| footer.flex_none())
                                    .when(!compact, |footer| {
                                        footer
                                            .h(px(landing::COMPOSER_ROW))
                                            .child(crate::theme::icon(
                                                "plus",
                                                "+",
                                                palette.ink.opacity(0.70),
                                                20.,
                                                self.portal_icons,
                                            ))
                                            .child(div().w(px(12.)))
                                    })
                                    .child(crate::theme::icon(
                                        "mic",
                                        "♩",
                                        palette.ink.opacity(0.64),
                                        18.,
                                        self.portal_icons,
                                    ))
                                    .when(!compact, |footer| footer.child(div().flex_1()))
                                    .child(if tile.running {
                                        button(
                                            "interrupt",
                                            if tile.interrupting {
                                                "Stopping…"
                                            } else {
                                                "Stop"
                                            },
                                            palette,
                                        )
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
                                        .h(px(26.))
                                        .px(px(4.))
                                        .gap(px(5.))
                                        .when(crate::mvp::MVP, |b| b.rounded(px(0.)))
                                        .text_size(px(12.))
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded(px(if crate::mvp::MVP { 0. } else { 2. }))
                                                .bg(palette.ink),
                                        )
                                        .on_click(
                                            cx.listener(move |app, _, _, cx| {
                                                app.activate_tile(key, cx);
                                                app.interrupt(cx);
                                            }),
                                        )
                                    } else {
                                        button("send", "Send", palette)
                                            .h(px(24.))
                                            .px(px(4.))
                                            .gap(px(5.))
                                            .when(crate::mvp::MVP, |b| b.rounded(px(0.)))
                                            .text_size(px(12.))
                                            .text_color(palette.ink.opacity(if disabled {
                                                0.64
                                            } else {
                                                1.
                                            }))
                                            .child(crate::theme::icon(
                                                "corner-down-left",
                                                "↵",
                                                palette.ink.opacity(0.64),
                                                16.,
                                                self.portal_icons,
                                            ))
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
                                            .when(!disabled, |b| {
                                                b.on_click(cx.listener(move |app, _, _, cx| {
                                                    app.activate_tile(key, cx);
                                                    app.click_send(cx);
                                                }))
                                            })
                                    }),
                            ),
                    ),
            )
    }
}
