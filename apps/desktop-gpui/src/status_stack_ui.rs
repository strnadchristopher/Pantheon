//! The thin, session-owned shelf directly above the composer.
use crate::{
    activity_rows::{duration, mono_tail},
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::{Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::activity_state::Subagent;
use std::time::Duration;

fn title(text: impl Into<SharedString>, palette: Palette) -> Div {
    div()
        .w_full()
        .min_w_0()
        .truncate()
        .text_size(px(14.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.ink)
        .child(text.into())
}

impl Workspace {
    pub(crate) fn status_stack(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &tile.live_activity;
        let key = tile.key;
        let children: Vec<_> = state
            .subagents
            .values()
            .filter(|child| !child.terminal())
            .collect();
        let leaving: Vec<_> = state
            .subagents
            .values()
            .filter(|child| {
                child
                    .leaving_at
                    .is_some_and(|at| at.elapsed() < Duration::from_millis(180))
            })
            .collect();
        if leaving.is_empty()
            && children.is_empty()
            && state.todos.is_empty()
            && state.processes.is_empty()
            && state.git.is_none()
        {
            return div().into_any_element();
        }
        let collapsed = children.len() > 2 && !state.expanded.contains("subagents");
        let observed = tile.key == self.active;
        column()
            .id(("status-stack", key))
            .w_full()
            .max_h(px(360.))
            .overflow_y_scroll()
            .flex_shrink_0()
            .px(px(16.))
            .bg(palette.ink.opacity(0.025))
            .when(collapsed, |view| {
                view.child(
                    row()
                        .id(("subagents-summary", key))
                        .relative()
                        .min_h(px(38.))
                        .w_full()
                        .gap(px(8.))
                        .cursor_pointer()
                        .when(observed, |view| {
                            view.children(probe::region(
                                &self.probe,
                                "activity-subagents-summary",
                                None,
                            ))
                        })
                        .hover(|style| style.bg(palette.hover))
                        .child(muted("◌", palette))
                        .child(
                            title(format!("{} subagents working", children.len()), palette)
                                .flex_1(),
                        )
                        .child(muted("⌄", palette))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.toggle_stack(key, "subagents".into(), cx)
                        })),
                )
            })
            .when(!collapsed, |view| {
                view.when(children.len() > 2, |view| {
                    view.child(
                        button(("collapse-subagents", key), "Collapse subagents", palette)
                            .h(px(28.))
                            .text_size(px(12.))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.toggle_stack(key, "subagents".into(), cx)
                            })),
                    )
                })
                .children(
                    children
                        .iter()
                        .map(|child| self.subagent_bar(tile, child, palette, cx)),
                )
            })
            .children(
                leaving
                    .into_iter()
                    .map(|child| self.subagent_bar(tile, child, palette, cx)),
            )
            .when(!state.todos.is_empty(), |view| {
                let done = state
                    .todos
                    .iter()
                    .filter(|todo| matches!(todo.status.as_str(), "completed" | "done"))
                    .count();
                let current = state
                    .todos
                    .iter()
                    .find(|todo| todo.status == "in_progress")
                    .or_else(|| {
                        state
                            .todos
                            .iter()
                            .find(|todo| !matches!(todo.status.as_str(), "completed" | "done"))
                    })
                    .map(|todo| todo.content.as_str())
                    .unwrap_or("Plan complete");
                let open = state.expanded.contains("todos");
                view.child(
                    column()
                        .w_full()
                        .border_t_1()
                        .border_color(palette.line)
                        .child(
                            row()
                                .id(("todo-shelf", key))
                                .relative()
                                .min_h(px(36.))
                                .w_full()
                                .gap(px(8.))
                                .cursor_pointer()
                                .when(observed, |view| {
                                    view.children(probe::region(
                                        &self.probe,
                                        "activity-todos",
                                        None,
                                    ))
                                })
                                .hover(|style| style.bg(palette.hover))
                                .child(
                                    muted(format!("{done} of {}", state.todos.len()), palette)
                                        .text_size(px(12.)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .flex_1()
                                        .text_size(px(12.))
                                        .text_color(palette.muted)
                                        .child(current.to_owned()),
                                )
                                .child(muted(if open { "⌃" } else { "⌄" }, palette))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.toggle_stack(key, "todos".into(), cx)
                                })),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(2.))
                                .rounded_full()
                                .bg(palette.line)
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(done as f32 / state.todos.len() as f32))
                                        .rounded_full()
                                        .bg(palette.muted),
                                ),
                        )
                        .when(open, |view| {
                            view.child(
                                column()
                                    .id(("todo-checklist", key))
                                    .max_h(px(150.))
                                    .overflow_y_scroll()
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .children(state.todos.iter().map(|todo| {
                                        row()
                                            .gap(px(8.))
                                            .child(muted(
                                                match todo.status.as_str() {
                                                    "completed" | "done" => "✓",
                                                    "in_progress" => "◌",
                                                    _ => "○",
                                                },
                                                palette,
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(palette.muted)
                                                    .child(todo.content.clone()),
                                            )
                                    })),
                            )
                        }),
                )
            })
            .children(state.processes.iter().map(|process| {
                let id = process.session_id.clone();
                let expand_id = format!("process:{id}");
                let open = state.expanded.contains(&expand_id);
                let stop_id = id.clone();
                column()
                    .w_full()
                    .border_t_1()
                    .border_color(palette.line)
                    .child(
                        row()
                            .min_h(px(36.))
                            .gap(px(8.))
                            .child(
                                row()
                                    .id(SharedString::from(format!("process-{key}-{id}")))
                                    .relative()
                                    .min_w_0()
                                    .flex_1()
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .when(observed, |view| {
                                        view.children(probe::region(
                                            &self.probe,
                                            &format!("activity-process-{id}"),
                                            None,
                                        ))
                                    })
                                    .hover(|style| style.bg(palette.hover))
                                    .child(muted(
                                        if process.running() {
                                            "◌"
                                        } else if process.exit_code.is_some_and(|code| code != 0) {
                                            "✗"
                                        } else {
                                            "✓"
                                        },
                                        palette,
                                    ))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_size(px(12.))
                                            .text_color(palette.muted)
                                            .child(
                                                process
                                                    .command
                                                    .lines()
                                                    .next()
                                                    .unwrap_or("Background process")
                                                    .to_owned(),
                                            ),
                                    )
                                    .when_some(process.uptime_seconds, |view, seconds| {
                                        view.child(
                                            muted(duration(seconds as f64), palette)
                                                .text_size(px(12.)),
                                        )
                                    })
                                    .child(muted(if open { "⌃" } else { "⌄" }, palette))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.toggle_stack(key, expand_id.clone(), cx)
                                    })),
                            )
                            .when(process.running(), |view| {
                                view.child(
                                    button(
                                        SharedString::from(format!("stop-process-{key}-{id}")),
                                        if process.stopping {
                                            "Stopping…"
                                        } else {
                                            "Stop"
                                        },
                                        palette,
                                    )
                                    .h(px(26.))
                                    .relative()
                                    .when(observed, |view| {
                                        view.children(probe::region(
                                            &self.probe,
                                            &format!("activity-stop-process-{id}"),
                                            None,
                                        ))
                                    })
                                    .text_size(px(12.))
                                    .on_click(cx.listener(
                                        move |app, _, _, cx| {
                                            app.stop_stack_work(key, stop_id.clone(), true, cx)
                                        },
                                    )),
                                )
                            }),
                    )
                    .when_some(process.feedback.clone(), |view, feedback| {
                        view.child(muted(feedback, palette).text_size(px(12.)))
                    })
                    .when(open, |view| {
                        view.child(
                            column()
                                .id(SharedString::from(format!("process-output-{key}-{id}")))
                                .w_full()
                                .max_h(px(140.))
                                .overflow_y_scroll()
                                .py(px(8.))
                                .child(mono_tail(
                                    process
                                        .output_tail
                                        .as_deref()
                                        .filter(|text| !text.is_empty())
                                        .unwrap_or(if process.output_preview.is_empty() {
                                            "Waiting for output…"
                                        } else {
                                            &process.output_preview
                                        }),
                                    palette,
                                )),
                        )
                    })
            }))
            .when_some(state.git.as_ref(), |view, git| {
                let open = state.expanded.contains("review");
                let branch = if git.detached {
                    "Detached HEAD"
                } else {
                    git.branch.as_deref().unwrap_or("Worktree")
                };
                view.child(
                    column()
                        .w_full()
                        .border_t_1()
                        .border_color(palette.line)
                        .child(
                            row()
                                .id(("made-changes", key))
                                .relative()
                                .min_h(px(36.))
                                .w_full()
                                .gap(px(8.))
                                .cursor_pointer()
                                .when(observed, |view| {
                                    view.children(probe::region(
                                        &self.probe,
                                        "activity-made-changes",
                                        None,
                                    ))
                                })
                                .hover(|style| style.bg(palette.hover))
                                .child(muted("⑂", palette))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(palette.muted)
                                        .child(branch.to_owned()),
                                )
                                .child(div().flex_1())
                                .child(
                                    muted(format!("{} files changed", git.changed), palette)
                                        .text_size(px(12.)),
                                )
                                .child(
                                    muted(format!("+{} −{}", git.added, git.removed), palette)
                                        .text_size(px(12.)),
                                )
                                .child(muted(if open { "⌃" } else { "⌄" }, palette))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.activate_tile(key, cx);
                                    app.toggle_stack(key, "review".into(), cx);
                                    app.open_right_sidebar(
                                        crate::workspace::right_sidebar::RightTab::Changes,
                                        cx,
                                    );
                                })),
                        )
                        .when(open, |view| {
                            view.child(
                                column()
                                    .id(("changed-files", key))
                                    .relative()
                                    .w_full()
                                    .max_h(px(180.))
                                    .overflow_y_scroll()
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .when(observed, |view| {
                                        view.children(probe::region(
                                            &self.probe,
                                            "activity-review",
                                            None,
                                        ))
                                    })
                                    .child(
                                        muted(tile.cwd.clone().unwrap_or_default(), palette)
                                            .text_size(px(12.)),
                                    )
                                    .when(state.review_error, |view| {
                                        view.child(
                                            button(
                                                ("retry-review", key),
                                                "Couldn't load files · Retry",
                                                palette,
                                            )
                                            .on_click(
                                                cx.listener(move |app, _, _, cx| {
                                                    if let Some(tile) = app.tile_mut(key) {
                                                        tile.live_activity
                                                            .expanded
                                                            .remove("review");
                                                    }
                                                    app.toggle_stack(key, "review".into(), cx);
                                                }),
                                            ),
                                        )
                                    })
                                    .when(!state.review_error && state.files.is_none(), |view| {
                                        view.child(muted("Loading changes…", palette))
                                    })
                                    .children(state.files.iter().flatten().map(|file| {
                                        row()
                                            .gap(px(8.))
                                            .child(
                                                muted(file.status.clone(), palette)
                                                    .text_size(px(12.)),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .flex_1()
                                                    .text_size(px(12.))
                                                    .text_color(palette.ink)
                                                    .child(file.path.clone()),
                                            )
                                            .child(
                                                muted(
                                                    format!("+{} −{}", file.added, file.removed),
                                                    palette,
                                                )
                                                .text_size(px(12.)),
                                            )
                                    })),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn subagent_bar(
        &self,
        tile: &Tile,
        child: &Subagent,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = tile.key;
        let id = child.subagent_id.clone();
        let expand_id = format!("child:{id}");
        let open = tile.live_activity.expanded.contains(&expand_id);
        let stop_id = id.clone();
        let meta = [
            (!child.model.is_empty()).then_some(child.model.clone()),
            Some(if child.status == "queued" {
                "Queued".into()
            } else if child.tool_name.is_empty() {
                "Thinking".into()
            } else {
                child.tool_name.clone()
            }),
            child
                .elapsed()
                .map(hermes_desktop_gpui::transcript::elapsed_label),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let bar = column()
            .w_full()
            .border_b_1()
            .border_color(palette.line)
            .child(
                row()
                    .min_h(px(58.))
                    .gap(px(10.))
                    .child(
                        row()
                            .id(SharedString::from(format!("subagent-{key}-{id}")))
                            .relative()
                            .min_w_0()
                            .flex_1()
                            .gap(px(10.))
                            .cursor_pointer()
                            .when(tile.key == self.active, |view| {
                                view.children(probe::region(
                                    &self.probe,
                                    &format!("activity-subagent-{id}"),
                                    None,
                                ))
                            })
                            .hover(|style| style.bg(palette.hover))
                            .child(div().size(px(6.)).rounded_full().bg(palette.muted))
                            .child(
                                column()
                                    .min_w_0()
                                    .flex_1()
                                    .gap(px(3.))
                                    .child(
                                        row().w_full().child(
                                            title(
                                                if child.goal.is_empty() {
                                                    "Subagent".into()
                                                } else {
                                                    child.goal.clone()
                                                },
                                                palette,
                                            )
                                            .flex_1(),
                                        ),
                                    )
                                    .child(muted(meta, palette).text_size(px(12.)).truncate()),
                            )
                            .child(muted(if open { "⌃" } else { "⌄" }, palette))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.toggle_stack(key, expand_id.clone(), cx)
                            })),
                    )
                    .child(
                        button(
                            SharedString::from(format!("stop-subagent-{key}-{id}")),
                            if child.stopping {
                                "Stopping…"
                            } else {
                                "Stop"
                            },
                            palette,
                        )
                        .h(px(26.))
                        .relative()
                        .when(tile.key == self.active, |view| {
                            view.children(probe::region(
                                &self.probe,
                                &format!("activity-stop-subagent-{id}"),
                                None,
                            ))
                        })
                        .text_size(px(12.))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.stop_stack_work(key, stop_id.clone(), false, cx)
                        })),
                    ),
            )
            .when_some(child.feedback.clone(), |view, feedback| {
                view.child(muted(feedback, palette).text_size(px(12.)))
            })
            .when(open, |view| {
                view.child(
                    column()
                        .id(SharedString::from(format!("subagent-detail-{key}-{id}")))
                        .relative()
                        .w_full()
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .py(px(8.))
                        .pl(px(16.))
                        .gap(px(6.))
                        .when(tile.key == self.active, |view| {
                            view.children(probe::region(
                                &self.probe,
                                "activity-subagent-detail",
                                None,
                            ))
                        })
                        .children(
                            child
                                .lines
                                .iter()
                                .map(|line| muted(line.clone(), palette).text_size(px(12.))),
                        )
                        .when_some(child.tail.as_ref(), |view, tail| {
                            view.child(mono_tail(
                                if tail.is_empty() {
                                    "Transcript unavailable"
                                } else {
                                    tail
                                },
                                palette,
                            ))
                        })
                        .when(child.tail.is_none(), |view| {
                            view.child(muted("Loading transcript…", palette).text_size(px(12.)))
                        }),
                )
            })
            .overflow_hidden();
        if child.terminal() {
            bar.with_animation(
                SharedString::from(format!("subagent-leave-{key}-{id}")),
                Animation::new(Duration::from_millis(180)).with_easing(|t| 1. - (1. - t).powi(3)),
                |view, t| view.max_h(px(260. * (1. - t))).opacity(1. - t),
            )
            .into_any_element()
        } else {
            bar.with_animation(
                SharedString::from(format!("subagent-enter-{key}-{id}")),
                Animation::new(Duration::from_millis(180)).with_easing(|t| 1. - (1. - t).powi(3)),
                |view, t| view.max_h(px(260. * t)).opacity(0.4 + 0.6 * t),
            )
            .into_any_element()
        }
    }
}
