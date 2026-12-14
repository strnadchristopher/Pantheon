use crate::{
    probe::{self, Control},
    theme::{CONTENT_PAD, Palette},
    ui::{button, column, muted, row},
    workspace::{Boot, Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::wire::PromptKind;

#[path = "strike.rs"]
mod strike;
pub(crate) use strike::Strike;
const COMPACT_TOOLBAR_WIDTH: f32 = 610.;

/// A session picked up by its chat header or sidebar row. Dropped on a
/// composer it inserts `reference`.
#[derive(Clone)]
pub(crate) struct SessionDrag {
    reference: String,
    title: String,
    palette: Palette,
}

/// The chip that follows the pointer. GPUI paints a drag view at the pointer
/// less the grab offset, so the offset is padded back in to keep it at the pointer.
pub(crate) struct SessionDragPreview {
    drag: SessionDrag,
    grab: Point<Pixels>,
}

pub(crate) fn session_drag_preview(
    drag: &SessionDrag,
    grab: Point<Pixels>,
    _: &mut Window,
    cx: &mut App,
) -> Entity<SessionDragPreview> {
    let drag = drag.clone();
    cx.new(|_| SessionDragPreview { drag, grab })
}

impl Render for SessionDragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let palette = self.drag.palette;
        let chip = row()
            .gap(px(6.))
            .h(px(28.))
            .max_w(px(280.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.brand_ink.opacity(0.5))
            .shadow_md()
            .text_size(px(12.5))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.brand_ink)
                    .child("@"),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.ink)
                    .child(self.drag.title.clone()),
            );
        div()
            .pl(self.grab.x + px(10.))
            .pt(self.grab.y + px(10.))
            .child(chip)
    }
}

impl Workspace {
    /// The drag payload for a stored session, when it can be referenced.
    pub(crate) fn session_drag(
        &self,
        session_id: &str,
        title: &str,
        profile: Option<&str>,
        palette: Palette,
    ) -> Option<SessionDrag> {
        let profile = profile
            .filter(|name| !name.trim().is_empty())
            .or(self.profile_name.as_deref());
        let reference = hermes_desktop_gpui::session_ref::token(profile, session_id)?;
        let title = match title.trim() {
            "" => "Untitled chat".to_owned(),
            title => title.to_owned(),
        };
        Some(SessionDrag {
            reference,
            title,
            palette,
        })
    }

    fn drop_session(
        &mut self,
        key: u64,
        drag: &SessionDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .map(|tile| tile.draft.clone())
        else {
            return;
        };
        self.activate_tile(key, cx);
        draft.update(cx, |editor, cx| {
            editor.insert_reference(&drag.reference, window, cx);
        });
    }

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
                    "",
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
            || tile.draft.read(cx).is_composing()
            || tile
                .images
                .iter()
                .any(|image| image.uploading || image.error.is_some())
            || !self.can_send_tile(tile)
            || (tile.draft.read(cx).text.trim().is_empty() && tile.images.is_empty());
        let key = tile.key;
        let width = tile.composer_width.clone();
        let compact = width.get() < px(COMPACT_TOOLBAR_WIDTH);
        let workspace = cx.entity().downgrade();
        let inset = if !landing && self.tight_composer {
            12.
        } else {
            CONTENT_PAD
        };
        let strike = tile.strike.clone();
        strike.update(cx, |key, _| {
            key.configure(tile, palette, disabled, inset, probe.clone())
        });
        let instruments = row()
            .min_w_0()
            .gap(px(4.))
            .justify_end()
            .when(compact, |r| r.w_full().flex_wrap())
            .child(self.model_pill(tile, palette, cx))
            .children(self.effort_chip(tile, palette, cx))
            .children(self.subscription_trigger(tile, palette, cx));
        let mut instruments = Some(instruments);
        let dock = self.praxis_dock(tile, palette, cx);
        let progress = dock.as_ref().map(|_| self.praxis_progress(tile));
        let cards = self.session_cards(tile, palette, cx);
        column()
            .relative()
            .w_full()
            .items_center()
            .px(px(0.))
            .gap(px(8.))
            .child(self.status_stack(tile, palette, cx))
            .children(self.voice_panel(tile, palette, cx))
            .when_some(tile.notice.clone(), |view, notice| {
                view.child(muted(notice, palette).text_color(palette.error))
            })
            .when_some(
                tile.model_confirm.clone().filter(|ask| {
                    !tile.running
                        && tile
                            .session
                            .as_ref()
                            .is_some_and(|session| session.session_id == ask.session)
                }),
                |view, ask| {
                    view.child(
                        row()
                            .w_full()
                            .justify_between()
                            .gap(px(10.))
                            .child(muted(ask.message, palette).flex_1())
                            .child(
                                row()
                                    .gap(px(6.))
                                    .child(
                                        button("model-confirm-keep", "Keep current model", palette)
                                            .on_click(
                                                cx.listener(|app, _, _, cx| app.keep_model(cx)),
                                            ),
                                    )
                                    .child(
                                        button("model-confirm-switch", "Switch anyway", palette)
                                            .on_click(
                                                cx.listener(|app, _, _, cx| app.confirm_model(cx)),
                                            ),
                                    ),
                            ),
                    )
                },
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
                Self::queued_previews(&tile.pending)
                    .into_iter()
                    .enumerate()
                    .map(|(index, preview)| {
                        muted(preview, palette)
                            .relative()
                            .children(
                                probe
                                    .as_ref()
                                    .map(|p| p.region(format!("queued-preview/{index}"), None)),
                            )
                            .max_w_full()
                            .px(px(8.))
                            .min_w_0()
                            .h(px(18.))
                            .line_height(px(18.))
                            .line_clamp(1)
                            .text_ellipsis()
                    }),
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
                                .relative()
                                .children(probe::region(
                                    &probe,
                                    format!("composer-prompt/{choice}"),
                                    None,
                                ))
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
                // The live Praxis run docks above the session cards, which
                // sit flush on the input's top edge.
                column().w_full().children(dock).children(cards).child(
                    column()
                        .w_full()
                        .relative()
                        .child(
                            canvas(
                                move |bounds, window, _| {
                                    let before = width.get() < px(COMPACT_TOOLBAR_WIDTH);
                                    width.set(bounds.size.width);
                                    if before != (bounds.size.width < px(COMPACT_TOOLBAR_WIDTH)) {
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
                        .on_drop(cx.listener(move |app, drag: &SessionDrag, window, cx| {
                            app.drop_session(key, drag, window, cx);
                            cx.stop_propagation();
                        }))
                        .border_t_1()
                        .border_color(palette.line.opacity(0.55))
                        .when(palette.glass, |card| {
                            card.bg(palette.elevated.opacity(0.28))
                        })
                        .drag_over::<SessionDrag>(move |style, _, _, _| {
                            style
                                .bg(palette.brand_ink.opacity(0.08))
                                .border_color(palette.brand_ink.opacity(0.7))
                        })
                        .children(progress.map(|progress| {
                            crate::workspace::praxis_ui::progress_meter(
                                key, progress, palette, &probe,
                            )
                        }))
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
                        .when(cfg!(windows) && palette.dark && palette.glass, |card| {
                            // Keep the text opaque. A small optical correction for
                            // bright body copy only, leaving secondary ink alone.
                            card.text_color(Hsla {
                                l: palette.ink.l.min(0.915),
                                ..palette.ink
                            })
                        })
                        .when(
                            cfg!(windows)
                                && probe.is_some()
                                && std::env::var_os("PARITY_TYPE_FACE").is_some(),
                            |card| {
                                let family = match std::env::var("PARITY_TYPE_FACE").as_deref() {
                                    Ok("variable") => "Segoe UI Variable Text",
                                    Ok("segoe") => "Segoe UI",
                                    _ => "Geist",
                                };
                                card.child(
                                    column()
                                        .font_family(family)
                                        .font_weight(FontWeight::NORMAL)
                                        .text_size(px(hermes_desktop_gpui::landing::CHAT_TEXT))
                                        .line_height(px(hermes_desktop_gpui::landing::CHAT_LINE))
                                        .child(
                                            div().text_color(palette.ink).child(
                                                "Bright letters on glass. Il1 O0 Wm 0123456789",
                                            ),
                                        )
                                        .child(div().text_color(palette.muted).child(
                                            "Bright letters on glass. Il1 O0 Wm 0123456789",
                                        )),
                                )
                            },
                        )
                        .child(self.slash_keys(key, tile.draft.clone().into_any_element(), cx))
                        .children(self.slash_popover(tile, palette, cx))
                        .when(compact, |card| card.children(instruments.take()))
                        .child(
                            row()
                                .min_w_0()
                                .gap(px(if compact { 4. } else { 6. }))
                                .child(
                                    button("attach-files", "", palette)
                                        .size(px(28.))
                                        .flex_none()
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
                                .child(self.dictation_button(tile, palette, cx).flex_none())
                                .child(self.voice_button(tile, palette, cx).flex_none())
                                .child(div().flex_auto().min_w_0())
                                .children(instruments.take())
                                .when(tile.running, |footer| {
                                    let label = if tile.interrupting {
                                        "Stopping…"
                                    } else {
                                        "Stop"
                                    };
                                    let ink = palette.error;
                                    footer.child(
                                        div()
                                            .id("interrupt")
                                            .mr(px(if compact { 4. } else { 6. }))
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .rounded(px(8.))
                                            .bg(ink.opacity(0.09))
                                            .hover(move |s| s.bg(ink.opacity(0.15)))
                                            .active(move |s| s.bg(ink.opacity(0.22)))
                                            .border_1()
                                            .border_color(gpui::transparent_black())
                                            .focus(move |s| s.border_color(ink))
                                            .h(px(32.))
                                            .w(px(if compact { 32. } else { 76. }))
                                            .flex_none()
                                            .px_0()
                                            .justify_center()
                                            .gap(px(6.))
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(ink)
                                            .when(!compact && !tile.interrupting, |key| {
                                                key.child(
                                                    div().size(px(9.)).rounded(px(2.)).bg(ink),
                                                )
                                                .child("Stop")
                                            })
                                            .when(compact || tile.interrupting, |key| {
                                                key.child(div().relative().child(
                                                    crate::icons::icon(
                                                        if tile.interrupting {
                                                            "clock"
                                                        } else {
                                                            "stop"
                                                        },
                                                        ink,
                                                        14.,
                                                    ),
                                                ))
                                            })
                                            .tooltip(move |_, cx| hint(label, palette, cx))
                                            .relative()
                                            .track_focus(&tile.stop_focus)
                                            .children(probe::region(
                                                &probe,
                                                "stop",
                                                Some(Control {
                                                    role: "button",
                                                    name: label.into(),
                                                    focus: tile.stop_focus.clone(),
                                                    disabled: tile.interrupting,
                                                }),
                                            ))
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                app.activate_tile(key, cx);
                                                app.interrupt(cx);
                                            })),
                                    )
                                })
                                .child(
                                    div()
                                        .id(("send", key))
                                        .tab_index(0)
                                        .tab_stop(!disabled)
                                        .w(px(90.))
                                        .h(px(32.))
                                        .flex_none()
                                        .relative()
                                        .child(strike.clone())
                                        .on_hover(move |over, _, cx| {
                                            strike.update(cx, |s, cx| {
                                                s.hover = *over;
                                                cx.notify();
                                            })
                                        })
                                        .tooltip(move |_, cx| {
                                            hint(
                                                "Enter to send or steer · Alt+Enter to queue",
                                                palette,
                                                cx,
                                            )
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
                                        .when(disabled, |button| button.cursor_default())
                                        .when(!disabled, |button| {
                                            button
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |app, _, _, cx| {
                                                        app.press_key(key, true, cx)
                                                    }),
                                                )
                                                .on_mouse_up(
                                                    MouseButton::Left,
                                                    cx.listener(move |app, _, _, cx| {
                                                        app.press_key(key, false, cx)
                                                    }),
                                                )
                                                .on_mouse_up_out(
                                                    MouseButton::Left,
                                                    cx.listener(move |app, _, _, cx| {
                                                        app.press_key(key, false, cx)
                                                    }),
                                                )
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.activate_tile(key, cx);
                                                    app.click_send(cx);
                                                }))
                                        }),
                                ),
                        ),
                ),
            )
            .children(self.subscription_menu(tile, palette, compact, cx))
    }

    fn press_key(&self, key: u64, down: bool, cx: &mut Context<Self>) {
        if let Some(tile) = self.tabs.iter().find(|t| t.key == key) {
            tile.strike.update(cx, |s, cx| {
                if s.pressed != down {
                    s.pressed = down;
                    cx.notify();
                }
            });
        }
    }
}

pub(crate) fn hint(text: impl Into<SharedString>, palette: Palette, cx: &mut App) -> AnyView {
    crate::shell_widgets::tooltip_view(text, palette, cx)
}
