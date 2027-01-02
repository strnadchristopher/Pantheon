use hermes_desktop_gpui::workspace_lifecycle::OverlayAction;
#[path = "palette_ui.rs"]
mod palette_ui;
pub(crate) use palette_ui::{PaletteState, step_cursor};
#[path = "pantheon_ui.rs"]
pub(crate) mod pantheon_ui;
#[path = "settings_errors.rs"]
mod settings_errors;
#[path = "settings_projects.rs"]
mod settings_projects;
#[path = "settings_ui.rs"]
mod settings_ui;
#[path = "sidebar_ui.rs"]
mod sidebar_ui;
#[path = "thread_ui.rs"]
mod thread_ui;
pub(crate) use thread_ui::ThreadView;

#[path = "row_fade.rs"]
pub(crate) mod row_fade;
#[path = "transcript_edge.rs"]
pub(crate) mod transcript_edge;
#[cfg(test)]
#[path = "user_bubble_tests.rs"]
mod user_bubble_tests;

use crate::discovery;
use crate::{
    editor::Editor,
    scrollbar::Scrolls,
    theme::*,
    workspace::{Boot, Overlay, Workspace},
};
use crate::{
    pages::Page,
    probe::{self, Control},
    transcript_selection::{BLOCK_KEY_STRIDE, CopySelection, Media, join_selected},
    transcript_text,
    workspace::Tile,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::landing::{self, Place};
use hermes_desktop_gpui::oracle_attention::{GroupKey, chat_group};
use hermes_desktop_gpui::sidebar_groups::{self, GoalState};
use hermes_desktop_gpui::tiling::{self, Area, Layout};
use hermes_desktop_gpui::transcript::{self, Block, CodePaint, HighlightRequest};
use hermes_desktop_gpui::ui_settings::SessionGrouping;
use hermes_desktop_gpui::window_chrome;
use hermes_desktop_gpui::wire::{ActivityState, Message, SessionRow};
use serde_json::json;

actions!(
    workspace,
    [
        NewChat,
        NewTile,
        FlipLayout,
        FullscreenTile,
        WorkspacePicker,
        SaveWorkspace,
        CycleLayout,
        CloseChat,
        ReopenClosed,
        Sidebar,
        PaletteOpen,
        StarModel,
        HistoryOpen,
        AppearanceOpen,
        Notifications,
        Cancel,
        Compose,
        Expand,
        Send,
        Queue,
        Back,
        Forward,
        NextTab,
        PreviousTab,
        NextFocus,
        PreviousFocus,
        FocusTileLeft,
        FocusTileRight,
        FocusTileUp,
        FocusTileDown,
        MoveTileLeft,
        MoveTileRight,
        MoveTileUp,
        MoveTileDown,
        ScreenToggle,
        SearchChats,
        Quit
    ]
);

pub fn bind(cx: &mut App, primary: &str) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-f", StarModel, Some("Workspace")),
        KeyBinding::new("alt-enter", Queue, Some("Workspace")),
        KeyBinding::new("ctrl-alt-enter", NewTile, Some("Workspace")),
        KeyBinding::new("ctrl-alt-w", CloseChat, Some("Workspace")),
        KeyBinding::new("ctrl-alt-space", CycleLayout, Some("Workspace")),
        KeyBinding::new("ctrl-alt-/", FlipLayout, Some("Workspace")),
        KeyBinding::new("ctrl-alt-f", FullscreenTile, Some("Workspace")),
        KeyBinding::new("ctrl-alt-o", WorkspacePicker, Some("Workspace")),
        KeyBinding::new("ctrl-alt-s", SaveWorkspace, Some("Workspace")),
        // Between chats: the tile beside the active one, else the next chat.
        // Ctrl+Alt+Arrow has no text-editing meaning, so it works from the
        // composer too (Electron's #115980 rebinding of Next/Previous chat).
        KeyBinding::new("ctrl-alt-left", FocusTileLeft, Some("Workspace")),
        KeyBinding::new("ctrl-alt-right", FocusTileRight, Some("Workspace")),
        KeyBinding::new("ctrl-alt-up", FocusTileUp, Some("Workspace")),
        KeyBinding::new("ctrl-alt-down", FocusTileDown, Some("Workspace")),
        KeyBinding::new("ctrl-alt-shift-left", MoveTileLeft, Some("Workspace")),
        KeyBinding::new("ctrl-alt-shift-right", MoveTileRight, Some("Workspace")),
        KeyBinding::new("ctrl-alt-shift-up", MoveTileUp, Some("Workspace")),
        KeyBinding::new("ctrl-alt-shift-down", MoveTileDown, Some("Workspace")),
        KeyBinding::new(&format!("{primary}-n"), NewChat, Some("Workspace")),
        KeyBinding::new(&format!("{primary}-w"), CloseChat, Some("Workspace")),
        KeyBinding::new(
            &format!("{primary}-shift-t"),
            ReopenClosed,
            Some("Workspace"),
        ),
        // Ctrl+D: the sidebar. Ctrl+B stays Bold in the editor, so a sidebar
        // key never fights a formatting key.
        KeyBinding::new(&format!("{primary}-d"), Sidebar, Some("Workspace")),
        KeyBinding::new(&format!("{primary}-k"), PaletteOpen, Some("Workspace")),
        KeyBinding::new(&format!("{primary}-p"), PaletteOpen, Some("Workspace")),
        KeyBinding::new(
            &format!("{primary}-shift-h"),
            HistoryOpen,
            Some("Workspace"),
        ),
        KeyBinding::new(&format!("{primary}-,"), AppearanceOpen, Some("Workspace")),
        KeyBinding::new(
            &format!("{primary}-shift-i"),
            Notifications,
            Some("Workspace"),
        ),
        KeyBinding::new(&format!("{primary}-l"), Compose, Some("Workspace")),
        // The agent's screen (computer use) and the sidebar's chat search.
        KeyBinding::new(
            &format!("{primary}-shift-s"),
            ScreenToggle,
            Some("Workspace"),
        ),
        KeyBinding::new(
            &format!("{primary}-shift-k"),
            SearchChats,
            Some("Workspace"),
        ),
        KeyBinding::new(&format!("{primary}-shift-e"), Expand, Some("Workspace")),
        KeyBinding::new("alt-left", Back, Some("Workspace")),
        KeyBinding::new("alt-right", Forward, Some("Workspace")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Workspace")),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, Some("Workspace")),
        KeyBinding::new("tab", NextFocus, Some("Workspace")),
        KeyBinding::new("shift-tab", PreviousFocus, Some("Workspace")),
        KeyBinding::new("escape", Cancel, Some("Workspace")),
        KeyBinding::new("enter", Send, Some("Editor")),
        KeyBinding::new(&format!("{primary}-q"), Quit, None),
    ]);
}

#[track_caller]
pub(crate) fn column() -> Div {
    div().flex().flex_col()
}
#[track_caller]
pub(crate) fn row() -> Div {
    div().flex().items_center()
}

#[track_caller]
fn heading(label: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family("Oswald")
        .font_weight(FontWeight::LIGHT)
        .text_size(crate::theme::scaled(size))
        .child(label.into())
}

thread_local! {
    static KEYBOARD_FOCUS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Focus moved by Tab/Shift+Tab since the last mouse press.
pub(crate) fn keyboard_focus() -> bool {
    KEYBOARD_FOCUS.with(std::cell::Cell::get)
}

pub(crate) fn set_keyboard_focus(keyboard: bool) {
    KEYBOARD_FOCUS.with(|cell| cell.set(keyboard));
}

#[track_caller]
pub(crate) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: Palette,
) -> Stateful<Div> {
    let label = label.into();
    let ring = keyboard_focus();
    row()
        .id(id)
        .tab_index(0)
        .h(px(30.))
        .px(px(9.))
        .rounded(px(3.))
        .text_size(crate::theme::scaled(14.))
        .cursor_pointer()
        // GPUI accepts one hover refinement per element. Callers can set its base style.
        .hover(move |style| style.bg(palette.hover))
        // A neutral hairline ring, only while navigating by keyboard (GPUI
        // has no focus-visible, so a click would otherwise leave a box).
        .when(ring, |button| {
            button.focus(move |style| style.border_color(palette.ink.opacity(0.28)))
        })
        .border_1()
        .border_color(gpui::transparent_black())
        // An empty label would still take a flex gap and push content right.
        .when(!label.is_empty(), |button| button.child(label))
}

/// DESIGN.md: an agent's chats are 40px rows.
pub(crate) const SESSION_ROW_HEIGHT: f32 = 40.;
/// A chat row with its latest line under the title (`session_latest`).
pub(crate) const SESSION_ROW_TWO_LINE_HEIGHT: f32 = 52.;
/// What a chat row grows by when it carries its project's and agent's pills over the title.
pub(crate) const SESSION_ROW_PILLS: f32 = 18.;
/// Settings takes most of the window on each axis.
fn settings_extent(window: Pixels, min: f32, max: f32) -> f32 {
    (f32::from(window) * 0.84).clamp(min, max)
}

/// Settings → Updates: the app and backend updaters beside their patch notes.
pub(crate) const UPDATES_TAB: usize = 5;
/// Settings' Errors tab follows the seven fixed tabs and stays visible while selected.
pub(crate) const ERRORS_TAB: usize = 7;

#[track_caller]
pub(crate) fn row_title(title: impl Into<SharedString>) -> Div {
    // GPUI's nowrap measurement can reuse the unconstrained text layout after
    // the flex row gets its final width. A one-line clamp measures at that width.
    div()
        .flex_1()
        .min_w_0()
        .line_clamp(1)
        .text_ellipsis()
        .child(row_fade::Leaf(StyledText::new(title.into())))
}

#[track_caller]
pub(crate) fn muted(text: impl Into<SharedString>, palette: Palette) -> Div {
    div()
        .text_color(palette.muted)
        .text_size(crate::theme::scaled(13.))
        .child(text.into())
}

#[track_caller]
pub(crate) fn search_strip(input: Entity<crate::editor::Editor>, p: Palette) -> Div {
    row()
        .flex_none()
        .h(px(44.))
        .px(px(16.))
        .gap(px(10.))
        .border_b_1()
        .border_color(p.hairline)
        .child(crate::icons::icon("search", p.muted, 16.))
        .child(div().min_w_0().flex_1().child(input))
}

pub(crate) fn list_row(id: impl Into<ElementId>, selected: bool, p: Palette) -> Stateful<Div> {
    row()
        .id(id)
        .relative()
        .h(px(36.))
        .flex_none()
        .px(px(12.))
        .gap(px(8.))
        .rounded(px(7.))
        .text_size(crate::theme::scaled(14.))
        .text_color(p.ink)
        .cursor_pointer()
        .when(selected, |r| {
            r.bg(p.brand_ink.opacity(0.11)).child(
                div()
                    .absolute()
                    .left(px(3.))
                    .top(px(10.))
                    .w(px(2.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(p.brand_ink),
            )
        })
        .when(!selected, |r| r.hover(move |s| s.bg(p.hover)))
}

pub(crate) fn tint_editor(entity: &Entity<Editor>, palette: Palette, cx: &mut Context<Workspace>) {
    if entity.read(cx).accent != palette.brand_ink || entity.read(cx).muted != palette.muted {
        entity.update(cx, |editor, cx| {
            editor.accent = palette.brand_ink;
            editor.muted = palette.muted;
            cx.notify();
        });
    }
}

impl Workspace {
    /// The sidebar sits beside the sessions (also while it slides). Set by
    /// `advance_sidebar` each frame for the current window width.
    fn sidebar_docked(&self, _width: Pixels) -> bool {
        self.pushed_sidebar_width() > 0.
    }

    pub(super) fn shell_geometry(&self, size: Size<Pixels>) -> landing::ShellGeometry {
        let sidebar = self.pushed_sidebar_width();
        let mut shell = landing::shell_geometry(
            f32::from(size.width),
            f32::from(size.height),
            sidebar,
            self.status_open,
        );
        if self.archie.is_some() && shell.rail > 0. {
            shell.stage_width += shell.rail - ARCHIE_RAIL;
            shell.rail = ARCHIE_RAIL;
        }
        shell.stage_width = (shell.stage_width - self.native_pane_width()).max(1.);
        shell
    }

    pub(crate) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Instant to the input: the slide starts on the next frame and the
        // choice is saved in the background.
        if self.sidebar_placement(window.viewport_size()).pushes() {
            self.sidebar = !self.sidebar;
            // Focus inside the closing sidebar (say, the Settings gear after
            // Settings closed) would vanish with it and strand the shortcuts.
            // The board keeps its own keys.
            let on_board = self
                .boards
                .focus
                .as_ref()
                .is_some_and(|focus| focus.contains_focused(window, cx));
            if !self.sidebar
                && self.current_overlay().is_none()
                && !on_board
                && !self.tile().pane_focus.contains_focused(window, cx)
            {
                self.focus_draft(window, cx);
            }
            self.schedule_save(cx);
        } else {
            self.transition_overlay(OverlayAction::ToggleSidebarSheet);
        }
        cx.notify();
    }

    fn cycle_tab(&mut self, direction: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_overlay().is_some() {
            return;
        }
        let keys = self.layout_keys();
        // From Oracle, which is not among them, next is the first chat and previous the last.
        let index = keys
            .iter()
            .position(|key| *key == self.stage_key())
            .unwrap_or(if direction > 0 {
                keys.len().max(1) - 1
            } else {
                0
            });
        let next = (index as isize + direction).rem_euclid(keys.len().max(1) as isize) as usize;
        if let Some(key) = keys.get(next) {
            self.select(*key, window, cx);
        }
    }

    fn workspace(&self, palette: Palette, size: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let width = size.width;
        let docked = self.sidebar_docked(width);
        let shell = self.shell_geometry(size);
        let right_available = f32::from(width)
            - shell.rail
            - shell.inset
            - 2. * shell.border
            - self.pushed_sidebar_width();
        // A native plugin pane docked on the right. A layer that covers the sessions (the board,
        // computer use) stops at its edge: its surface is clear in glass themes, so anything
        // under it would read through it.
        let docked_right = self.native_pane_width();
        // A window too narrow to share: the sidebar slides over the sessions.
        let overlaid = self
            .shell
            .sidebar_placement
            .is_some_and(|placement| !placement.pushes())
            && self.shell.sidebar_shown > 0.;
        // row() centers controls on the cross axis. The shell and the frame
        // are flex containers whose panels must stretch in the block axis.
        let mut layout = div().flex().flex_1().min_h_0().overflow_hidden();
        layout.style().align_items = Some(AlignItems::Stretch);
        let mut frame = div()
            .flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .mt(px(shell.inset))
            .mr(px(shell.inset))
            .mb(px(shell.floor));
        frame.style().align_items = Some(AlignItems::Stretch);
        layout
            .when(shell.rail > 0., |layout| {
                layout.child(self.rail(palette, shell.rail, cx))
            })
            .child(
                frame
                    .when(shell.border > 0., |frame| {
                        let (color, y, blur) = if palette.dark {
                            (gpui::black().opacity(0.20), -4., 30.)
                        } else {
                            (Hsla::from(rgb(0x121426)).opacity(0.10), 8., 12.)
                        };
                        frame
                            .rounded(px(FRAME_RADIUS))
                            .border_1()
                            .border_color(palette.line)
                            .bg(palette.canvas)
                            .when(self.archie.is_none(), |frame| {
                                frame.shadow(vec![BoxShadow {
                                    color,
                                    offset: point(px(0.), px(y)),
                                    blur_radius: px(blur * 0.5),
                                    spread_radius: px(0.),
                                }])
                            })
                    })
                    .when(docked, |frame| frame.child(self.sidebar_slot(palette, cx)))
                    // Under a settled board the sessions are not drawn (nothing
                    // about them changes); while it slides they fade beneath it.
                    // The screen view draws the active chat itself: the sessions under it are
                    // not drawn (one copy of each composer, nothing showing through glass).
                    // Jobs and Results stand in for them the same way.
                    .child(
                        if self.board_covers() || self.screen.open || self.page_covers() {
                            div().flex_1().min_w_0().into_any_element()
                        } else if self.boards.open || self.boards.moving {
                            self.stage(palette, size, cx)
                                .opacity(1. - self.boards.progress)
                                .into_any_element()
                        } else {
                            self.stage(palette, size, cx).into_any_element()
                        },
                    )
                    .children(self.native_pane(palette, cx))
                    .children(if self.page_covers() {
                        None
                    } else {
                        self.board_layer(
                            palette,
                            self.pushed_sidebar_width(),
                            docked_right,
                            right_available - docked_right,
                            cx,
                        )
                    })
                    // Computer use covers the sessions area (the board's place), never a sidebar.
                    .children(if self.page_covers() {
                        None
                    } else {
                        self.screen_layer(palette, self.pushed_sidebar_width(), docked_right, cx)
                    })
                    .children(
                        self.visible_page()
                            .filter(|_| self.page_covers())
                            .map(|page| {
                                self.page_overlay(page, right_available - docked_right, palette, cx)
                                    .left(px(self.pushed_sidebar_width()))
                                    .right(px(docked_right))
                            }),
                    )
                    .when(docked && !self.shell.sidebar_moving, |frame| {
                        frame.child(self.sidebar_sash(size, cx))
                    })
                    .when(overlaid, |frame| {
                        frame
                            // No dimming: a click beside the sidebar closes it.
                            .when(self.sidebar_sheet_open(), |frame| {
                                frame.child(
                                    div()
                                        .id("sidebar-scrim")
                                        .absolute()
                                        .inset_0()
                                        .occlude()
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.dismiss(window, cx)
                                        })),
                                )
                            })
                            .child(
                                row()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .bottom_0()
                                    .occlude()
                                    .when(width < px(COMPACT) && !crate::mvp::MVP, |sheet| {
                                        sheet.child(self.rail(palette, RAIL, cx).h_full())
                                    })
                                    .child(self.sidebar_slot(palette, cx).h_full()),
                            )
                    }),
            )
    }

    fn status_bar_toggle(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        row()
            .id("status-bar-toggle")
            .tab_index(0)
            .absolute()
            .children(probe::region(&self.probe, "statusToggle", None))
            .right(px(if self.status_open { 6. } else { 13. }))
            .bottom(px(if self.status_open { 12. } else { 13. }))
            .size(px(20.))
            .justify_center()
            .rounded(px(6.))
            .bg(palette.chip())
            .hover(move |view| view.bg(palette.hover))
            .cursor_pointer()
            .child(crate::icons::icon("panel-bottom", palette.ink, 13.))
            .on_click(cx.listener(|app, _, _, cx| {
                app.status_open = !app.status_open;
                app.save_ui_settings(cx);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|app, event: &MouseDownEvent, _, cx| {
                    app.status_menu = Some(event.position);
                    cx.notify();
                }),
            )
    }

    fn rail(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Div {
        let welcome = self.boot == Boot::Welcome;
        let rail_color = palette.ink.opacity(0.6);
        let icon_button = |id: &'static str, icon: &'static str, active: bool, spotlight: bool| {
            row()
                .id(id)
                .tab_index(0)
                .size(px(RAIL_BUTTON))
                .justify_center()
                .rounded(px(6.))
                .relative()
                .cursor_pointer()
                .when(active || spotlight, |button| button.bg(palette.selected))
                .hover(move |button| button.bg(palette.hover))
                .focus(move |button| button.bg(palette.selected))
                .child(crate::theme::icon(
                    icon,
                    if active || spotlight {
                        palette.ink
                    } else {
                        rail_color
                    },
                    20.,
                ))
        };
        let nav = [
            (Page::Agents, "rail-robot", Some(Place::Agents)),
            (Page::Connections, "circle-square", Some(Place::Connections)),
            (Page::Capabilities, "plug", None),
            (Page::Library, "file", None),
            (Page::Routines, "clock", Some(Place::Routines)),
        ];
        column()
            .w(px(width))
            .flex_none()
            .items_center()
            .gap(px(8.))
            .pt(px(RAIL_NAV_TOP))
            .pb(px(40.))
            .bg(palette.canvas)
            .relative()
            .children(probe::region(&self.probe, "rail", None))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(window_chrome::RAIL_MARK_TOP))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .size(px(RAIL_MARK))
                            .children(probe::region(&self.probe, "windowMark", None))
                            .child(crate::brand::mark(palette.dark, RAIL_MARK)),
                    ),
            )
            .child(
                icon_button(
                    "rail-chat",
                    "message",
                    !welcome && self.current_overlay().is_none() && !self.tile().is_updates(),
                    self.welcome_rail_spot(Place::Chats),
                )
                .children(probe::region(&self.probe, "rail-chat", None))
                .on_click(cx.listener(|app, _, window, cx| {
                    if app.tile().is_updates() {
                        if let Some(key) = app
                            .tabs
                            .iter()
                            .find(|tile| !app.is_board_tile(tile.key) && !tile.is_updates())
                            .map(|tile| tile.key)
                        {
                            app.select(key, window, cx);
                        } else {
                            app.new_chat(window, cx);
                        }
                    } else {
                        app.dismiss(window, cx);
                    }
                })),
            )
            .children(nav.into_iter().map(|(page, glyph, place)| {
                icon_button(
                    page.id(),
                    glyph,
                    self.visible_page() == Some(page),
                    place.is_some_and(|place| self.welcome_rail_spot(place)),
                )
                .track_focus(&self.page_nav_focus[page.index()])
                .children(probe::region(
                    &self.probe,
                    format!("nav-{}", page.id()),
                    None,
                ))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.page_nav_focus[page.index()].focus(window);
                    app.show(Overlay::Page(page), window, cx)
                }))
            }))
            .children(
                self.native
                    .host
                    .contributions(hermes_desktop_gpui::native_plugins::Area::Page)
                    .into_iter()
                    .map(|(plugin, c)| {
                        let id = SharedString::from(format!("native-nav/{plugin}/{}", c.id));
                        let selected = self.native.selected.as_ref().is_some_and(|key| {
                            key.plugin == plugin
                                && self.current_overlay() == Some(Overlay::NativePlugin)
                        });
                        row()
                            .id(id.clone())
                            .tab_index(0)
                            .size(px(RAIL_BUTTON))
                            .justify_center()
                            .rounded(px(6.))
                            .relative()
                            .cursor_pointer()
                            .when(selected, |button| button.bg(palette.selected))
                            .hover(move |button| button.bg(palette.hover))
                            .child(crate::theme::icon(
                                match plugin {
                                    "quota" => "chart",
                                    "hermes-memory-ui" => "folder",
                                    "hermes-genui" => "zap",
                                    _ => "plug",
                                },
                                if selected { palette.ink } else { rail_color },
                                20.,
                            ))
                            .children(probe::region(&self.probe, id.to_string(), None))
                            .on_click(cx.listener(move |app, _, w, cx| {
                                let target = c.target();
                                app.open_native(
                                    plugin,
                                    target.surface,
                                    target.pane,
                                    target.recent_resource,
                                    w,
                                    cx,
                                )
                            }))
                    }),
            )
            .child(
                icon_button("rail-updates", "download", self.updates_page_shown(), false)
                    .children(probe::region(&self.probe, "rail-updates", None))
                    .when(self.update_count() > 0, |button| {
                        button.child(
                            div()
                                .absolute()
                                .right(px(2.))
                                .top(px(2.))
                                .min_w(px(14.))
                                .h(px(14.))
                                .px(px(3.))
                                .rounded(px(7.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(palette.brand)
                                .text_color(palette.on_brand)
                                .text_size(crate::theme::scaled(9.))
                                .children(probe::region(&self.probe, "updateBadge", None))
                                .child(self.update_count().to_string()),
                        )
                    })
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.show_settings_tab(UPDATES_TAB, window, cx)
                    })),
            )
            .child(div().flex_1())
            .child(
                icon_button(
                    "rail-tray",
                    "bell",
                    self.current_overlay() == Some(Overlay::Tray),
                    false,
                )
                .track_focus(&self.notifications_focus)
                .children(probe::region(
                    &self.probe,
                    "rail-notifications",
                    Some(Control {
                        role: "button",
                        name: "Notifications".into(),
                        focus: self.notifications_focus.clone(),
                        disabled: false,
                    }),
                ))
                .when(self.inbox.unread > 0, |bell| {
                    bell.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .size(px(5.))
                            .rounded_full()
                            .bg(palette.brand_ink),
                    )
                })
                .on_click(cx.listener(|app, _, window, cx| {
                    app.show(Overlay::Tray, window, cx);
                    if app.current_overlay() == Some(Overlay::Tray) {
                        app.set_notification_return_focus();
                    }
                })),
            )
            .child(
                icon_button("rail-status", "status-toggle", false, false)
                    .children(probe::region(&self.probe, "rail-status", None))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.status_open = !app.status_open;
                        app.save_ui_settings(cx);
                        cx.notify();
                    })),
            )
            .child(
                icon_button(
                    "rail-settings",
                    "settings-cog",
                    self.current_overlay() == Some(Overlay::Appearance),
                    false,
                )
                .children(probe::region(&self.probe, "rail-settings", None))
                .when(self.errors.has_unread(), |gear| {
                    gear.child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .right(px(5.))
                            .size(px(5.))
                            .rounded_full()
                            .bg(palette.error)
                            .children(probe::region(&self.probe, "settings-error-dot", None)),
                    )
                })
                .on_click(
                    cx.listener(|app, _, window, cx| app.show(Overlay::Appearance, window, cx)),
                ),
            )
    }

    pub(crate) fn session_rows(
        &self,
        history: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let (sessions, loading, cursor) = if history {
            (
                &self.history.rows,
                self.history.loading,
                &self.history.cursor,
            )
        } else {
            (&self.rows, self.listing, &self.cursor)
        };
        // Set once the Drafts heading is drawn, so the first chat group below
        // it gets the roomier gap between groups.
        let mut headed = false;
        if !history {
            let drafts: Vec<_> = self
                .parked_drafts
                .iter()
                .rev()
                // Not a board chat's words (they wait for that chat), nor a stray key or two.
                .filter(|draft| draft.listed())
                .filter(|draft| !self.home_draft(draft.key, draft.stored.as_deref()))
                .filter(|draft| {
                    draft
                        .stored
                        .as_ref()
                        .is_none_or(|id| !sessions.iter().any(|row| &row.session_id == id))
                })
                .collect();
            if !drafts.is_empty() {
                headed = true;
                rows.push(self.section_heading(
                    sidebar_groups::DRAFTS,
                    "Drafts",
                    muted("Drafts", palette).text_size(crate::theme::scaled(12.)),
                    true,
                    palette,
                    cx,
                ));
            }
            let folded = self.ui_settings.section_collapsed(sidebar_groups::DRAFTS);
            rows.extend(drafts.into_iter().filter(|_| !folded).map(|draft| {
                let id = draft.key;
                let title = draft
                    .text
                    .lines()
                    .next()
                    .filter(|text| !text.trim().is_empty())
                    .unwrap_or(draft.title.as_str())
                    .to_owned();
                button(("open-draft", id), "", palette)
                    .relative()
                    .w_full()
                    .flex_none()
                    .child(row_title(title))
                    .children(probe::region(
                        &self.probe,
                        format!("parked-draft-{id}"),
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, w, cx| app.open_parked(id, w, cx)))
                    .into_any_element()
            }));
        }
        // Chats open on some client that the listed page does not reach are listed too.
        let beyond = if history {
            Vec::new()
        } else {
            self.active_rows_beyond(sessions)
        };
        let open = self.open_chats();
        let board_supported = self.board_shown();
        let placed = self.chat_groups();
        let shown_of = |session: &SessionRow| {
            placed
                .get(&crate::workspace::shell_state::session_id(session))
                .or_else(|| placed.get(&session.session_id))
        };
        let goal_of = |session: &SessionRow| shown_of(session)?.row.goal.as_deref();
        let status_of = |session: &SessionRow| {
            let sid = crate::workspace::shell_state::session_id(session);
            chat_group(
                shown_of(session).map(|shown| shown.group),
                self.waiting.contains_key(&sid),
                self.row_activity(session) != ActivityState::Idle,
            )
        };
        let on_screen = self.tile().stored.as_deref();
        let mut ordered: Vec<_> = sessions
            .iter()
            .chain(beyond.iter())
            .filter(|session| {
                !self.home_session(&crate::workspace::shell_state::session_id(session))
                    && !self.home_session(&session.session_id)
            })
            // A Project Manager is opened from its project, never listed as a chat.
            .filter(|session| self.listed_chat(session))
            // A chat parked in a board's To Do is the person's own list item.
            .filter(|session| {
                history
                    || !board_supported
                    || !(self
                        .boards
                        .shelved(&crate::workspace::shell_state::session_id(session))
                        || self.boards.shelved(&session.session_id))
            })
            // Chats with no title and no preview are noise ("Untitled"). Keep
            // one only while it is the chat on screen.
            .filter(|session| {
                !crate::workspace::shell_state::is_blank(session)
                    || on_screen
                        == Some(crate::workspace::shell_state::session_id(session).as_str())
            })
            .map(|session| {
                let mut view = self.row_view(session);
                let status = status_of(session);
                // The feed's words count only while it agrees about where the chat is.
                match shown_of(session).filter(|shown| shown.group == status) {
                    Some(shown) => view.line = Some(shown.row.quiet_line().to_owned()),
                    None if status == GroupKey::Running => view.line = Some("Working".to_owned()),
                    None => {}
                }
                (session, view, status)
            })
            .collect();
        let line_kind = |session: &SessionRow, status: GroupKey| {
            shown_of(session)
                .filter(|shown| shown.group == status)
                .map_or("", |shown| shown.row.line_kind.as_str())
        };
        let by_project = !history && self.ui_settings.session_grouping == SessionGrouping::Project;
        let section = |view: &crate::workspace::pantheon_state::RowView, status: GroupKey| {
            let project = view.project.as_ref().map(|project| project.id.as_str());
            sidebar_groups::section(status, project, by_project)
        };
        let goal_section = |session: &SessionRow,
                            view: &crate::workspace::pantheon_state::RowView,
                            status: GroupKey| {
            let project = view.project.as_ref().map(|project| project.id.as_str());
            sidebar_groups::goal_section(status, project, goal_of(session), by_project)
                .filter(|_| !history)
        };
        // Each goal heading's one state and count, both over the chats that sit under it.
        let mut goals = std::collections::HashMap::<String, (GoalState, usize)>::new();
        for (session, view, status) in &ordered {
            if let Some(key) = goal_section(session, view, *status) {
                let state = GoalState::of(line_kind(session, *status));
                let goal = goals.entry(key).or_insert((state, 0));
                *goal = (goal.0.max(state), goal.1 + 1);
            }
        }
        if !history {
            let order = {
                let chats: Vec<_> = ordered
                    .iter()
                    .map(|(session, view, status)| sidebar_groups::Chat {
                        status: *status,
                        project: view.project.as_ref().map(|project| project.id.as_str()),
                        goal: goal_of(session),
                        pinned: view.pinned,
                        // A row acted on moves before the gateway says when it did.
                        entered: shown_of(session)
                            .filter(|shown| {
                                shown.group == *status && shown.row.state == status.id()
                            })
                            .map(|shown| shown.row.since)
                            .or(session.last_active_at),
                    })
                    .collect();
                sidebar_groups::order(&chats, by_project)
            };
            let mut unplaced: Vec<_> = ordered.into_iter().map(Some).collect();
            ordered = order
                .into_iter()
                .filter_map(|index| unplaced[index].take())
                .collect();
            let shown = ordered.iter().filter(|(session, view, status)| {
                !self.ui_settings.section_collapsed(&section(view, *status))
                    && !goal_section(session, view, *status)
                        .is_some_and(|goal| self.ui_settings.section_collapsed(&goal))
            });
            self.observe_row_motion(shown.map(|(session, view, status)| {
                (
                    crate::workspace::shell_state::session_id(session),
                    status.id(),
                    view.title.clone(),
                )
            }));
        } else {
            // Search results: pinned matches first, then the gateway's order.
            ordered.sort_by_key(|(_, view, _)| !view.pinned);
        }
        let mut counts = std::collections::HashMap::new();
        // By project, a heading says how many of its chats are unread.
        let mut unread = std::collections::HashMap::<String, usize>::new();
        for (_, view, status) in &ordered {
            if by_project && view.unread && self.pantheon_supported() {
                *unread.entry(section(view, *status)).or_default() += 1;
            }
            // Done counts what is unread, not its chats: the list pages in, so a total would only
            // say how far it has scrolled. An older gateway can't say what is unread.
            if *status != GroupKey::Done || (view.unread && self.pantheon_supported()) {
                *counts.entry(*status).or_insert(0) += 1;
            }
        }
        let mut group = String::new();
        let mut folded = false;
        let mut under: Option<String> = None;
        for (session, mut view, of) in ordered {
            let goal = goal_section(session, &view, of);
            if !history {
                let key = section(&view, of);
                let label = match &view.project {
                    _ if !by_project => of.label().to_owned(),
                    Some(project) => project.name.clone(),
                    None => "No project".to_owned(),
                };
                if key != group {
                    let first = group.is_empty() && !headed;
                    folded = self.ui_settings.section_collapsed(&key);
                    let heading = if by_project {
                        self.project_group_name(
                            view.project.as_ref(),
                            &label,
                            unread.get(&key).copied().unwrap_or(0),
                            palette,
                        )
                    } else {
                        self.chat_group_name(of, counts.get(&of).copied().unwrap_or(0), palette)
                    };
                    let heading = self.section_heading(&key, &label, heading, first, palette, cx);
                    let heading = match view.project.as_ref().filter(|_| by_project) {
                        Some(project) => self.with_project_menu(project.id.clone(), heading, cx),
                        None => heading,
                    };
                    group = key;
                    rows.push(self.moving_row(&group, heading));
                }
                if folded {
                    continue;
                }
                if goal != under {
                    under = goal.clone();
                    if let (Some(key), Some(name)) = (&goal, goal_of(session)) {
                        let (state, count) =
                            goals.get(key).copied().unwrap_or((GoalState::Working, 1));
                        let heading = self.goal_heading(key, name, state, count, palette, cx);
                        rows.push(self.moving_row(key, heading));
                    }
                }
                if goal
                    .as_deref()
                    .is_some_and(|goal| self.ui_settings.section_collapsed(goal))
                {
                    continue;
                }
                if by_project {
                    // The heading already names it.
                    view.project = None;
                }
            }
            let sid = session
                .resolved_id
                .clone()
                .unwrap_or_else(|| session.session_id.clone());
            // The dot says what the line under it says.
            let state = match (of, line_kind(session, of), self.row_activity(session)) {
                (GroupKey::Running, "stalled", _) => ActivityState::Stalled,
                (GroupKey::Running, "status", ActivityState::Working) => {
                    ActivityState::WaitingOnBackground
                }
                (_, _, state) => state,
            };
            let waiting = self
                .waiting
                .get(&sid)
                .and_then(|kind| crate::workspace::approval_ui::wait_label(*kind, palette));
            let waits = waiting.is_some();
            let status = row()
                .gap(px(8.))
                .children(self.native_session_tag(&sid))
                // Waiting on the person says for what; the dot is for work in motion.
                .children(waiting.map(|label| {
                    label.relative().children(probe::region(
                        &self.probe,
                        format!("session-waiting/{sid}"),
                        None,
                    ))
                }))
                // Idle is the norm; only a chat doing something gets a dot.
                .when(state != ActivityState::Idle && !waits, |status| {
                    status.child(
                        div()
                            .flex_none()
                            .size(px(7.))
                            .rounded_full()
                            .bg(crate::activity_ui::activity_color(state, palette)),
                    )
                })
                // Finished and not read yet: the rows a Done heading counts as new.
                .when(
                    of == GroupKey::Done
                        && state == ActivityState::Idle
                        && view.unread
                        && self.pantheon_supported(),
                    |status| {
                        status.child(
                            div()
                                .relative()
                                .flex_none()
                                .size(px(7.))
                                .rounded_full()
                                .bg(palette.brand_ink)
                                .children(probe::region(
                                    &self.probe,
                                    format!("unread:{sid}"),
                                    None,
                                )),
                        )
                    },
                )
                // Open in this window: a mark on the row, which stays in its group.
                .when(
                    open.contains(&sid) || open.contains(&session.session_id),
                    |status| {
                        status.child(
                            div()
                                .relative()
                                .flex_none()
                                .children(probe::region(
                                    &self.probe,
                                    format!("open-here:{sid}"),
                                    None,
                                ))
                                .child(crate::theme::icon("split", palette.muted, 14.)),
                        )
                    },
                )
                .into_any_element();
            let control = self.native_session_control(&sid, palette, cx);
            let id = sid.clone();
            let item = self.session_row(
                sid,
                view,
                Some(status),
                control,
                sidebar_ui::RowAction::Archive,
                palette,
                cx,
            );
            rows.push(if history {
                item
            } else {
                let item = match goal {
                    Some(_) => div()
                        .w_full()
                        .flex_none()
                        .pl(px(14.))
                        .child(item)
                        .into_any_element(),
                    None => item,
                };
                self.moving_row(&id, item)
            });
        }
        if history && let Some(error) = &self.history.error {
            rows.push(
                muted(error.clone(), palette)
                    .flex_none()
                    .px(px(10.))
                    .into_any_element(),
            );
        } else if loading && sessions.is_empty() {
            rows.push(
                muted("Loading chats…", palette)
                    .flex_none()
                    .px(px(10.))
                    .into_any_element(),
            );
        } else if history && sessions.is_empty() {
            rows.push(
                muted("No sessions yet.", palette)
                    .flex_none()
                    .px(px(10.))
                    .into_any_element(),
            );
        }
        // Stays through a refresh, which ignores a second press, so the rows below it stay put.
        // Under a folded last section it would add chats nobody sees.
        if cursor.is_some() && !folded {
            rows.push(
                button("load-more", "Load more", palette)
                    .relative()
                    .flex_none()
                    .children(probe::region(
                        &self.probe,
                        if history {
                            "history-load-more"
                        } else {
                            "load-more"
                        },
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if history {
                            app.search_history(true, cx);
                        } else {
                            app.refresh_list(true, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        rows
    }

    pub(crate) fn shows_session_stage(&self) -> bool {
        self.opened_chat && matches!(self.boot, Boot::Ready | Boot::Reconnecting | Boot::Offline)
    }

    pub(crate) fn stage(
        &self,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        // While the board's panel holds the keys, the sessions keep showing
        // the chat the board set aside.
        let tile = self.stage_tile();
        let use_tile_area =
            self.shell.pane_layout.is_some() || (self.classic && self.layout_count() > 1);
        column()
            .relative()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .bg(
                if !self.classic
                    && self.archie.is_none()
                    && !palette.glass
                    && (self.boot == Boot::Welcome || tile.messages.is_empty())
                {
                    crate::theme::portal_paint(landing::stage_veil(palette.dark))
                } else {
                    palette.stage
                },
            )
            .when(self.classic || !use_tile_area, |stage| {
                stage.child(self.band(palette, cx))
            })
            .child(match (self.opened_chat, self.boot) {
                (true, Boot::Ready | Boot::Reconnecting | Boot::Offline) if use_tile_area => {
                    self.tile_area(palette, size, cx).into_any_element()
                }
                // Oracle with its overview pane (`home-overview-v1`).
                (true, Boot::Ready | Boot::Reconnecting | Boot::Offline) if self.oracle_view() => {
                    let width = self.shell_geometry(size).stage_width;
                    self.oracle_body(tile, palette, width, cx)
                        .into_any_element()
                }
                (true, Boot::Ready | Boot::Reconnecting | Boot::Offline) => self
                    .chat_surface(tile, palette, None, false, cx)
                    .into_any_element(),
                (_, Boot::Welcome) => self.welcome_surface(palette, cx).into_any_element(),
                _ => self.startup(palette, cx).into_any_element(),
            })
    }

    pub(super) fn chat_surface(
        &self,
        tile: &Tile,
        palette: Palette,
        header: Option<(Option<usize>, f32, bool)>,
        header_only: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = tile.key;
        let has_thread = tile.has_thread();
        let body = column()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when(has_thread, |body| body.bg(palette.stage))
            .when(
                !has_thread && self.layout_keys().len() > 1 && !self.is_board_tile(key),
                |body| body.bg(palette.landing),
            )
            .when(key == self.active, |body| {
                body.children(probe::region(&self.probe, "chat", None))
            })
            .when_some(header.and_then(|(index, _, _)| index), |body, index| {
                body.children(probe::region(&self.probe, format!("tile{index}"), None))
            })
            .when(tile.child_session.is_none(), |body| {
                body.child(self.activity_row(tile, palette, cx))
            })
            .child(if let Some(child) = &tile.child_session {
                self.child_session_body(tile, child, palette, cx)
                    .into_any_element()
            } else if has_thread {
                self.conversation(tile, palette, cx).into_any_element()
            } else {
                self.landing(tile, header.and_then(|(index, _, _)| index), palette, cx)
                    .into_any_element()
            })
            .when_some(
                self.activity_open.filter(|panel| panel.tile == key),
                |body, panel| {
                    body.child(if panel.is_subagents() {
                        self.subagent_popover(tile, palette, cx)
                    } else {
                        self.activity_popover(tile, panel, palette, cx)
                    })
                },
            );
        column()
            .id(("chat-surface", key))
            .when(tile.child_session.is_none(), |view| {
                view.on_drop(cx.listener(move |app, paths: &ExternalPaths, _, cx| {
                    app.attach_paths(key, paths.paths().to_vec(), cx);
                    cx.stop_propagation();
                }))
            })
            .track_focus(&tile.pane_focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |app, _, _, cx| app.activate_tile(key, cx)))
            .when_some(header, |tile_view, (index, height, caption_edge)| {
                tile_view.child(
                    self.chat_header(tile, height, caption_edge, palette, cx)
                        .children(index.and_then(|index| {
                            probe::region(&self.probe, format!("tileHeader{index}"), None)
                        })),
                )
            })
            .when(!header_only, |view| view.child(body))
    }

    fn band(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let tile = self.stage_tile();
        if self.classic {
            return self.classic_band(tile, palette, cx).into_any_element();
        }
        // One header for a lone chat and for every tile: transparent, the
        // chat's name and a close button (no back/forward, no tab strip).
        self.shell.leading_tile.set(Some(tile.key));
        self.chat_header(tile, landing::CHAT_BAR_HEIGHT, true, palette, cx)
            .into_any_element()
    }

    fn startup(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let (title, subtitle) = match self.boot {
            Boot::Connecting => ("Lighting the altar…", "Connecting to the gateway…"),
            Boot::Offline => (
                "Gateway disconnected",
                "Reconnect to the gateway serving this profile.",
            ),
            Boot::Welcome => unreachable!("rendered by the discovery surface"),
            Boot::Setup => (
                "Set up Hermes",
                "Run `pantheon setup` in a terminal to connect a model provider, then check again.",
            ),
            Boot::Ready => unreachable!("rendered by the chat stage"),
            Boot::Reconnecting => unreachable!("rendered by the existing chat"),
        };
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .relative()
            .px(px(24.))
            .gap(px(12.))
            .child(
                img("hermes.png")
                    .size(px(72.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(heading(title, 40.))
            .child(muted(subtitle, palette))
            .child(
                button("startup-machines", "Machines", palette).on_click(cx.listener(
                    |app, _, window, cx| {
                        app.boot_recovery.reset();
                        app.show(Overlay::Page(Page::Machines), window, cx);
                    },
                )),
            )
            .when(matches!(self.boot, Boot::Offline | Boot::Setup), |view| {
                view.child(
                    button(
                        "retry",
                        if self.boot == Boot::Setup {
                            "Check again"
                        } else {
                            "Reconnect"
                        },
                        palette,
                    )
                    .bg(palette.brand)
                    .text_color(palette.on_brand)
                    .on_click(cx.listener(|app, _, _, cx| app.connect(cx))),
                )
            })
    }

    fn landing(
        &self,
        tile: &Tile,
        tile_index: Option<usize>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let first = self.newcomer && self.rows.is_empty();
        let tiled = tile_index.is_some();
        let docked =
            crate::mvp::MVP || tiled || f32::from(self.stage_height) < landing::LANDING_TALL;
        let floor = if crate::mvp::MVP {
            0.
        } else if tiled {
            landing::conversation_dock_insets(true, self.tight_composer).1
        } else {
            COMPOSER_FLOOR
        };
        let (gutter, width) = if crate::mvp::MVP {
            (0., f32::MAX)
        } else if tiled {
            (
                landing::LANDING_GUTTER - landing::DOCK_GRAB_MARGIN,
                f32::MAX,
            )
        } else {
            (landing::LANDING_GUTTER, landing::dock_width(f32::MAX))
        };
        // A chat that is still opening fills the thread area with a centred
        // status line; the composer docks under it so it does not jump later.
        // A blank chat uses the same spot for one quiet line on how to start.
        let opening = tile.refreshing;
        let hint = docked
            && !opening
            && !(self.newcomer && !tiled)
            && !self.is_home(tile)
            && !self.is_board_tile(tile.key);
        let status = if opening {
            Some(("opening", "Opening chat…"))
        } else if hint {
            Some(("blankHint", landing::BLANK_CHAT_HINT))
        } else {
            None
        };
        let docked = docked || opening;
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .px(px(gutter))
            .when(docked, |view| view.justify_end().pb(px(floor)))
            .when(!docked, |view| {
                view.justify_center()
                    .pb(px(2. * landing::LANDING_CENTER_RISE))
            })
            .when_some(status, |view, (anchor, text)| {
                view.child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(probe::region(
                            &self.probe,
                            format!("{anchor}Area{}", tile.key),
                            None,
                        ))
                        .child(
                            div()
                                .relative()
                                .children(probe::region(
                                    &self.probe,
                                    format!("{anchor}{}", tile.key),
                                    None,
                                ))
                                .child(muted(text, palette)),
                        ),
                )
            })
            .child(
                column()
                    .relative()
                    .w_full()
                    .when(!crate::mvp::MVP && !tiled, |dock| dock.max_w(px(width)))
                    .when(tile.key == self.active, |dock| {
                        dock.children(probe::region(&self.probe, "composer", None))
                    })
                    .when_some(tile_index, |dock, index| {
                        dock.children(probe::region(
                            &self.probe,
                            format!("tileComposer{index}"),
                            None,
                        ))
                    })
                    .when(self.newcomer && !tiled && !opening, |dock| {
                        dock.child(
                            column()
                                .px(px(landing::DOCK_GRAB_MARGIN))
                                .gap(px(landing::GROUP_GAP))
                                .mb(px(if first {
                                    landing::FIRST_GREETING_GAP
                                } else {
                                    16.
                                }))
                                .when(first, |greeting| {
                                    greeting.child(discovery::eyebrow(landing::EYEBROW, palette))
                                })
                                .child(
                                    column()
                                        .gap(px(if first { landing::HEADING_GAP } else { 16. }))
                                        .child(discovery::title(if first {
                                            landing::WELCOME
                                        } else {
                                            "Welcome back."
                                        }))
                                        .child(
                                            div()
                                                .line_height(crate::theme::scaled(if first {
                                                    14. * 1.43
                                                } else {
                                                    21.
                                                }))
                                                .font_weight(if first {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(palette.ink.opacity(if first {
                                                    0.70
                                                } else {
                                                    0.64
                                                }))
                                                .child(landing::LANDING_SUBTITLE),
                                        ),
                                ),
                        )
                    })
                    .child(
                        div()
                            .px(px(if crate::mvp::MVP {
                                0.
                            } else {
                                landing::DOCK_GRAB_MARGIN
                            }))
                            .child(self.composer(tile, palette, true, cx)),
                    ),
            )
    }

    fn conversation(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        let (fade, floor) = if self.classic {
            (0., 8.)
        } else {
            landing::conversation_dock_insets(true, self.tight_composer)
        };
        column()
            .min_h_0()
            .flex_1()
            .items_center()
            .child({
                let view = AnyView::from(self.thread_view(tile, cx));
                // The acceptance probe re-collects regions every frame, so it needs a live render.
                if self.probe.is_some() {
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .child(view)
                        .into_any_element()
                } else {
                    view.cached(StyleRefinement::default().w_full().flex_1().min_h_0())
                        .into_any_element()
                }
            })
            .child(
                column()
                    .w_full()
                    .items_center()
                    .px(px(if crate::mvp::MVP {
                        0.
                    } else if self.classic {
                        6.
                    } else {
                        landing::LANDING_GUTTER - landing::DOCK_GRAB_MARGIN
                    }))
                    .child(
                        column()
                            .relative()
                            .w_full()
                            .px(px(if crate::mvp::MVP {
                                0.
                            } else {
                                landing::DOCK_GRAB_MARGIN
                            }))
                            .pt(px(fade))
                            .pb(px(floor))
                            .when(tile.key == self.active, |dock| {
                                dock.children(probe::region(&self.probe, "composer", None))
                            })
                            .when(tile.editing_message.is_some(), |dock| {
                                let key = tile.key;
                                dock.child(
                                    row()
                                        .w_full()
                                        .px(px(24.))
                                        .pb(px(8.))
                                        .justify_between()
                                        .text_size(crate::theme::scaled(12.))
                                        .text_color(palette.muted)
                                        .child("Editing message · sending replaces later replies")
                                        .child(
                                            div()
                                                .id("cancel-message-edit")
                                                .cursor_pointer()
                                                .child("Cancel")
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.cancel_message_edit(key, cx)
                                                })),
                                        ),
                                )
                            })
                            .child(if let Some(held) = self.held_composer(tile, palette, cx) {
                                held
                            } else if self.classic {
                                self.classic_composer(tile, palette, cx)
                            } else {
                                self.composer(tile, palette, false, cx)
                            }),
                    ),
            )
    }

    /// What a KPI `paint` mark reports (see `hermes_desktop_gpui::kpi`); built only when enabled.
    fn kpi_state(&self, cx: &App) -> String {
        let tile = self.tile();
        format!(
            "boot={:?} sid={} msgs={} attached={} tabs={} overlay={} sidebar={} draft={} rows={} stream={}",
            self.boot,
            tile.stored.as_deref().unwrap_or("-"),
            tile.messages.len(),
            tile.session.is_some() && !tile.refreshing,
            self.tabs.len(),
            self.current_overlay().map_or_else(
                || "-".to_owned(),
                |overlay| format!("{overlay:?}").replace(' ', "")
            ),
            self.sidebar,
            tile.draft.read(cx).text.len(),
            self.rows.len(),
            tile.stream.len(),
        )
    }

    pub(crate) fn selected_transcript_text(&self, tile: &Tile, cx: &App) -> String {
        use crate::markdown::MdBlock;

        let selection = tile.selection.read(cx);
        selection.selected_text(|ix| {
            let Some(message) = tile.visible_message(ix) else {
                return String::new();
            };
            if !matches!(message.role.as_str(), "user" | "assistant")
                || transcript::is_machine_notice(message)
            {
                return String::new();
            }
            let blocks = tile.parsed_blocks(ix);
            let mut parts = Vec::new();
            for (block, body) in blocks.iter().enumerate() {
                let start = block * BLOCK_KEY_STRIDE;
                let mut push = |cell, text| parts.push(((ix, start + cell), text));
                match body {
                    MdBlock::Heading(_, inline)
                    | MdBlock::Paragraph(inline)
                    | MdBlock::Quote(inline)
                    | MdBlock::Item { body: inline, .. } => push(0, &inline.text),
                    MdBlock::Code { text, .. } => push(0, text),
                    MdBlock::TableRow { cells, .. } => {
                        for (cell, inline) in cells.iter().enumerate() {
                            push(cell, &inline.text);
                        }
                    }
                    MdBlock::NativeDirective {
                        name,
                        resource,
                        literal,
                    } if !self.native_directive_replaces_text(name, resource) => push(0, literal),
                    MdBlock::Media { path, .. }
                        if !matches!(
                            selection.media.get(path),
                            Some(Media::Ready(..) | Media::Loading)
                        ) =>
                    {
                        push(0, path)
                    }
                    MdBlock::Image { .. }
                    | MdBlock::Rule
                    | MdBlock::NativeDirective { .. }
                    | MdBlock::Media { .. } => {}
                }
            }
            join_selected(
                parts
                    .into_iter()
                    .map(|(key, text)| (key, text.as_str(), 0..text.len())),
            )
        })
    }

    fn render_state(&self, dark: bool, window: &Window, cx: &App) -> serde_json::Value {
        let tile = self.tile();
        let editor = tile.draft.read(cx);
        let selection = editor.selection();
        let transcript_selection = tile.selection.read(cx);
        let mut state = json!({"transcriptSelection": {
                "anchor": transcript_selection.anchor, "end": transcript_selection.end,
                "focused": transcript_selection.focus.is_focused(window),
                "text": self.selected_transcript_text(tile, cx),
            },
            "refreshing": tile.refreshing, "generation": tile.generation,
            "boot": match self.boot {
            Boot::Connecting => "connecting", Boot::Setup => "setup", Boot::Welcome => "welcome",
            Boot::Ready => "ready", Boot::Reconnecting => "reconnecting", Boot::Offline => "offline",
        }, "overlay": self.current_overlay().map(|overlay| match overlay {
            Overlay::NativePlugin => "native-plugin",
            Overlay::Page(page) => page.id(), Overlay::Palette => "palette", Overlay::History => "history",
            Overlay::Appearance => "appearance", Overlay::Cleanup => "cleanup", Overlay::Tray => "tray", Overlay::Workspaces => "workspaces",
            Overlay::Avatars => "avatars",
            Overlay::TilingMenu => "tiling-menu",
            Overlay::ModelPicker => "model-picker",
            Overlay::Approval | Overlay::FooterApproval => "approval",
            Overlay::Reasoning => "reasoning",
        }), "prompts": self.prompts_observation(tile), "session": tile.stored, "draft": editor.text, "compact": !editor.expanded && editor.text.is_empty(),

            "archieGlass": self.archie.is_some(),
            "libraryCollection": self.library.collection(),
            "management": self.management_observation(cx),
            "nativePlugins": self.native_observation(),
            "nativePluginScope": self.native.host.scope(),
            "paletteInventory": (self.current_overlay() == Some(Overlay::Palette)).then(|| self.palette_inventory()),
            "quotaRows": self.models.quotas.iter().map(|quota| [&quota.label, &quota.remaining()].map(String::to_owned)).collect::<Vec<_>>(),
            "overlayFocused": self.current_overlay().is_some_and(|mode| {
                if mode.is_chrome_menu() {
                    self.chrome_menu_has_focus(window)
                } else {
                    self.overlay_focus.is_focused(window) || self.overlay_focus.contains_focused(window, cx)
                }
            }),
            "welcomeStep": (self.boot == Boot::Welcome).then_some(self.discovery_step.id()),
            "portalIcons": true, "landingModel": self.landing_model,
            "sessionModel": tile.session.as_ref().and_then(|session| session.info.model.as_deref()),
            "approvalMode": self.chrome.approval, "effort": self.shown_effort(tile),
            "running": tile.running, "interrupting": tile.interrupting,
            "messages": tile.messages.iter().map(|msg| [msg.role.clone(), msg.text()]).collect::<Vec<_>>(),
            "transcriptItems": tile.list.item_count(),
            "olderMessages": tile.older.cursor.is_some(),
            "stream": tile.stream, "layout": self.tiling.layout.label(), "flipped": self.tiling.flipped, "fullscreen": self.tiling.fullscreen,
            "tabs": self.tabs.len(), "workspaceNames": self.tiling.workspaces.iter().map(|saved| &saved.name).collect::<Vec<_>>(), "dark": dark, "portal": !self.classic, "pageLoaded": match self.current_overlay() {
                Some(Overlay::Page(Page::Machines)) => true,
                Some(Overlay::Page(Page::Library)) => matches!(self.page_data.0.get(&Page::Library), Some(Ok(content)) if content.warning.is_none()),
                Some(Overlay::Page(Page::Routines)) => self.routines_loaded(),
                Some(Overlay::Page(Page::Artifacts)) => self.artifacts_loaded(),
                Some(Overlay::Page(Page::Results)) => self.results_loaded(),
                Some(Overlay::Page(Page::Fleet)) => self.fleet_loaded(),
                Some(Overlay::Page(_)) => self.management.loaded,
                _ => false,
            }, "bootDetails": self.boot_recovery.expanded.then(|| self.banner.as_deref()).flatten()});
        let composer = json!({
            "composerRecording": tile.recorder.is_some() && !tile.transcribing,
            "composerTranscribing": tile.transcribing,
            "composerModel": tile.composer_route().0,
            "composerAttachments": tile.images.iter().map(|image| json!({"id": image.id, "tile": tile.key, "name": image.name, "thumbnail": image.preview.is_some(), "duration_s": image.duration_s, "uploading": image.uploading, "error": image.error.is_some(), "ready": image.staged.is_some() || image.reference.is_some()})).collect::<Vec<_>>(),
            "draftSelectionBytes": [selection.start, selection.end], "windowActive": window.is_window_active(), "notices": self.notices.observation(),
        });
        if let (Some(state), serde_json::Value::Object(fields)) = (state.as_object_mut(), composer)
        {
            state.extend(fields);
        }
        state["errors"] = self.errors.len().into();
        state["errorsUnread"] = self.errors.has_unread().into();
        state["errorLatest"] = self
            .errors
            .newest_first()
            .next()
            .map(|entry| entry.message.as_str())
            .into();
        state["errorRepeats"] = self
            .errors
            .newest_first()
            .map(|entry| entry.count)
            .max()
            .unwrap_or(0)
            .into();
        state["activeChats"] = self.active_chats_observation();
        state["slashSkills"] = tile.slash.names().into();
        state["slash"] = tile.slash.probe();
        state["optimisticSend"] = tile.optimistic.as_ref().map(|send| serde_json::json!({"id": send.id, "phase": send.phase, "visible": send.visible()})).unwrap_or_default();
        state["activeTile"] = self
            .tabs
            .iter()
            .position(|other| other.key == self.active)
            .into();
        // Anchors such as `project-header/{key}` name tiles by key, not position.
        state["activeKey"] = self.active.into();
        state["draftFocused"] = editor.focus.is_focused(window).into();
        state["imageViewer"] = self.image_viewer_state(window);
        state["home"] = self.is_home(tile).into();
        state["pantheon"] = self.pantheon_observation();
        state["board"] = self.board_observation(window, cx);
        state["oracle"] = self.oracle_observation();
        state["oracle"]["panel"]["focused"] = self.attention_focused(window).into();
        state["banner"] = self.banner.as_deref().into();
        state["files"] = self.file_observation(window);
        state["nativeInventory"] = self.native_inventory_observation();
        state["modelPillLabel"] = {
            let tile = self.tile();
            let routed = tile.draft_model.is_none()
                && tile
                    .session
                    .as_ref()
                    .is_some_and(|session| session.info.auto_routed == Some(true));
            json!({
                "routed": routed,
                "model": tile.session.as_ref().and_then(|s| s.info.model.clone()),
                "reason": tile.session.as_ref().and_then(|s| s.info.route_reason.clone()),
                "manual": tile.draft_model.as_ref().map(|c| c.model.clone()),
            })
        };
        state["composerProvider"] = json!(tile.composer_route().1);
        state["subscriptionPinned"] = tile.subscription_pinned.into();
        state["routing"] = tile.routing.into();
        state["favorites"] = json!(self.models.favorites);
        state["paletteFocused"] = self.palette.input.read(cx).focus.is_focused(window).into();
        state["paletteIndex"] = json!(self.palette.cursor.1);
        state["acceptedSends"] = json!(tile.send_count);
        state["sendAgeMs"] = json!(
            tile.send_accepted
                .filter(|at| at.elapsed().as_millis() < 260)
                .map(|at| at.elapsed().as_millis())
        );
        state["settingsTab"] = self.settings_tab.into();
        state["approvalSettings"] = self.approval_settings_observation();
        state["credentials"] = self.credentials_observation(cx);
        state["catalogCached"] = matches!(self.models.catalog, Some(Ok(_))).into();
        state["effortSaving"] = tile.editing_effort.into();
        state["textSize"] = self.ui_settings.text_size.label().into();
        state["navigationTabs"] = json!(
            self.tabs
                .iter()
                .map(|tab| json!({
                    "key": tab.key, "session": tab.stored, "draft": tab.draft.read(cx).text,
                    "messages": tab.messages.len(), "running": tab.running,
                    "childDraftFocused": tab.child_session.as_ref()
                        .is_some_and(|child| child.draft.read(cx).focus.is_focused(window)),
                    "refreshing": tab.refreshing, "attachments": tab.images.len(),
                    "outbox": tab.outbox.len(), "submission": format!("{:?}", tab.submission),
                }))
                .collect::<Vec<_>>()
        );
        state["shell"] = self.shell_observation();
        state["checkpoint"] = self.checkpoint_observation(cx);
        state["contextUse"] = self.context_observation();
        state["nextPrompt"] = self.next_prompt_observation();
        state["sidebarSearch"] = self.sidebar_search_observation(window, cx);
        state["screen"] = self.screen_observation();
        state["upstream"] = self.upstream_observation();
        state["childSession"] =
            tile.child_session
                .as_ref()
                .map_or(serde_json::Value::Null, |child| {
                    json!({
                        "id": child.id, "session": child.session, "running": child.running,
                        "canSteer": self.boot == Boot::Ready && child.can_steer(tile),
                        "messages": child.rows.iter().map(Message::text).collect::<Vec<_>>(),
                        "feedback": child.feedback, "draft": child.draft.read(cx).text,
                        "draftFocused": child.draft.read(cx).focus.is_focused(window),
                    })
                });
        state["activityStack"] = json!({
            "subagents": tile.live_activity.active_subagents().count(),
            "allSubagents": self.subagent_count(tile),
            "subagentTree": tile.live_activity.subagent_tree().into_iter()
                .map(|(child, level)| json!([child.subagent_id, level])).collect::<Vec<_>>(),
            "goals": tile.live_activity.subagents.values().map(|child| &child.goal).collect::<Vec<_>>(),
            "cards": tile.live_activity.active_subagents().map(|child| json!({
                "id": child.subagent_id,
                "title": self.session_card_title(child),
                "session": child.child_session_id,
                "action": hermes_desktop_gpui::activity_state::card_action(child),
            })).collect::<Vec<_>>(),
            "expandThinking": self.ui_settings.expand_thinking,
            "subagentParent": tile.session.as_ref().and_then(|session| {
                hermes_desktop_gpui::activity_state::subagent_parent(
                    session.info.source.as_deref(),
                    session.info.parent_session_id.as_deref(),
                )
            }),
            "todos": tile.live_activity.todos.len(),
            "processes": tile.live_activity.processes.len(),
            "runningProcesses": tile.live_activity.processes.iter().filter(|process| process.running()).count(),
            "expanded": tile.live_activity.expanded,
            "git": tile.live_activity.git.is_some(),
            "changedFiles": tile.live_activity.git.as_ref().map(|git| git.changed),
            "reviewFiles": tile.live_activity.files.as_ref().map(Vec::len),
            "goal": tile.live_activity.goal.state(tile.running).map(|goal| {
                let now = crate::status_stack_ui::epoch_seconds();
                let (continue_turns, dismiss) = crate::status_stack_ui::goal_actions(tile, now);
                json!({
                    "state": goal.key(),
                    "label": tile.live_activity.goal.label(goal),
                    "turns": tile.live_activity.goal.turns(),
                    "meta": tile.live_activity.goal.meta(goal, tile.running, now),
                    "continueTurns": continue_turns,
                    "dismiss": dismiss,
                })
            }),
        });
        state["transcriptScrollOffset"] =
            json!(f32::from(tile.list.logical_scroll_top().offset_in_item));
        state["transcriptScrollItem"] = json!(match tile
            .thread_item_at(tile.list.logical_scroll_top().item_ix)
        {
            Some(crate::workspace::ThreadItem::Stream) => "stream",
            Some(crate::workspace::ThreadItem::Message(_)) => "message",
            _ => "tail",
        });
        state
    }

    pub(crate) fn page_overlay(
        &self,
        page: Page,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let covers = self.page_covers();
        let close = button("close-page", "", palette)
            .child(crate::icons::icon("close", palette.ink.opacity(0.75), 16.))
            .track_focus(&self.close_focus)
            .relative()
            .w(px(30.))
            .px_0()
            .justify_center()
            .children(probe::region(
                &self.probe,
                "close",
                Some(Control {
                    role: "button",
                    name: "Close".into(),
                    focus: self.close_focus.clone(),
                    disabled: false,
                }),
            ))
            .on_click(cx.listener(|app, _, w, cx| app.dismiss(w, cx)));
        column()
            .id("page-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.overlay_focus)
            // In the sessions' place: their surface, clear where the window is glass.
            .bg(if covers {
                if palette.glass {
                    palette.stage
                } else {
                    palette.stage.opacity(1.)
                }
            } else if self.archie.is_some() || palette.glass {
                palette.elevated
            } else {
                palette.stage
            })
            .children(probe::region(&self.probe, "page", None))
            .when(page == Page::Library, |overlay| {
                overlay.pt(px(58.)).child(self.library_page(palette, cx))
            })
            .when(page != Page::Library, |overlay| {
                let top = if page == Page::Agents { 7. } else { 56. };
                overlay.child(
                    column()
                        .flex_1()
                        .min_h_0()
                        .mt(px(top))
                        .when(!covers, |body| body.mr(px(7.)).mb(px(41.)))
                        .child(self.management_page(page, width, palette, cx)),
                )
            })
            .children(
                self.page_show_sidebar(palette, cx)
                    .map(|show| show.absolute().top(px(14.)).left(px(14.))),
            )
            .child(close.absolute().top(px(14.)).right(px(14.)))
    }

    fn overlay(
        &self,
        mode: Overlay,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = match mode {
            Overlay::NativePlugin => "Plugin",
            Overlay::Palette => "Command palette",
            Overlay::History => "History",
            Overlay::Appearance => "Settings",
            Overlay::Cleanup => "Disk cleanup",
            Overlay::Tray => "Notifications",
            Overlay::Workspaces => "Session tiling",
            Overlay::Avatars => "Agent avatars",
            Overlay::Approval
            | Overlay::FooterApproval
            | Overlay::Reasoning
            | Overlay::TilingMenu
            | Overlay::ModelPicker => unreachable!(),
            Overlay::Page(page) => page.title(),
        };
        let card =
            column()
                .id("portal-overlay-card")
                .track_focus(&self.overlay_focus)
                .relative()
                .children(probe::region(
                    &self.probe,
                    match mode {
                        Overlay::Palette => "palette",
                        Overlay::Workspaces => "workspaces",
                        _ => "dialog",
                    },
                    None,
                ))
                .when(mode == Overlay::Tray, |card| {
                    card.children(probe::region(&self.probe, "notifications", None))
                })
                .occlude()
                .min_h_0()
                .w(px(match mode {
                    Overlay::NativePlugin => 920.,
                    Overlay::Appearance => settings_extent(size.width, 680., 1360.),
                    Overlay::Palette => 544.,
                    Overlay::Tray => 344.,
                    Overlay::Avatars => 760.,
                    _ => 520.,
                }))
                .max_w_full()
                .max_h(relative(0.86))
                .when(mode == Overlay::NativePlugin, |card| {
                    card.h(px(f32::from(size.height) * 0.86))
                })
                .when(mode == Overlay::Avatars, |card| card.h(px(620.)))
                .bg(palette.elevated)
                .when(mode == Overlay::Appearance, |card| {
                    // settings_extent already leaves a margin; the shared 86% cap would clip it.
                    card.max_h(relative(1.))
                        .h(px(settings_extent(size.height, 520., 1040.)))
                        .bg(if self.ui_settings.look().transparent && palette.glass {
                            palette.elevated.opacity(0.965)
                        } else {
                            palette.elevated.opacity(1.)
                        })
                })
                .border_1()
                .border_color(palette.line)
                .rounded(px(12.))
                .shadow_lg()
                .when(mode == Overlay::Tray, |card| {
                    card.child(
                        div()
                            .px(px(16.))
                            .pt(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label),
                    )
                })
                .when(
                    !matches!(
                        mode,
                        Overlay::Palette | Overlay::Tray | Overlay::NativePlugin
                    ),
                    |card| {
                        // Quiet header: semibold title, icon close, hairline below.
                        card.child(
                            row()
                                .flex_none()
                                .justify_between()
                                .h(px(52.))
                                .pl(px(20.))
                                .pr(px(12.))
                                .border_b_1()
                                .border_color(palette.hairline)
                                .child(
                                    div()
                                        .text_size(crate::theme::scaled(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(label),
                                )
                                .child(
                                    button("close-overlay", "", palette)
                                        .size(px(28.))
                                        .px(px(0.))
                                        .rounded(px(6.))
                                        .justify_center()
                                        .child(crate::theme::icon(
                                            "close",
                                            palette.ink.opacity(0.6),
                                            16.,
                                        ))
                                        .tooltip(crate::shell_widgets::tooltip_with(
                                            "Close",
                                            Some("Esc"),
                                            palette,
                                        ))
                                        .on_click(cx.listener(|app, _, w, cx| app.dismiss(w, cx))),
                                ),
                        )
                    },
                )
                .when(mode == Overlay::Appearance, |card| {
                    card.child(self.settings_body(palette, cx))
                })
                .when(mode == Overlay::Avatars, |card| {
                    card.child(self.avatar_picker(palette, cx))
                })
                .when(mode == Overlay::Palette, |card| {
                    card.child(search_strip(self.palette.input.clone(), palette))
                })
                .when(mode == Overlay::History, |card| {
                    card.child(
                        row()
                            .mx(px(20.))
                            .mt(px(12.))
                            .mb(px(10.))
                            .gap(px(8.))
                            .p(px(6.))
                            .bg(palette.composer)
                            .rounded(px(6.))
                            .child(div().flex_1().child(self.search.clone()))
                            .child(button("run-search", "Search", palette).on_click(
                                cx.listener(|app, _, _, cx| app.search_history(false, cx)),
                            )),
                    )
                })
                .when(
                    !matches!(mode, Overlay::Appearance | Overlay::Avatars),
                    |card| {
                        card.child(
                            column()
                                .id(("overlay-content", 0usize))
                                .min_h_0()
                                .when(mode == Overlay::NativePlugin, |list| list.flex_1())
                                .when(mode != Overlay::NativePlugin, |list| {
                                    list.overflow_y_scroll().px(px(20.)).pt(px(8.)).pb(px(20.))
                                })
                                .when(mode == Overlay::Tray, |list| {
                                    list.px(px(12.)).pt(px(12.)).pb(px(12.))
                                })
                                .gap(px(if mode == Overlay::Palette { 0. } else { 4. }))
                                .when(mode == Overlay::Palette, |list| {
                                    list.max_h(px(360.)).px(px(6.)).pt(px(2.)).pb(px(6.))
                                })
                                .children(match mode {
                                    Overlay::NativePlugin => vec![self.native_page(palette, cx)],
                                    Overlay::Palette => self.palette_rows(palette, cx),
                                    Overlay::History => self.session_rows(true, palette, cx),
                                    Overlay::Cleanup => self.cleanup_rows(palette, cx),
                                    Overlay::Tray => self.tray_rows(palette, cx),
                                    Overlay::Workspaces => self.workspace_rows(palette, cx),
                                    Overlay::Approval
                                    | Overlay::FooterApproval
                                    | Overlay::Reasoning
                                    | Overlay::TilingMenu
                                    | Overlay::ModelPicker
                                    | Overlay::Appearance
                                    | Overlay::Avatars
                                    | Overlay::Page(_) => Vec::new(),
                                })
                                .map(|list| match mode {
                                    Overlay::NativePlugin => list.into_any_element(),
                                    Overlay::Palette => list
                                        .scrollbar_on(&self.palette.scroll, palette)
                                        .into_any_element(),
                                    _ => list.scrollbar(palette).into_any_element(),
                                }),
                        )
                    },
                )
                // A long sheet cut by the card's edge read as clipped. A soft
                // fade says "more below"; at the end it only covers padding.
                .when(
                    matches!(
                        mode,
                        Overlay::Cleanup | Overlay::History | Overlay::Workspaces
                    ),
                    |card| {
                        card.child(
                            div()
                                .absolute()
                                .left(px(1.))
                                .right(px(1.))
                                .bottom(px(1.))
                                .h(px(28.))
                                .rounded_b(px(7.))
                                .bg(linear_gradient(
                                    180.,
                                    linear_color_stop(palette.elevated.opacity(0.), 0.),
                                    linear_color_stop(palette.elevated, 1.),
                                )),
                        )
                    },
                );
        div()
            .id("portal-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .p(px(16.))
            .when(mode == Overlay::Tray, |frame| {
                frame
                    .items_end()
                    .justify_start()
                    .pl(px(self.shell_geometry(size).rail + 8.))
                    .pb(px(136.))
            })
            .when(mode == Overlay::Palette, |frame| {
                frame.items_start().justify_center().pt(px(12.))
            })
            .when(!matches!(mode, Overlay::Tray | Overlay::Palette), |frame| {
                frame.items_center().justify_center()
            })
            .child(
                div()
                    .id("overlay-scrim")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .when(!matches!(mode, Overlay::Tray | Overlay::Palette), |scrim| {
                        scrim.bg(gpui::black().opacity(0.42))
                    })
                    .on_click(cx.listener(|app, _, w, cx| app.dismiss(w, cx))),
            )
            .child(card)
    }

    fn tray_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut items = Vec::new();
        if self.inbox.loading {
            items.push(muted("Loading notifications…", palette).into_any_element());
        }
        if let Some(reason) = &self.inbox.error {
            items.push(muted(reason.clone(), palette).into_any_element());
            items.push(
                button("refresh-tray", "Retry", palette)
                    .on_click(cx.listener(|app, _, _, cx| app.refresh_inbox(cx)))
                    .into_any_element(),
            );
        } else if self.inbox.items.is_empty() && !self.inbox.loading && items.is_empty() {
            items.push(muted("No notifications", palette).into_any_element());
        }
        for item in &self.inbox.items {
            let sid = item.session_id.clone();
            let title = item.job_name.clone();
            items.push(
                column()
                    .py(px(8.))
                    .gap(px(4.))
                    .child(
                        button(
                            SharedString::from(format!("inbox:{sid}")),
                            if item.unread {
                                format!("•  {title}")
                            } else {
                                title.clone()
                            },
                            palette,
                        )
                        .on_click(cx.listener(move |app, _, w, cx| {
                            if app.boot == Boot::Ready {
                                app.open_stored(sid.clone(), title.clone(), w, cx);
                                app.read_inbox(sid.clone(), cx);
                            }
                        })),
                    )
                    .child(muted(item.preview.clone(), palette).px(px(9.)))
                    .into_any_element(),
            );
        }
        items
    }
}

fn render_transcript_block_with_fade(
    block: Block<'_>,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    fade_tail: usize,
    fade_alphas: Vec<f32>,
    selection: Option<crate::transcript_selection::Binding>,
) -> Div {
    let Block::Code {
        text: value,
        language,
    } = block;
    let request = highlighting.and_then(|(model, cx)| {
        HighlightRequest::bounded(value, language, palette.dark).map(|key| (model, cx, key))
    });
    let paint = request
        .as_ref()
        .and_then(|(model, cx, key)| model.read(*cx).paint(key));
    let code = !matches!(paint.as_deref(), Some(CodePaint::Prose));
    div()
        .w_full()
        .when(code, |element| {
            element
                .min_w_0()
                .flex_shrink_0()
                .overflow_hidden()
                .font_family("JetBrains Mono")
                .border_1()
                .border_color(gpui::transparent_black())
                .child(transcript_edge::surface(
                    palette
                        .ink
                        .opacity(if palette.dark { 0.025 } else { 0.018 }),
                    palette.ink.opacity(0.08),
                    7.,
                ))
                .rounded(px(7.))
                .px(px(12.))
                .py(px(10.))
                .text_color(palette.ink.opacity(0.9))
        })
        .relative()
        .child(
            row()
                .w_full()
                .h(px(24.))
                .mb(px(8.))
                .pr(px(30.))
                .text_size(crate::theme::scaled(11.))
                .text_color(palette.muted)
                .child({
                    let label = if language.is_empty() {
                        "Code"
                    } else {
                        language
                    }
                    .to_owned();
                    if let Some(binding) = selection.clone() {
                        // The snippet as the chat lists it (its id is its content).
                        let id = hermes_desktop_gpui::chat_files::code_id(
                            if language.is_empty() {
                                "text"
                            } else {
                                language
                            },
                            value,
                        );
                        button(("code-view", binding.key.1), label, palette)
                            .h(px(24.))
                            .px(px(4.))
                            .text_size(crate::theme::scaled(11.))
                            .tooltip(crate::shell_widgets::tooltip("View", palette))
                            .children(probe.map(|p| {
                                p.region(
                                    format!("code-view/{}-{}", binding.key.0, binding.key.1),
                                    None,
                                )
                            }))
                            .on_click(move |_, _, cx| {
                                binding.state.update(cx, |_, cx| {
                                    cx.emit(crate::transcript_selection::OpenArtifact(id.clone()))
                                });
                                cx.stop_propagation();
                            })
                            .into_any_element()
                    } else {
                        div().child(label).into_any_element()
                    }
                }),
        )
        .child(
            div()
                .absolute()
                .right(px(10.))
                .top(px(8.))
                .child(code_copy_button(
                    selection.clone(),
                    value.to_owned(),
                    palette,
                    probe,
                )),
        )
        .child(transcript_text::TranscriptText {
            value: value.into(),
            selection: selection.clone(),
            links: Vec::new(),
            code,
            highlighting: request.map(|(model, _, key)| (model.clone(), key)),
            paint,
            observe: probe.cloned().map(|probe| (probe, "code".to_owned())),
            spans: Vec::new(),
            size: None,
            accent: Some(palette.brand_ink),
            fade_tail,
            fade_alphas,
        })
}

fn message_action_button(
    id: (&'static str, usize),
    icon: &'static str,
    label: &'static str,
    palette: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_size(crate::theme::scaled(14.))
        .text_color(palette.muted)
        .cursor_pointer()
        .hover(|s| s.bg(palette.hover).text_color(palette.ink))
        .tooltip(crate::shell_widgets::tooltip(label, palette))
        .child(crate::icons::icon(icon, palette.muted, 14.))
}

fn code_copy_button(
    binding: Option<crate::transcript_selection::Binding>,
    text: String,
    palette: Palette,
    probe: Option<&probe::Probe>,
) -> Stateful<Div> {
    let key = binding.as_ref().map_or((0, 0), |b| b.key);
    let copied = binding.as_ref().is_some_and(|b| b.copied);
    div()
        .id(("code-copy", key.1))
        .relative()
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(crate::theme::scaled(15.))
        .text_color(palette.muted)
        .hover(|s| s.bg(palette.hover).text_color(palette.ink))
        .tooltip(crate::shell_widgets::tooltip("Copy", palette))
        .children(probe.map(|p| p.region(format!("code-copy/{}-{}", key.0, key.1), None)))
        .when(copied, |button| {
            button.children(probe.map(|p| p.region("code-copied", None)))
        })
        .flex_none()
        .child(crate::icons::icon(
            if copied { "check" } else { "copy" },
            palette.muted,
            14.,
        ))
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            if let Some(b) = &binding {
                b.state.update(cx, |s, cx| {
                    s.copied = Some((key, std::time::Instant::now()));
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        Timer::after(std::time::Duration::from_millis(1500)).await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                });
            }
            cx.stop_propagation();
        })
}

fn bold_spans(
    inline: &crate::markdown::Inline,
) -> Vec<(std::ops::Range<usize>, crate::markdown::Style)> {
    let mut out = Vec::with_capacity(inline.spans.len() * 2 + 1);
    let mut cursor = 0;
    let len = inline.text.len();
    let bold_only = crate::markdown::Style {
        bold: true,
        ..Default::default()
    };
    for (range, style) in &inline.spans {
        let start = range.start.clamp(cursor, len);
        let end = range.end.clamp(start, len);
        if start > cursor {
            out.push((cursor..start, bold_only));
        }
        if end > start {
            out.push((
                start..end,
                crate::markdown::Style {
                    bold: true,
                    ..*style
                },
            ));
        }
        cursor = end;
    }
    if cursor < len {
        out.push((cursor..len, bold_only));
    }
    out
}

fn text_binding(
    selection: Option<(&Entity<crate::transcript_selection::Selection>, usize, &App)>,
    block: usize,
    palette: Palette,
) -> Option<crate::transcript_selection::Binding> {
    selection.map(|(state, message, cx)| {
        let key = (message, block * BLOCK_KEY_STRIDE);
        let s = state.read(cx);
        crate::transcript_selection::Binding {
            state: state.clone(),
            key,
            accent: palette.brand_ink,
            copied: s
                .copied
                .is_some_and(|(k, at)| k == key && at.elapsed().as_millis() < 1500),
            menu: s.menu == Some(key),
            hovered_link: s
                .hovered_link
                .as_ref()
                .filter(|(k, _)| *k == key)
                .map(|(_, range)| range.clone()),
        }
    })
}

pub(crate) fn render_md_block(
    block: &crate::markdown::MdBlock,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    // Opacity of the newest characters, newest first; empty once the text has settled.
    fade: &[f32],
    selection: Option<crate::transcript_selection::Binding>,
) -> Div {
    let observe_inline = |text: &str| {
        probe
            .filter(|probe| selection.is_some() || probe.reply_target(text))
            .map(|probe| {
                (
                    probe.clone(),
                    if probe.reply_target(text) {
                        "reply".to_owned()
                    } else {
                        let b = selection.as_ref().unwrap();
                        format!("transcript-text/{}-{}", b.key.0, b.key.1)
                    },
                )
            })
    };
    let fade_for = |text: &str| crate::reveal::Reveal::tail_fade(text, fade);
    let menu = selection.clone().filter(|b| b.menu);
    match block {
        crate::markdown::MdBlock::Heading(level, inline) => {
            let size = match level {
                1 => 22.,
                2 => 18.,
                3 => 16.,
                _ => 15.,
            };
            let (fade_tail, fade_alphas) = fade_for(&inline.text);
            div()
                .w_full()
                .mt(px(14.))
                .child(transcript_text::TranscriptText {
                    value: inline.text.clone(),
                    selection: selection.clone(),
                    links: inline.links.clone(),
                    code: false,
                    highlighting: None,
                    paint: None,
                    observe: observe_inline(&inline.text),
                    spans: bold_spans(inline),
                    size: Some(size),
                    accent: Some(palette.brand_ink),
                    fade_tail,
                    fade_alphas,
                })
        }
        crate::markdown::MdBlock::Paragraph(inline) => {
            let (fade_tail, fade_alphas) = fade_for(&inline.text);
            div().w_full().child(transcript_text::TranscriptText {
                value: inline.text.clone(),
                selection: selection.clone(),
                links: inline.links.clone(),
                code: false,
                highlighting: None,
                paint: None,
                observe: observe_inline(&inline.text),
                spans: inline.spans.clone(),
                size: None,
                accent: Some(palette.brand_ink),
                fade_tail,
                fade_alphas,
            })
        }
        crate::markdown::MdBlock::Item {
            depth,
            marker,
            body,
        } => {
            let (fade_tail, fade_alphas) = fade_for(&body.text);
            row()
                .w_full()
                .items_start()
                .pl(px(16. * *depth as f32))
                .gap(px(8.))
                .child(
                    div()
                        .w(px(18.))
                        .flex_none()
                        .text_size(crate::theme::scaled(landing::CHAT_TEXT))
                        .line_height(crate::theme::scaled(landing::CHAT_LINE))
                        .text_color(palette.muted)
                        // Task-list markers draw as icons, not ☑/☐ font glyphs.
                        .map(|lead| match marker.as_str() {
                            "☑" | "☐" => lead.pt(px(4.)).child(crate::icons::icon(
                                if marker == "☑" {
                                    "checkbox-checked"
                                } else {
                                    "checkbox"
                                },
                                palette.muted,
                                15.,
                            )),
                            _ => lead.child(marker.clone()),
                        }),
                )
                .child(column().w_full().flex_1().min_w_0().child(
                    transcript_text::TranscriptText {
                        value: body.text.clone(),
                        selection: selection.clone(),
                        links: body.links.clone(),
                        code: false,
                        highlighting: None,
                        paint: None,
                        observe: observe_inline(&body.text),
                        spans: body.spans.clone(),
                        size: None,
                        accent: Some(palette.brand_ink),
                        fade_tail,
                        fade_alphas,
                    },
                ))
        }
        crate::markdown::MdBlock::Quote(inline) => {
            let (fade_tail, fade_alphas) = fade_for(&inline.text);
            div()
                .w_full()
                .border_l_1()
                .border_color(palette.line)
                .pl(px(12.))
                .text_color(palette.ink.opacity(0.8))
                .child(transcript_text::TranscriptText {
                    value: inline.text.clone(),
                    selection: selection.clone(),
                    links: inline.links.clone(),
                    code: false,
                    highlighting: None,
                    paint: None,
                    observe: observe_inline(&inline.text),
                    spans: inline.spans.clone(),
                    size: None,
                    accent: Some(palette.brand_ink),
                    fade_tail,
                    fade_alphas,
                })
        }
        crate::markdown::MdBlock::Code { lang, text } => {
            let (fade_tail, fade_alphas) = fade_for(text);
            render_transcript_block_with_fade(
                Block::Code {
                    text,
                    language: lang,
                },
                palette,
                probe,
                highlighting,
                fade_tail,
                fade_alphas,
                selection.clone(),
            )
        }
        crate::markdown::MdBlock::TableRow { cells, header } => div()
            .w_full()
            .flex()
            .items_start()
            .border_b_1()
            .border_color(palette.line)
            .children(cells.iter().enumerate().map(|(cell, body)| {
                let binding = selection.clone().map(|mut b| {
                    b.key.1 += cell;
                    b
                });
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(8.))
                    .py(px(7.))
                    .when(cell > 0, |cell| {
                        cell.border_l_1().border_color(palette.line.opacity(0.5))
                    })
                    .child(transcript_text::TranscriptText {
                        value: body.text.clone(),
                        selection: binding,
                        links: body.links.clone(),
                        code: false,
                        highlighting: None,
                        paint: None,
                        observe: observe_inline(&body.text),
                        spans: if *header {
                            bold_spans(body)
                        } else {
                            body.spans.clone()
                        },
                        size: None,
                        accent: Some(palette.brand_ink),
                        fade_tail: 0,
                        fade_alphas: Vec::new(),
                    })
            })),
        crate::markdown::MdBlock::Image { url, alt } => {
            let link = url.clone();
            let bind = selection.clone();
            let image = img(crate::plugin_images::source(url.clone().into()))
                .w_full()
                .h(px(220.))
                .object_fit(ObjectFit::Contain)
                .with_loading(move || muted("Loading image…", palette).into_any_element())
                .with_fallback(move || muted("Image unavailable", palette).into_any_element());
            column()
                .w_full()
                .gap(px(6.))
                .child(transcript_edge::Row(
                    div()
                        .id(SharedString::from(format!("image-{url}")))
                        .w_full()
                        .cursor_pointer()
                        .relative()
                        .children(probe::region(&probe.cloned(), "chat-web-image", None))
                        .tooltip(crate::shell_widgets::tooltip("View image", palette))
                        .child(image)
                        .on_click(move |_, window, cx| {
                            if let Some(binding) = &bind {
                                let picture = crate::plugin_images::loaded(&link, window, cx);
                                binding.state.update(cx, |_, cx| match picture {
                                    Some(picture) => cx.emit(picture),
                                    None => cx.emit(crate::transcript_selection::OpenArtifact(
                                        link.to_string(),
                                    )),
                                });
                            } else if link.starts_with("https://") {
                                cx.open_url(&link);
                            }
                        }),
                ))
                .when(!alt.is_empty(), |v| {
                    v.child(muted(alt.clone(), palette).text_size(crate::theme::scaled(12.)))
                })
        }
        crate::markdown::MdBlock::Media { path, settled } => {
            div().w_full().child(crate::transcript_media::MediaBlock {
                path: path.clone(),
                settled: *settled,
                binding: selection.clone(),
                palette,
                probe: probe.cloned(),
            })
        }
        crate::markdown::MdBlock::NativeDirective { literal, .. } => {
            return render_md_block(
                &crate::markdown::MdBlock::Paragraph(crate::markdown::Inline {
                    text: literal.clone(),
                    spans: Vec::new(),
                    links: Vec::new(),
                }),
                palette,
                probe,
                highlighting,
                fade,
                selection,
            );
        }
        crate::markdown::MdBlock::Rule => div().w_full().h(px(1.)).bg(palette.line).my(px(8.)),
    }
    .when_some(menu, |body, binding| {
        body.child(
            div()
                .id(("selection-menu", binding.key.1))
                .absolute()
                .right(px(4.))
                .top(px(2.))
                .px(px(14.))
                .py(px(7.))
                .rounded(px(6.))
                .bg(palette.elevated)
                .border_1()
                .border_color(palette.line)
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.ink)
                .cursor_pointer()
                .children(probe.map(|p| p.region("selection-copy", None)))
                .child("Copy")
                // The transcript drops a selection on a blank press; this is not one.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    binding.state.update(cx, |s, cx| {
                        cx.emit(CopySelection);
                        s.menu = None;
                        cx.notify();
                    });
                    cx.stop_propagation();
                }),
        )
    })
    .relative()
    .flex_none()
}

fn render_stream_message(
    blocks: &[crate::markdown::MdBlock],
    fade: &[f32],
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    selection: Option<(&Entity<crate::transcript_selection::Selection>, usize, &App)>,
    mut native: std::collections::BTreeMap<usize, Div>,
) -> Div {
    if blocks.is_empty() {
        return div();
    }
    let last_text = blocks
        .iter()
        .rposition(|block| !matches!(block, crate::markdown::MdBlock::Rule));
    let parts = blocks.iter().enumerate().map(|(ix, block)| {
        let board = native.remove(&ix);
        let part = ReplyPart::of(block, board.is_some());
        let block = board.unwrap_or_else(|| {
            render_md_block(
                block,
                palette,
                probe,
                highlighting,
                if last_text == Some(ix) { fade } else { &[] },
                text_binding(selection, ix, palette),
            )
        });
        (part, block)
    });
    match palette.reply {
        Some(fill) => reply_bubbles(parts.collect(), fill, probe),
        None => column()
            .w_full()
            .gap(px(10.))
            .children(parts.map(|(_, block)| block)),
    }
}

/// The agent's words in bubbles: short text is hugged, code, tables and lists take the whole width.
/// Boards, pictures and files are surfaces of their own, so they stand between bubbles at full width.
fn reply_bubbles(parts: Vec<(ReplyPart, Div)>, fill: Hsla, probe: Option<&probe::Probe>) -> Div {
    let mut segments: Vec<(ReplyPart, Vec<Div>)> = Vec::new();
    for (part, block) in parts {
        match segments.last_mut() {
            Some((held, blocks)) if part != ReplyPart::Bare && *held != ReplyPart::Bare => {
                if part == ReplyPart::Wide {
                    *held = part;
                }
                blocks.push(block);
            }
            _ => segments.push((part, vec![block])),
        }
    }
    column()
        .w_full()
        .gap(px(8.))
        .children(segments.into_iter().map(|(part, blocks)| {
            let body = column().min_w_0().max_w_full().gap(px(10.));
            if part == ReplyPart::Bare {
                return row().w_full().child(body.w_full().children(blocks));
            }
            row().w_full().justify_start().child(
                body.when(part == ReplyPart::Wide, |body| body.w_full())
                    .relative()
                    .px(px(BUBBLE_PAD_X))
                    .py(px(BUBBLE_PAD_Y))
                    .child(transcript_edge::surface(
                        fill,
                        gpui::transparent_black(),
                        bubble_corners(false),
                    ))
                    .children(probe.map(|p| p.region("chat-reply-bubble", None)))
                    .children(blocks),
            )
        }))
}

/// The two lines under a finished reply: how long it took, and its actions.
pub(crate) const DURATION_ROW: f32 = 26.;
pub(crate) const ACTIONS_ROW: f32 = 28.;

const BUBBLE_RADIUS: f32 = 18.;
/// The bottom corner on the sender's side.
const BUBBLE_TAIL: f32 = 6.;
const BUBBLE_PAD_X: f32 = 14.;
const BUBBLE_PAD_Y: f32 = 10.;
/// The least room left of one of the person's messages, and the widest one gets: a readable line.
const BUBBLE_GUTTER: f32 = 48.;
const BUBBLE_MAX: f32 = 680.;

fn bubble_corners(mine: bool) -> gpui::Corners<gpui::Pixels> {
    let mut corners = gpui::Corners::all(px(BUBBLE_RADIUS));
    if mine {
        corners.bottom_right = px(BUBBLE_TAIL);
    } else {
        corners.bottom_left = px(BUBBLE_TAIL);
    }
    corners
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReplyPart {
    Text,
    Wide,
    Bare,
}

impl ReplyPart {
    /// `mounted`: the block is a plugin's board, not its text.
    fn of(block: &crate::markdown::MdBlock, mounted: bool) -> Self {
        use crate::markdown::MdBlock;
        match block {
            _ if mounted => Self::Bare,
            MdBlock::Image { .. } | MdBlock::Media { .. } => Self::Bare,
            MdBlock::Code { .. }
            | MdBlock::TableRow { .. }
            | MdBlock::Item { .. }
            | MdBlock::Quote(_)
            | MdBlock::Rule => Self::Wide,
            _ => Self::Text,
        }
    }
}

/// The width limit of a user bubble, held by a box around it. On the bubble itself the limit came
/// after its text was measured at the full row width, so text that wrapped only at the narrower
/// width spilled out below the bubble.
pub(crate) fn bubble_cap(chat: bool) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .justify_end()
        .when(chat, |cap| cap.max_w(crate::theme::scaled(BUBBLE_MAX)))
}

pub(crate) fn render_message(
    message: &Message,
    cached_blocks: Option<&[crate::markdown::MdBlock]>,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    selection: Option<(&Entity<crate::transcript_selection::Selection>, usize, &App)>,
    native: std::collections::BTreeMap<usize, Div>,
) -> Div {
    let text = if cached_blocks.is_some() {
        String::new()
    } else {
        message.text()
    };
    if cached_blocks.is_none() && text.is_empty() {
        return div();
    }
    match message.role.as_str() {
        "user" => {
            let owned;
            let blocks = match cached_blocks {
                Some(blocks) => blocks,
                None => {
                    owned = hermes_desktop_gpui::user_images::blocks(message);
                    &owned
                }
            };
            if blocks.is_empty() {
                return div();
            }
            let reactions = reaction_chips(message, palette, probe);
            let chat = palette.reply.is_some();
            let corners = if chat {
                bubble_corners(true)
            } else {
                gpui::Corners::all(px(6.))
            };
            let bubble = row()
                // Also in a column that hugs its right edge, where a long line would run off the left.
                .w_full()
                .justify_end()
                .when(chat, |line| line.pl(px(BUBBLE_GUTTER)))
                // The same whether or not a turn is running: a turn starting must not move the transcript.
                .pt(px(if palette.classic {
                    1.
                } else {
                    landing::PROMPT_CLEARANCE
                }))
                // Room below every user bubble for a reaction to hang into: one that arrives
                // live (a 👍 on a follow-up mid-turn) never moves the transcript.
                .pb(px(landing::PROMPT_CLEARANCE))
                .child(
                    bubble_cap(chat).child(
                        column()
                            .debug_selector(|| "user-bubble".into())
                            .min_w_0()
                            .max_w_full()
                            .when(palette.classic, |bubble| {
                                bubble
                                    .w_full()
                                    .max_w_full()
                                    .border_1()
                                    .border_color(palette.line)
                            })
                            .px(px(if chat { BUBBLE_PAD_X } else { 10. }))
                            .py(px(if chat { BUBBLE_PAD_Y } else { 6. }))
                            .gap(px(10.))
                            .relative()
                            .child(transcript_edge::surface(
                                palette.bubble,
                                gpui::transparent_black(),
                                corners,
                            ))
                            .text_size(crate::theme::scaled(landing::CHAT_TEXT))
                            .line_height(crate::theme::scaled(landing::CHAT_LINE))
                            .when_some(
                                message.display_kind.as_deref().and_then(|kind| match kind {
                                    "composer_steered" => Some("Steered"),
                                    "composer_queued" => Some("Queued"),
                                    "composer_sending" => Some("Sending…"),
                                    _ => None,
                                }),
                                |bubble, status| {
                                    bubble.child(
                                        muted(status, palette).text_size(crate::theme::scaled(12.)),
                                    )
                                },
                            )
                            .children(blocks.iter().enumerate().map(|(ix, block)| {
                                render_md_block(
                                    block,
                                    palette,
                                    probe,
                                    highlighting,
                                    &[],
                                    text_binding(selection, ix, palette),
                                )
                            }))
                            .children(reactions.map(|chips| {
                                div()
                                    .absolute()
                                    .left(px(-8.))
                                    .bottom(px(-landing::PROMPT_CLEARANCE))
                                    .child(chips)
                            })),
                    ),
                );
            match transcript::compaction_marker(message) {
                Some(label) => column()
                    .w_full()
                    .child(compaction_divider(label, palette, probe))
                    .child(bubble),
                None => bubble,
            }
        }
        "assistant" => {
            let owned;
            let blocks = match cached_blocks {
                Some(blocks) => blocks,
                None => {
                    owned = crate::markdown::parse_assistant(&text);
                    &owned
                }
            };
            if blocks.is_empty() {
                return div();
            }
            let body =
                render_stream_message(blocks, &[], palette, probe, highlighting, selection, native);
            column()
                .w_full()
                .child(body)
                .children(
                    reaction_chips(message, palette, probe)
                        .map(|chips| row().pt(px(6.)).child(chips)),
                )
                .when_some(message.duration_s, |turn, duration| {
                    turn.child(
                        row()
                            .relative()
                            .children(probe.map(|probe| probe.region("turn-duration", None)))
                            // The footer centers the timer next to 14 px action icons with 6 px block padding.
                            .h(px(DURATION_ROW))
                            .px(px(2.))
                            .text_size(crate::theme::scaled(12.))
                            .line_height(crate::theme::scaled(20.))
                            .text_color(palette.muted)
                            .gap(px(5.))
                            .child(crate::icons::icon("clock", palette.muted, 12.))
                            .child(transcript::elapsed_label(duration)),
                    )
                })
        }
        "tool" => column()
            .gap(px(4.))
            .child(muted(
                message.name.clone().unwrap_or_else(|| "Tool".into()),
                palette,
            ))
            .child(
                div()
                    .max_h(px(130.))
                    .overflow_hidden()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(palette.muted)
                    .child(text),
            ),
        _ => div(),
    }
}

/// A hairline with a quiet caption where a cold long chat was compacted before this message went
/// out. Everything above it is still the full transcript.
fn compaction_divider(label: String, palette: Palette, probe: Option<&probe::Probe>) -> Div {
    let rule = || div().flex_1().h(px(1.)).bg(palette.line);
    row()
        .relative()
        .w_full()
        .items_center()
        .gap(px(10.))
        .pt(px(14.))
        .pb(px(6.))
        .children(probe.map(|probe| probe.region("compaction-marker", None)))
        .child(rule())
        .child(
            div()
                .flex_none()
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.muted)
                .child(label),
        )
        .child(rule())
}

/// How long after a live reaction arrives it still pops in (a later paint shows it settled).
const REACTION_POP: std::time::Duration = std::time::Duration::from_millis(900);

/// The reactions on a message, as small emoji chips. One that just arrived pops in: a quick
/// overshoot and settle, still for reduced motion.
fn reaction_chips(
    message: &Message,
    palette: Palette,
    probe: Option<&probe::Probe>,
) -> Option<Div> {
    use hermes_desktop_gpui::message_reactions as reactions;
    let chips = reactions::chips(&reactions::reactions(message));
    if chips.is_empty() {
        return None;
    }
    let row_key = message
        .row_id
        .map_or_else(|| format!("live-{}", message.role), |id| id.to_string());
    let fresh = message
        .reacted_at
        .is_some_and(|at| at.elapsed() < REACTION_POP)
        && !crate::shell_widgets::reduced_motion();
    Some(
        row()
            .gap(px(4.))
            .children(chips.into_iter().map(|(emoji, count)| {
                let chip = row()
                    .relative()
                    .h(px(24.))
                    .px(px(7.))
                    .gap(px(3.))
                    .rounded_full()
                    .bg(palette.elevated)
                    .border_1()
                    .border_color(palette.line)
                    .shadow(vec![BoxShadow {
                        color: gpui::black().opacity(if palette.dark { 0.3 } else { 0.08 }),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(3.),
                        spread_radius: px(0.),
                    }])
                    .text_size(crate::theme::scaled(13.))
                    .line_height(crate::theme::scaled(16.))
                    .children(
                        probe
                            .map(|p| p.region(format!("message-reaction/{row_key}/{emoji}"), None)),
                    )
                    .child(div().child(emoji.clone()))
                    .when(count > 1, |chip| {
                        chip.child(
                            div()
                                .text_size(crate::theme::scaled(11.))
                                .text_color(palette.muted)
                                .child(count.to_string()),
                        )
                    });
                if !fresh {
                    return chip.into_any_element();
                }
                chip.with_animation(
                    SharedString::from(format!("reaction-pop-{row_key}-{emoji}")),
                    Animation::new(std::time::Duration::from_millis(220)),
                    |chip, t| {
                        // Up to 112 % in the first 60 % of the time, then settle back to size.
                        let scale = if t < 0.6 {
                            0.55 + 0.57 * ease_out_quint()(t / 0.6)
                        } else {
                            1.12 - 0.12 * ((t - 0.6) / 0.4)
                        };
                        chip.opacity((t * 3.).min(1.))
                            .h(px(24. * scale))
                            .px(px(7. * scale))
                            .text_size(crate::theme::scaled(13. * scale))
                    },
                )
                .into_any_element()
            })),
    )
}

impl Workspace {
    pub(crate) fn palette_for(&self, appearance: WindowAppearance) -> Palette {
        let palette = Palette::new(self.theme, appearance);
        let palette = if self.classic {
            palette.classic()
        } else {
            palette
        };
        let palette = self.archie.map_or(palette, |colors| colors.apply(palette));
        if self.classic {
            palette
        } else if self.ui_settings.backdrop.artwork().is_some() {
            palette.veiled(f32::from(self.ui_settings.backdrop_veil) / 100.)
        } else if self.ui_settings.window_transparent && self.archie.is_some() {
            palette.walglass(self.ui_settings.walglass_transparency)
        } else if self.ui_settings.window_transparent {
            palette.glass()
        } else {
            palette
        }
    }
}

impl Workspace {
    /// The per-frame bookkeeping that runs before anything is measured.
    fn begin_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        hermes_desktop_gpui::kpi::frame_begin(|| self.kpi_state(cx));
        self.sync_file_viewer(window, cx);
        self.sync_context_use(cx);
        self.settle_credentials_focus(window);
        self.probe_screen(cx);
        // A status line set directly (`banner = Some(..)`) still reaches the tray.
        self.errors
            .observe(self.banner.as_deref(), std::time::Instant::now());
        self.sync_window_background(window);
        self.sync_text_size(window);
        self.sync_agent_avatars(window);
        self.sync_avatar_choices(window, cx);
    }

    /// The footer approval closes once the status bar it hangs from is gone.
    fn close_unavailable_footer_approval(&mut self, status_available: bool) {
        if !self.classic
            && self.current_overlay() == Some(Overlay::FooterApproval)
            && (!status_available || !self.status_open)
        {
            self.close_overlay();
            if self.current_overlay().is_none() {
                self.focus_on_landing = true;
            }
        }
    }

    /// Advance the sidebar and board animations, then record the geometry this frame lays out with.
    fn advance_shell(
        &mut self,
        size: Size<Pixels>,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DockMotion {
        self.advance_sidebar(size, window);
        self.advance_board(window, cx);
        self.advance_job_chat(window, cx);
        let now = std::time::Instant::now();
        let animate = !self.classic && !crate::shell_widgets::reduced_motion();
        let plugin_moving = self.advance_native_pane(now, animate);
        self.stage_height = px(self.shell_geometry(size).stage_height);
        self.shell.sidebar_docked = self.sidebar_docked(width);
        self.tight_composer = width < px(COMPACT) || size.height <= px(480.);
        self.landing_focus = self.tile().draft.read(cx).focus.is_focused(window);
        DockMotion {
            now,
            plugin: plugin_moving,
        }
    }

    /// Advance the session panes' slide, ask for another frame while a dock or pane is still moving, and report which are.
    fn advance_motion(
        &mut self,
        size: Size<Pixels>,
        docks: DockMotion,
        window: &mut Window,
    ) -> serde_json::Value {
        let panes_moving = self.advance_panes(size, docks.now);
        if docks.plugin || panes_moving {
            window.request_animation_frame();
        }
        serde_json::json!({"panes": panes_moving, "plugin": docks.plugin})
    }

    /// Move keyboard focus after switching chats or opening the landing surface.
    fn run_focus_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.active_chats.refocus) && window.focused(cx).is_none() {
            self.focus.focus(window);
        }
        if self.focus_on_landing {
            self.focus_on_landing = false;
            let focus = if self.current_overlay() == Some(Overlay::NativePlugin) {
                self.overlay_focus.clone()
            } else {
                self.tile().draft.read(cx).focus.clone()
            };
            window.on_next_frame(move |window, _| focus.focus(window));
            window.request_animation_frame();
        }
    }

    /// Flip between landscape and portrait tiling when the window's shape calls for it.
    fn follow_orientation(&mut self, shell: &landing::ShellGeometry) {
        self.tiling.portrait = self.tiling.preferences.follow_orientation
            && tiling::portrait(
                self.tiling.portrait,
                Area {
                    width: shell.stage_width,
                    height: shell.stage_height + landing::CHAT_BAR_HEIGHT,
                },
            );
    }

    /// The composer's placeholder, compact landing and tint on every tile, and the tint of each open editor field.
    fn style_editors(&self, palette: Palette, cx: &mut Context<Self>) {
        let draft_hint: SharedString = format!(
            "Ask {}",
            self.agent_name
                .as_ref()
                .map(SharedString::as_ref)
                .unwrap_or("Hermes")
        )
        .into();
        if let Some(answer) = self.ask_answer_editor() {
            tint_editor(answer, palette, cx);
        }
        for tile in &self.tabs {
            tint_editor(&tile.draft, palette, cx);
            tint_editor(&tile.clarify, palette, cx);
            let hint = if self.is_manager_tile(tile.key) {
                SharedString::from(crate::workspace::MANAGER_HINT)
            } else if self.is_job_chat(tile.key) {
                SharedString::from(crate::workspace::JOB_HINT)
            } else {
                draft_hint.clone()
            };
            if tile.draft.read(cx).placeholder != hint || !tile.draft.read(cx).compact_landing {
                tile.draft.update(cx, |editor, cx| {
                    editor.placeholder = hint;
                    editor.compact_landing = true;
                    cx.notify();
                });
            }
            if let Some(probe) = &self.probe {
                let observed = tile.key == self.active;
                tile.draft.update(cx, |editor, cx| {
                    if editor.observation.is_some() != observed {
                        editor.observation =
                            observed.then(|| (probe.clone(), "draft".into(), "Message"));
                        cx.notify();
                    }
                });
            }
        }
        if self.current_overlay() == Some(Overlay::Page(Page::Machines)) {
            tint_editor(&self.machines.url.clone(), palette, cx);
        }
        for editor in self.board_editors() {
            tint_editor(&editor, palette, cx);
        }
        if self.current_overlay() == Some(Overlay::Palette) {
            tint_editor(&self.palette.input.clone(), palette, cx);
            if let Some(probe) = &self.probe {
                self.palette.input.update(cx, |editor, cx| {
                    if editor.observation.is_none() {
                        editor.observation = Some((
                            probe.clone(),
                            "paletteInput".into(),
                            crate::workspace::PALETTE_SEARCH_LABEL,
                        ));
                        cx.notify();
                    }
                });
            }
        }
    }

    /// The keyboard bindings every Workspace view answers to.
    fn workspace_key_bindings(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let root = Self::chat_key_bindings(root, cx);
        let root = Self::tile_key_bindings(root, cx);
        Self::focus_key_bindings(root, cx)
    }

    /// Keys for chats and the window: new chat, close, sidebars, palette, escape, send.
    fn chat_key_bindings(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|a, _: &NewChat, w, cx| a.new_chat(w, cx)))
            .on_action(cx.listener(|a, _: &NewTile, w, cx| a.new_tile(w, cx)))
            .on_action(cx.listener(|a, _: &CloseChat, w, cx| {
                if a.current_overlay().is_some() || a.activity_open.is_some() {
                    a.dismiss(w, cx);
                } else if a.tile().child_session.is_some() {
                    a.close_child_session(a.active, w, cx);
                } else if a.board_open() {
                    // Never a workspace tile from under the board: its panel, then the board.
                    a.board_escape(w, cx);
                } else {
                    a.close_tile(a.active, w, cx);
                }
            }))
            .on_action(cx.listener(|a, _: &ReopenClosed, w, cx| a.reopen_closed(w, cx)))
            .on_action(cx.listener(|a, _: &Sidebar, w, cx| a.toggle_sidebar(w, cx)))
            .on_action(cx.listener(|a, _: &PaletteOpen, w, cx| a.show(Overlay::Palette, w, cx)))
            .on_action(cx.listener(|a, _: &HistoryOpen, w, cx| a.show(Overlay::History, w, cx)))
            .on_action(cx.listener(|a, _: &ScreenToggle, w, cx| a.toggle_screen(w, cx)))
            .on_action(cx.listener(|a, _: &SearchChats, w, cx| {
                // The sidebar's field: shown first if the sidebar was hidden.
                if !a.sidebar && !a.sidebar_sheet_open() {
                    a.toggle_sidebar(w, cx);
                }
                a.sidebar_search.input.read(cx).focus.focus(w);
                cx.notify();
            }))
            .on_action(
                cx.listener(|a, _: &AppearanceOpen, w, cx| a.show(Overlay::Appearance, w, cx)),
            )
            .on_action(cx.listener(|a, _: &Notifications, w, cx| {
                // The notifications tray lives behind the hidden rail in the MVP shell.
                if !crate::mvp::MVP {
                    a.show(Overlay::Tray, w, cx)
                }
            }))
            .on_action(cx.listener(|a, _: &Cancel, w, cx| {
                // Escape in the sidebar's search field clears it first.
                if a.sidebar_searching() && a.sidebar_search.input.read(cx).focus.is_focused(w) {
                    a.clear_sidebar_search(w, cx);
                    return;
                }
                // Escape closes the screen view (a held lease stays held).
                if a.screen.open && a.current_overlay().is_none() {
                    a.close_screen(w, cx);
                    return;
                }
                if a.close_image_viewer(w, cx)
                    || a.close_file_viewer(w, cx)
                    || a.cancel_routine_input(w, cx)
                    || (a.chat_overlay().is_none() && a.close_composer_menu(w, cx))
                    // Escape in Oracle's attention panel: the keys go back to Oracle's composer.
                    || (a.current_overlay().is_none() && a.attention_cancel(w, cx))
                {
                    return;
                }
                if a.current_overlay().is_none()
                    && a.pantheon.menu.is_none()
                    && a.pantheon.renaming.is_none()
                    && a.activity_open.is_none()
                    && a.tile().child_session.is_none()
                    && (a.board_escape(w, cx) || a.oracle_escape(w, cx))
                {
                    return;
                }
                if a.boot_recovery.visible {
                    a.boot_recovery.dismiss(w, &a.focus, cx);
                } else {
                    a.dismiss(w, cx);
                }
            }))
            .on_action(cx.listener(|a, _: &Compose, w, cx| {
                if a.chat_overlay().is_none() && a.boot == Boot::Ready {
                    a.focus_draft(w, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|a, _: &Expand, w, cx| a.toggle_expanded(w, cx)))
            .on_action(cx.listener(|a, _: &Queue, w, cx| a.queue_draft(w, cx)))
            // Up/Down from a list search field (palette, model picker) move its highlight.
            .on_action(cx.listener(|a, _: &crate::editor::Up, _, cx| a.step_list(-1, cx)))
            .on_action(cx.listener(|a, _: &crate::editor::Down, _, cx| a.step_list(1, cx)))
            .on_action(cx.listener(|a, _: &StarModel, _, cx| {
                if a.current_overlay() == Some(Overlay::ModelPicker) {
                    a.star_highlighted_model(cx)
                } else {
                    cx.propagate()
                }
            }))
            .on_action(cx.listener(|a, _: &Send, w, cx| {
                // Enter in the board composer adds a task to Triage, Enter in the
                // To Do editor starts it, and Enter in a project field saves that field.
                if a.board_composer_send(w, cx)
                    || a.board_body_enter(w, cx)
                    || a.board_fields_enter(w, cx)
                {
                    cx.notify();
                } else if a.pantheon.renaming.is_some() {
                    a.commit_rename(w, cx);
                } else if a
                    .pantheon
                    .editing
                    .as_ref()
                    .is_some_and(|edit| edit.name.read(cx).focus.is_focused(w))
                {
                    a.save_project_edit(cx);
                } else if a.current_overlay() == Some(Overlay::ModelPicker) {
                    a.choose_highlighted_model(w, cx);
                } else if a.current_overlay() == Some(Overlay::Palette) {
                    if !a.palette.input.read(cx).is_composing() {
                        a.select_palette(w, cx);
                    }
                } else {
                    a.send_draft(w, cx);
                }
            }))
    }

    /// Keys that move between tiles and tabs, or move a tile.
    fn tile_key_bindings(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|a, _: &Back, w, cx| a.navigate(false, w, cx)))
            .on_action(cx.listener(|a, _: &Forward, w, cx| a.navigate(true, w, cx)))
            .on_action(cx.listener(|a, _: &NextTab, w, cx| a.cycle_tab(1, w, cx)))
            .on_action(cx.listener(|a, _: &PreviousTab, w, cx| a.cycle_tab(-1, w, cx)))
            .on_action(cx.listener(|a, _: &FocusTileLeft, w, cx| {
                a.move_between_tiles(tiling::Direction::Left, false, w, cx)
            }))
            .on_action(cx.listener(|a, _: &FocusTileRight, w, cx| {
                a.move_between_tiles(tiling::Direction::Right, false, w, cx)
            }))
            .on_action(cx.listener(|a, _: &FocusTileUp, w, cx| {
                a.move_between_tiles(tiling::Direction::Up, false, w, cx)
            }))
            .on_action(cx.listener(|a, _: &FocusTileDown, w, cx| {
                a.move_between_tiles(tiling::Direction::Down, false, w, cx)
            }))
            .on_action(cx.listener(|a, _: &MoveTileLeft, w, cx| {
                a.move_between_tiles(tiling::Direction::Left, true, w, cx)
            }))
            .on_action(cx.listener(|a, _: &MoveTileRight, w, cx| {
                a.move_between_tiles(tiling::Direction::Right, true, w, cx)
            }))
            .on_action(cx.listener(|a, _: &MoveTileUp, w, cx| {
                a.move_between_tiles(tiling::Direction::Up, true, w, cx)
            }))
            .on_action(cx.listener(|a, _: &MoveTileDown, w, cx| {
                a.move_between_tiles(tiling::Direction::Down, true, w, cx)
            }))
    }

    /// Tab and Shift+Tab, and the keyboard-focus rings that follow them.
    fn focus_key_bindings(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root
            // GPUI has no :focus-visible. Rings show after Tab and hide again
            // on the next mouse press, so a clicked button doesn't keep a box.
            .capture_any_mouse_down(|_, _, _| set_keyboard_focus(false))
            .on_action(cx.listener(|a, _: &NextFocus, w, cx| {
                if a.current_overlay().is_some_and(Overlay::is_chrome_menu) {
                    return;
                }
                set_keyboard_focus(true);
                a.board_take_tab(w, cx);
                w.focus_next();
                if a.current_overlay().is_some() && !a.overlay_focus.contains_focused(w, cx) {
                    a.overlay_focus.focus(w);
                    w.focus_next();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|a, _: &PreviousFocus, w, cx| {
                if a.current_overlay().is_some_and(Overlay::is_chrome_menu) {
                    return;
                }
                set_keyboard_focus(true);
                a.board_take_tab(w, cx);
                w.focus_prev();
                if a.current_overlay().is_some() && !a.overlay_focus.contains_focused(w, cx) {
                    a.overlay_focus.focus(w);
                    w.focus_next();
                }
                cx.notify();
            }))
    }

    /// The tiling layout bindings: flip, fullscreen, workspace picker, save and cycle.
    fn tiling_key_bindings(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_action(cx.listener(|app, _: &FlipLayout, _, cx| app.flip_tiles(cx)))
            .on_action(cx.listener(|app, _: &FullscreenTile, _, cx| app.fullscreen_tile(cx)))
            .on_action(
                cx.listener(|app, _: &WorkspacePicker, w, cx| app.show(Overlay::Workspaces, w, cx)),
            )
            .on_action(cx.listener(|app, _: &SaveWorkspace, _, cx| app.save_workspace(cx)))
            .on_action(cx.listener(|app, _: &CycleLayout, _, cx| {
                app.cycle_layout(cx);
            }))
    }

    /// Drags that end on a mouse release anywhere in the window: sidebars, sashes, the master ratio and board cards.
    fn pointer_drags(root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        root.on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
            // A release outside the window never reaches on_mouse_up; the
            // first move back without the button down ends the drag there.
            if event.pressed_button != Some(MouseButton::Left) {
                if app.tiling.sash.take().is_some() | app.tiling.master_drag.take().is_some() {
                    app.schedule_save(cx);
                    cx.notify();
                }
                app.board_cancel_drag(cx);
            } else {
                app.board_pointer(event.position, cx);
            }
            app.drag_effort(event.position.x, cx);
            app.drag_sidebar(event.position.x, cx);
            if let Some((axis, start, ratio, dimension)) = app.tiling.master_drag {
                let position = match axis {
                    tiling::Axis::Row => event.position.x,
                    tiling::Axis::Column => event.position.y,
                };
                app.tiling.master_ratio =
                    (ratio + f32::from(position - start) / dimension).clamp(0.15, 0.85);
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|app, _, window, cx| {
                if app.tiling.sash.take().is_some() | app.tiling.master_drag.take().is_some() {
                    app.schedule_save(cx);
                    cx.notify();
                }
                app.board_release(window, cx);
            }),
        )
    }

    /// The page the sidebar picked, laid over the stage beside the rail.
    fn page_layer(
        &self,
        root: Stateful<Div>,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Jobs and Results are drawn in the sessions' place instead (`workspace`).
        if let Some(page) = self.visible_page().filter(|_| !self.page_covers()) {
            let shell = self.shell_geometry(size);
            let width = f32::from(size.width) - shell.rail;
            root.child(
                self.page_overlay(page, width, palette, cx)
                    .left(px(shell.rail)),
            )
        } else {
            root
        }
    }

    /// The status bar, its toggle, its popovers and its right-click menu.
    fn status_bar_layer(
        &self,
        root: Stateful<Div>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use hermes_desktop_gpui::ui_settings::StatusItem;
        // MVP: a closed status bar leaves nothing behind; Ctrl+P → "Toggle status bar" reopens it.
        root.when(self.status_open || !crate::mvp::MVP, |root| {
            root.child(self.status_bar_toggle(palette, cx))
        })
        .when(self.status_open, |view| {
            view.child(
                row()
                    .id("status-bar")
                    .absolute()
                    .bottom(px(12.))
                    .right(px(35.))
                    .gap(px(9.))
                    .children(probe::region(&self.probe, "status-bar", None))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|app, event: &MouseDownEvent, _, cx| {
                            app.status_menu = Some(event.position);
                            cx.notify();
                        }),
                    )
                    .when(self.ui_settings.shows(StatusItem::Workspace), |bar| {
                        bar.children(self.session_cwd_chip(self.tile(), palette).map(|chip| {
                            chip.relative()
                                .h(px(20.))
                                .px(px(6.))
                                .rounded(px(6.))
                                .bg(palette.chip())
                                .font_family("JetBrains Mono")
                                .children(probe::region(&self.probe, "statusWorkspace", None))
                        }))
                    })
                    .when(self.ui_settings.shows(StatusItem::Approval), |bar| {
                        bar.children(self.approval_chip(palette, cx))
                    })
                    .when(self.ui_settings.shows(StatusItem::Quota), |bar| {
                        bar.children(self.fork_quota_row(palette, cx))
                    })
                    .when(self.ui_settings.shows(StatusItem::Plugins), |bar| {
                        bar.children(
                            // The plugin chips duplicate the subscription chips.
                            if self.models.quotas.iter().any(|q| q.has_data()) {
                                None
                            } else {
                                self.native_status(palette, cx)
                            },
                        )
                    })
                    .children(self.context_chip(palette, cx)),
            )
            .children(self.context_popover(palette, cx))
        })
        .children(self.row_menu(palette, cx))
        .when_some(self.status_menu, |view, pos| {
            view.child(
                anchored()
                    .position(pos)
                    .anchor(Corner::BottomRight)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        column()
                            .id("status-menu")
                            .relative()
                            .occlude()
                            .min_w(px(200.))
                            .py(px(4.))
                            .bg(palette.elevated)
                            .border_1()
                            .border_color(palette.line)
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.ink)
                            .children(probe::region(&self.probe, "status-menu", None))
                            .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                                app.status_menu = None;
                                cx.notify();
                            }))
                            .children(StatusItem::ALL.into_iter().map(|item| {
                                self.status_menu_row(
                                    item.label(),
                                    item.label(),
                                    self.ui_settings.shows(item),
                                    palette,
                                )
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        app.ui_settings.toggle(item);
                                        app.save_ui_settings(cx);
                                        cx.notify();
                                    },
                                ))
                            }))
                            // Optional and off by default: this chat's context window.
                            .child(
                                self.status_menu_row(
                                    "status-context-use",
                                    "Context use",
                                    self.ui_settings.context_meter,
                                    palette,
                                )
                                .on_click(cx.listener(
                                    |app, _, _, cx| {
                                        app.ui_settings.context_meter =
                                            !app.ui_settings.context_meter;
                                        if !app.ui_settings.context_meter {
                                            app.context_use.open = false;
                                        }
                                        app.save_ui_settings(cx);
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            )
        })
    }

    #[track_caller]
    fn status_menu_row(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        palette: Palette,
    ) -> Stateful<Div> {
        row()
            .id(id)
            .relative()
            .h(px(28.))
            .px(px(10.))
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |r| r.bg(palette.hover))
            .children(probe::region(&self.probe, label, None))
            .child(div().w(px(14.)).when(checked, |mark| {
                mark.child(crate::icons::icon("check", palette.ink, 14.))
            }))
            .child(label)
    }

    /// Whatever is open above the stage: the overlay or chrome menu, the dragged board card and its menu.
    fn overlay_layers(
        &self,
        root: Stateful<Div>,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        root.when_some(
            self.current_overlay()
                .filter(|mode| !matches!(mode, Overlay::Page(_))),
            |root, mode| {
                if mode.is_chrome_menu() {
                    root.child(self.chrome_menu(mode, palette, size, cx))
                } else {
                    root.child(self.overlay(mode, palette, size, cx))
                }
            },
        )
        .children(self.board_leaving(palette))
        .children(self.board_ghost(palette))
        .children(self.board_card_menu(palette, cx))
    }

    /// What shows behind the window: the portal artwork, or the fixture's wallpaper.
    fn window_backdrop(&self, palette: Palette) -> Option<AnyElement> {
        let artwork = (!self.classic)
            .then(|| crate::portal_background::artwork(self.ui_settings.backdrop, palette))
            .flatten();
        artwork.map(IntoElement::into_any_element).or_else(|| {
            (palette.glass
                && matches!(
                    self.launch.mode,
                    hermes_desktop_gpui::gateway::Mode::Fixture { .. }
                ))
            .then(|| crate::shell_widgets::fixture_wallpaper().into_any_element())
        })
    }

    /// The classic shell's logo, and the contact sheet of icons the fixture shows.
    fn window_marks(&self, root: Stateful<Div>, palette: Palette) -> Stateful<Div> {
        root.when(self.classic, |root| {
            root.child(
                div()
                    .absolute()
                    .left(px(14.))
                    .top(px(7.))
                    .children(probe::region(&self.probe, "windowMark", None))
                    .child(crate::brand::mark(palette.dark, 20.)),
            )
        })
        // Fixture only: Pantheon's icon contact sheet.
        .when(
            self.probe.as_ref().is_some_and(|p| p.show_icon_sheet()),
            |root| {
                root.child(crate::icons::contact_sheet(palette).children(probe::region(
                    &self.probe,
                    "icon-sheet",
                    None,
                )))
            },
        )
    }
}

/// What the plugin dock did this frame: the instant it advanced to, and whether it is still sliding.
struct DockMotion {
    now: std::time::Instant,
    plugin: bool,
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_stats::Frame::begin();
        self.begin_frame(window, cx);
        self.sync_routine_window(window, cx);
        self.sync_notices(window, cx);
        self.settle_subagent_list(window, cx);
        let palette = self.palette_for(window.appearance());
        self.sync_roster(palette, cx);
        self.sync_read_marks(window, cx);
        let mut size = window.viewport_size();
        #[cfg(any(feature = "click-to-source", debug_assertions))]
        crate::click_to_source::make_room(&mut size, window, cx);
        let top_inset = px(window_chrome::titlebar_inset(
            cfg!(target_os = "macos"),
            window.is_fullscreen(),
        ));
        size.height = (size.height - top_inset).max(px(0.));
        let width = size.width;
        let status_available = !self.classic && width >= px(COMPACT) && size.height > px(480.);
        self.close_unavailable_footer_approval(status_available);
        let docks = self.advance_shell(size, width, window, cx);
        self.run_focus_requests(window, cx);
        let shell = self.shell_geometry(size);
        self.follow_orientation(&shell);
        let motion = self.advance_motion(size, docks, window);
        let rows_moving = self.advance_row_motion(window);
        if let Some(probe) = &self.probe {
            probe.begin();
        }
        for tile in &mut self.tabs {
            tile.pane_focused = tile.pane_focus.contains_focused(window, cx);
        }
        self.style_editors(palette, cx);
        let observation = self.probe.clone().map(|probe| {
            let mut state = self.render_state(palette.dark, window, cx);
            state["motion"] = motion;
            // Travelling board cards: their anchors are not where a click would land yet.
            state["motion"]["boardCards"] = self.boards.card_motion.borrow().moving().into();
            state["motion"]["sidebarRows"] = rows_moving.into();
            (probe, state)
        });
        if self.current_overlay() == Some(Overlay::History) {
            tint_editor(&self.search.clone(), palette, cx);
        }
        let backdrop = palette.backdrop;
        let window_root = div()
            .id("workspace")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(backdrop)
            .font_family("Geist")
            .text_size(crate::theme::scaled(14.))
            .text_color(palette.ink)
            .track_focus(&self.focus)
            .key_context("Workspace")
            .tab_group();
        let window_root = Self::workspace_key_bindings(window_root, cx);
        let window_root = window_root
            .child(if self.boot_recovery.visible {
                self.boot_recovery_panel(palette, window, cx)
                    .into_any_element()
            } else if self.classic {
                self.classic_workspace(palette, size, cx).into_any_element()
            } else {
                self.workspace(palette, size, cx).into_any_element()
            })
            // The status bar's floor also runs under the docked sidebar: carry
            // the sidebar's veil and seam to the window's bottom edge so the
            // sidebar doesn't stop 40px short over the wallpaper.
            .when(
                !self.classic
                    && shell.floor > 0.
                    && self.sidebar_docked(width)
                    && (self.archie.is_some() || palette.glass),
                |root| {
                    root.child(
                        div()
                            .absolute()
                            .left(px(shell.rail))
                            .bottom_0()
                            .w(px(self.shell.sidebar_shown))
                            .h(px(shell.floor))
                            .bg(palette.sidebar)
                            .border_r_1()
                            .border_color(palette.hairline),
                    )
                },
            );
        let window_root = Self::tiling_key_bindings(window_root, cx);
        let window_root = Self::pointer_drags(window_root, cx);
        let window_root = window_root.when(!self.classic, |root| {
            self.page_layer(root, palette, size, cx)
        });
        let window_root = self.window_marks(window_root, palette);
        let window_root = window_root
            .when(status_available && !self.boot_recovery.visible, |root| {
                self.status_bar_layer(root, palette, cx)
            });
        let window_root = self.overlay_layers(window_root, palette, size, cx);
        let window_root = window_root.when(hermes_desktop_gpui::kpi::enabled(), |view| {
            view.child(
                canvas(
                    |_, _, _| (),
                    |_, (), _, _| hermes_desktop_gpui::kpi::frame_painted(),
                )
                .absolute()
                .inset_0(),
            )
        });
        let view = if top_inset > px(0.) {
            div()
                .size_full()
                .pt(top_inset)
                .bg(backdrop)
                .child(window_root)
                .into_any_element()
        } else {
            window_root.into_any_element()
        };
        let backdrop = self.window_backdrop(palette);
        // The viewers sit above everything, outside the Workspace key context, with the file
        // menu and notice over them; the probe publishes last so it sees their regions too.
        let file_viewer = self.file_viewer_layer(palette, window, cx);
        let viewer = self.image_viewer_layer(palette, window, cx);
        let file_layer = self.file_layer(palette, cx);
        let notice_layer = self.notice_layer(palette, cx);
        div()
            .size_full()
            .relative()
            .children(backdrop)
            .child(view)
            .children(file_viewer)
            .children(viewer)
            .children(file_layer)
            .children(notice_layer)
            .when_some(observation, |root, (probe, state)| {
                // Deferred at the highest priority: it paints after every popover drawn above
                // the rest (also deferred), so their regions are in the same observation.
                root.child(
                    gpui::deferred(
                        gpui::canvas(
                            |_, _, _| (),
                            move |_, (), window, _| probe.publish(state, window),
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .priority(usize::MAX),
                )
            })
            .into_any_element()
    }
}
