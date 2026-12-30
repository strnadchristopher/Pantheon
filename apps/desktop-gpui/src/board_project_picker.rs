//! The board's project picker: the menu under the header's project button,
//! the scrim behind it, and what remembers that a press just closed it.
use super::{
    Workspace,
    board::{Boards, CLICK_AFTER_DROP},
    board_ui::{BOARD_PAD, HEADER},
};
use crate::{
    probe,
    scrollbar::{Scrollbar, Scrolls},
    theme::Palette,
    ui::{button, column, row_title},
};
use gpui::{prelude::*, *};
use std::time::Instant;

/// What only the picker needs to remember between frames.
#[derive(Default)]
pub(crate) struct ProjectPicker {
    /// When a press outside the menu last closed it.
    closed: Option<Instant>,
}

/// Dims the board under the open project picker so its rows read over busy
/// columns (and the wallpaper, in glass). gpui can't blur in-window content, so
/// a darker veil does the job; it also eats presses, which close the menu.
pub(super) fn board_picker_scrim(palette: Palette) -> Deferred {
    deferred(
        div()
            .id("board-picker-scrim")
            .absolute()
            .top(px(HEADER))
            .left_0()
            .right_0()
            .bottom_0()
            .bg(black().opacity(if palette.dark { 0.5 } else { 0.28 }))
            .occlude(),
    )
}

impl Boards {
    /// A press outside the project menu closed it.
    pub(crate) fn close_picker(&mut self) {
        if std::mem::take(&mut self.picker) {
            self.project_picker.closed = Some(Instant::now());
        }
    }

    /// The picker's own click that follows a press which just closed its menu.
    pub(crate) fn picker_just_closed(&self) -> bool {
        self.project_picker
            .closed
            .is_some_and(|at| at.elapsed() < CLICK_AFTER_DROP)
    }
}

impl Workspace {
    pub(super) fn board_picker_menu(&self, palette: Palette, cx: &mut Context<Self>) -> Scrollbar {
        let current = self.boards.project.clone();
        column()
            .id("board-picker-menu")
            .absolute()
            .top(px(HEADER - 6.))
            .left(px(BOARD_PAD - 6.))
            .w(px(280.))
            .max_h(px(360.))
            .overflow_y_scroll()
            .py(px(4.))
            .rounded(px(8.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .shadow(vec![BoxShadow {
                color: black().opacity(if palette.dark { 0.45 } else { 0.18 }),
                offset: point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
            }])
            .occlude()
            .children(probe::region(&self.probe, "board-picker-menu", None))
            .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                app.boards.close_picker();
                cx.notify();
            }))
            .children(
                self.pantheon
                    .projects
                    .iter()
                    .filter(|project| !project.id.starts_with("new-"))
                    .enumerate()
                    .map(|(index, project)| {
                        let id = project.id.clone();
                        let chosen = current.as_deref() == Some(project.id.as_str());
                        button(("board-project", index), "", palette)
                            .relative()
                            .h(px(32.))
                            .mx(px(4.))
                            .px(px(8.))
                            .gap(px(10.))
                            .rounded(px(6.))
                            .text_size(crate::theme::scaled(13.))
                            .children(probe::region(
                                &self.probe,
                                format!("board-project:{}", project.name),
                                None,
                            ))
                            .child(self.project_badge(
                                &project.id,
                                &project.color,
                                8.,
                                16.,
                                palette,
                            ))
                            .child(row_title(project.name.clone()).text_color(palette.ink))
                            .child(div().w(px(14.)).flex_none().when(chosen, |mark| {
                                mark.child(crate::icons::icon("check", palette.ink, 14.))
                            }))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.open_board(id.clone(), window, cx)
                            }))
                    }),
            )
            .scrollbar(palette)
    }
}
