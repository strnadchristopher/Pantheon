//! The project view, drawn (`project-manager-v1`): the Project Manager conversation as the
//! stage, a divider, and the board in a pane on the right. The pane reads as a kanban at a
//! glance: what needs the person first, empty lanes folded to slim rails, one line per card.
//! A thread opens in the pane in the board's place and Back returns to the board as it was.
use super::Workspace;
use super::board_ui::{
    BOARD_PAD, COLUMN_GAP, HEADER, axis_locked, card_fill, column_fill, disabled, icon_button,
    secondary, status_tone, unread_dot,
};
use crate::{
    probe::{self, Control},
    shell_widgets::{reduced_motion, tooltip, tooltip_with},
    theme::Palette,
    ui::{column, keyboard_focus, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    project_board::{self as model, Action, CardView, Status},
    project_manager::{self as pm, LineTone},
};
use std::time::Duration;

/// An open lane never gets narrower than a card title and its line need. Two fit the default
/// pane of a common window: what needs the person beside what is in progress.
const LANE_MIN: f32 = 208.;
/// A folded lane: wide enough for its dot and its name spelled down the rail.
const RAIL: f32 = 34.;
const PANE_PAD: f32 = 12.;
/// The thread layer travels this far as it slides in over the board.
const THREAD_TRAVEL: f32 = 28.;
/// In the pane the conversation starts work; the board's own composer files a To Do item.
const PANE_COMPOSER_HINT: &str = "Add a task to To Do";

impl Workspace {
    // --- the header ------------------------------------------------------------------------

    pub(super) fn manager_header(
        &self,
        palette: Palette,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = self.boards.pm.wanted();
        // While the pane is away, a card waiting on the person marks the way back to it.
        let dot = !open && self.board_needs_you();
        let toggle = icon_button("pm-pane-toggle", "layout-columns", palette)
            .when(open, |toggle| toggle.bg(palette.selected))
            .children(probe::region(&self.probe, "pm-pane-toggle", None))
            .when(dot, |toggle| {
                toggle.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .size(px(8.))
                        .rounded_full()
                        .border_2()
                        .border_color(palette.stage)
                        .bg(status_tone(Status::NeedsYou, palette))
                        .children(probe::region(&self.probe, "pm-pane-dot", None)),
                )
            })
            .tooltip(tooltip(
                match (open, dot) {
                    (true, _) => "Hide the board",
                    (false, true) => "Show the board · a thread needs you",
                    (false, false) => "Show the board",
                },
                palette,
            ))
            .on_click(cx.listener(|app, _, _, cx| app.toggle_board_pane(cx)));
        row()
            .id("pm-header")
            .relative()
            .flex_none()
            .h(px(HEADER))
            .px(px(BOARD_PAD - 6.))
            .gap(px(6.))
            .border_b_1()
            .border_color(palette.hairline)
            .children(probe::region(&self.probe, "pm-header", None))
            .children(self.board_show_sidebar(palette, cx))
            .child(self.board_picker(palette, cx))
            .when(width >= 560., |header| {
                header.child(
                    div()
                        .flex_none()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(palette.muted)
                        .child("Project Manager"),
                )
            })
            .child(div().flex_1())
            .children(self.board_repo().filter(|_| width >= 900.).map(|repo| {
                div()
                    .min_w_0()
                    .mr(px(6.))
                    .truncate()
                    .font_family("JetBrains Mono")
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.muted)
                    .child(repo)
            }))
            .child(toggle)
            .child(self.board_settings_button(palette, cx))
            .child(self.board_close_button("Close project", palette, cx))
            .when(self.boards.picker, |header| {
                header.child(deferred(self.board_picker_menu(palette, cx)).with_priority(1))
            })
    }

    // --- the split -------------------------------------------------------------------------

    pub(super) fn manager_body(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Div {
        let state = &self.boards.pm;
        state.width.set(width);
        let beside = pm::side_by_side(width);
        let full = if beside {
            state.pane_width(width)
        } else {
            width
        };
        let shown = (full * state.progress).round();
        let mut body = div().flex().flex_1().min_h_0().relative();
        body.style().align_items = Some(AlignItems::Stretch);
        // Narrow: the conversation fades under the board sliding over it, and is not drawn
        // once covered (the surfaces are translucent over the window's backdrop).
        let covered = !beside && state.progress >= 1. && !state.moving;
        body.map(|body| {
            if covered {
                body.child(div().flex_1().min_w_0())
            } else if !beside && state.progress > 0. {
                body.child(self.manager_stage(palette, cx).opacity(1. - state.progress))
            } else {
                body.child(self.manager_stage(palette, cx))
            }
        })
        .when(beside && shown > 0., |body| {
            body.child(self.manager_divider(palette, cx)).child(
                // The pane keeps its full width and travels in from the right edge.
                div()
                    .relative()
                    .flex_none()
                    .h_full()
                    .w(px(shown))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w(px(full))
                            .child(self.manager_pane(palette, full, cx)),
                    ),
            )
        })
        .when(!beside && shown > 0., |body| {
            // Narrow: the board slides over the conversation, which stays put underneath.
            body.child(
                div()
                    .id("pm-pane-over")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(shown))
                    .overflow_hidden()
                    .occlude()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w(px(full))
                            .child(self.manager_pane(palette, full, cx)),
                    ),
            )
        })
    }

    fn manager_stage(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let tile = self.boards.pm.shown.and_then(|key| self.tile_ref(key));
        // A Project Manager with nothing said yet introduces itself above the composer.
        let fresh = tile
            .is_some_and(|tile| !tile.refreshing && tile.session.is_some() && !tile.has_thread());
        let project = self
            .boards
            .project
            .as_deref()
            .and_then(|id| self.pantheon.project(id))
            .map(|project| project.name.clone());
        column()
            .id("pm-stage")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(probe::region(&self.probe, "pm-stage", None))
            .child(match tile {
                Some(tile) => self
                    .chat_surface(tile, palette, None, false, cx)
                    .into_any_element(),
                None => self.manager_waiting(palette, cx),
            })
            .when(fresh, |stage| {
                stage.child(
                    column()
                        .absolute()
                        .top(px(72.))
                        .left_0()
                        .right_0()
                        .px(px(40.))
                        .items_center()
                        .gap(px(10.))
                        .children(probe::region(&self.probe, "pm-intro", None))
                        .child(
                            div()
                                .text_size(crate::theme::scaled(20.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.ink)
                                .child("What needs doing?"),
                        )
                        .child(
                            div()
                                .max_w(px(400.))
                                .text_center()
                                .text_size(crate::theme::scaled(14.))
                                .line_height(crate::theme::scaled(21.))
                                .text_color(palette.muted)
                                .child(match &project {
                                    Some(name) => format!(
                                        "Work you describe for {name} becomes threads on the \
                                         board. I post here when one finishes or needs you."
                                    ),
                                    None => "Work you describe becomes threads on the board. I \
                                             post here when one finishes or needs you."
                                        .to_owned(),
                                }),
                        ),
                )
            })
    }

    /// Before the conversation is there: finding it, or why it could not be opened.
    fn manager_waiting(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let error = self
            .boards
            .pm
            .error
            .as_ref()
            .filter(|(project, _)| self.boards.project.as_deref() == Some(project.as_str()))
            .map(|(_, why)| why.clone());
        let center = column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .px(px(32.))
            .gap(px(10.));
        match error {
            Some(why) => center
                .child(
                    div()
                        .relative()
                        .text_size(crate::theme::scaled(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.ink)
                        .children(probe::region(&self.probe, "pm-error", None))
                        .child("The Project Manager couldn't open"),
                )
                .child(muted(why, palette).text_size(crate::theme::scaled(13.)))
                .child(
                    secondary("pm-retry", "Try again", palette)
                        .mt(px(4.))
                        .children(probe::region(&self.probe, "pm-retry", None))
                        .on_click(cx.listener(|app, _, _, cx| app.retry_manager(cx))),
                )
                .into_any_element(),
            None => center
                .child(
                    // Shaped like the conversation that is on its way.
                    column().w_full().max_w(px(420.)).gap(px(10.)).children(
                        [(0.62, true), (0.88, false), (0.7, false)].map(|(share, right)| {
                            row().w_full().when(right, |line| line.justify_end()).child(
                                div()
                                    .h(px(14.))
                                    .w(relative(share))
                                    .rounded(px(7.))
                                    .bg(palette.ink.opacity(if palette.dark {
                                        0.06
                                    } else {
                                        0.05
                                    })),
                            )
                        }),
                    ),
                )
                .child(
                    div()
                        .relative()
                        .pt(px(8.))
                        .children(probe::region(&self.probe, "pm-loading", None))
                        .child(muted("Opening the Project Manager…", palette)),
                )
                .into_any_element(),
        }
    }

    /// A hairline with a wider grip: drag to share the view differently, double-click to reset.
    fn manager_divider(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let dragging = self.boards.pm.divider.is_some();
        div()
            .relative()
            .flex_none()
            .w(px(1.))
            .h_full()
            .bg(palette.hairline)
            .child(
                div()
                    .id("pm-divider")
                    .group("pm-divider")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-4.))
                    .w(px(9.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .children(probe::region(&self.probe, "pm-divider", None))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(3.5))
                            .w(px(2.))
                            .rounded_full()
                            .when(dragging, |grip| grip.bg(palette.brand_ink.opacity(0.55)))
                            .group_hover("pm-divider", |grip| {
                                grip.bg(palette.brand_ink.opacity(0.4))
                            }),
                    )
                    .tooltip(tooltip("Drag to resize · double-click to reset", palette))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                app.reset_divider(cx);
                            } else {
                                app.begin_divider(f32::from(event.position.x));
                                cx.notify();
                            }
                        }),
                    ),
            )
    }

    // --- the pane --------------------------------------------------------------------------

    fn manager_pane(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Div {
        let thread = (self.boards.panel.is_some() || self.boards.closing.is_some())
            && self.boards.panel_progress > 0.;
        // Surfaces are translucent over the window's backdrop: once a thread has fully covered
        // the board, the board is not drawn under it. Its scroll handles keep its place.
        let covered = self.boards.panel.is_some() && self.boards.panel_progress >= 1.;
        if let Some(editor) = &self.boards.composer
            && editor.read(cx).placeholder.as_ref() != PANE_COMPOSER_HINT
        {
            editor.update(cx, |editor, cx| {
                editor.placeholder = PANE_COMPOSER_HINT.into();
                cx.notify();
            });
        }
        column()
            .relative()
            .size_full()
            .bg(palette.stage)
            .when(!pm::side_by_side(self.boards.pm.width.get()), |pane| {
                pane.border_l_1().border_color(palette.hairline)
            })
            .children(probe::region(&self.probe, "pm-pane", None))
            .when(!covered, |pane| {
                pane.children(self.board_error(palette, cx))
                    .child(self.pane_lanes(palette, width, cx))
                    .children(self.board_composer(palette, cx))
            })
            .when(thread, |pane| {
                pane.child(self.pane_thread(palette, width, cx))
            })
    }

    fn pane_lanes(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let current = self.boards.current();
        let views = current
            .map(|(project, board)| board.views(project))
            .unwrap_or_default();
        let loaded = current.is_some_and(|(_, board)| board.loaded);
        if loaded && views.is_empty() && self.boards.drag.is_none() {
            return self.pane_empty(palette);
        }
        let lanes: Vec<(Status, Vec<&CardView>, bool)> = pm::PANE_LANES
            .iter()
            .map(|status| {
                let cards: Vec<&CardView> =
                    views.iter().filter(|view| view.status == *status).collect();
                let over = self
                    .boards
                    .drag
                    .as_ref()
                    .is_some_and(|drag| drag.over == Some(*status));
                let folded = pm::lane_collapsed(
                    cards.len(),
                    loaded,
                    self.boards.pm.expanded.contains(status),
                    over,
                );
                (*status, cards, folded)
            })
            .collect();
        let rails = lanes.iter().filter(|(_, _, folded)| *folded).count() as f32;
        let open = lanes.len() as f32 - rails;
        let room =
            width - 2. * PANE_PAD - rails * (RAIL + COLUMN_GAP) - (open - 1.).max(0.) * COLUMN_GAP;
        let lane_width = if open > 0. {
            (room / open).max(LANE_MIN).floor()
        } else {
            0.
        };
        div()
            .id("pm-lanes")
            .flex()
            .gap(px(COLUMN_GAP))
            .p(px(PANE_PAD))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_x_scroll()
            .map(axis_locked)
            .track_scroll(&self.boards.scroll)
            .children(
                lanes
                    .into_iter()
                    .enumerate()
                    .map(|(index, (status, cards, folded))| {
                        if folded {
                            self.pane_rail(index, status, palette, cx)
                        } else {
                            self.pane_lane(index, status, &cards, loaded, lane_width, palette, cx)
                        }
                    }),
            )
    }

    /// Nothing on the board yet: say where its cards will come from, not six empty rails.
    fn pane_empty(&self, palette: Palette) -> Stateful<Div> {
        column()
            .id("pm-lanes")
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .px(px(32.))
            .gap(px(8.))
            .children(probe::region(&self.probe, "pm-board-empty", None))
            .child(
                div()
                    .size(px(40.))
                    .mb(px(4.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(column_fill(palette))
                    .child(crate::icons::icon("layout-columns", palette.muted, 18.)),
            )
            .child(
                div()
                    .text_size(crate::theme::scaled(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .child("Nothing on the board yet"),
            )
            .child(
                div()
                    .max_w(px(280.))
                    .text_center()
                    .text_size(crate::theme::scaled(13.))
                    .line_height(crate::theme::scaled(19.))
                    .text_color(palette.muted)
                    .child(
                        "Threads the Project Manager starts appear here. A task you add below \
                         waits in To Do.",
                    ),
            )
    }

    /// An empty lane, folded: its dot and name down a slim rail. A click opens it; so does a
    /// held card coming over it.
    fn pane_rail(
        &self,
        index: usize,
        status: Status,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let takes = self
            .boards
            .drag
            .as_ref()
            .and_then(|drag| model::drop_action(drag.from, status));
        let store = self.boards.column_bounds.clone();
        let letters = status.label().to_uppercase();
        column()
            .id(("pm-rail", index))
            .relative()
            .flex_none()
            .w(px(RAIL))
            .h_full()
            .items_center()
            .pt(px(14.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(column_fill(palette))
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(move |rail| rail.bg(palette.hover))
            // A held card could land here: say so before it arrives.
            .when(takes.is_some(), |rail| {
                rail.border_color(palette.brand_ink.opacity(0.45))
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        let mut store = store.borrow_mut();
                        store.retain(|(lane, _)| *lane != status);
                        store.push((status, bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(probe::region(
                &self.probe,
                format!("pane-rail:{}", status.id()),
                None,
            ))
            .child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(status_tone(status, palette)),
            )
            .child(
                column()
                    .items_center()
                    .text_size(px(10.))
                    .line_height(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.muted)
                    .children(letters.chars().map(|letter| {
                        if letter == ' ' {
                            div().h(px(6.))
                        } else {
                            div().child(letter.to_string())
                        }
                    })),
            )
            .tooltip(tooltip(
                format!("{} · nothing here", status.label()),
                palette,
            ))
            .on_click(cx.listener(move |app, _, _, cx| app.toggle_lane(status, cx)))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn pane_lane(
        &self,
        index: usize,
        status: Status,
        cards: &[&CardView],
        loaded: bool,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drag = self.boards.drag.as_ref();
        let takes = drag.and_then(|drag| model::drop_action(drag.from, status));
        let over = drag.is_some_and(|drag| drag.over == Some(status));
        let store = self.boards.column_bounds.clone();
        let opened = self.boards.pm.expanded.contains(&status);
        let mergeable = cards
            .iter()
            .filter(|view| view.pending.is_none())
            .filter(|view| view.card.pr.as_ref().is_some_and(|pr| pr.mergeable))
            .count();
        let merge_all = (status == Status::PrOpen)
            .then(|| self.board_merge_all(palette, cx))
            .flatten();
        let small = |id: &'static str, label: &'static str| {
            crate::ui::button(id, "", palette)
                .relative()
                .flex_none()
                .h(px(24.))
                .px(px(8.))
                .rounded(px(6.))
                .text_size(crate::theme::scaled(12.))
                .children(probe::region(&self.probe, id, None))
                .child(label)
        };
        column()
            .id(("pm-lane", index))
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .rounded(px(12.))
            .bg(column_fill(palette))
            .border_1()
            .border_color(transparent_black())
            .when(over && takes.is_some(), |lane| {
                lane.border_color(palette.brand_ink.opacity(0.55))
                    .bg(palette.brand_ink.opacity(0.07))
            })
            .when(
                drag.is_some() && takes.is_none() && drag.is_some_and(|d| d.from != status),
                |lane| lane.opacity(0.5),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        let mut store = store.borrow_mut();
                        store.retain(|(lane, _)| *lane != status);
                        store.push((status, bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(probe::region(
                &self.probe,
                format!("pane-lane:{}", status.id()),
                None,
            ))
            .child(
                row()
                    .flex_none()
                    .h(px(38.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.))
                            .rounded_full()
                            .bg(status_tone(status, palette)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.ink)
                            .child(status.label()),
                    )
                    .when(!cards.is_empty(), |header| {
                        header.child(
                            div()
                                .text_size(crate::theme::scaled(12.))
                                .text_color(palette.muted)
                                .child(cards.len().to_string()),
                        )
                    })
                    .child(div().flex_1())
                    .when(
                        status == Status::PrOpen
                            && mergeable > 0
                            && self.boards.can_begin_merge_all(),
                        |header| {
                            header.child(
                                small("board-merge-all", "Merge all…")
                                    .text_color(status_tone(Status::PrOpen, palette))
                                    .tooltip(tooltip(
                                        "Review and merge every open pull request that can merge",
                                        palette,
                                    ))
                                    .on_click(cx.listener(|app, _, _, cx| app.begin_merge_all(cx))),
                            )
                        },
                    )
                    .when(status == Status::Done && !cards.is_empty(), |header| {
                        header.child(
                            small("board-clear-done", "Clear")
                                .text_color(palette.muted)
                                .tooltip(tooltip(
                                    "Dismiss every finished card. Chats are kept.",
                                    palette,
                                ))
                                .on_click(cx.listener(|app, _, _, cx| app.dismiss_done(cx))),
                        )
                    })
                    // An empty lane the person opened folds back the same way.
                    .when(opened && cards.is_empty(), |header| {
                        header.child(
                            icon_button(
                                SharedString::from(format!("pm-lane-fold:{}", status.id())),
                                "chevron-left",
                                palette,
                            )
                            .size(px(24.))
                            .children(probe::region(
                                &self.probe,
                                format!("pm-lane-fold:{}", status.id()),
                                None,
                            ))
                            .tooltip(tooltip("Fold this lane", palette))
                            .on_click(
                                cx.listener(move |app, _, _, cx| app.toggle_lane(status, cx)),
                            ),
                        )
                    }),
            )
            .child(
                column()
                    .id(("pm-lane-cards", index))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .map(axis_locked)
                    .when_some(self.boards.pm.lanes.get(index), |list, scroll| {
                        list.track_scroll(scroll)
                    })
                    .px(px(6.))
                    .pb(px(6.))
                    .gap(px(6.))
                    .children(merge_all)
                    .when(!loaded && cards.is_empty(), |list| {
                        // Shaped like the cards that will arrive.
                        list.children((0..if index < 2 { 2 } else { 1 }).map(|_| {
                            div()
                                .flex_none()
                                .h(px(58.))
                                .rounded(px(8.))
                                .bg(card_fill(palette).opacity(0.6))
                        }))
                    })
                    .when(loaded && cards.is_empty(), |list| {
                        list.child(
                            div()
                                .pt(px(18.))
                                .w_full()
                                .flex()
                                .justify_center()
                                .child(muted("Nothing here", palette).text_size(px(12.))),
                        )
                    })
                    .children(cards.iter().map(|view| {
                        let card = self.pane_card(view, palette, cx);
                        self.card_slot(&view.card.id, card, palette)
                    })),
            )
            .into_any_element()
    }

    /// A card in the pane: its title and exactly one supporting line.
    fn pane_card(&self, view: &CardView, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = view.card.id.clone();
        let selected = self
            .boards
            .panel
            .as_ref()
            .is_some_and(|panel| panel.card == id);
        let held = self
            .boards
            .drag
            .as_ref()
            .is_some_and(|drag| drag.card == id);
        let unread = self
            .boards
            .current()
            .is_some_and(|(_, board)| board.is_unread(&id));
        let tone = status_tone(view.status, palette);
        let focus = self.boards.card_focus.get(&id).cloned();
        let bounds = self.boards.card_bounds.clone();
        let (press_id, click_id, key_id, bounds_id, menu_id) =
            (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let menu_open = self
            .boards
            .card_menu
            .as_ref()
            .is_some_and(|menu| menu.card == id);
        let from = view.status;
        let empty = view.title.trim().is_empty();
        let line = pm::card_line(view).map(|line| self.card_line(&id, line, palette));
        div()
            .id(SharedString::from(format!("board-card:{id}")))
            .relative()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(3.))
            .pl(px(13.))
            .pr(px(11.))
            .py(px(9.))
            .rounded(px(8.))
            .bg(card_fill(palette))
            .border_1()
            .border_color(if selected {
                palette.brand_ink.opacity(0.7)
            } else {
                transparent_black()
            })
            .cursor_pointer()
            .tab_index(0)
            .when_some(focus.as_ref(), |card, focus| card.track_focus(focus))
            .when(keyboard_focus() && !selected, |card| {
                card.focus(move |style| style.border_color(palette.ink.opacity(0.35)))
            })
            .when(!selected, |card| {
                card.hover(move |style| style.border_color(palette.ink.opacity(0.16)))
            })
            .when(menu_open && !selected, |card| {
                card.border_color(palette.ink.opacity(0.24))
            })
            .when(held, |card| card.opacity(0.35))
            .when(view.pending.is_some() && !held, |card| card.opacity(0.7))
            .child(
                canvas(
                    move |rect, _, _| {
                        bounds.borrow_mut().insert(bounds_id, rect);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(focus.clone().and_then(|focus| {
                probe::region(
                    &self.probe,
                    format!("board-card:{}", view.title),
                    Some(Control {
                        role: "button",
                        name: view.title.clone(),
                        focus,
                        disabled: false,
                    }),
                )
            }))
            .children(probe::region(
                &self.probe,
                format!("board-card-id:{id}"),
                None,
            ))
            // The lane's tone as a thin inset edge: it never moves the text.
            .child(
                div()
                    .absolute()
                    .left(px(3.))
                    .top(px(9.))
                    .bottom(px(9.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(tone.opacity(0.75)),
            )
            .child(
                row()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::theme::scaled(13.5))
                            .line_height(crate::theme::scaled(19.))
                            .line_clamp(2)
                            .text_color(if empty { palette.muted } else { palette.ink })
                            .when(unread, |title| title.font_weight(FontWeight::SEMIBOLD))
                            .child(if empty {
                                "New task".to_owned()
                            } else {
                                view.title.clone()
                            }),
                    )
                    .when(unread, |title| {
                        title.child(
                            div()
                                .relative()
                                .mt(px(6.))
                                .children(probe::region(
                                    &self.probe,
                                    format!("board-card-unread:{id}"),
                                    None,
                                ))
                                .child(unread_dot(palette)),
                        )
                    }),
            )
            .children(line)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, event: &MouseDownEvent, _, _| {
                    app.board_press(press_id.clone(), from, event.position);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    app.open_board_card_menu(menu_id.clone(), event.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                if event.is_keyboard() || app.boards.just_dropped() {
                    return;
                }
                app.open_board_card(click_id.clone(), window, cx);
            }))
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if matches!(key, "enter" | "space") {
                    cx.stop_propagation();
                    app.open_board_card(key_id.clone(), window, cx);
                } else if matches!(key, "menu" | "contextmenu")
                    || (key == "f10" && event.keystroke.modifiers.shift)
                {
                    cx.stop_propagation();
                    app.board_card_menu_from_keys(key_id.clone(), window, cx);
                }
            }))
            .into_any_element()
    }

    /// The card's one line: live step, what is needed, the PR's state, or the task's next line.
    fn card_line(&self, id: &str, line: pm::CardLine, palette: Palette) -> Div {
        let attention = status_tone(Status::NeedsYou, palette);
        let pr = status_tone(Status::PrOpen, palette);
        let (color, lines) = match line.tone {
            LineTone::Working => (palette.ink.opacity(0.66), 1),
            LineTone::Attention => (palette.ink.opacity(0.86), 2),
            LineTone::Pr => (pr, 1),
            LineTone::PrBlocked | LineTone::Error => (palette.error, 1),
            LineTone::Quiet => (palette.muted, 1),
        };
        let mark: Option<AnyElement> = match line.tone {
            LineTone::Working => Some(working_mark(id, palette)),
            LineTone::Attention => Some(
                crate::icons::icon("bell", attention, 12.)
                    .flex_none()
                    .mt(px(2.5))
                    .into_any_element(),
            ),
            LineTone::Pr | LineTone::PrBlocked => Some(
                crate::icons::icon("branch", color, 12.)
                    .flex_none()
                    .mt(px(2.5))
                    .into_any_element(),
            ),
            _ => None,
        };
        row().items_start().gap(px(6.)).children(mark).child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .text_size(crate::theme::scaled(12.))
                .line_height(crate::theme::scaled(17.))
                .line_clamp(lines)
                .text_ellipsis()
                .when(line.tone == LineTone::Working, |text| {
                    text.font_family("JetBrains Mono")
                        .text_size(crate::theme::scaled(11.5))
                })
                .text_color(color)
                .children(probe::region(
                    &self.probe,
                    format!("board-card-line:{id}"),
                    None,
                ))
                .child(line.text),
        )
    }

    // --- a thread in the pane ------------------------------------------------------------------

    fn pane_thread(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let panel = self
            .boards
            .panel
            .clone()
            .or_else(|| self.boards.closing.clone());
        let view = panel.as_ref().and_then(|panel| {
            self.boards
                .boards
                .get(&panel.project)
                .and_then(|board| board.view(&panel.project, &panel.card))
        });
        let progress = self.boards.panel_progress;
        let live = self.boards.panel.is_some();
        column()
            .id("pm-thread")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(((1. - progress) * THREAD_TRAVEL).round()))
            .w(px(width))
            .bg(palette.stage)
            .occlude()
            .opacity(progress)
            .children(probe::region(&self.probe, "pm-thread", None))
            .when_some(view, |layer, view| {
                layer
                    .child(self.pane_thread_header(&view, palette, cx))
                    .when(live, |layer| {
                        layer.child(self.board_panel_body(&view, palette, cx))
                    })
            })
    }

    /// Back to the board, the thread's title and status, and Stop while it works. What else
    /// the thread offers (Retry, Mark done, Merge, Reopen, Dismiss) sits on one quiet row below.
    fn pane_thread_header(&self, view: &CardView, palette: Palette, cx: &mut Context<Self>) -> Div {
        let id = view.card.id.clone();
        let todo = self.boards.body.is_some();
        let prompts = self
            .boards
            .shown
            .and_then(|key| self.tile_ref(key))
            .is_some_and(|tile| !tile.prompts.is_empty());
        let working = matches!(view.status, Status::Running | Status::Triage);
        let stop = working && model::actions(view.status).contains(&Action::Shelve);
        let others: Vec<Action> = model::actions(view.status)
            .iter()
            .copied()
            .filter(|action| !(working && *action == Action::Shelve))
            .filter(|action| !(matches!(action, Action::Retry | Action::Complete) && prompts))
            .filter(|action| !(todo && *action == Action::Triage))
            .collect();
        let tone = status_tone(view.status, palette);
        let chip_label = match view.pending {
            Some(action) => action.pending(),
            None => view.status.label(),
        };
        let action_button = |index: usize, action: Action, cx: &mut Context<Self>| {
            let name = format!("board-action:{}", action.name());
            let label = match view.pending {
                Some(pending) if pending == action => pending.pending(),
                _ => action.label(),
            };
            let control = secondary(SharedString::from(name.clone()), label, palette)
                .h(px(26.))
                .px(px(10.))
                .text_size(crate::theme::scaled(12.))
                .when(index == 0 && action != Action::Shelve, |control| {
                    control.text_color(palette.brand_ink)
                })
                .children(probe::region(&self.probe, name, None));
            let blocked =
                action == Action::Merge && !view.card.pr.as_ref().is_some_and(|pr| pr.mergeable);
            if view.pending.is_some() || blocked {
                disabled(control).into_any_element()
            } else {
                let id = id.clone();
                control
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.board_act(id.clone(), action, cx)),
                    )
                    .into_any_element()
            }
        };
        let extras = !others.is_empty() || view.note.is_some() || view.card.pr.is_some();
        column()
            .flex_none()
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                row()
                    .h(px(46.))
                    .pl(px(6.))
                    .pr(px(10.))
                    .gap(px(6.))
                    .child(
                        icon_button("pm-thread-back", "chevron-left", palette)
                            .children(probe::region(&self.probe, "pm-thread-back", None))
                            .tooltip(tooltip_with("Back to the board", Some("Esc"), palette))
                            .on_click(
                                cx.listener(|app, _, window, cx| app.close_board_panel(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::scaled(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.ink)
                            .children(probe::region(&self.probe, "pm-thread-title", None))
                            .child(if view.title.trim().is_empty() {
                                "New task".to_owned()
                            } else {
                                view.title.clone()
                            }),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .h(px(20.))
                            .px(px(7.))
                            .flex()
                            .items_center()
                            .rounded(px(5.))
                            .bg(tone.opacity(0.14))
                            .text_size(crate::theme::scaled(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tone)
                            .children(probe::region(&self.probe, "pm-thread-status", None))
                            .child(chip_label),
                    )
                    .when(stop, |header| {
                        let control = secondary("board-action:stop", "Stop", palette)
                            .h(px(26.))
                            .px(px(10.))
                            .text_size(crate::theme::scaled(12.))
                            .children(probe::region(&self.probe, "board-action:stop", None))
                            .tooltip(tooltip(
                                "Stop the thread and move it back to To Do. Its chat is kept.",
                                palette,
                            ));
                        header.child(if view.pending.is_some() {
                            disabled(control).into_any_element()
                        } else {
                            let id = id.clone();
                            control
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.board_act(id.clone(), Action::Shelve, cx)
                                }))
                                .into_any_element()
                        })
                    }),
            )
            .when(extras, |header| {
                header.child(
                    column()
                        .px(px(12.))
                        .pb(px(10.))
                        .gap(px(8.))
                        .children(view.note.clone().map(|note| {
                            div()
                                .text_size(crate::theme::scaled(12.))
                                .text_color(palette.error)
                                .children(probe::region(&self.probe, "board-panel-note", None))
                                .child(note)
                        }))
                        .children(self.board_pr(view, palette, cx))
                        .when(
                            !others.is_empty() && self.boards.confirm.is_none(),
                            |block| {
                                block.child(
                                    row().gap(px(6.)).flex_wrap().children(
                                        others
                                            .iter()
                                            .enumerate()
                                            .map(|(index, action)| {
                                                action_button(index, *action, cx)
                                            })
                                            .collect::<Vec<_>>(),
                                    ),
                                )
                            },
                        ),
                )
            })
    }
}

/// In Progress: a small accent mark that breathes while the thread works (still for reduced motion).
fn working_mark(id: &str, palette: Palette) -> AnyElement {
    let mark = div()
        .flex_none()
        .mt(px(5.5))
        .size(px(6.))
        .rounded_full()
        .bg(palette.brand_ink);
    if reduced_motion() {
        return mark.into_any_element();
    }
    mark.with_animation(
        SharedString::from(format!("pm-working-{id}")),
        Animation::new(Duration::from_millis(1600))
            .repeat()
            .with_easing(pulsating_between(0.35, 1.)),
        |mark, delta| mark.opacity(delta),
    )
    .into_any_element()
}
