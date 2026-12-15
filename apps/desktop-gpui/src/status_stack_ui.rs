//! The thin, session-owned shelf above the composer, and the session cards
//! fused to the input's top edge.
use crate::{
    activity_rows::duration,
    probe,
    shell_widgets::tooltip,
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::{Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::activity_state::{
    CARD_LEAVE, Process, Subagent, card_action, card_corners, card_title,
};
use hermes_desktop_gpui::goal_status::GoalState;

/// Two lines of text (title, then current action): a card never grows taller.
const CARD_HEIGHT: f32 = 40.;
const CARD_MAX_WIDTH: f32 = 240.;
/// Only the row's two outer top corners take this radius.
const CARD_RADIUS: f32 = 10.;

struct SessionCard {
    id: String,
    session: String,
    label: String,
    hint: String,
    action: String,
    color: Hsla,
    elapsed: Option<String>,
    leaving: bool,
    stopping: Option<bool>,
}

// Every shelf row shares one geometry: a fixed leading glyph column, the
// content and a chevron. Process rows also reserve an action column.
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

/// A shelf row's text action (Stop, Continue); `busy` dims it while its request is in flight.
fn row_action(id: impl Into<ElementId>, label: &'static str, busy: bool, palette: Palette) -> Stateful<Div> {
    button(id, label, palette)
        .relative()
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(palette.ink.opacity(if busy { 0.6 } else { 0.9 }))
}

fn stop_button(id: SharedString, stopping: bool, palette: Palette) -> Stateful<Div> {
    row_action(id, if stopping { "Stopping…" } else { "Stop" }, stopping, palette)
}

pub(crate) fn epoch_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0., |elapsed| elapsed.as_secs_f64())
}

/// The goal row's actions: Continue's round when the goal ran out of turns, and whether it went
/// stale enough to dismiss. Continue sends a turn, so only from a quiet composer: it never carries
/// the draft's attachments or races a send in flight.
pub(crate) fn goal_actions(tile: &Tile, now: f64) -> (Option<u64>, bool) {
    let track = &tile.live_activity.goal;
    let quiet = !tile.running
        && tile.images.is_empty()
        && tile.submission.pending().is_none()
        && tile.submission.recovery().is_none();
    (
        track.continue_turns().filter(|_| quiet),
        track.dismissable(tile.running, now),
    )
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
        // A clean worktree is not news: "0 files changed" stays hidden.
        let git = state.git.as_ref().filter(|git| git.changed > 0);
        let goal = state.goal.state(tile.running);
        // A recovery offer: last, so it never displaces the work rows above it.
        let checkpoint = self.checkpoint_shelf(tile, palette, cx);
        if state.todos.is_empty()
            && state.processes.is_empty()
            && git.is_none()
            && goal.is_none()
            && checkpoint.is_none()
        {
            return div().into_any_element();
        }
        let observed = tile.key == self.active;
        // Hairlines go between rows, never above the first one. Workers are
        // session cards on the input instead (`session_cards`).
        let above_todos = goal.is_some();
        let above_processes = above_todos || !state.todos.is_empty();
        let above_git = above_processes || !state.processes.is_empty();
        let above_checkpoint = above_git || git.is_some();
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
            .when_some(goal, |view, goal| {
                view.child(self.goal_shelf(tile, goal, observed, palette, cx))
            })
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
                        .when(above_todos, |view| {
                            view.border_t_1().border_color(palette.hairline)
                        })
                        .child(
                            row().w_full().child(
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
                                        muted(format!("{done} of {}", state.todos.len()), palette)
                                            .text_size(px(12.)),
                                    )
                                    .child(chevron(open, palette))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.toggle_stack(key, "todos".into(), cx)
                                    })),
                            ),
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
                self.process_row(tile, process, above_processes || index > 0, palette, cx)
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
                            row().w_full().child(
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
                                    .child(lead(crate::icons::icon("branch", palette.muted, 13.)))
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
                            ),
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
            .when_some(checkpoint, |view, checkpoint| {
                view.child(checkpoint.when(above_checkpoint, |row| {
                    row.border_t_1().border_color(palette.hairline)
                }))
            })
            .into_any_element()
    }

    /// The session's standing `/goal`: the todo row's geometry, its state as
    /// the leading dot and a muted label; expanding it shows why it holds.
    fn goal_shelf(
        &self,
        tile: &Tile,
        goal: GoalState,
        observed: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = tile.key;
        let track = &tile.live_activity.goal;
        let open = tile.live_activity.expanded.contains("goal");
        let color = match goal {
            GoalState::Active | GoalState::Resumed => palette.online,
            GoalState::Blocked | GoalState::GaveUp => palette.error,
            GoalState::Parked | GoalState::Paused | GoalState::WaitingOnYou | GoalState::Checking => {
                palette.brand_ink
            }
        };
        // A check in flight takes the plan's in-progress glyph; every settled state is a dot.
        let glyph = if goal == GoalState::Checking {
            lead(crate::icons::icon("pending", color, 13.))
        } else {
            dot(color)
        };
        let title = track
            .goal
            .as_ref()
            .map(|goal| goal.title.clone())
            .unwrap_or_default();
        let detail = track.detail(goal);
        let now = epoch_seconds();
        let pending = track.command;
        let (continue_turns, dismissable) = goal_actions(tile, now);
        let actions = (continue_turns.is_some() || dismissable).then(|| {
            row()
                .flex_none()
                .gap(px(2.))
                .when_some(continue_turns, |view, turns| {
                    let busy = pending == Some("continue");
                    view.child(
                        row_action(
                            ("goal-continue", key),
                            if busy { "Continuing…" } else { "Continue" },
                            busy,
                            palette,
                        )
                        .when(observed, |view| {
                            view.children(probe::region(&self.probe, "activity-goal-continue", None))
                        })
                        .tooltip(tooltip(format!("Continue for {turns} more turns"), palette))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            cx.stop_propagation();
                            app.goal_command(key, "continue", cx);
                            app.focus_draft(window, cx);
                        })),
                    )
                })
                .when(dismissable, |view| {
                    view.child(
                        button(("goal-dismiss", key), "", palette)
                            .relative()
                            .px_0()
                            .size(px(26.))
                            .rounded(px(6.))
                            .justify_center()
                            .opacity(if pending == Some("clear") { 0.45 } else { 1. })
                            .when(observed, |view| {
                                view.children(probe::region(&self.probe, "activity-goal-dismiss", None))
                            })
                            .child(crate::icons::icon("close", palette.muted, 12.))
                            .tooltip(tooltip("Dismiss goal", palette))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                cx.stop_propagation();
                                app.goal_command(key, "clear", cx);
                                // The row leaves with the goal; keep keys live.
                                app.focus_draft(window, cx);
                            })),
                    )
                })
        });
        column()
            .w_full()
            .child(
                row().w_full().child(
                    row()
                        .id(("goal-shelf", key))
                        .relative()
                        .min_h(px(36.))
                        .flex_1()
                        .min_w_0()
                        .px(px(6.))
                        .gap(px(10.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(observed, |view| {
                            view.children(probe::region(&self.probe, "activity-goal", None))
                        })
                        .hover(|style| style.bg(palette.hover))
                        .child(glyph)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .flex_1()
                                .text_size(px(13.))
                                .text_color(palette.ink.opacity(0.85))
                                .child(title),
                        )
                        .child(
                            muted(track.meta(goal, tile.running, now), palette).text_size(px(12.)),
                        )
                        // Ahead of the chevron, so it stays in line with the rows below.
                        .children(actions)
                        .child(chevron(open, palette))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.toggle_stack(key, "goal".into(), cx)
                        })),
                ),
            )
            .when(open, |view| {
                view.child(
                    column()
                        .id(("goal-detail", key))
                        .relative()
                        .w_full()
                        .pl(px(6. + LEAD + 10.))
                        .pr(px(6.))
                        .py(px(8.))
                        .gap(px(8.))
                        .when(observed, |view| {
                            view.children(probe::region(&self.probe, "activity-goal-detail", None))
                        })
                        .children(detail.into_iter().enumerate().map(|(index, line)| {
                            div()
                                .text_size(px(12.))
                                .text_color(if index == 0 {
                                    palette.ink.opacity(0.85)
                                } else {
                                    palette.muted
                                })
                                .child(line)
                        })),
                )
            })
    }

    /// The other sessions this chat is running (its workers), as one-line
    /// cards fused to the input's top edge like tabs. A card shows its
    /// session's title and never expands; a click opens that session.
    pub(crate) fn session_cards(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cards: Vec<_> = if self.is_home(tile) {
            hermes_desktop_gpui::transcript::active_home_tasks(&tile.messages)
                .into_iter()
                .map(|task| SessionCard {
                    id: task.session.into(),
                    session: task.session.into(),
                    label: task.title.into(),
                    hint: format!("Open {}", task.title),
                    action: "Open session".into(),
                    color: palette.online,
                    elapsed: None,
                    leaving: false,
                    stopping: None,
                })
                .collect()
        } else {
            tile.live_activity
                .session_cards()
                .into_iter()
                .map(|child| self.worker_card(child, palette))
                .collect()
        };
        if cards.is_empty() {
            return None;
        }
        let count = cards.len();
        Some(
            row()
                .id(("session-cards", tile.key))
                .relative()
                .w_full()
                .flex_none()
                .when(tile.key == self.active, |view| {
                    view.children(probe::region(&self.probe, "session-cards", None))
                })
                .children(
                    cards.into_iter().enumerate().map(|(index, card)| {
                        self.session_card(tile, card, index, count, palette, cx)
                    }),
                )
                .into_any_element(),
        )
    }

    /// A worker card's label: the payload's title, else its stored session's
    /// title as the workspace knows it, else a short cut of its task.
    pub(crate) fn session_card_title(&self, child: &Subagent) -> String {
        let known = Some(child.title.as_str())
            .filter(|title| !title.trim().is_empty())
            .or_else(|| self.known_session_title(&child.child_session_id));
        card_title(known, &child.goal)
    }

    /// A stored session's title as the workspace knows it, if it has one.
    pub(crate) fn known_session_title(&self, id: &str) -> Option<&str> {
        if id.is_empty() {
            return None;
        }
        self.rows
            .iter()
            .chain(&self.history_rows)
            .filter(|row| row.session_id == id || row.resolved_id.as_deref() == Some(id))
            .map(|row| row.title.as_str())
            .find(|title| !title.trim().is_empty())
            .or_else(|| {
                self.tabs
                    .iter()
                    .filter_map(|open| open.session.as_ref())
                    .filter(|session| session.session_id == id)
                    .filter_map(|session| session.info.title.as_deref())
                    .find(|title| !title.trim().is_empty())
            })
    }

    fn worker_card(&self, child: &Subagent, palette: Palette) -> SessionCard {
        let label = self.session_card_title(child);
        let leaving = child.terminal();
        let hint = child.feedback.clone().unwrap_or_else(|| {
            if !child.child_session_id.is_empty() {
                format!("Open {label}")
            } else {
                "Starting…".into()
            }
        });
        SessionCard {
            id: child.subagent_id.clone(),
            session: child.child_session_id.clone(),
            label,
            hint,
            action: card_action(child),
            color: match child.status.as_str() {
                "queued" => palette.muted,
                "failed" | "error" | "timeout" => palette.error,
                _ if leaving => palette.muted,
                _ => palette.online,
            },
            elapsed: child
                .elapsed()
                .map(hermes_desktop_gpui::transcript::elapsed_label),
            leaving,
            stopping: (!leaving).then_some(child.stopping),
        }
    }

    fn session_card(
        &self,
        tile: &Tile,
        card: SessionCard,
        index: usize,
        count: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = tile.key;
        let observed = key == self.active;
        let SessionCard {
            id,
            session,
            label,
            hint,
            action,
            color,
            elapsed,
            leaving,
            stopping,
        } = card;
        let (round_left, round_right) = card_corners(index, count);
        let openable = !session.is_empty();
        let observed_action = action.clone();
        let card =
            row()
                .id(SharedString::from(format!("session-card-{key}-{id}")))
                .relative()
                .flex_1()
                .min_w_0()
                .max_w(px(CARD_MAX_WIDTH))
                .h(px(CARD_HEIGHT))
                .pl(px(10.))
                .pr(px(4.))
                .gap(px(8.))
                .overflow_hidden()
                .bg(palette
                    .ink
                    .opacity(if palette.dark { 0.045 } else { 0.035 }))
                // Neighbours share one edge: each card draws its right side, the
                // first also its left. The bottom is the input's own top border.
                .border_t_1()
                .border_r_1()
                .border_color(palette.ink.opacity(0.07))
                .when(round_left, |card| {
                    card.border_l_1().rounded_tl(px(CARD_RADIUS))
                })
                .when(round_right, |card| card.rounded_tr(px(CARD_RADIUS)))
                .when(openable, |card| {
                    card.cursor_pointer()
                        .hover(move |card| card.bg(palette.ink.opacity(0.065)))
                })
                .when(observed, |card| {
                    let probe = self.probe.clone();
                    let region = format!("session-card/{id}");
                    card.children(probe.map(|probe| {
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, _, _| {
                                probe.record(
                                    region.clone(),
                                    bounds,
                                    None,
                                    Some(serde_json::json!({"action": observed_action})),
                                )
                            },
                        )
                        .absolute()
                        .inset_0()
                    }))
                })
                .child(div().size(px(6.)).flex_none().rounded_full().bg(color))
                .child(
                    // Two clamped lines: `truncate` inside a nested column
                    // lays out at its min-content width and shows only "…".
                    column()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .line_clamp(1)
                                .text_ellipsis()
                                .text_size(px(12.5))
                                .line_height(px(17.))
                                .text_color(palette.ink.opacity(0.86))
                                .child(label.clone()),
                        )
                        .child(
                            div()
                                .w_full()
                                .line_clamp(1)
                                .text_ellipsis()
                                .text_size(px(11.5))
                                .line_height(px(15.))
                                .text_color(palette.muted)
                                .child(action),
                        ),
                )
                .children(elapsed.map(|label| {
                    div()
                        .flex_none()
                        .font_family("JetBrains Mono")
                        .text_size(px(11.))
                        .text_color(palette.muted)
                        .child(label)
                }))
                .when_some(stopping, |card, stopping| {
                    let stop_id = id.clone();
                    card.child(
                        div()
                            .id(SharedString::from(format!("stop-subagent-{key}-{id}")))
                            .relative()
                            .size(px(22.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .opacity(if stopping { 0.45 } else { 1. })
                            .hover(move |stop| stop.bg(palette.hover))
                            .when(observed, |stop| {
                                stop.children(probe::region(
                                    &self.probe,
                                    format!("activity-stop-subagent-{id}"),
                                    None,
                                ))
                            })
                            .child(crate::icons::icon("stop", palette.muted, 10.))
                            .tooltip(tooltip(
                                if stopping {
                                    "Stopping…"
                                } else {
                                    "Stop subagent"
                                },
                                palette,
                            ))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                cx.stop_propagation();
                                app.stop_stack_work(key, stop_id.clone(), false, cx);
                                // The card leaves with the worker; keep keys live.
                                app.focus_draft(window, cx);
                            })),
                    )
                })
                .tooltip(tooltip(hint, palette))
                .on_click(cx.listener(move |app, _, window, cx| {
                    if session.is_empty() {
                        return;
                    }
                    app.open_stored(session.clone(), label.clone(), window, cx);
                    app.focus_draft(window, cx);
                }));
        let ease = |t: f32| 1. - (1. - t).powi(3);
        if crate::shell_widgets::reduced_motion() {
            card.into_any_element()
        } else if leaving {
            card.with_animation(
                SharedString::from(format!("session-card-leave-{key}-{id}")),
                Animation::new(CARD_LEAVE).with_easing(ease),
                |card, t| card.opacity(1. - t),
            )
            .into_any_element()
        } else {
            card.with_animation(
                SharedString::from(format!("session-card-enter-{key}-{id}")),
                Animation::new(CARD_LEAVE).with_easing(ease),
                |card, t| card.opacity(0.4 + 0.6 * t),
            )
            .into_any_element()
        }
    }
}

/// Width of the Stop column when any process can be stopped.
pub(crate) fn process_action(tile: &Tile) -> f32 {
    if tile.live_activity.processes.iter().any(Process::running) {
        ACTION
    } else {
        0.
    }
}

impl Workspace {
    /// One background-process row in the shelf: its command's first line,
    /// uptime and Stop. Compact: the output stays out of the composer.
    fn process_row(
        &self,
        tile: &Tile,
        process: &Process,
        hairline: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = tile.key;
        let observed = tile.key == self.active;
        let action = process_action(tile);
        let id = process.session_id.clone();
        let stop_id = id.clone();
        let failed = process.exit_code.is_some_and(|code| code != 0);
        column()
            .w_full()
            .when(hairline, |view| {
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
                            .when(observed, |view| {
                                view.children(probe::region(
                                    &self.probe,
                                    &format!("activity-process-{id}"),
                                    None,
                                ))
                            })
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
                                            if failed { palette.error } else { palette.muted },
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
                                    muted(duration(seconds as f64), palette).text_size(px(12.)),
                                )
                            }),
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
    }
}
