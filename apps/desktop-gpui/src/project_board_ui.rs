//! Project boards, drawn: the sidebar's Projects menu, the board that slides
//! over the sessions, its six columns and cards, and the one panel on the
//! right that shows a card's text or its real chat.
use super::Workspace;
use super::approval_ui::wait_label;
use super::pantheon_state::MenuPage;
use crate::{
    probe::{self, Control},
    scrollbar::{Scrollbar, Scrolls},
    shell_widgets::{segmented, switch, tooltip, tooltip_with},
    theme::Palette,
    ui::{button, column, keyboard_focus, muted, row, row_title},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::project_board::{self as model, Action, CardView, PrMode, Status};
use std::{cell::RefCell, rc::Rc};

pub(super) const HEADER: f32 = 52.;
const COLUMN_MIN: f32 = 196.;
pub(super) const COLUMN_GAP: f32 = 8.;
pub(super) const BOARD_PAD: f32 = 16.;
const PANEL_MIN: f32 = 400.;
const PANEL_MAX: f32 = 560.;
/// Below this the panel takes the whole board.
const NARROW: f32 = 760.;
const ICON: f32 = 16.;

/// Show whole columns, not the first few letters of the next status.
fn column_width(room: f32) -> f32 {
    let usable = room - 2. * BOARD_PAD + COLUMN_GAP;
    let count = (usable / (COLUMN_MIN + COLUMN_GAP))
        .floor()
        .clamp(1., Status::COLUMNS.len() as f32);
    (usable / count - COLUMN_GAP).max(COLUMN_MIN)
}

/// Keep a scroller on its own axis: the wheel scrolls columns down, Shift+wheel
/// (delivered as a horizontal delta) pans the board. GPUI otherwise feeds the
/// other axis's delta into a single-axis scroller, so both would move.
pub(super) fn axis_locked<E: Styled>(mut element: E) -> E {
    element.style().restrict_scroll_to_axis = Some(true);
    element
}

/// Cards sit on their column with one cue: a fill.
pub(super) fn card_fill(palette: Palette) -> Hsla {
    if palette.glass {
        palette.ink.opacity(0.08)
    } else if palette.dark {
        palette.ink.opacity(0.065)
    } else {
        palette.elevated
    }
}

pub(super) fn column_fill(palette: Palette) -> Hsla {
    palette.ink.opacity(if palette.dark { 0.03 } else { 0.04 })
}

#[track_caller]
pub(super) fn icon_button(
    id: impl Into<ElementId>,
    icon: &'static str,
    palette: Palette,
) -> Stateful<Div> {
    button(id, "", palette)
        .relative()
        .size(px(28.))
        .flex_none()
        .px(px(0.))
        .rounded(px(6.))
        .justify_center()
        .child(crate::icons::icon(icon, palette.ink.opacity(0.7), ICON))
}

pub(super) fn primary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: Palette,
) -> Stateful<Div> {
    button(id, label, palette)
        .relative()
        .flex_none()
        .h(px(32.))
        .px(px(14.))
        .rounded(px(8.))
        .text_size(crate::theme::scaled(13.))
        .font_weight(FontWeight::MEDIUM)
        .bg(palette.brand)
        .text_color(palette.on_brand)
        .hover(move |style| style.bg(palette.brand.opacity(0.88)))
}

pub(super) fn secondary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: Palette,
) -> Stateful<Div> {
    button(id, label, palette)
        .relative()
        .flex_none()
        .h(px(32.))
        .px(px(12.))
        .rounded(px(8.))
        .text_size(crate::theme::scaled(13.))
        .border_color(palette.line)
}

pub(super) fn disabled(element: Stateful<Div>) -> Stateful<Div> {
    element.opacity(0.45).cursor_default()
}

/// Unread work: the sidebar's unread dot, in the accent.
pub(super) fn unread_dot(palette: Palette) -> Div {
    div()
        .flex_none()
        .size(px(7.))
        .rounded_full()
        .bg(palette.brand_ink)
}

/// Each lane's quiet tone: a dot by its name and a thin edge on its cards. Muted for the
/// person's own list, the accent for work in motion, warm for what waits on them, green for
/// finished, violet for an open pull request.
pub(crate) fn status_tone(status: Status, palette: Palette) -> Hsla {
    match status {
        Status::Todo | Status::Unknown => palette.muted.opacity(0.7),
        Status::Triage => hsla(42. / 360., 0.70, if palette.dark { 0.60 } else { 0.45 }, 1.),
        Status::Running => palette.brand_ink,
        Status::NeedsYou => hsla(22. / 360., 0.80, if palette.dark { 0.62 } else { 0.50 }, 1.),
        Status::PrOpen => hsla(
            268. / 360.,
            0.55,
            if palette.dark { 0.70 } else { 0.55 },
            1.,
        ),
        Status::Done => palette.online,
    }
}

/// A card's press, right-click, click and keys, shared by the board and the project pane.
pub(super) fn card_listeners(
    card: Stateful<Div>,
    id: &str,
    from: Status,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let (press_id, click_id, key_id, menu_id) =
        (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
    card.on_mouse_down(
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
    .on_click(cx.listener(move |app, event: &ClickEvent, _, cx| {
        if event.is_keyboard() || app.boards.just_dropped() {
            return;
        }
        app.open_board_card(click_id.clone(), cx);
    }))
    .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
        let key = event.keystroke.key.as_str();
        if matches!(key, "enter" | "space") {
            cx.stop_propagation();
            app.open_board_card(key_id.clone(), cx);
        } else if matches!(key, "menu" | "contextmenu")
            || (key == "f10" && event.keystroke.modifiers.shift)
        {
            cx.stop_propagation();
            app.board_card_menu_from_keys(key_id.clone(), window, cx);
        }
    }))
}

/// Records a lane's bounds, so a held card knows which lane it is over.
pub(super) fn drop_target(
    store: Rc<RefCell<Vec<(Status, Bounds<Pixels>)>>>,
    status: Status,
) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            let mut store = store.borrow_mut();
            store.retain(|(lane, _)| *lane != status);
            store.push((status, bounds));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl Workspace {
    // --- the sidebar's Projects menu ---------------------------------------------

    pub(crate) fn projects_menu(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Classic keeps its own single-chat layout; the board lives in the Portal shell.
        if !self.board_shown() || self.classic {
            return None;
        }
        let open = self.boards.menu_open;
        let unread_total = self.boards.unread_total();
        let current = self
            .boards
            .open
            .then_some(self.boards.project.as_deref())
            .flatten();
        let projects: Vec<_> = self
            .pantheon
            .projects
            .iter()
            .filter(|project| !project.id.starts_with("new-"))
            .collect();
        let toggle = button("projects-menu", "", palette)
            .relative()
            .h(px(32.))
            .px(px(10.))
            .rounded(px(8.))
            .text_size(crate::theme::scaled(13.))
            .text_color(palette.ink.opacity(0.85))
            .children(probe::region(&self.probe, "projects-menu", None))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(px(ICON))
                    .children(probe::region(&self.probe, "projects-row-icon", None))
                    .child(crate::icons::icon(
                        "layout-columns",
                        palette.ink.opacity(0.75),
                        ICON,
                    )),
            )
            .child(
                div()
                    .relative()
                    .ml(px(10.))
                    .children(probe::region(&self.probe, "projects-row-label", None))
                    .child("Projects"),
            )
            // Work that finished or needs the person, on any board, until they open it.
            .when(unread_total > 0, |toggle| {
                toggle.child(
                    div()
                        .relative()
                        .ml(px(8.))
                        .children(probe::region(&self.probe, "projects-unread", None))
                        .child(unread_dot(palette)),
                )
            })
            .child(div().ml_auto().child(crate::icons::icon(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                palette.muted,
                14.,
            )))
            .tooltip(tooltip(
                match (open, unread_total) {
                    (true, 0) => "Hide projects".to_owned(),
                    (false, 0) => "Show projects".to_owned(),
                    (_, 1) => "1 board update to read".to_owned(),
                    (_, n) => format!("{n} board updates to read"),
                },
                palette,
            ))
            .on_click(cx.listener(|app, _, _, cx| app.toggle_projects_menu(cx)));
        let mut items: Vec<AnyElement> = Vec::new();
        if open {
            for (index, project) in projects.iter().enumerate() {
                let id = project.id.clone();
                let (menu_id, key_id, bounds_id) = (id.clone(), id.clone(), id.clone());
                let bounds_store = self.pantheon.row_bounds.clone();
                let selected = current == Some(project.id.as_str());
                items.push(
                    button(("projects-menu-item", index), "", palette)
                        .relative()
                        .h(px(32.))
                        .pl(px(36.))
                        .pr(px(10.))
                        .gap(px(10.))
                        .rounded(px(8.))
                        .text_size(crate::theme::scaled(13.))
                        .when(selected, |item| item.bg(palette.selected))
                        .children(probe::region(
                            &self.probe,
                            format!("projects-menu-item:{}", project.name),
                            None,
                        ))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                let page = MenuPage::Project;
                                app.open_menu(menu_id.clone(), page, event.position, window, cx);
                            }),
                        )
                        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                            let key = event.keystroke.key.as_str();
                            if matches!(key, "menu" | "contextmenu")
                                || (key == "f10" && event.keystroke.modifiers.shift)
                            {
                                cx.stop_propagation();
                                app.row_menu_from_keys(key_id.clone(), window, cx);
                            }
                        }))
                        // Where the keyboard opens this row's menu.
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    bounds_store.borrow_mut().insert(bounds_id, bounds);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(self.project_badge(&project.id, &project.color, 8., 16., palette))
                        .child(row_title(project.name.clone()).text_color(palette.ink))
                        .when(self.boards.unread_in(&project.id) > 0, |item| {
                            let count = self.boards.unread_in(&project.id);
                            item.child(
                                row()
                                    .relative()
                                    .ml_auto()
                                    .flex_none()
                                    .gap(px(6.))
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .children(probe::region(
                                        &self.probe,
                                        format!("projects-menu-unread:{}", project.name),
                                        None,
                                    ))
                                    .child(count.to_string())
                                    .child(unread_dot(palette)),
                            )
                            .tooltip(tooltip(
                                if count == 1 {
                                    "1 update to read".to_owned()
                                } else {
                                    format!("{count} updates to read")
                                },
                                palette,
                            ))
                        })
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if app.boards.open && app.boards.project.as_deref() == Some(id.as_str())
                            {
                                app.close_board(window, cx);
                            } else {
                                app.open_board(id.clone(), window, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
            if projects.is_empty() {
                items.push(
                    row()
                        .h(px(32.))
                        .pl(px(36.))
                        .pr(px(4.))
                        .justify_between()
                        .child(
                            muted(
                                match &self.pantheon.projects_error {
                                    Some(reason) => format!(
                                        "Projects couldn't load: {}",
                                        super::pantheon_state::one_line_reason(reason, 60)
                                    ),
                                    None => "No projects yet".into(),
                                },
                                palette,
                            )
                            .flex_1()
                            .min_w(px(0.))
                            .truncate(),
                        )
                        .children(self.pantheon.projects_error.is_some().then(|| {
                            button("projects-retry", "Retry", palette)
                                .relative()
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .text_size(crate::theme::scaled(12.))
                                .children(probe::region(&self.probe, "projects-retry", None))
                                .on_click(cx.listener(|app, _, _, cx| app.load_projects(cx)))
                        }))
                        .child(
                            button("projects-menu-new", "New project", palette)
                                .relative()
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .text_size(crate::theme::scaled(12.))
                                .children(probe::region(&self.probe, "projects-menu-new", None))
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.show_project_settings(window, cx);
                                    app.create_project(window, cx);
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        Some(
            column()
                .gap(px(2.))
                .child(toggle)
                .children(items)
                .into_any_element(),
        )
    }

    // --- the board -----------------------------------------------------------------

    /// The board over the sessions: from the sidebar's edge (`left`) across
    /// `width`, to the frame's right.
    pub(crate) fn board_layer(
        &self,
        palette: Palette,
        left: f32,
        right: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let boards = &self.boards;
        if !self.board_shown() || (!boards.open && !boards.moving && boards.progress <= 0.) {
            return None;
        }
        let width = width.max(320.);
        let progress = boards.progress;
        // Slides out from under the sidebar; reversible mid-flight.
        let offset = -(1. - progress) * width;
        let surface = if palette.glass {
            palette.stage
        } else {
            palette.stage.opacity(1.)
        };
        Some(
            div()
                .id("project-board-layer")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(left))
                .right(px(right))
                .overflow_hidden()
                // Nothing under the board takes the pointer, so the board
                // carries its own drag listeners (the window's are behind it).
                .occlude()
                .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        if !app.drag_divider(f32::from(event.position.x), cx) {
                            app.board_pointer(event.position, cx);
                        }
                    } else {
                        app.end_divider(cx);
                        app.board_cancel_drag(cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|app, _, window, cx| {
                        if !app.end_divider(cx) {
                            app.board_release(window, cx);
                        }
                    }),
                )
                .child(
                    column()
                        .id("project-board")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(offset.round()))
                        .w(px(width))
                        .bg(surface)
                        .when_some(boards.focus.as_ref(), |board, focus| {
                            board.track_focus(focus)
                        })
                        .children(probe::region(&self.probe, "project-board", None))
                        .map(|board| {
                            if self.manager_view() {
                                // The project view: its Project Manager, the board in a pane.
                                board
                                    .child(self.manager_header(palette, width, cx))
                                    .child(self.manager_body(palette, width, cx))
                            } else {
                                board
                                    .child(self.board_header(palette, width, cx))
                                    .children(self.board_error(palette, cx))
                                    .child(self.board_body(palette, width, cx))
                                    .children(self.board_composer(palette, cx))
                            }
                        })
                        .when(boards.picker, |board| {
                            board.child(super::project_picker::board_picker_scrim(palette))
                        }),
                )
                .into_any_element(),
        )
    }

    /// The project's linked repository, once its settings are read.
    pub(super) fn board_repo(&self) -> Option<String> {
        self.boards
            .project
            .as_ref()
            .and_then(|id| self.boards.settings.get(id))
            .and_then(|state| state.ready())
            .map(|settings| settings.repo.clone())
            .filter(|repo| !repo.is_empty())
    }

    /// The project's name, a menu of the others.
    pub(super) fn board_picker(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let project = self
            .boards
            .project
            .as_deref()
            .and_then(|id| self.pantheon.project(id));
        button("board-picker", "", palette)
            .relative()
            .h(px(32.))
            .px(px(10.))
            .gap(px(8.))
            .rounded(px(8.))
            .max_w(px(320.))
            .when_some(self.boards.picker_focus.as_ref(), |picker, focus| {
                picker.track_focus(focus)
            })
            .when(self.boards.picker, |picker| picker.bg(palette.selected))
            .children(probe::region(&self.probe, "board-picker", None))
            .children(
                project.map(|project| {
                    self.project_badge(&project.id, &project.color, 8., 16., palette)
                }),
            )
            .child(
                row_title(project.map_or_else(|| "Projects".to_owned(), |p| p.name.clone()))
                    .text_size(crate::theme::scaled(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink),
            )
            .child(crate::icons::icon("chevron-down", palette.muted, 14.))
            .tooltip(tooltip("Switch project", palette))
            .on_click(cx.listener(|app, _, _, cx| {
                // The press that closed the menu (outside it) is this same click.
                if !app.boards.picker && !app.boards.picker_just_closed() {
                    app.boards.picker = true;
                } else {
                    app.boards.picker = false;
                }
                cx.notify();
            }))
    }

    /// The board covers the chat headers, and with them the only mouse path back to a closed
    /// sidebar: its header carries the same button.
    pub(super) fn board_show_sidebar(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        (!self.classic && !self.shell.sidebar_docked).then(|| {
            icon_button("board-show-sidebar", "layout-sidebar-left", palette)
                .bg(palette.ink.opacity(if palette.dark { 0.08 } else { 0.06 }))
                .children(probe::region(&self.probe, "board-show-sidebar", None))
                .tooltip(tooltip_with(
                    "Show sidebar",
                    Some(if cfg!(target_os = "macos") {
                        "⌘ D"
                    } else {
                        "Ctrl D"
                    }),
                    palette,
                ))
                .on_click(cx.listener(|app, _, window, cx| app.show_sidebar_from_board(window, cx)))
        })
    }

    fn board_header(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let repo = self.board_repo();
        let room = width - self.panel_width(width) * self.boards.panel_progress;
        let step = self.board_column_width(width) + COLUMN_GAP;
        let content =
            (COLUMN_MIN + COLUMN_GAP) * Status::COLUMNS.len() as f32 - COLUMN_GAP + 2. * BOARD_PAD;
        let picker = self.board_picker(palette, cx);
        row()
            .id("board-header")
            .relative()
            .flex_none()
            .h(px(HEADER))
            .px(px(BOARD_PAD - 6.))
            .gap(px(8.))
            .border_b_1()
            .border_color(palette.hairline)
            .children(self.board_show_sidebar(palette, cx))
            .child(picker)
            .children(repo.filter(|_| width >= 600.).map(|repo| {
                div()
                    .min_w_0()
                    .truncate()
                    .font_family("JetBrains Mono")
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.muted)
                    .child(repo)
            }))
            .child(div().flex_1())
            .when(room > 0. && room < content, |header| {
                header.children(
                    [
                        ("board-prev", "chevron-left", "Previous column", 1.),
                        ("board-next", "chevron-right", "Next column", -1.),
                    ]
                    .into_iter()
                    .map(|(id, icon, label, direction)| {
                        icon_button(id, icon, palette)
                            .children(probe::region(&self.probe, id, None))
                            .tooltip(tooltip(label, palette))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let scroll = &app.boards.scroll;
                                let mut offset = scroll.offset();
                                offset.x = (offset.x + px(direction * step))
                                    .clamp(-scroll.max_offset().width, px(0.));
                                scroll.set_offset(offset);
                                cx.notify();
                            }))
                    }),
                )
            })
            .child(self.board_settings_button(palette, cx))
            .child(self.board_close_button("Close board", palette, cx))
            .when(self.boards.picker, |header| {
                // Deferred above the scrim: the columns and cards that follow the
                // header in the tree would otherwise paint over the menu.
                header.child(deferred(self.board_picker_menu(palette, cx)).with_priority(1))
            })
    }

    pub(super) fn board_settings_button(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        icon_button("board-settings", "settings", palette)
            .children(probe::region(&self.probe, "board-settings", None))
            .tooltip(tooltip("Project settings", palette))
            .on_click(cx.listener(|app, _, window, cx| {
                let Some(id) = app.boards.project.clone() else {
                    return;
                };
                app.open_project_settings(id, window, cx);
            }))
    }

    pub(super) fn board_close_button(
        &self,
        label: &'static str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        icon_button("board-close", "close", palette)
            .children(probe::region(&self.probe, "board-close", None))
            .tooltip(tooltip_with(label, Some("Esc"), palette))
            .on_click(cx.listener(|app, _, window, cx| app.close_board(window, cx)))
    }

    pub(super) fn board_error(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, board) = self.boards.current()?;
        let error = board.error.clone()?;
        Some(
            row()
                .flex_none()
                .gap(px(12.))
                .px(px(BOARD_PAD))
                .py(px(8.))
                .text_size(crate::theme::scaled(13.))
                .child(div().text_color(palette.error).child(if board.loaded {
                    format!("Board not refreshed · {error}")
                } else {
                    format!("Board couldn't load · {error}")
                }))
                .child(
                    secondary("board-retry", "Try again", palette)
                        .h(px(28.))
                        .children(probe::region(&self.probe, "board-retry", None))
                        .on_click(cx.listener(|app, _, _, cx| app.list_board(cx))),
                )
                .into_any_element(),
        )
    }

    fn panel_width(&self, width: f32) -> f32 {
        if width < NARROW {
            width
        } else {
            (width * 0.42).clamp(PANEL_MIN, PANEL_MAX)
        }
    }

    fn board_column_width(&self, width: f32) -> f32 {
        let full = column_width(width);
        if width < NARROW {
            return full;
        }
        // Move with the drawer instead of snapping at each column breakpoint.
        let beside = column_width(width - self.panel_width(width));
        full + (beside - full) * self.boards.panel_progress
    }

    fn board_body(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Div {
        let narrow = width < NARROW;
        let panel_open = self.boards.panel.is_some();
        let panel_width = self.panel_width(width);
        let slot = (panel_width * self.boards.panel_progress).round();
        // A narrow board gives the whole width to an open panel.
        let columns_hidden =
            narrow && panel_open && !self.boards.moving && self.boards.panel_progress >= 1.;
        let mut body = div().flex().flex_1().min_h_0().relative();
        body.style().align_items = Some(AlignItems::Stretch);
        body.when(!columns_hidden, |body| {
            body.child(self.board_columns(palette, self.board_column_width(width), cx))
        })
        .when(slot > 0., |body| {
            body.child(self.board_panel_slot(palette, slot, panel_width, narrow, cx))
        })
    }

    fn board_columns(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Scrollbar {
        let views = self
            .boards
            .current()
            .map(|(project, board)| board.views(project))
            .unwrap_or_default();
        let loaded = self.boards.current().is_some_and(|(_, board)| board.loaded);
        // Each column must be a direct child for native scroll bounds and Tab reveal.
        div()
            .id("board-columns")
            .flex()
            .gap(px(COLUMN_GAP))
            .p(px(BOARD_PAD))
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .map(axis_locked)
            .children(Status::COLUMNS.iter().enumerate().map(|(index, status)| {
                // Done's lane also holds open pull requests, first: they still have a step.
                let mut cards: Vec<&CardView> = views
                    .iter()
                    .filter(|view| view.status.lane() == *status)
                    .collect();
                cards.sort_by_key(|view| view.status != Status::PrOpen);
                self.board_column(index, *status, &cards, loaded, width, palette, cx)
            }))
            .scrollbar_on(&self.boards.scroll, palette)
    }

    fn board_column(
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
        let mergeable = cards
            .iter()
            .filter(|view| view.status == Status::PrOpen && view.pending.is_none())
            .filter(|view| view.card.pr.as_ref().is_some_and(|pr| pr.mergeable))
            .count();
        let merge_all = (status == Status::Done)
            .then(|| self.board_merge_all(palette, cx))
            .flatten();
        column()
            .id(("board-column", index))
            .relative()
            .w(px(width))
            .flex_none()
            .h_full()
            .rounded(px(12.))
            .bg(column_fill(palette))
            .border_1()
            .border_color(transparent_black())
            .when(over && takes.is_some(), |column| {
                column
                    .border_color(palette.brand_ink.opacity(0.55))
                    .bg(palette.brand_ink.opacity(0.07))
            })
            // While a card is held, columns that won't take it step back.
            .when(
                drag.is_some() && takes.is_none() && drag.is_some_and(|d| d.from != status),
                |column| column.opacity(0.5),
            )
            .child(drop_target(self.boards.column_bounds.clone(), status))
            .children(probe::region(
                &self.probe,
                format!("board-column:{}", status.id()),
                None,
            ))
            .child(
                row()
                    .flex_none()
                    .h(px(40.))
                    .px(px(12.))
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
                    .when(status == Status::Done && !cards.is_empty(), |header| {
                        header.child(div().flex_1())
                    })
                    // Every open pull request that GitHub says can merge, after one confirmation.
                    .when(
                        status == Status::Done
                            && mergeable > 0
                            && self.boards.can_begin_merge_all(),
                        |header| {
                            header.child(
                                button("board-merge-all", "", palette)
                                    .relative()
                                    .h(px(24.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .text_size(px(12.))
                                    .text_color(status_tone(Status::PrOpen, palette))
                                    .children(probe::region(&self.probe, "board-merge-all", None))
                                    .tooltip(tooltip(
                                        "Review and merge every open pull request that can merge",
                                        palette,
                                    ))
                                    .child("Merge all…")
                                    .on_click(cx.listener(|app, _, _, cx| app.begin_merge_all(cx))),
                            )
                        },
                    )
                    // Done work piles up: one press clears it (chats are kept).
                    .when(status == Status::Done && !cards.is_empty(), |header| {
                        header.child(
                            button("board-clear-done", "", palette)
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .text_size(crate::theme::scaled(12.))
                                .text_color(palette.muted)
                                .children(probe::region(&self.probe, "board-clear-done", None))
                                .tooltip(tooltip(
                                    "Dismiss every finished card. Chats are kept.",
                                    palette,
                                ))
                                .child("Clear")
                                .on_click(cx.listener(|app, _, _, cx| app.dismiss_done(cx))),
                        )
                    }),
            )
            .child(
                column()
                    .id(("board-column-cards", index))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .map(axis_locked)
                    .px(px(8.))
                    .pb(px(8.))
                    .gap(px(8.))
                    .children(merge_all)
                    .when(!loaded && cards.is_empty(), |list| {
                        // Shaped like the cards that will arrive.
                        list.children((0..if index < 3 { 2 } else { 1 }).map(|_| {
                            div()
                                .flex_none()
                                .h(px(56.))
                                .rounded(px(8.))
                                .bg(card_fill(palette).opacity(0.6))
                        }))
                    })
                    .children(cards.iter().map(|view| {
                        let card = self.board_card(view, palette, cx);
                        self.card_slot(&view.card.id, card, palette)
                    }))
                    .scrollbar(palette),
            )
            .into_any_element()
    }

    /// Merge all, at the top of Done's lane: exactly what will merge and one confirmation,
    /// then its progress, and where it stopped.
    pub(super) fn board_merge_all(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let all = self.boards.merge_all.as_ref()?;
        if self.boards.project.as_deref() != Some(all.project.as_str()) {
            return None;
        }
        let board = self.boards.boards.get(&all.project);
        let line = |text: String, color: Hsla| {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(color)
                .child(text)
        };
        let mut block = column()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(status_tone(Status::PrOpen, palette).opacity(0.5))
            .bg(card_fill(palette))
            .children(probe::region(&self.probe, "board-merge-all-panel", None));
        if !all.confirmed {
            let count = all.queue.len();
            block = block
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(palette.ink)
                        .child(if count == 1 {
                            "Merge 1 pull request?".to_owned()
                        } else {
                            format!("Merge {count} pull requests?")
                        }),
                )
                .children(all.queue.iter().map(|(id, _, head, base)| {
                    let pr = board
                        .and_then(|board| board.card(id))
                        .and_then(|card| card.pr.as_ref());
                    let short: String = head.chars().take(7).collect();
                    let name =
                        pr.map_or_else(|| id.clone(), |pr| format!("{} #{}", pr.repo, pr.number));
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(px(11.))
                        .text_color(palette.muted)
                        // Exactly what will merge: wrapped, never cut.
                        .child(format!("{name} → {base} · head {short}"))
                }))
                .when(all.skipped > 0, |block| {
                    block.child(line(
                        format!(
                            "{} not mergeable yet and left out.",
                            if all.skipped == 1 {
                                "1 is".to_owned()
                            } else {
                                format!("{} are", all.skipped)
                            }
                        ),
                        palette.muted,
                    ))
                })
                .child(line(
                    "Each merges only at the head shown. The first refusal stops the rest.".into(),
                    palette.muted,
                ))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            primary("board-merge-all-confirm", "Merge all", palette)
                                .children(probe::region(
                                    &self.probe,
                                    "board-merge-all-confirm",
                                    None,
                                ))
                                .on_click(cx.listener(|app, _, _, cx| app.confirm_merge_all(cx))),
                        )
                        .child(
                            secondary("board-merge-all-cancel", "Cancel", palette)
                                .children(probe::region(
                                    &self.probe,
                                    "board-merge-all-cancel",
                                    None,
                                ))
                                .on_click(cx.listener(|app, _, _, cx| app.cancel_merge_all(cx))),
                        ),
                );
            return Some(block.into_any_element());
        }
        let total = all.merged + all.queue.len() + usize::from(all.current.is_some());
        match &all.stopped {
            None => {
                block = block
                    .child(line(
                        format!("Merging… {} of {total}", all.merged + 1),
                        palette.ink,
                    ))
                    .child(
                        secondary("board-merge-all-stop", "Stop after this one", palette)
                            .h(px(28.))
                            .children(probe::region(&self.probe, "board-merge-all-stop", None))
                            .on_click(cx.listener(|app, _, _, cx| app.cancel_merge_all(cx))),
                    );
            }
            Some(reason) => {
                let merged = if all.merged == 1 {
                    "Merged 1 pull request.".to_owned()
                } else {
                    format!("Merged {} pull requests.", all.merged)
                };
                block =
                    block
                        .child(line(merged, palette.ink))
                        .when(!reason.is_empty(), |block| {
                            block.child(line(reason.clone(), palette.error).children(
                                probe::region(&self.probe, "board-merge-all-stopped", None),
                            ))
                        })
                        .child(
                            secondary("board-merge-all-done", "OK", palette)
                                .h(px(28.))
                                .children(probe::region(&self.probe, "board-merge-all-done", None))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.boards.merge_all = None;
                                    cx.notify();
                                })),
                        );
            }
        }
        Some(block.into_any_element())
    }

    /// The composer along the bottom: every send is a new To Do task. Start runs
    /// it with the model picked beside it (Auto routes it).
    pub(super) fn board_composer(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editor = self.boards.composer.clone()?;
        crate::ui::tint_editor(&editor, palette, cx);
        let ready = self.boot == super::Boot::Ready && self.boards.project.is_some();
        let empty = editor.read(cx).text.trim().is_empty();
        let picked = self.boards.composer_model.as_ref();
        let label = picked.map_or_else(
            || "Auto".to_owned(),
            |choice| {
                self.composer_model_rows()
                    .into_iter()
                    .find(|row| row.model == choice.model)
                    .map_or_else(|| choice.model.clone(), |row| row.label)
            },
        );
        let pill = button("board-composer-model", "", palette)
            .relative()
            .flex_none()
            .h(px(30.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(8.))
            .max_w(px(220.))
            .text_size(crate::theme::scaled(12.))
            .text_color(palette.muted)
            .when(self.boards.composer_menu, |pill| pill.bg(palette.selected))
            .children(probe::region(&self.probe, "board-composer-model", None))
            .when(picked.is_none(), |pill| {
                pill.child(crate::icons::icon("wand", palette.muted, 13.))
            })
            .child(row_title(label))
            .child(crate::icons::icon("chevron-up", palette.muted, 13.))
            .tooltip(tooltip("Model for new tasks", palette))
            .on_click(cx.listener(|app, _, _, cx| app.toggle_composer_menu(cx)));
        let reading = self.boards.files.reading();
        let send = icon_button("board-composer-send", "arrow-up", palette)
            .children(probe::region(&self.probe, "board-composer-send", None))
            .tooltip(tooltip_with(
                if reading {
                    "Reading files…"
                } else {
                    "Add to To Do"
                },
                Some("Enter"),
                palette,
            ))
            .when(empty || !ready || reading, |send| {
                send.opacity(0.45).cursor_default()
            })
            .on_click(cx.listener(|app, _, _, cx| app.submit_board_composer(cx)));
        let attach = icon_button("board-composer-attach", "plus", palette)
            .children(probe::region(&self.probe, "board-composer-attach", None))
            .tooltip(tooltip("Attach files", palette))
            .on_click(cx.listener(|app, _, window, cx| {
                // Typing (and Enter) carries on in the composer after picking.
                app.focus_board_composer(window, cx);
                app.pick_board_files(cx);
            }));
        let files = self.board_file_chips(palette, cx);
        Some(
            div()
                .id("board-composer")
                .relative()
                .flex_none()
                .px(px(BOARD_PAD))
                .pb(px(BOARD_PAD))
                .child(
                    div()
                        .id("board-composer-surface")
                        .relative()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .pl(px(6.))
                        .pr(px(6.))
                        .py(px(6.))
                        .rounded(px(12.))
                        .bg(card_fill(palette))
                        .border_1()
                        .border_color(palette.line)
                        .drag_over::<ExternalPaths>(move |style, _, _, _| {
                            style
                                .bg(palette.brand_ink.opacity(0.08))
                                .border_color(palette.brand_ink.opacity(0.7))
                        })
                        .on_drop(cx.listener(|app, paths: &ExternalPaths, window, cx| {
                            app.focus_board_composer(window, cx);
                            app.attach_board_paths(paths.paths().to_vec(), cx);
                            cx.stop_propagation();
                        }))
                        .children(probe::region(&self.probe, "board-composer", None))
                        .children(files.map(|files| div().pl(px(2.)).child(files)))
                        .child(
                            row()
                                .gap(px(8.))
                                .child(attach)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .max_h(px(160.))
                                        .py(px(4.))
                                        .text_size(crate::theme::scaled(14.))
                                        .child(editor),
                                )
                                .child(pill)
                                .child(send),
                        ),
                )
                .when(self.boards.composer_menu, |bar| {
                    bar.child(self.board_composer_menu(palette, cx))
                })
                .into_any_element(),
        )
    }

    fn composer_model_rows(&self) -> Vec<hermes_desktop_gpui::model_routing::ModelRow> {
        match &self.models.catalog {
            Some(Ok(catalog)) => {
                hermes_desktop_gpui::model_routing::model_rows(catalog, "", &self.models.favorites)
            }
            _ => Vec::new(),
        }
    }

    fn board_composer_menu(&self, palette: Palette, cx: &mut Context<Self>) -> Scrollbar {
        use hermes_desktop_gpui::{model_catalog::ModelChoice, model_routing};
        let rows = self.composer_model_rows();
        let current = self.boards.composer_model.clone();
        let status = match &self.models.catalog {
            None => Some("Loading models…".to_owned()),
            Some(Err(e)) => Some(e.clone()),
            _ if rows.is_empty() => Some("No models found".to_owned()),
            _ => None,
        };
        let item = |id: ElementId,
                    label: String,
                    hint: String,
                    chosen: bool,
                    choice: Option<ModelChoice>,
                    cx: &mut Context<Self>| {
            button(id, "", palette)
                .relative()
                .h(px(30.))
                .mx(px(4.))
                .px(px(8.))
                .gap(px(8.))
                .rounded(px(6.))
                .text_size(crate::theme::scaled(13.))
                .children(probe::region(
                    &self.probe,
                    format!("board-composer-option:{label}"),
                    None,
                ))
                .when(choice.is_none(), |r| {
                    r.child(crate::icons::icon("wand", palette.muted, 14.))
                })
                .child(row_title(label).flex_1().text_color(palette.ink))
                .child(div().w(px(14.)).flex_none().when(chosen, |mark| {
                    mark.child(crate::icons::icon("check", palette.brand_ink, 14.))
                }))
                .tooltip(tooltip(hint, palette))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.choose_composer_model(choice.clone(), window, cx)
                }))
        };
        let auto = item(
            "board-composer-auto".into(),
            "Auto".to_owned(),
            model_routing::AUTO_MODEL_HINT.to_owned(),
            current.is_none(),
            None,
            cx,
        );
        let models: Vec<_> = rows
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let provider = model_routing::pick_seat(&row.providers, &self.models.quotas, None)
                    .unwrap_or_else(|| row.providers[0].clone());
                let chosen = current
                    .as_ref()
                    .is_some_and(|c| c.model == row.model && row.providers.contains(&c.provider));
                item(
                    ("board-composer-choice", index).into(),
                    row.label.clone(),
                    format!("{} · {}", row.group, row.model),
                    chosen,
                    Some(ModelChoice {
                        model: row.model,
                        provider,
                    }),
                    cx,
                )
            })
            .collect();
        column()
            .id("board-composer-menu")
            .absolute()
            .bottom(px(BOARD_PAD + 50.))
            .right(px(BOARD_PAD))
            .w(px(280.))
            .max_h(px(360.))
            .overflow_y_scroll()
            .py(px(4.))
            .rounded(px(8.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .occlude()
            .children(probe::region(&self.probe, "board-composer-menu", None))
            .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                app.boards.close_composer_menu();
                cx.notify();
            }))
            .child(auto)
            .children(status.map(|s| muted(s, palette).px(px(12.)).py(px(6.))))
            .children(models)
            .scrollbar(palette)
    }

    fn board_card(&self, view: &CardView, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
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
        let fill = card_fill(palette);
        let meta: Option<(String, Hsla)> = if let Some(note) = &view.note {
            Some((note.clone(), palette.error))
        } else if view.save_error.is_some() {
            Some(("Not saved".into(), palette.error))
        } else if let Some(action) = view.pending {
            Some((action.pending().into(), palette.muted))
        } else if let Some(pr) = &view.card.pr {
            Some((
                if pr.detail.is_empty() {
                    format!("#{}", pr.number)
                } else {
                    format!("#{} · {}", pr.number, pr.detail)
                },
                if pr.mergeable {
                    palette.muted
                } else {
                    palette.error
                },
            ))
        } else if view.status == Status::Running {
            // In Progress: the model it runs on; its latest step goes on the line below.
            view.card.model.clone().map(|model| (model, palette.muted))
        } else if let Some(detail) = view.card.detail.as_deref().and_then(model::shown_detail) {
            Some((
                detail,
                if view.status == Status::NeedsYou {
                    palette.ink.opacity(0.8)
                } else {
                    palette.muted
                },
            ))
        } else if view.status == Status::Todo && !view.card.attachments.is_empty() {
            let files = match view.card.attachments.len() {
                1 => "1 attachment".to_owned(),
                n => format!("{n} attachments"),
            };
            Some((
                view.card
                    .model
                    .as_ref()
                    .map_or(files.clone(), |model| format!("{model} · {files}")),
                palette.muted,
            ))
        } else {
            view.card.model.clone().map(|model| (model, palette.muted))
        };
        let step = (view.status == Status::Running && view.pending.is_none())
            .then(|| view.card.activity.clone().filter(|a| !a.trim().is_empty()))
            .flatten();
        let unread = self
            .boards
            .current()
            .is_some_and(|(_, board)| board.is_unread(&id));
        let tone = status_tone(view.status, palette);
        let merge = (view.status == Status::PrOpen && view.pending.is_none())
            .then(|| view.card.pr.as_ref().map(|pr| pr.mergeable))
            .flatten();
        let merge_id = id.clone();
        // To Do: Start sends the card to Triage without opening it (pending shows "Starting…").
        let start = view.status == Status::Todo && view.pending.is_none();
        let start_id = id.clone();
        let age = model::card_age(&view.card, model::now());
        let focus = self.boards.card_focus.get(&id).cloned();
        let bounds = self.boards.card_bounds.clone();
        let bounds_id = id.clone();
        let menu_open = self
            .boards
            .card_menu
            .as_ref()
            .is_some_and(|menu| menu.card == id);
        let from = view.status;
        let empty = view.title.trim().is_empty();
        div()
            .id(SharedString::from(format!("board-card:{id}")))
            .relative()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(8.))
            .bg(fill)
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
            // The card stays in place, faded, while its ghost travels.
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
            // The lane's tone as a thin inset edge, like a chat's project bar: never moves text.
            .child(
                div()
                    .absolute()
                    .left(px(3.))
                    .top(px(10.))
                    .bottom(px(10.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(tone.opacity(0.75)),
            )
            .child(
                row()
                    .items_start()
                    .gap(px(8.))
                    .child(crate::agent_avatar_ui::beside(
                        view.card.agent_name.as_deref(),
                        16.,
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::theme::scaled(14.))
                            .line_height(crate::theme::scaled(20.))
                            .line_clamp(2)
                            .text_color(if empty { palette.muted } else { palette.ink })
                            .when(unread, |title| title.font_weight(FontWeight::SEMIBOLD))
                            .child(if empty {
                                "New task".to_owned()
                            } else {
                                view.label()
                            }),
                    ))
                    // Unread until the person opens it.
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
            .children(
                view.waits_on()
                    .and_then(|kind| wait_label(kind, palette))
                    .map(|label| {
                        label.relative().children(probe::region(
                            &self.probe,
                            format!("board-card-waiting:{id}"),
                            None,
                        ))
                    }),
            )
            .when(meta.is_some() || age.is_some(), |card| {
                // What's happening on the left, how long it's sat here on the right.
                card.child(
                    row()
                        .items_start()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().children(meta.map(|(text, color)| {
                            div()
                                .text_size(crate::theme::scaled(12.))
                                .line_height(crate::theme::scaled(17.))
                                .line_clamp(2)
                                .text_color(color)
                                .child(text)
                        })))
                        .children(age.map(|age| {
                            div()
                                .flex_none()
                                .text_size(crate::theme::scaled(11.))
                                .line_height(crate::theme::scaled(17.))
                                .text_color(palette.muted.opacity(0.8))
                                .children(probe::region(
                                    &self.probe,
                                    format!("board-card-age:{id}"),
                                    None,
                                ))
                                .child(age)
                        })),
                )
            })
            .children(step.map(|step| {
                // A flex child of a row, like the line above: a long step ends in an ellipsis.
                row().child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        // A one-line clamp measures at the row's final width (see `row_title`).
                        .line_clamp(1)
                        .text_ellipsis()
                        .font_family("JetBrains Mono")
                        .text_color(palette.ink.opacity(0.7))
                        .children(probe::region(
                            &self.probe,
                            format!("board-card-step:{id}"),
                            None,
                        ))
                        .child(step),
                )
            }))
            // An open pull request still has a step: its state, and Merge behind the confirmation.
            .when_some(merge, |card, mergeable| {
                card.child(
                    row()
                        .gap(px(8.))
                        .pt(px(2.))
                        .child(
                            div()
                                .flex_none()
                                .px(px(6.))
                                .rounded(px(4.))
                                .text_size(px(11.))
                                .line_height(px(17.))
                                .bg(status_tone(Status::PrOpen, palette).opacity(0.14))
                                .text_color(status_tone(Status::PrOpen, palette))
                                .child(if mergeable { "PR open" } else { "PR blocked" }),
                        )
                        .child(div().flex_1())
                        .child({
                            let control = button(
                                SharedString::from(format!("board-card-merge:{id}")),
                                "Merge…",
                                palette,
                            )
                            .relative()
                            .flex_none()
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .text_size(px(12.))
                            .children(probe::region(
                                &self.probe,
                                format!("board-card-merge:{id}"),
                                None,
                            ));
                            if mergeable {
                                control
                                    .text_color(status_tone(Status::PrOpen, palette))
                                    .tooltip(tooltip("Review and merge this pull request", palette))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.stop_propagation();
                                        app.merge_from_card(merge_id.clone(), cx)
                                    }))
                            } else {
                                disabled(control).tooltip(tooltip(
                                    view.card
                                        .pr
                                        .as_ref()
                                        .map(|pr| pr.detail.clone())
                                        .filter(|detail| !detail.is_empty())
                                        .unwrap_or_else(|| "Not mergeable yet".into()),
                                    palette,
                                ))
                            }
                        }),
                )
            })
            .when(start, |card| {
                card.child(row().pt(px(2.)).child(div().flex_1()).child({
                    let control = button(
                        SharedString::from(format!("board-card-start:{id}")),
                        Action::Triage.label(),
                        palette,
                    )
                    .relative()
                    .flex_none()
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .children(probe::region(
                        &self.probe,
                        format!("board-card-start:{id}"),
                        None,
                    ));
                    if empty {
                        disabled(control).tooltip(tooltip("Write the task first", palette))
                    } else {
                        control
                            .text_color(status_tone(Status::Triage, palette))
                            .tooltip(tooltip("Send to Triage", palette))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |app, _, _, cx| {
                                cx.stop_propagation();
                                app.board_act(start_id.clone(), Action::Triage, cx)
                            }))
                    }
                }))
            })
            .map(|card| card_listeners(card, &id, from, cx))
            .into_any_element()
    }

    /// A card's right-click menu (drawn at the window's root, over everything):
    /// Delete task on To Do, Mark done on Needs You.
    pub(crate) fn board_card_menu(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.boards.card_menu.as_ref()?;
        let focus = self.boards.card_menu_focus.clone()?;
        let id = menu.card.clone();
        let (key_id, click_id) = (id.clone(), id.clone());
        let complete = menu.complete;
        let (row_id, glyph, label, ink) = if complete {
            (
                "board-card-complete",
                "check",
                Action::Complete.label(),
                palette.ink,
            )
        } else {
            ("board-card-delete", "cross", "Delete task", palette.error)
        };
        let take = move |app: &mut Self, id: String, cx: &mut Context<Self>| {
            if complete {
                app.complete_board_card(id, cx)
            } else {
                app.delete_board_card(id, cx)
            }
        };
        Some(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(
                    column()
                        .id("board-card-menu")
                        .track_focus(&focus)
                        .relative()
                        .occlude()
                        .min_w(px(170.))
                        .py(px(4.))
                        .bg(palette.elevated)
                        .border_1()
                        .border_color(palette.line)
                        .rounded(px(8.))
                        .text_size(crate::theme::scaled(13.))
                        .children(probe::region(&self.probe, "board-card-menu", None))
                        .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                            app.close_board_card_menu(cx);
                        }))
                        .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
                            match event.keystroke.key.as_str() {
                                "enter" | "space" => take(app, key_id.clone(), cx),
                                "escape" => {
                                    app.close_board_card_menu(cx);
                                }
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .child(
                            row()
                                .id(row_id)
                                .relative()
                                .h(px(crate::ui::pantheon_ui::MENU_ROW))
                                .mx(px(4.))
                                .px(px(8.))
                                .gap(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .text_color(ink)
                                // The menu's only row: highlighted, as Enter takes it.
                                .bg(palette.hover)
                                .children(probe::region(&self.probe, row_id, None))
                                .child(crate::icons::icon(glyph, ink.opacity(0.8), 16.))
                                .child(row_title(label))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    take(app, click_id.clone(), cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The held card, following the pointer (drawn at the window's root, over everything).
    pub(crate) fn board_ghost(&self, palette: Palette) -> Option<AnyElement> {
        let drag = self.boards.drag.as_ref()?;
        let (project, board) = self.boards.current()?;
        let view = board.view(project, &drag.card)?;
        if drag.composer.is_some() {
            // Over a composer the card becomes the reference it will drop.
            let title = match view.title.trim() {
                "" => "New task".to_owned(),
                title => title.to_owned(),
            };
            return Some(
                anchored()
                    .position(drag.pointer + point(px(10.), px(10.)))
                    .child(self.board_ghost_chip(title, palette))
                    .into_any_element(),
            );
        }
        let position = drag.pointer - drag.offset;
        Some(
            anchored()
                .position(position)
                .child(
                    div()
                        .w(drag.size.width)
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .bg(palette.elevated)
                        .shadow(vec![BoxShadow {
                            color: black().opacity(if palette.dark { 0.45 } else { 0.18 }),
                            offset: point(px(0.), px(8.)),
                            blur_radius: px(16.),
                            spread_radius: px(0.),
                        }])
                        .children(probe::region(&self.probe, "board-ghost", None))
                        .child(crate::agent_avatar_ui::beside(
                            view.card.agent_name.as_deref(),
                            16.,
                            div()
                                .text_size(crate::theme::scaled(14.))
                                .line_height(crate::theme::scaled(20.))
                                .line_clamp(2)
                                .text_color(palette.ink)
                                .child(view.label()),
                        )),
                )
                .into_any_element(),
        )
    }

    // --- the panel -------------------------------------------------------------------

    fn board_panel_slot(
        &self,
        palette: Palette,
        slot: f32,
        panel_width: f32,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Div {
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
        // The panel takes space: the columns narrow beside it rather than under it.
        div()
            .relative()
            .flex_none()
            .h_full()
            .w(px(slot))
            .overflow_hidden()
            .child(
                column()
                    .id("board-panel")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(panel_width))
                    .when(!narrow, |panel| {
                        panel.border_l_1().border_color(palette.hairline)
                    })
                    .children(probe::region(&self.probe, "board-panel", None))
                    .when_some(view, |panel, view| {
                        let live = self.boards.panel.is_some();
                        panel
                            .child(self.board_panel_header(&view, narrow, palette, cx))
                            .when(live, |panel| {
                                panel.child(self.board_panel_body(&view, palette, cx))
                            })
                    }),
            )
    }

    fn board_panel_header(
        &self,
        view: &CardView,
        narrow: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = view.card.id.clone();
        let todo = self.boards.body.is_some();
        let prompts = self
            .boards
            .shown
            .and_then(|key| self.tile_ref(key))
            .is_some_and(|tile| !tile.prompts.is_empty());
        let actions: Vec<Action> = model::actions(view.status)
            .iter()
            .copied()
            // Answering the question resumes the work; Retry is for a failed run, and
            // Mark done for a finished one.
            .filter(|action| !(matches!(action, Action::Retry | Action::Complete) && prompts))
            .filter(|action| !(todo && *action == Action::Triage))
            .collect();
        let status_line = [
            Some(view.status_label().to_owned()),
            view.card.model.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        // In Progress shows its latest step where a finished card shows its result.
        let detail = if view.status == Status::Running {
            view.card
                .activity
                .clone()
                .filter(|step| !step.trim().is_empty())
        } else {
            view.card
                .detail
                .as_deref()
                .and_then(model::shown_detail)
                .filter(|_| view.card.pr.is_none())
        };
        let dates = model::card_dates(&view.card, view.status, model::now());
        column()
            .flex_none()
            .px(px(16.))
            .pb(px(12.))
            .gap(px(8.))
            .border_b_1()
            .border_color(palette.hairline)
            .child(
                row()
                    .h(px(HEADER - 4.))
                    .gap(px(6.))
                    .when(narrow, |header| {
                        header.child(
                            icon_button("board-panel-back", "chevron-left", palette)
                                .ml(px(-6.))
                                .children(probe::region(&self.probe, "board-panel-back", None))
                                .tooltip(tooltip("Back to the board", palette))
                                .on_click(cx.listener(|app, _, _, cx| app.close_board_panel(cx))),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .children(probe::region(&self.probe, "board-panel-status", None))
                            .child(status_line),
                    )
                    .child(
                        icon_button("board-panel-close", "close", palette)
                            .mr(px(-6.))
                            .children(probe::region(&self.probe, "board-panel-close", None))
                            .tooltip(tooltip_with("Close", Some("Esc"), palette))
                            .on_click(cx.listener(|app, _, _, cx| app.close_board_panel(cx))),
                    ),
            )
            .when(!todo, |header| {
                header.child(crate::agent_avatar_ui::beside(
                    view.card.agent_name.as_deref(),
                    18.,
                    div()
                        .text_size(crate::theme::scaled(15.))
                        .line_height(crate::theme::scaled(22.))
                        .font_weight(FontWeight::MEDIUM)
                        .line_clamp(2)
                        .text_color(palette.ink)
                        .child(view.label()),
                ))
            })
            .children(dates.map(|dates| {
                div()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.muted)
                    .children(probe::region(&self.probe, "board-panel-dates", None))
                    .child(dates)
            }))
            .children(detail.map(|detail| {
                div()
                    .text_size(crate::theme::scaled(13.))
                    .line_height(crate::theme::scaled(19.))
                    .line_clamp(4)
                    .text_color(if view.status == Status::NeedsYou {
                        palette.ink
                    } else {
                        palette.muted
                    })
                    .children(probe::region(&self.probe, "board-panel-detail", None))
                    .child(detail)
            }))
            .children(view.note.clone().map(|note| {
                div()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.error)
                    .children(probe::region(&self.probe, "board-panel-note", None))
                    .child(note)
            }))
            .children(self.board_pr(view, palette, cx))
            .when(
                !actions.is_empty() && self.boards.confirm.is_none(),
                |header| {
                    header.child(
                        row()
                            .gap(px(8.))
                            .children(actions.into_iter().enumerate().map(|(index, action)| {
                                let label = match view.pending {
                                    Some(pending) if pending == action => pending.pending(),
                                    _ => action.label(),
                                };
                                let busy = view.pending.is_some();
                                let merge_blocked = action == Action::Merge
                                    && !view.card.pr.as_ref().is_some_and(|pr| pr.mergeable);
                                let probe_name = format!("board-action:{}", action.name());
                                let control = if index == 0 && action != Action::Shelve {
                                    primary(SharedString::from(probe_name.clone()), label, palette)
                                } else {
                                    secondary(
                                        SharedString::from(probe_name.clone()),
                                        label,
                                        palette,
                                    )
                                }
                                .children(probe::region(&self.probe, probe_name, None));
                                let id = id.clone();
                                if busy || merge_blocked {
                                    disabled(control)
                                        .when(merge_blocked, |control| {
                                            let reason = view
                                                .card
                                                .pr
                                                .as_ref()
                                                .map(|pr| pr.detail.clone())
                                                .filter(|detail| !detail.is_empty())
                                                .unwrap_or_else(|| "Not mergeable yet".into());
                                            control.tooltip(tooltip(reason, palette))
                                        })
                                        .into_any_element()
                                } else {
                                    control
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.board_act(id.clone(), action, cx)
                                        }))
                                        .into_any_element()
                                }
                            })),
                    )
                },
            )
    }

    /// The linked pull request, or the merge the person is confirming.
    pub(super) fn board_pr(
        &self,
        view: &CardView,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(confirm) = self
            .boards
            .confirm
            .as_ref()
            .filter(|c| c.card == view.card.id)
        {
            let short: String = confirm.head_sha.chars().take(7).collect();
            return Some(
                column()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(palette.line)
                    .children(probe::region(&self.probe, "board-merge", None))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(14.))
                            .line_height(crate::theme::scaled(20.))
                            .text_color(palette.ink)
                            .child(format!(
                                "Merge {} #{} into {}?",
                                confirm.repo, confirm.number, confirm.base
                            )),
                    )
                    .child(
                        div()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::scaled(11.))
                            .text_color(palette.muted)
                            .child(format!("Head {short}")),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                primary("board-merge-confirm", "Merge", palette)
                                    .children(probe::region(
                                        &self.probe,
                                        "board-merge-confirm",
                                        None,
                                    ))
                                    .on_click(cx.listener(|app, _, _, cx| app.confirm_merge(cx))),
                            )
                            .child(
                                secondary("board-merge-cancel", "Cancel", palette)
                                    .children(probe::region(
                                        &self.probe,
                                        "board-merge-cancel",
                                        None,
                                    ))
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.boards.confirm = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let pr = view.card.pr.as_ref()?;
        let url = pr.url.clone();
        Some(
            column()
                .gap(px(4.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(column_fill(palette))
                .children(probe::region(&self.probe, "board-pr", None))
                .child(
                    row()
                        .gap(px(8.))
                        .child(crate::icons::icon("branch", palette.muted, 14.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::scaled(13.))
                                .text_color(palette.ink)
                                .child(format!("{} #{} → {}", pr.repo, pr.number, pr.base)),
                        )
                        .child(
                            button("board-pr-open", "Open", palette)
                                .relative()
                                .flex_none()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .text_size(crate::theme::scaled(12.))
                                .text_color(palette.brand_ink)
                                .children(probe::region(&self.probe, "board-pr-open", None))
                                .tooltip(tooltip(url.clone(), palette))
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        ),
                )
                .when(!pr.detail.is_empty(), |block| {
                    block.child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .line_height(crate::theme::scaled(17.))
                            .text_color(if pr.mergeable {
                                palette.muted
                            } else {
                                palette.error
                            })
                            .child(pr.detail.clone()),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn board_panel_body(
        &self,
        view: &CardView,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some((_, editor)) = &self.boards.body {
            let id = view.card.id.clone();
            let retry = id.clone();
            let empty = editor.read(cx).text.trim().is_empty();
            let starting = view.pending == Some(Action::Triage);
            let start = primary(
                "board-action:start",
                if starting {
                    Action::Triage.pending()
                } else {
                    Action::Triage.label()
                },
                palette,
            )
            .children(probe::region(&self.probe, "board-action:start", None));
            return column()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("board-body-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(16.))
                        .pt(px(12.))
                        .child(
                            div()
                                .relative()
                                .children(probe::region(&self.probe, "board-body", None))
                                .child(editor.clone()),
                        )
                        .children(
                            self.board_card_files(&view.card, view.pending.is_none(), palette, cx)
                                .map(|files| div().pt(px(12.)).pb(px(4.)).child(files)),
                        )
                        .scrollbar(palette),
                )
                .child(
                    row()
                        .flex_none()
                        .gap(px(8.))
                        .px(px(16.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(palette.hairline)
                        .children(view.save_error.clone().map(|reason| {
                            row()
                                .gap(px(8.))
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(crate::theme::scaled(12.))
                                        .text_color(palette.error)
                                        .child(format!("Not saved · {reason}")),
                                )
                                .child(
                                    button("board-save-retry", "Retry", palette)
                                        .relative()
                                        .flex_none()
                                        .h(px(24.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .text_size(crate::theme::scaled(12.))
                                        .children(probe::region(
                                            &self.probe,
                                            "board-save-retry",
                                            None,
                                        ))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.retry_board_save(retry.clone(), cx)
                                        })),
                                )
                        }))
                        .child(div().flex_1())
                        .child(if empty || starting {
                            disabled(start).into_any_element()
                        } else {
                            start
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.board_act(id.clone(), Action::Triage, cx)
                                }))
                                .into_any_element()
                        }),
                )
                .into_any_element();
        }
        if let Some(tile) = self.boards.shown.and_then(|key| self.tile_ref(key)) {
            // The real chat: its transcript, composer, approvals and stop.
            return self
                .chat_surface(tile, palette, None, false, cx)
                .into_any_element();
        }
        // Triage: the routing agent has not started the chat yet.
        column()
            .flex_1()
            .min_h_0()
            .px(px(16.))
            .pt(px(16.))
            .gap(px(8.))
            .child(
                div()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(palette.muted)
                    .children(probe::region(&self.probe, "board-waiting", None))
                    .child(match view.pending {
                        Some(action) => action.pending(),
                        None => "Waiting for the routing agent",
                    }),
            )
            .child(
                div()
                    .text_size(crate::theme::scaled(14.))
                    .line_height(crate::theme::scaled(21.))
                    .text_color(palette.ink.opacity(0.8))
                    .child(view.card.body.clone()),
            )
            .into_any_element()
    }

    // --- Settings -----------------------------------------------------------------------

    /// Settings → Chats: the profile's default for code changes in repo-linked projects.
    pub(crate) fn board_settings_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.board_shown() {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let state = &self.boards.global;
        let on = state.ready().is_some_and(|settings| settings.open_prs);
        let description = match state {
            super::board::Load::Failed(reason) => format!("Couldn't load · {reason}"),
            super::board::Load::Ready(_) => {
                "Code changes in projects linked to a GitHub repository go through a pull request. Off edits files directly.".into()
            }
            _ => "Loading…".into(),
        };
        rows.push(
            switch("setting-open-prs", "Open pull requests", on, palette)
                .description(description)
                .disabled(state.ready().is_none())
                .probe(probe::region(&self.probe, "setting-open-prs", None))
                .on_toggle(self.act(cx, move |app, _, cx| app.set_global_open_prs(!on, cx)))
                .into_any_element(),
        );
        if matches!(state, super::board::Load::Failed(_)) {
            rows.push(
                button("setting-open-prs-retry", "Try again", palette)
                    .relative()
                    .mx(px(10.))
                    .h(px(28.))
                    .rounded(px(6.))
                    .text_size(crate::theme::scaled(13.))
                    .children(probe::region(&self.probe, "setting-open-prs-retry", None))
                    .on_click(cx.listener(|app, _, _, cx| app.read_board_settings(None, cx)))
                    .into_any_element(),
            );
        }
        if let Some(note) = self.boards.settings_note.get("") {
            rows.push(
                div()
                    .px(px(10.))
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.error)
                    .child(note.clone())
                    .into_any_element(),
            );
        }
        rows
    }

    /// Settings → a project's repository, base branch and pull request choice.
    pub(crate) fn board_project_fields(
        &self,
        project: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.board_shown() {
            return None;
        }
        let fields = self
            .boards
            .fields
            .as_ref()
            .filter(|fields| fields.project == project)?;
        let label = |text: &'static str| {
            div()
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.muted)
                .child(text)
        };
        let field = |editor: AnyElement, name: &'static str| {
            div()
                .relative()
                .w_full()
                .px(px(8.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(palette.line)
                .text_size(crate::theme::scaled(13.5))
                .children(probe::region(&self.probe, name, None))
                .child(editor)
        };
        let state = self
            .boards
            .settings
            .get(project)
            .cloned()
            .unwrap_or_default();
        let global = self.boards.global.ready().map(|settings| settings.open_prs);
        let mode = state.ready().map(|settings| settings.pr_mode);
        let id = project.to_owned();
        let this = cx.entity().downgrade();
        let choice: AnyElement = match (&state, mode) {
            (_, Some(mode)) => segmented(
                "project-pr-mode",
                &PrMode::ALL.map(|mode| (mode, mode.label())),
                mode,
                palette,
                |label| {
                    probe::region(
                        &self.probe,
                        format!("project-pr-mode-{}", label.to_lowercase()),
                        None,
                    )
                },
                move |mode, _, cx| {
                    let id = id.clone();
                    let _ = this.update(cx, |app, cx| app.set_project_pr_mode(id, mode, cx));
                },
            )
            .into_any_element(),
            (super::board::Load::Failed(reason), None) => {
                let retry = project.to_owned();
                row()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.error)
                            .child(format!("Couldn't load · {reason}")),
                    )
                    .child(
                        button("project-board-retry", "Try again", palette)
                            .relative()
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .text_size(crate::theme::scaled(12.))
                            .children(probe::region(&self.probe, "project-board-retry", None))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.read_board_settings(Some(retry.clone()), cx)
                            })),
                    )
                    .into_any_element()
            }
            _ => muted("Loading…", palette)
                .text_size(crate::theme::scaled(12.))
                .into_any_element(),
        };
        Some(
            column()
                .gap(px(10.))
                .child(
                    column()
                        .gap(px(4.))
                        .child(label("GitHub repository"))
                        .child(field(
                            fields.repo.clone().into_any_element(),
                            "project-repo",
                        )),
                )
                .child(
                    column()
                        .gap(px(4.))
                        .child(label("Base branch"))
                        .child(field(
                            fields.branch.clone().into_any_element(),
                            "project-base-branch",
                        )),
                )
                .child(
                    column()
                        .gap(px(4.))
                        .child(label("Quick check"))
                        .child(field(
                            fields.quick_check.clone().into_any_element(),
                            "project-quick-check",
                        ))
                        .child(
                            muted(
                                "Agents run this before opening a pull request. Pantheon never runs it.",
                                palette,
                            )
                            .text_size(crate::theme::scaled(12.)),
                        ),
                )
                .child(
                    column()
                        .gap(px(6.))
                        .child(
                            row()
                                .justify_between()
                                .child(label("Open pull requests"))
                                .children(global.map(|on| {
                                    muted(
                                        if on {
                                            "Default is On"
                                        } else {
                                            "Default is Off"
                                        },
                                        palette,
                                    )
                                    .text_size(crate::theme::scaled(12.))
                                })),
                        )
                        .child(choice),
                )
                .children(self.boards.settings_note.get(project).map(|note| {
                    div()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.error)
                        .children(probe::region(&self.probe, "project-board-note", None))
                        .child(note.clone())
                }))
                .into_any_element(),
        )
    }
}
