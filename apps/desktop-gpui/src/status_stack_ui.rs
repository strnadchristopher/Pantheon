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

// Every shelf row shares one geometry: a fixed leading glyph column, the
// content, a chevron, then (while anything can be stopped) a fixed action
// column, so titles, chevrons and Stop buttons each sit on one edge.
const LEAD: f32 = 14.;
const ACTION: f32 = 76.;

fn lead(glyph: impl IntoElement) -> Div {
    div()
        .w(px(LEAD))
        .flex_none()
        .flex()
        .justify_center()
        .child(glyph)
}

fn dot(color: Hsla) -> Div {
    lead(div().size(px(7.)).rounded_full().bg(color))
}

fn chevron(open: bool, palette: Palette) -> Div {
    crate::activity_rows::disclosure(open, palette)
}

fn action_column(width: f32) -> Div {
    row().w(px(width)).flex_none().justify_end()
}

fn stop_button(id: SharedString, stopping: bool, palette: Palette) -> Stateful<Div> {
    button(id, if stopping { "Stopping…" } else { "Stop" }, palette)
        .relative()
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(palette.ink.opacity(if stopping { 0.6 } else { 0.9 }))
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
        // A clean worktree is not news: "0 files changed" stays hidden.
        let git = state.git.as_ref().filter(|git| git.changed > 0);
        if leaving.is_empty()
            && children.is_empty()
            && state.todos.is_empty()
            && state.processes.is_empty()
            && git.is_none()
        {
            return div().into_any_element();
        }
        let grouped = children.len() > 2;
        let collapsed = grouped && !state.expanded.contains("subagents");
        let observed = tile.key == self.active;
        let stoppable = !children.is_empty()
            || !leaving.is_empty()
            || state.processes.iter().any(|process| process.running());
        let action = if stoppable { ACTION } else { 0. };
        // Hairlines go between rows, never above the first one.
        let has_subagents = grouped || !children.is_empty() || !leaving.is_empty();
        let above_processes = has_subagents || !state.todos.is_empty();
        let above_git = above_processes || !state.processes.is_empty();
        column()
            .id(("status-stack", key))
            .w_full()
            .max_h(px(360.))
            .overflow_y_scroll()
            .flex_shrink_0()
            .px(px(10.))
            .py(px(2.))
            .rounded(px(10.))
            .bg(palette.ink.opacity(0.03))
            // Three or more workers fold under one header row that also
            // folds them back up.
            .when(grouped, |view| {
                view.child(
                    row()
                        .w_full()
                        .child(
                            row()
                                .id(("subagents-summary", key))
                                .relative()
                                .min_h(px(40.))
                                .flex_1()
                                .min_w_0()
                                .px(px(6.))
                                .gap(px(10.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .when(observed, |view| {
                                    view.children(probe::region(
                                        &self.probe,
                                        "activity-subagents-summary",
                                        None,
                                    ))
                                })
                                .hover(|style| style.bg(palette.hover))
                                .child(dot(palette.online))
                                .child(
                                    title(format!("{} subagents working", children.len()), palette)
                                        .flex_1(),
                                )
                                .child(chevron(!collapsed, palette))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.toggle_stack(key, "subagents".into(), cx)
                                })),
                        )
                        .child(action_column(action)),
                )
            })
            .when(!collapsed, |view| {
                view.children(children.iter().enumerate().map(|(index, child)| {
                    let first = !grouped && index == 0;
                    self.subagent_bar(tile, child, action, first, palette, cx)
                }))
            })
            .children(leaving.into_iter().enumerate().map(|(index, child)| {
                let first = !grouped && children.is_empty() && index == 0;
                self.subagent_bar(tile, child, action, first, palette, cx)
            }))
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
                        .when(has_subagents, |view| {
                            view.border_t_1().border_color(palette.hairline)
                        })
                        .child(
                            row()
                                .w_full()
                                .child(
                                    row()
                                        .id(("todo-shelf", key))
                                        .relative()
                                        .min_h(px(36.))
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(6.))
                                        .gap(px(10.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .when(observed, |view| {
                                            view.children(probe::region(
                                                &self.probe,
                                                "activity-todos",
                                                None,
                                            ))
                                        })
                                        .hover(|style| style.bg(palette.hover))
                                        .child(lead(crate::icons::icon(
                                            "checkbox-checked",
                                            palette.muted,
                                            13.,
                                        )))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .flex_1()
                                                .text_size(px(13.))
                                                .text_color(palette.ink.opacity(0.85))
                                                .child(current.to_owned()),
                                        )
                                        .child(
                                            muted(
                                                format!("{done} of {}", state.todos.len()),
                                                palette,
                                            )
                                            .text_size(px(12.)),
                                        )
                                        .child(chevron(open, palette))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.toggle_stack(key, "todos".into(), cx)
                                        })),
                                )
                                .child(action_column(action)),
                        )
                        .child(
                            div()
                                .mx(px(6.))
                                .mb(px(6.))
                                .h(px(2.))
                                .rounded_full()
                                .bg(palette.line)
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(done as f32 / state.todos.len() as f32))
                                        .rounded_full()
                                        .bg(palette.ink.opacity(0.7)),
                                ),
                        )
                        .when(open, |view| {
                            view.child(
                                column()
                                    .id(("todo-checklist", key))
                                    .max_h(px(150.))
                                    .overflow_y_scroll()
                                    .px(px(6.))
                                    .py(px(8.))
                                    .gap(px(8.))
                                    .children(state.todos.iter().map(|todo| {
                                        let done =
                                            matches!(todo.status.as_str(), "completed" | "done");
                                        row()
                                            .gap(px(10.))
                                            .child(lead(crate::icons::icon(
                                                match todo.status.as_str() {
                                                    "completed" | "done" => "circle-check",
                                                    "in_progress" => "pending",
                                                    _ => "circle",
                                                },
                                                palette.muted,
                                                13.,
                                            )))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(if done {
                                                        palette.muted
                                                    } else {
                                                        palette.ink.opacity(0.85)
                                                    })
                                                    .child(todo.content.clone()),
                                            )
                                    })),
                            )
                        }),
                )
            })
            .children(state.processes.iter().enumerate().map(|(index, process)| {
                let id = process.session_id.clone();
                let expand_id = format!("process:{id}");
                let open = state.expanded.contains(&expand_id);
                let stop_id = id.clone();
                let failed = process.exit_code.is_some_and(|code| code != 0);
                column()
                    .w_full()
                    .when(above_processes || index > 0, |view| {
                        view.border_t_1().border_color(palette.hairline)
                    })
                    .child(
                        row()
                            .w_full()
                            .child(
                                row()
                                    .id(SharedString::from(format!("process-{key}-{id}")))
                                    .relative()
                                    .min_h(px(36.))
                                    .min_w_0()
                                    .flex_1()
                                    .px(px(6.))
                                    .gap(px(10.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .when(observed, |view| {
                                        view.children(probe::region(
                                            &self.probe,
                                            &format!("activity-process-{id}"),
                                            None,
                                        ))
                                    })
                                    .hover(|style| style.bg(palette.hover))
                                    .child(if process.running() {
                                        dot(palette.online)
                                    } else {
                                        lead(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(palette.muted)
                                                .when(failed, |view| view.text_color(palette.error))
                                                .child(crate::icons::icon(
                                                    if failed { "cross" } else { "check" },
                                                    if failed {
                                                        palette.error
                                                    } else {
                                                        palette.muted
                                                    },
                                                    13.,
                                                )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .font_family("JetBrains Mono")
                                            .text_size(px(12.))
                                            .text_color(palette.ink.opacity(0.85))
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
                                    .child(chevron(open, palette))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.toggle_stack(key, expand_id.clone(), cx)
                                    })),
                            )
                            .child(action_column(action).when(process.running(), |view| {
                                view.child(
                                    stop_button(
                                        SharedString::from(format!("stop-process-{key}-{id}")),
                                        process.stopping,
                                        palette,
                                    )
                                    .when(observed, |view| {
                                        view.children(probe::region(
                                            &self.probe,
                                            &format!("activity-stop-process-{id}"),
                                            None,
                                        ))
                                    })
                                    .on_click(cx.listener(
                                        move |app, _, window, cx| {
                                            app.stop_stack_work(key, stop_id.clone(), true, cx);
                                            // The button leaves with the process; keep keys live.
                                            app.focus_draft(window, cx);
                                        },
                                    )),
                                )
                            })),
                    )
                    .when_some(process.feedback.clone(), |view, feedback| {
                        view.child(
                            muted(feedback, palette)
                                .pl(px(6. + LEAD + 10.))
                                .pb(px(6.))
                                .text_size(px(12.)),
                        )
                    })
                    .when(open, |view| {
                        view.child(
                            column()
                                .id(SharedString::from(format!("process-output-{key}-{id}")))
                                .w_full()
                                .max_h(px(140.))
                                .overflow_y_scroll()
                                .pl(px(6. + LEAD + 10.))
                                .pr(px(6.))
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
            .when_some(git, |view, git| {
                let open = state.expanded.contains("review");
                let branch = if git.detached {
                    "Detached HEAD"
                } else {
                    git.branch.as_deref().unwrap_or("Worktree")
                };
                view.child(
                    column()
                        .w_full()
                        .when(above_git, |view| {
                            view.border_t_1().border_color(palette.hairline)
                        })
                        .child(
                            row()
                                .w_full()
                                .child(
                                    row()
                                        .id(("made-changes", key))
                                        .relative()
                                        .min_h(px(36.))
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(6.))
                                        .gap(px(10.))
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .when(observed, |view| {
                                            view.children(probe::region(
                                                &self.probe,
                                                "activity-made-changes",
                                                None,
                                            ))
                                        })
                                        .hover(|style| style.bg(palette.hover))
                                        .child(lead(crate::icons::icon(
                                            "branch",
                                            palette.muted,
                                            13.,
                                        )))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .truncate()
                                                .text_size(px(13.))
                                                .text_color(palette.ink.opacity(0.85))
                                                .child(branch.to_owned()),
                                        )
                                        .child(
                                            muted(
                                                if git.changed == 1 {
                                                    "1 file changed".to_owned()
                                                } else {
                                                    format!("{} files changed", git.changed)
                                                },
                                                palette,
                                            )
                                            .text_size(px(12.)),
                                        )
                                        .child(
                                            row()
                                                .gap(px(4.))
                                                .text_size(px(12.))
                                                .child(
                                                    div()
                                                        .text_color(palette.online)
                                                        .child(format!("+{}", git.added)),
                                                )
                                                .child(
                                                    div()
                                                        .text_color(palette.error)
                                                        .child(format!("−{}", git.removed)),
                                                ),
                                        )
                                        .child(chevron(open, palette))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.activate_tile(key, cx);
                                            app.toggle_stack(key, "review".into(), cx);
                                            app.open_right_sidebar(
                                                crate::workspace::right_sidebar::RightTab::Changes,
                                                cx,
                                            );
                                        })),
                                )
                                .child(action_column(action)),
                        )
                        .when(open, |view| {
                            view.child(
                                column()
                                    .id(("changed-files", key))
                                    .relative()
                                    .w_full()
                                    .max_h(px(180.))
                                    .overflow_y_scroll()
                                    .pl(px(6. + LEAD + 10.))
                                    .pr(px(6.))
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
        action: f32,
        first: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = tile.key;
        let id = child.subagent_id.clone();
        let expand_id = format!("child:{id}");
        let open = tile.live_activity.expanded.contains(&expand_id);
        let stop_id = id.clone();
        let queued = child.status == "queued";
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
            .when(!first, |bar| {
                bar.border_t_1().border_color(palette.hairline)
            })
            .child(
                row()
                    .w_full()
                    .child(
                        row()
                            .id(SharedString::from(format!("subagent-{key}-{id}")))
                            .relative()
                            .min_h(px(52.))
                            .min_w_0()
                            .flex_1()
                            .px(px(6.))
                            .gap(px(10.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(tile.key == self.active, |view| {
                                view.children(probe::region(
                                    &self.probe,
                                    &format!("activity-subagent-{id}"),
                                    None,
                                ))
                            })
                            .hover(|style| style.bg(palette.hover))
                            .child(dot(if queued {
                                palette.muted
                            } else {
                                palette.online
                            }))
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
                            .child(chevron(open, palette))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.toggle_stack(key, expand_id.clone(), cx)
                            })),
                    )
                    .child(
                        action_column(action).child(
                            stop_button(
                                SharedString::from(format!("stop-subagent-{key}-{id}")),
                                child.stopping,
                                palette,
                            )
                            .when(tile.key == self.active, |view| {
                                view.children(probe::region(
                                    &self.probe,
                                    &format!("activity-stop-subagent-{id}"),
                                    None,
                                ))
                            })
                            .on_click(cx.listener(
                                move |app, _, window, cx| {
                                    app.stop_stack_work(key, stop_id.clone(), false, cx);
                                    // The bar leaves with the worker; keep keys live.
                                    app.focus_draft(window, cx);
                                },
                            )),
                        ),
                    ),
            )
            .when_some(child.feedback.clone(), |view, feedback| {
                view.child(
                    muted(feedback, palette)
                        .pl(px(6. + LEAD + 10.))
                        .pb(px(6.))
                        .text_size(px(12.)),
                )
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
                        .pl(px(6. + LEAD + 10.))
                        .pr(px(6.))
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
