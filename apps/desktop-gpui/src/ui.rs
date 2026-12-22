use hermes_desktop_gpui::workspace_lifecycle::OverlayAction;
#[path = "palette_ui.rs"]
mod palette_ui;
pub(crate) use palette_ui::step_cursor;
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

#[path = "row_fade.rs"]
pub(crate) mod row_fade;
#[path = "transcript_edge.rs"]
pub(crate) mod transcript_edge;

use crate::discovery;
use crate::{
    editor::Editor,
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
        RightSidebar,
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
        // Ctrl+D / Ctrl+Shift+D: the left and right sidebars. Ctrl+B stays Bold
        // in the editor, so a sidebar key never fights a formatting key.
        KeyBinding::new(&format!("{primary}-d"), Sidebar, Some("Workspace")),
        KeyBinding::new(
            &format!("{primary}-shift-d"),
            RightSidebar,
            Some("Workspace"),
        ),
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
/// Settings takes most of the window on each axis.
fn settings_extent(window: Pixels, min: f32, max: f32) -> f32 {
    (f32::from(window) * 0.84).clamp(min, max)
}

/// Settings → Updates: the app and backend updaters beside their patch notes.
pub(crate) const UPDATES_TAB: usize = 5;
/// Settings' Errors tab follows the seven fixed tabs and stays visible while selected.
pub(crate) const ERRORS_TAB: usize = 7;

/// A one-line list title that yields width to its row's fixed decorations.
/// Sidebar group for a chat. Age-based so it needs no time-zone data.
/// Pinned first (the user's own order), then Active: chats open in a
/// tile right now, directly above Today.
fn session_group(session: &SessionRow, pinned: bool, open: bool, now: f64) -> &'static str {
    if pinned {
        return "Pinned";
    }
    if open {
        return "Active";
    }
    match session.last_active_at.map(|at| (now - at) / 86_400.) {
        Some(days) if days < 1. => "Today",
        Some(days) if days < 2. => "Yesterday",
        Some(days) if days < 7. => "Last 7 days",
        Some(_) => "Older",
        None => "Recent",
    }
}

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
        if !self.classic {
            shell.stage_width =
                (shell.stage_width - self.right_sidebar.width(shell.stage_width)).max(1.);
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
        let index = keys
            .iter()
            .position(|key| *key == self.stage_key())
            .unwrap_or(0);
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
        // The panes docked on the right (the right sidebar, a native plugin pane). A layer that
        // covers the sessions (the board, computer use) stops at their edge: its surface is
        // clear in glass themes, so anything under it would read through it.
        let docked_right = if self.classic {
            0.
        } else {
            self.right_sidebar.width(right_available)
        } + self.native_pane_width();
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
                    .child(if self.board_covers() || self.screen.open {
                        div().flex_1().min_w_0().into_any_element()
                    } else if self.boards.open || self.boards.moving {
                        self.stage(palette, size, cx)
                            .opacity(1. - self.boards.progress)
                            .into_any_element()
                    } else {
                        self.stage(palette, size, cx).into_any_element()
                    })
                    .child(self.right_sidebar_panel(palette, right_available, cx))
                    .children(self.native_pane(palette, cx))
                    .children(self.board_layer(
                        palette,
                        self.pushed_sidebar_width(),
                        docked_right,
                        right_available - docked_right,
                        cx,
                    ))
                    // Computer use covers the sessions area (the board's place), never a sidebar.
                    .children(self.screen_layer(
                        palette,
                        self.pushed_sidebar_width(),
                        docked_right,
                        cx,
                    ))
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
        let icon_button = |id: &'static str,
                           icon: &'static str,
                           fallback: &'static str,
                           active: bool,
                           spotlight: bool| {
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
                    fallback,
                    if active || spotlight {
                        palette.ink
                    } else {
                        rail_color
                    },
                    20.,
                    self.portal_icons,
                ))
        };
        let nav = [
            (Page::Agents, "rail-robot", "", Some(Place::Agents)),
            (
                Page::Connections,
                "circle-square",
                "",
                Some(Place::Connections),
            ),
            (Page::Capabilities, "plug", "", None),
            (Page::Library, "file", "", None),
            (Page::Routines, "clock", "", Some(Place::Routines)),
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
                    "",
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
            .children(nav.into_iter().map(|(page, glyph, fallback, place)| {
                icon_button(
                    page.id(),
                    glyph,
                    fallback,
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
                                "",
                                if selected { palette.ink } else { rail_color },
                                20.,
                                self.portal_icons,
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
                icon_button(
                    "rail-updates",
                    "download",
                    "",
                    self.updates_page_shown(),
                    false,
                )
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
                .on_click(
                    cx.listener(|app, _, window, cx| {
                        app.show_settings_tab(UPDATES_TAB, window, cx)
                    }),
                ),
            )
            .child(div().flex_1())
            .child(
                icon_button(
                    "rail-tray",
                    "bell",
                    "",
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
                .when(self.unread > 0, |bell| {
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
                icon_button("rail-status", "status-toggle", "", false, false)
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
                    "",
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
                &self.history_rows,
                self.history_loading,
                &self.history_cursor,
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
                // A board chat's words wait for that chat, not in the list.
                .filter(|draft| !draft.board)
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
                rows.push(
                    muted("Drafts", palette)
                        .relative()
                        .children(probe::region(&self.probe, "group-Drafts", None))
                        .flex_none()
                        .h(px(26.))
                        .px(px(10.))
                        .pt(px(4.))
                        .text_size(crate::theme::scaled(12.))
                        .into_any_element(),
                );
            }
            rows.extend(drafts.into_iter().map(|draft| {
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
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0., |elapsed| elapsed.as_secs_f64());
        // Pinned chats first, then those open in a tile, then the rest; each
        // group keeps the list's activity order (the sort is stable).
        // The Active group: the list every client shares (or, on an older gateway, the chats
        // open here), including active chats the listed page does not reach.
        let open = self.active_group();
        let beyond = if history {
            Vec::new()
        } else {
            self.active_rows_beyond(sessions)
        };
        let board_supported = self.board_supported();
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
            .map(|session| (session, self.row_view(session)))
            .collect();
        let by_project = !history && self.ui_settings.session_grouping == SessionGrouping::Project;
        if !history {
            if by_project {
                // The list is in activity order: rank each project by its latest chat.
                let ranks = hermes_desktop_gpui::ui_settings::project_ranks(
                    &ordered
                        .iter()
                        .map(|(_, view)| {
                            (view.pinned, view.project.as_ref().map(|p| p.id.as_str()))
                        })
                        .collect::<Vec<_>>(),
                );
                let mut ranked: Vec<_> = ranks.into_iter().zip(ordered).collect();
                ranked.sort_by_key(|(rank, _)| *rank);
                ordered = ranked.into_iter().map(|(_, item)| item).collect();
            } else {
                ordered.sort_by_key(|(session, view)| {
                    let sid = crate::workspace::shell_state::session_id(session);
                    if view.pinned {
                        0
                    } else if open.contains(&sid) || open.contains(&session.session_id) {
                        1
                    } else {
                        2
                    }
                });
            }
            if self.active_chats.supported {
                ordered.sort_by_key(|(session, _)| {
                    self.active_chats.rank(session).unwrap_or(usize::MAX)
                });
            }
            rows.extend(self.undo_row(palette, cx));
        } else {
            // Search results: pinned matches first, then the gateway's order.
            ordered.sort_by_key(|(_, view)| !view.pinned);
        }
        let mut group = String::new();
        for (session, view) in ordered {
            // Chats with no title and no preview are noise ("Untitled"). Keep
            // one only while it is the chat on screen.
            if crate::workspace::shell_state::is_blank(session)
                && self.tile().stored.as_deref()
                    != Some(crate::workspace::shell_state::session_id(session).as_str())
            {
                continue;
            }
            if !history {
                let sid = crate::workspace::shell_state::session_id(session);
                let is_open = open.contains(&sid) || open.contains(&session.session_id);
                let (key, label) = if self.active_chats.supported && is_open {
                    ("active".to_owned(), "Active".to_owned())
                } else if by_project {
                    match (&view.project, view.pinned) {
                        (_, true) => ("pinned".to_owned(), "Pinned".to_owned()),
                        (Some(project), _) => {
                            (format!("project:{}", project.id), project.name.clone())
                        }
                        (None, _) => ("none".to_owned(), "No project".to_owned()),
                    }
                } else {
                    let label = session_group(session, view.pinned, is_open, now);
                    (label.to_owned(), label.to_owned())
                };
                if key != group {
                    let first = group.is_empty() && !headed;
                    group = key;
                    // Groups breathe: more air above a heading than below it.
                    rows.push(
                        muted(label.clone(), palette)
                            .relative()
                            .children(probe::region(&self.probe, format!("group-{label}"), None))
                            .flex_none()
                            .h(px(if first { 26. } else { 38. }))
                            .px(px(10.))
                            .pt(px(if first { 4. } else { 16. }))
                            .text_size(crate::theme::scaled(12.))
                            .into_any_element(),
                    );
                }
            }
            let sid = session
                .resolved_id
                .clone()
                .unwrap_or_else(|| session.session_id.clone());
            let state = self
                .activity
                .get(&sid)
                .map(|(activity, _)| activity.summary.state)
                .or_else(|| self.activity_rows.get(&sid).map(|activity| activity.state))
                .unwrap_or(if session.running {
                    ActivityState::Working
                } else {
                    ActivityState::Idle
                });
            let status = row()
                .gap(px(8.))
                .children(self.native_session_tag(&sid))
                // Idle is the norm; only a chat doing something gets a dot.
                .when(state != ActivityState::Idle, |status| {
                    status.child(
                        div()
                            .flex_none()
                            .size(px(7.))
                            .rounded_full()
                            .bg(crate::activity_ui::activity_color(state, palette)),
                    )
                })
                .into_any_element();
            let control = self.native_session_control(&sid, palette, cx);
            rows.push(self.session_row(
                sid,
                view,
                Some(status),
                control,
                sidebar_ui::RowAction::Archive,
                palette,
                cx,
            ));
        }
        if history && let Some(error) = &self.history_error {
            rows.push(
                muted(error.clone(), palette)
                    .flex_none()
                    .px(px(10.))
                    .into_any_element(),
            );
        } else if loading {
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
        if cursor.is_some() && !loading {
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
            .when(
                self.outage_since
                    .is_some_and(|at| at.elapsed().as_secs() >= 15),
                |body| {
                    body.child(
                        row()
                            .absolute()
                            .top(px(44.))
                            .right(px(12.))
                            .gap(px(8.))
                            .items_center()
                            .px(px(8.))
                            .bg(palette.elevated)
                            .rounded(px(6.))
                            .child(muted(
                                "Connection lost. Hermes will keep trying to reconnect.",
                                palette,
                            ))
                            .child(
                                button(("reconnect", key), "Reconnect now", palette)
                                    .on_click(cx.listener(|app, _, _, cx| app.connect(cx))),
                            ),
                    )
                },
            )
            .when(key == self.active, |body| {
                body.children(probe::region(&self.probe, "chat", None))
            })
            .when_some(header.and_then(|(index, _, _)| index), |body, index| {
                body.children(probe::region(&self.probe, format!("tile{index}"), None))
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
                |body, panel| body.child(self.activity_popover(tile, panel, palette, cx)),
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
                "Choose a model provider with hermes setup, then check again.",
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
            landing::conversation_dock_insets(self.composer_compact(tile, cx), self.tight_composer)
                .1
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

    /// The transcript scroller. It renders inside a cached [`ThreadView`], so keystrokes
    /// in the composer (which only dirty the editor) do not rebuild every message.
    pub(crate) fn thread_column(
        &self,
        key: u64,
        list_state: ListState,
        pane_focus: FocusHandle,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selection = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .unwrap()
            .selection
            .clone();
        let focus = selection.read(cx).focus.clone();
        let offset = list_state.logical_scroll_top();
        let faded = list_state.max_offset_for_scrollbar().height > px(0.)
            && (offset.item_ix > 0 || offset.offset_in_item > px(0.));
        let blank = selection.clone();
        let release = selection.clone();
        let release_outside = selection.clone();
        let keys = list_state.clone();
        div()
            .id(("thread", key as usize))
            .relative()
            .overflow_hidden()
            .track_focus(&focus)
            .on_key_down(move |event, window, cx| {
                let keystroke = &event.keystroke;
                let modifiers = &event.keystroke.modifiers;
                let copy = ((modifiers.control || modifiers.platform)
                    && event.keystroke.key == "c")
                    || (modifiers.control && event.keystroke.key == "insert");
                let state = selection.read(cx);
                if copy && !modifiers.alt && state.anchor != state.end {
                    selection.update(cx, |_, cx| cx.emit(CopySelection));
                    cx.stop_propagation();
                    return;
                }
                // A focused transcript reads from the keyboard, to its very top.
                let page = (window.viewport_size().height * 0.8).max(px(40.));
                match keystroke.key.as_str() {
                    "home" => keys.scroll_to(ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.),
                    }),
                    "end" => keys.scroll_to(ListOffset {
                        item_ix: keys.item_count(),
                        offset_in_item: px(0.),
                    }),
                    "pageup" => keys.scroll_by(-page),
                    "pagedown" => keys.scroll_by(page),
                    "up" => keys.scroll_by(px(-48.)),
                    "down" => keys.scroll_by(px(48.)),
                    _ => return,
                }
                window.refresh();
                cx.stop_propagation();
            })
            .w_full()
            .flex_1()
            .min_h_0()
            // Text blocks claim their own presses; a press on blank transcript
            // space drops a stale selection and keeps the pane's shortcuts.
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if !event.modifiers.shift {
                    blank.update(cx, |s, cx| {
                        if s.anchor.is_some() || s.menu.is_some() {
                            s.clear();
                            cx.notify();
                        }
                    });
                }
                pane_focus.focus(window)
            })
            .capture_any_mouse_up(move |event, _, cx| {
                if event.button == MouseButton::Left && release.read(cx).dragging {
                    let release = release.clone();
                    // Complete after child dispatch so text links still receive their click.
                    cx.defer(move |cx| release.update(cx, |s, _| s.dragging = false));
                }
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                release_outside.update(cx, |s, _| s.dragging = false);
            })
            .when(self.active == key, |thread| {
                thread.children(probe::region(&self.probe, "transcript-viewport", None))
            })
            .child(transcript_edge::Scope {
                content: gpui::list(
                    list_state.clone(),
                    cx.processor(move |app, ix, window, cx| {
                        app.render_thread_item(key, ix, window, cx)
                    }),
                )
                .size_full()
                .into_any_element(),
                list: list_state,
            })
            .when(faded, |thread| {
                thread.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(40.))
                        .children(probe::region(&self.probe, "transcript-top-fade", None)),
                )
            })
    }

    fn render_thread_item(
        &mut self,
        key: u64,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(entry) = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .and_then(|tile| tile.thread_item_at(ix))
        else {
            return div().into_any_element();
        };
        if ix == 0 {
            // The first item keeps clear of the stage's top edge (and its
            // scroll fade), so the transcript's top reads in full.
            let inner = self.render_thread_entry(key, entry, window, cx);
            return div().w_full().pt(px(14.)).child(inner).into_any_element();
        }
        self.render_thread_entry(key, entry, window, cx)
    }

    fn render_thread_entry(
        &mut self,
        key: u64,
        entry: crate::workspace::ThreadItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette_for(window.appearance());
        let Some(tile) = self.tile_ref(key) else {
            return div().into_any_element();
        };
        let probe = (tile.key == self.active)
            .then_some(self.probe.as_ref())
            .flatten();
        let inner = match entry {
            crate::workspace::ThreadItem::Updates => self.upstream_briefing(key, palette, cx),
            crate::workspace::ThreadItem::Message(msg_ix) => {
                let item = &tile.messages[msg_ix];
                if item.role == hermes_desktop_gpui::voice::ROLE {
                    // Display-only: what a live call said that is not the agent's answer.
                    let line = self.spoken_row(msg_ix, item, palette, probe);
                    let last = tile
                        .messages
                        .get(msg_ix + 1)
                        .is_none_or(|next| next.role != hermes_desktop_gpui::voice::ROLE);
                    return if last {
                        self.thread_row(line)
                    } else {
                        self.thread_row_tight(line)
                    };
                }
                let manager = self.is_manager_tile(tile.key);
                if (manager || self.is_home(tile))
                    && let Some(task) = transcript::TaskNotice::from_message(item)
                {
                    let card = self.task_notice_card(msg_ix, task, manager, palette, cx);
                    return self.thread_row(card);
                }
                // Oracle's note about a project (`home-overview-v1`): opens the project.
                if self.is_home(tile)
                    && let Some(note) =
                        hermes_desktop_gpui::oracle_overview::ProjectNote::from_message(item)
                {
                    let card = self.project_note_card(msg_ix, note, palette, cx);
                    return self.thread_row(card);
                }
                // What Oracle told a Project Manager on the person's behalf, labelled as Oracle's.
                if let Some(text) = hermes_desktop_gpui::oracle_overview::oracle_handoff(item) {
                    let mut shown = item.clone();
                    shown.text = Some(text.clone());
                    shown.content = None;
                    shown.original_text = None;
                    let bubble = render_message(
                        &shown,
                        None,
                        palette,
                        probe,
                        self.highlighting.as_ref().map(|model| (model, &**cx)),
                        tile.running,
                        None,
                        Default::default(),
                    );
                    return self.thread_row(self.oracle_handoff_row(
                        msg_ix,
                        &text,
                        bubble,
                        tile.running,
                        palette,
                    ));
                }
                // Thinking reads as its own row (open per the Expand thinking
                // setting); each tool call as one quiet explanation line
                // ("Read the Home directory") that unfolds its details.
                let step =
                    hermes_desktop_gpui::praxis::step_at(&tile.messages, msg_ix, tile.running);
                let step_only =
                    item.role == "tool" || (item.text_str().trim().is_empty() && step.is_some());
                if step_only {
                    let Some(step) = step else {
                        return div().into_any_element();
                    };
                    let (body, end) = match step.kind {
                        hermes_desktop_gpui::praxis::Kind::Thinking => {
                            (self.thinking_row(key, msg_ix, item, palette, cx), msg_ix)
                        }
                        hermes_desktop_gpui::praxis::Kind::Tool => {
                            // A settled group's later calls have no rows of
                            // their own: this row carries every call's line.
                            let group = if hermes_desktop_gpui::activity_state::group_tools(
                                &tile.messages,
                                msg_ix,
                                tile.running,
                            ) {
                                hermes_desktop_gpui::activity_state::tool_group_indices(
                                    &tile.messages,
                                    msg_ix,
                                )
                            } else {
                                vec![msg_ix]
                            };
                            let end = group.last().copied().unwrap_or(msg_ix).max(msg_ix);
                            let lines: Vec<AnyElement> = group
                                .into_iter()
                                .filter_map(|index| {
                                    hermes_desktop_gpui::praxis::step_at(
                                        &tile.messages,
                                        index,
                                        tile.running,
                                    )
                                })
                                .map(|step| self.tool_line(key, &step, &tile.messages, palette, cx))
                                .collect();
                            (column().w_full().children(lines).into_any_element(), end)
                        }
                    };
                    // The last step before the reply keeps the turn gap.
                    return if hermes_desktop_gpui::praxis::next_is_step(&tile.messages, end) {
                        self.thread_row_tight(body)
                    } else {
                        self.thread_row(body)
                    };
                }
                let animate = msg_ix >= tile.animated_from
                    && matches!(item.role.as_str(), "user" | "assistant");
                if transcript::is_machine_notice(item) {
                    // Same inset as tool rows: activity lines share one left edge.
                    return column()
                        .w_full()
                        .px(px(16.))
                        .py(px(8.))
                        .children(probe.map(|p| p.region("transcript-background-result", None)))
                        .children(probe.map(|p| p.region("activity-result", None)))
                        .child(crate::activity_rows::render_background_result(
                            item, &palette, probe, cx,
                        ))
                        .into_any_element();
                }
                let cached = matches!(item.role.as_str(), "assistant" | "user")
                    .then(|| tile.parsed_blocks(msg_ix));
                let native = cached
                    .iter()
                    .flat_map(|blocks| blocks.iter())
                    .enumerate()
                    .filter_map(|(ix, block)| {
                        let crate::markdown::MdBlock::NativeDirective { name, resource, .. } =
                            block
                        else {
                            return None;
                        };
                        self.native_directive(
                            name,
                            resource,
                            tile.stored.clone(),
                            palette,
                            probe,
                            cx,
                        )
                        .map(|board| (ix, board))
                    })
                    .collect();
                let rendered = render_message(
                    item,
                    cached.as_deref().map(Vec::as_slice),
                    palette,
                    probe,
                    self.highlighting.as_ref().map(|model| (model, &**cx)),
                    tile.running,
                    Some((&tile.selection, msg_ix, &**cx)),
                    native,
                );
                let actions = (matches!(item.role.as_str(), "user" | "assistant")
                    && !item.text_str().is_empty())
                .then(|| {
                    let user = item.role == "user";
                    let source = item.text();
                    let enabled = !tile.running
                        && !tile.refreshing
                        && !item.archived
                        && item.row_id.is_some();
                    let mut actions = row()
                        .gap(px(2.))
                        .h(px(28.))
                        .items_center()
                        .when(user, |row| row.justify_end())
                        .opacity(0.)
                        .group_hover("message", |s| s.opacity(1.))
                        .children(
                            probe.map(|p| p.region(format!("message-actions/{msg_ix}"), None)),
                        )
                        .child(
                            message_action_button(
                                ("message-copy", msg_ix),
                                "copy",
                                "Copy",
                                palette,
                            )
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
                                cx.stop_propagation();
                            }),
                        );
                    if enabled {
                        if user {
                            actions =
                                actions
                                    .child(
                                        message_action_button(
                                            ("message-edit", msg_ix),
                                            "edit",
                                            "Edit",
                                            palette,
                                        )
                                        .children(probe.map(|p| {
                                            p.region(format!("message-edit/{msg_ix}"), None)
                                        }))
                                        .on_click(
                                            cx.listener(move |app, _, window, cx| {
                                                app.edit_message(key, msg_ix, window, cx);
                                                cx.stop_propagation();
                                            }),
                                        ),
                                    )
                                    .child(
                                        message_action_button(
                                            ("message-fork", msg_ix),
                                            "fork",
                                            "Fork into a new chat",
                                            palette,
                                        )
                                        .children(probe.map(|p| {
                                            p.region(format!("message-fork/{msg_ix}"), None)
                                        }))
                                        .on_click(
                                            cx.listener(move |app, _, _, cx| {
                                                app.fork_message(key, msg_ix, cx);
                                                cx.stop_propagation();
                                            }),
                                        ),
                                    );
                        } else {
                            actions = actions.child(
                                message_action_button(
                                    ("message-retry", msg_ix),
                                    "retry",
                                    "Retry",
                                    palette,
                                )
                                .children(
                                    probe
                                        .map(|p| p.region(format!("message-retry/{msg_ix}"), None)),
                                )
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        app.retry_message(key, msg_ix, cx);
                                        cx.stop_propagation();
                                    },
                                )),
                            );
                        }
                    }
                    actions
                });
                // "Enhanced": what the model got, one quiet click away.
                let enhanced = self.enhanced_text(item);
                let enhanced_open =
                    enhanced.is_some() && self.pantheon.enhanced_open.contains(&(key, msg_ix));
                let sent_panel = enhanced.clone().filter(|_| enhanced_open).map(|sent| {
                    row().w_full().justify_end().child(
                        column()
                            .min_w_0()
                            .max_w_full()
                            .gap(px(4.))
                            .mt(px(6.))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(10.))
                            .bg(palette.hover)
                            .relative()
                            .children(
                                probe.map(|p| p.region(format!("enhanced-text/{msg_ix}"), None)),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(11.5))
                                    .text_color(palette.muted)
                                    .child("Sent to the model"),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(13.))
                                    .line_height(crate::theme::scaled(19.))
                                    .text_color(palette.ink.opacity(0.72))
                                    .child(sent),
                            ),
                    )
                });
                let footer: Option<AnyElement> = match (enhanced.is_some(), actions) {
                    (true, actions) => Some(
                        row()
                            .h(px(28.))
                            .gap(px(4.))
                            .justify_end()
                            .children(actions)
                            .child(
                                div()
                                    .id(("message-enhanced", msg_ix))
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .h(px(24.))
                                    .px(px(6.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(palette.muted)
                                    .hover(move |s| s.bg(palette.hover))
                                    .children(probe.map(|p| {
                                        p.region(format!("message-enhanced/{msg_ix}"), None)
                                    }))
                                    .child(crate::icons::icon("sparkle", palette.muted, 12.))
                                    .child("Enhanced")
                                    .tooltip(crate::shell_widgets::tooltip(
                                        if enhanced_open {
                                            "Hide the sent text"
                                        } else {
                                            "Show the text sent to the model"
                                        },
                                        palette,
                                    ))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.stop_propagation();
                                        let open = &mut app.pantheon.enhanced_open;
                                        if !open.remove(&(key, msg_ix)) {
                                            open.insert((key, msg_ix));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    ),
                    (false, actions) => actions.map(IntoElement::into_any_element),
                };
                let reasoning = step
                    .filter(|step| step.kind == hermes_desktop_gpui::praxis::Kind::Thinking)
                    .map(|_| self.thinking_row(key, msg_ix, item, palette, cx));
                let rendered = div().w_full().child(
                    div()
                        .id(("message", msg_ix))
                        .group("message")
                        .w_full()
                        .children(
                            probe.map(|p| p.region(format!("transcript-message/{msg_ix}"), None)),
                        )
                        .children(reasoning)
                        .child(rendered)
                        .children(sent_panel)
                        .children(footer),
                );
                if animate {
                    div().w_full().child(
                        rendered.with_animation(
                            ("msg-in", msg_ix),
                            Animation::new(std::time::Duration::from_millis(180))
                                .with_easing(ease_out_quint()),
                            |el, t| el.opacity(t).mt(px(6. * (1. - t))),
                        ),
                    )
                } else {
                    rendered
                }
            }
            crate::workspace::ThreadItem::PendingSubmission => {
                let text = tile
                    .optimistic
                    .as_ref()
                    .map(|send| send.text.clone())
                    .or_else(|| tile.submission.pending().map(|sent| sent.text.clone()));
                let Some(text) = text else {
                    return div().into_any_element();
                };
                let failed = tile.optimistic.as_ref().is_some_and(|send| {
                    matches!(
                        send.phase,
                        hermes_desktop_gpui::optimistic_send::Phase::Failed { .. }
                    )
                });
                column()
                    .w_full()
                    .items_end()
                    .relative()
                    .children(probe::region(
                        &self.probe,
                        if failed {
                            "composer-send-failed"
                        } else {
                            "composer-send-pending"
                        },
                        None,
                    ))
                    .child(
                        render_message(
                            &Message::plain("user", text),
                            None,
                            palette,
                            None,
                            None,
                            tile.running,
                            None,
                            Default::default(),
                        )
                        .w_full(),
                    )
                    .child(
                        row()
                            .gap(px(6.))
                            .px(px(12.))
                            .text_size(crate::theme::scaled(11.))
                            .when(!failed, |cue| {
                                cue.absolute().right(px(12.)).bottom(px(-14.))
                            })
                            .child(
                                muted(if failed { "Send failed" } else { "Sending…" }, palette)
                                    .text_size(crate::theme::scaled(11.)),
                            )
                            .when_some(
                                tile.optimistic
                                    .as_ref()
                                    .filter(|send| !send.attachment_names.is_empty()),
                                |cue, send| {
                                    cue.child(
                                        muted(send.attachment_names.join(" · "), palette)
                                            .text_size(crate::theme::scaled(11.))
                                            .max_w(px(180.))
                                            .truncate(),
                                    )
                                },
                            )
                            .when(failed, |actions| {
                                actions
                                    .child(
                                        button("retry-send", "Retry", palette)
                                            .relative()
                                            .children(probe::region(
                                                &self.probe,
                                                "composer-send-retry",
                                                None,
                                            ))
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                app.retry_optimistic_send(key, cx)
                                            })),
                                    )
                                    .child(
                                        button("edit-send", "Edit", palette)
                                            .relative()
                                            .children(probe::region(
                                                &self.probe,
                                                "composer-send-edit",
                                                None,
                                            ))
                                            .on_click(cx.listener(move |app, _, window, cx| {
                                                app.edit_optimistic_send(key, window, cx)
                                            })),
                                    )
                            }),
                    )
                    .when(failed, |bubble| {
                        bubble.children(tile.notice.clone().map(|notice| {
                            muted(notice, palette)
                                .text_size(crate::theme::scaled(11.))
                                .max_w(px(420.))
                                .px(px(12.))
                        }))
                    })
            }

            crate::workspace::ThreadItem::Stream => {
                let visible = tile.revealed_stream().to_owned();
                let fade = tile.running || !tile.reveal.done(&tile.stream);
                // A reference still arriving would paint its raw id, then jump to a title.
                let visible = if fade {
                    hermes_desktop_gpui::session_ref::settled_prefix(&visible)
                } else {
                    &visible
                };
                let blocks = crate::markdown::parse_live(visible, !fade);
                // A board pasted mid-stream mounts as soon as its tag line ends.
                let native = blocks
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, block)| {
                        let crate::markdown::MdBlock::NativeDirective { name, resource, .. } =
                            block
                        else {
                            return None;
                        };
                        self.native_directive(
                            name,
                            resource,
                            tile.stored.clone(),
                            palette,
                            probe,
                            cx,
                        )
                        .map(|board| {
                            let region = probe.map(|p| p.region("stream-plugin-block", None));
                            (ix, board.children(region))
                        })
                    })
                    .collect();
                render_stream_message(
                    &blocks,
                    fade,
                    palette,
                    probe,
                    self.highlighting.as_ref().map(|model| (model, &**cx)),
                    Some((&tile.selection, tile.messages.len(), &**cx)),
                    native,
                )
            }
            crate::workspace::ThreadItem::Outbox(index) => {
                use hermes_desktop_gpui::drafts::OutboxDelivery;
                let Some(entry) = tile.outbox.get(index) else {
                    return div().into_any_element();
                };
                let status = match entry.delivery {
                    OutboxDelivery::Queued => "Waiting for connection",
                    OutboxDelivery::Sending => "Sending…",
                    OutboxDelivery::Sent => "Sent",
                    OutboxDelivery::Failed { .. } => "Delivery unconfirmed",
                };
                column()
                    .items_end()
                    .child(render_message(
                        &Message::plain("user", entry.text.clone()),
                        None,
                        palette,
                        None,
                        None,
                        false,
                        None,
                        Default::default(),
                    ))
                    .child(
                        row()
                            .gap(px(4.))
                            .child(muted(status, palette))
                            .when(
                                index == 0
                                    && matches!(entry.delivery, OutboxDelivery::Failed { .. })
                                    && self.boot == Boot::Ready,
                                |actions| {
                                    actions.child(
                                        button(("outbox-retry", index), "Retry", palette).on_click(
                                            cx.listener(move |app, _, _, cx| {
                                                app.drain_outbox(key, true, cx)
                                            }),
                                        ),
                                    )
                                },
                            )
                            .when(entry.delivery != OutboxDelivery::Sending, |actions| {
                                actions
                                    .child(
                                        button(("outbox-edit", index), "Edit", palette).on_click(
                                            cx.listener(move |app, _, window, cx| {
                                                app.edit_outbox(key, index, window, cx)
                                            }),
                                        ),
                                    )
                                    .child(
                                        button(("outbox-cancel", index), "Cancel", palette)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                app.cancel_outbox(key, index, cx)
                                            })),
                                    )
                            }),
                    )
            }
            crate::workspace::ThreadItem::Working => {
                // Once the turn has thinking or tool use, its rows say it; in the project view the
                // activity pill does.
                if !tile.interrupting
                    && (hermes_desktop_gpui::praxis::has_current(&tile.messages)
                        || self.in_project_view(tile.key))
                {
                    return div().into_any_element();
                }
                let label = muted(
                    if tile.interrupting {
                        "Waiting for the turn to stop".into()
                    } else {
                        tile.tool
                            .as_ref()
                            .map(|tool| format!("Working on {tool}…"))
                            .unwrap_or_else(|| "Working…".into())
                    },
                    palette,
                )
                .text_color(if tile.interrupting {
                    palette.muted
                } else {
                    palette.brand_ink
                });
                // A pending turn has no new pixels until the next event.
                div().child(label)
            }
        };
        self.thread_row(inner.into_any_element())
    }

    /// A step line's frame: the chat column, without the turn gap, so a run's
    /// lines stack as one quiet block.
    fn thread_row_tight(&self, inner: AnyElement) -> AnyElement {
        row()
            .w_full()
            .justify_center()
            .items_start()
            .px(px(if self.classic { 4. } else { 16. }))
            .pb(px(2.))
            .child(
                column()
                    .min_w_0()
                    .flex_1()
                    .px(px(if self.classic { 19. } else { CONTENT_PAD }))
                    .child(inner),
            )
            .into_any_element()
    }

    /// A transcript row uses the pane width with its usual text gutters.
    fn thread_row(&self, inner: AnyElement) -> AnyElement {
        row()
            .w_full()
            .justify_center()
            .items_start()
            .px(px(if self.classic { 4. } else { 16. }))
            .pb(px(if self.classic { 12. } else { landing::TURN_GAP }))
            .child(
                column()
                    .min_w_0()
                    .flex_1()
                    .px(px(if self.classic { 19. } else { CONTENT_PAD }))
                    .child(inner),
            )
            .into_any_element()
    }

    fn thread_view(&self, tile: &Tile, cx: &mut Context<Self>) -> Entity<ThreadView> {
        tile.thread
            .get_or_init(|| {
                let workspace = cx.entity();
                let selection = tile.selection.clone();
                let list = tile.list.clone();
                cx.new(|cx| {
                    cx.observe(&selection, |_: &mut ThreadView, _, cx| cx.notify())
                        .detach();
                    let thread = cx.entity().downgrade();
                    list.set_scroll_handler(move |_, _, cx| {
                        let _ = thread.update(cx, |this, cx| {
                            this.return_started = None;
                            cx.notify();
                        });
                    });
                    cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
                    ThreadView {
                        workspace,
                        key: tile.key,
                        return_started: None,
                        unseen: false,
                        last_content: (0, 0),
                    }
                })
            })
            .clone()
    }

    fn conversation(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        let compact = self.composer_compact(tile, cx);
        let (fade, floor) = if self.classic {
            (0., 8.)
        } else {
            landing::conversation_dock_insets(compact, self.tight_composer)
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
                            .child(if self.classic {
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
            "boot={:?} sid={} msgs={} attached={} tabs={} overlay={} sidebar={} right={} draft={} rows={} stream={}",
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
            self.right_sidebar.prefs.open,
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
            Overlay::TilingMenu => "tiling-menu",
            Overlay::ModelPicker => "model-picker",
            Overlay::Approval | Overlay::FooterApproval => "approval",
            Overlay::Reasoning => "reasoning",
        }), "session": tile.stored, "draft": editor.text, "compact": !editor.expanded && editor.text.is_empty(),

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
            "portalIcons": self.portal_icons, "landingModel": self.landing_model,
            "sessionModel": tile.session.as_ref().and_then(|session| session.info.model.as_deref()),
            "approvalMode": self.chrome.approval, "effort": self.shown_effort(tile),
            "running": tile.running, "interrupting": tile.interrupting,
            "messages": tile.messages.iter().map(|msg| [msg.role.clone(), msg.text()]).collect::<Vec<_>>(),
            "transcriptItems": tile.list.item_count(),
            "stream": tile.stream, "layout": self.layout.label(), "flipped": self.flipped, "fullscreen": self.fullscreen,
            "tabs": self.tabs.len(), "workspaceNames": self.workspaces.iter().map(|saved| &saved.name).collect::<Vec<_>>(), "dark": dark, "portal": !self.classic, "pageLoaded": match self.current_overlay() {
                Some(Overlay::Page(Page::Machines)) => true,
                Some(Overlay::Page(Page::Library)) => matches!(self.page_data.0.get(&Page::Library), Some(Ok(content)) if content.warning.is_none()),
                Some(Overlay::Page(Page::Routines)) => self.routines_loaded(),
                Some(Overlay::Page(_)) => self.management.loaded,
                _ => false,
            }, "bootDetails": self.boot_recovery.expanded.then(|| self.banner.as_deref()).flatten()});
        let composer = json!({
            "composerRecording": tile.recorder.is_some() && !tile.transcribing,
            "composerTranscribing": tile.transcribing,
            "composerModel": tile.composer_route().0,
            "composerAttachments": tile.images.iter().map(|image| json!({"id": image.id, "tile": tile.key, "name": image.name, "thumbnail": image.preview.is_some(), "duration_s": image.duration_s, "uploading": image.uploading, "error": image.error.is_some(), "ready": image.staged.is_some() || image.reference.is_some()})).collect::<Vec<_>>(),
            "draftSelectionBytes": [selection.start, selection.end], "windowActive": window.is_window_active(),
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
        state["files"] = self.file_observation();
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
        state["paletteFocused"] = self.palette_input.read(cx).focus.is_focused(window).into();
        state["paletteIndex"] = json!(self.palette_cursor.1);
        state["acceptedSends"] = json!(tile.send_count);
        state["sendAgeMs"] = json!(
            tile.send_accepted
                .filter(|at| at.elapsed().as_millis() < 260)
                .map(|at| at.elapsed().as_millis())
        );
        state["settingsTab"] = self.settings_tab.into();
        state["catalogCached"] = matches!(self.models.catalog, Some(Ok(_))).into();
        state["effort"] = serde_json::to_value(self.shown_effort(tile)).unwrap_or_default();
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
        state["evidence"] = self.evidence_observation(cx);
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
            "thralls": self.thrall_count(tile),
            "thrallTree": tile.live_activity.thrall_tree().into_iter()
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
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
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
            // Routines sits beside the pushed sidebar on the workspace's own canvas; in glass
            // that canvas is clear, so it takes the raised surface like every other page.
            .bg(if page == Page::Routines {
                palette.cover(palette.canvas)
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
                        .mr(px(7.))
                        .mb(px(41.))
                        .child(self.management_page(page, palette, cx)),
                )
            })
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
                    _ => 520.,
                }))
                .max_w_full()
                .max_h(relative(0.86))
                .when(mode == Overlay::NativePlugin, |card| {
                    card.h(px(f32::from(size.height) * 0.86))
                })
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
                                            "",
                                            palette.ink.opacity(0.6),
                                            16.,
                                            true,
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
                .when(mode == Overlay::Palette, |card| {
                    card.child(search_strip(self.palette_input.clone(), palette))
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
                .when(mode != Overlay::Appearance, |card| {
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
                                list.max_h(px(360.))
                                    .px(px(6.))
                                    .pt(px(2.))
                                    .pb(px(6.))
                                    .track_scroll(&self.palette_scroll)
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
                                | Overlay::Page(_) => Vec::new(),
                            }),
                    )
                })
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
        if self.inbox_loading {
            items.push(muted("Loading notifications…", palette).into_any_element());
        }
        if let Some(reason) = &self.inbox_error {
            items.push(muted(reason.clone(), palette).into_any_element());
            items.push(
                button("refresh-tray", "Retry", palette)
                    .on_click(cx.listener(|app, _, _, cx| app.refresh_inbox(cx)))
                    .into_any_element(),
            );
        } else if self.inbox.is_empty() && !self.inbox_loading && items.is_empty() {
            items.push(muted("No notifications", palette).into_any_element());
        }
        for item in &self.inbox {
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
    let (value, language) = match block {
        Block::Paragraph(value) => (value, None),
        Block::Code { text, language } => (text, Some(language)),
    };
    let request = highlighting
        .zip(language)
        .and_then(|((model, cx), language)| {
            HighlightRequest::bounded(value, language, palette.dark).map(|key| (model, cx, key))
        });
    let paint = request
        .as_ref()
        .and_then(|(model, cx, key)| model.read(*cx).paint(key));
    let code = language.is_some() && !matches!(paint.as_deref(), Some(CodePaint::Prose));
    let target = if language.is_some() {
        Some("code")
    } else if probe.is_some_and(|probe| probe.reply_target(value)) {
        Some("reply")
    } else {
        None
    };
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
        .when(language.is_some(), |body| {
            body.child(
                row()
                    .w_full()
                    .h(px(24.))
                    .mb(px(8.))
                    .pr(px(30.))
                    .text_size(crate::theme::scaled(11.))
                    .text_color(palette.muted)
                    .child({
                        let label = language
                            .filter(|l| !l.is_empty())
                            .unwrap_or("Code")
                            .to_owned();
                        if let Some(binding) = selection.clone() {
                            // The snippet's own row in Artifacts (its id is its content).
                            let id = hermes_desktop_gpui::right_sidebar::code_id(
                                language.filter(|l| !l.is_empty()).unwrap_or("text"),
                                value,
                            );
                            button(("code-artifacts", binding.key.1), label, palette)
                                .h(px(24.))
                                .px(px(4.))
                                .text_size(crate::theme::scaled(11.))
                                .tooltip(crate::shell_widgets::tooltip(
                                    "View in Artifacts",
                                    palette,
                                ))
                                .children(probe.map(|p| {
                                    p.region(
                                        format!(
                                            "code-artifacts/{}-{}",
                                            binding.key.0, binding.key.1
                                        ),
                                        None,
                                    )
                                }))
                                .on_click(move |_, _, cx| {
                                    binding.state.update(cx, |_, cx| {
                                        cx.emit(crate::transcript_selection::OpenArtifacts(Some(
                                            id.clone(),
                                        )))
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
        })
        .child(transcript_text::TranscriptText {
            value: value.into(),
            selection: selection.clone(),
            links: Vec::new(),
            code,
            highlighting: request.map(|(model, _, key)| (model.clone(), key)),
            paint,
            observe: probe.cloned().zip(target.map(str::to_owned)),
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
    fade_tail: bool,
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
    let fade_for = |text: &str| {
        if fade_tail {
            crate::reveal::Reveal::tail_fade(text)
        } else {
            (0, Vec::new())
        }
    };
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
                .with_fallback(move || {
                    muted("Image unavailable · open in Artifacts", palette).into_any_element()
                });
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
                                    None => cx.emit(crate::transcript_selection::OpenArtifacts(
                                        Some(link.to_string()),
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
                fade_tail,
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
    fade: bool,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    selection: Option<(&Entity<crate::transcript_selection::Selection>, usize, &App)>,
    mut native: std::collections::BTreeMap<usize, Div>,
) -> Div {
    if blocks.is_empty() {
        return div();
    }
    let last_text = fade
        .then(|| {
            blocks
                .iter()
                .rposition(|block| !matches!(block, crate::markdown::MdBlock::Rule))
        })
        .flatten();
    column()
        .w_full()
        .gap(px(10.))
        .children(blocks.iter().enumerate().map(|(ix, block)| {
            native.remove(&ix).unwrap_or_else(|| {
                render_md_block(
                    block,
                    palette,
                    probe,
                    highlighting,
                    last_text == Some(ix),
                    text_binding(selection, ix, palette),
                )
            })
        }))
}

pub(crate) fn render_message(
    message: &Message,
    cached_blocks: Option<&[crate::markdown::MdBlock]>,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    running: bool,
    selection: Option<(&Entity<crate::transcript_selection::Selection>, usize, &App)>,
    mut native: std::collections::BTreeMap<usize, Div>,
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
                    owned = crate::markdown::parse(&text);
                    &owned
                }
            };
            if blocks.is_empty() {
                return div();
            }
            let reactions = reaction_chips(message, palette, probe);
            let bubble = row()
                .justify_end()
                .pt(px(if running || palette.classic {
                    1.
                } else {
                    landing::PROMPT_CLEARANCE
                }))
                // Room below every user bubble for a reaction to hang into: one that arrives
                // live (a 👍 on a follow-up mid-turn) never moves the transcript.
                .pb(px(landing::PROMPT_CLEARANCE))
                .child(
                    column()
                        .min_w_0()
                        .max_w_full()
                        .when(palette.classic, |bubble| {
                            bubble
                                .w_full()
                                .max_w_full()
                                .border_1()
                                .border_color(palette.line)
                        })
                        .px(px(10.))
                        .py(px(6.))
                        .gap(px(10.))
                        .relative()
                        .child(transcript_edge::surface(
                            palette.bubble,
                            gpui::transparent_black(),
                            6.,
                        ))
                        .rounded(px(6.))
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
                                false,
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
            let body = column()
                .w_full()
                .gap(px(10.))
                .children(blocks.iter().enumerate().map(|(ix, block)| {
                    native.remove(&ix).unwrap_or_else(|| {
                        render_md_block(
                            block,
                            palette,
                            probe,
                            highlighting,
                            false,
                            text_binding(selection, ix, palette),
                        )
                    })
                }));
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
                            .h(px(26.))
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
        self.sync_right_sidebar(cx);
        self.sync_decisions(cx);
        self.sync_context_use(cx);
        self.probe_screen(cx);
        // A status line set directly (`banner = Some(..)`) still reaches the tray.
        self.errors
            .observe(self.banner.as_deref(), std::time::Instant::now());
        self.sync_window_background(window);
        self.sync_text_size(window);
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
        let now = std::time::Instant::now();
        let animate_docks = !self.classic && !crate::shell_widgets::reduced_motion();
        let right_moving = self
            .right_sidebar
            .advance(now, animate_docks && self.right_sidebar.drag.is_none());
        let plugin_moving = self.advance_native_pane(now, animate_docks);
        self.stage_height = px(self.shell_geometry(size).stage_height);
        self.shell.sidebar_docked = self.sidebar_docked(width);
        self.tight_composer = width < px(COMPACT) || size.height <= px(480.);
        self.landing_focus = self.tile().draft.read(cx).focus.is_focused(window);
        DockMotion {
            now,
            right: right_moving,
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
        if docks.right || docks.plugin || panes_moving {
            window.request_animation_frame();
        }
        serde_json::json!({
            "panes": panes_moving, "rightbar": docks.right, "plugin": docks.plugin,
        })
    }

    /// Move keyboard focus where the last action asked for it: the composer, the notifications bell or the new-chat button.
    fn run_focus_requests(&mut self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) {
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
        let notifications = std::mem::take(&mut self.chrome.focus_notifications);
        let new_chat = std::mem::take(&mut self.chrome.focus_new_chat);
        if self.current_overlay().is_none() && (notifications || new_chat) {
            let focus = if notifications && (width >= px(COMPACT) || self.sidebar_sheet_open()) {
                self.notifications_focus.clone()
            } else if !notifications && (self.sidebar_docked(width) || self.sidebar_sheet_open()) {
                self.new_chat_focus.clone()
            } else {
                self.tile().draft.read(cx).focus.clone()
            };
            window.on_next_frame(move |window, _| focus.focus(window));
            window.request_animation_frame();
        }
    }

    /// Flip between landscape and portrait tiling when the window's shape calls for it.
    fn follow_orientation(&mut self, shell: &landing::ShellGeometry) {
        self.portrait = self.tiling_preferences.follow_orientation
            && tiling::portrait(
                self.portrait,
                Area {
                    width: shell.stage_width,
                    height: shell.stage_height + landing::CHAT_BAR_HEIGHT,
                },
            );
    }

    /// The composer's placeholder, compact landing and tint on every tile, and the tint of each open editor field.
    fn style_editors(&self, palette: Palette, cx: &mut Context<Self>) {
        let draft_hint: SharedString = if self.boot == Boot::Reconnecting {
            "Reconnecting…".into()
        } else {
            format!(
                "Ask {}",
                self.agent_name
                    .as_ref()
                    .map(SharedString::as_ref)
                    .unwrap_or("Hermes")
            )
            .into()
        };
        for tile in &self.tabs {
            tint_editor(&tile.draft, palette, cx);
            tint_editor(&tile.clarify, palette, cx);
            let compact = self.composer_compact(tile, cx);
            let hint = if self.is_manager_tile(tile.key) && self.boot != Boot::Reconnecting {
                SharedString::from(crate::workspace::MANAGER_HINT)
            } else {
                draft_hint.clone()
            };
            if tile.draft.read(cx).placeholder != hint
                || tile.draft.read(cx).compact_landing != compact
            {
                tile.draft.update(cx, |editor, cx| {
                    editor.placeholder = hint;
                    editor.compact_landing = compact;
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
            tint_editor(&self.palette_input.clone(), palette, cx);
            if let Some(probe) = &self.probe {
                self.palette_input.update(cx, |editor, cx| {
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
            .on_action(cx.listener(|a, _: &RightSidebar, _, cx| a.toggle_right_sidebar(cx)))
            .on_action(cx.listener(|a, _: &PaletteOpen, w, cx| a.show(Overlay::Palette, w, cx)))
            .on_action(cx.listener(|a, _: &HistoryOpen, w, cx| a.show(Overlay::History, w, cx)))
            .on_action(cx.listener(|a, _: &ScreenToggle, w, cx| a.toggle_screen(w, cx)))
            .on_action(cx.listener(|a, _: &SearchChats, w, cx| {
                // The sidebar's field: shown first if the sidebar was hidden.
                if !a.sidebar && !a.sidebar_sheet_open() {
                    a.toggle_sidebar(w, cx);
                }
                a.sidebar_search.read(cx).focus.focus(w);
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
                if a.sidebar_searching() && a.sidebar_search.read(cx).focus.is_focused(w) {
                    a.clear_sidebar_search(w, cx);
                    return;
                }
                // Escape closes the screen view (a held lease stays held).
                if a.screen.open && a.current_overlay().is_none() {
                    a.close_screen(w, cx);
                    return;
                }
                if a.close_image_viewer(w, cx)
                    || a.cancel_routine_input(w, cx)
                    || (a.current_overlay().is_none() && a.close_composer_menu(w, cx))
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
                if a.current_overlay().is_none() && a.boot == Boot::Ready {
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
                    if !a.palette_input.read(cx).is_composing() {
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
                app.finish_right_sidebar_drag();
                if app.sash.take().is_some() | app.master_drag.take().is_some() {
                    app.schedule_save(cx);
                    cx.notify();
                }
                app.board_cancel_drag(cx);
            } else {
                app.board_pointer(event.position, cx);
            }
            app.drag_effort(event.position.x, cx);
            app.drag_sidebar(event.position.x, cx);
            app.drag_right_sidebar(event.position.x, cx);
            if let Some((axis, start, ratio, dimension)) = app.master_drag {
                let position = match axis {
                    tiling::Axis::Row => event.position.x,
                    tiling::Axis::Column => event.position.y,
                };
                app.master_ratio =
                    (ratio + f32::from(position - start) / dimension).clamp(0.15, 0.85);
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|app, _, window, cx| {
                app.finish_right_sidebar_drag();
                if app.sash.take().is_some() | app.master_drag.take().is_some() {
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
        if let Some(page) = self.visible_page() {
            let shell = self.shell_geometry(size);
            let sidebar = if page == Page::Routines {
                self.pushed_sidebar_width()
            } else {
                0.
            };
            root.child(
                self.page_overlay(page, palette, cx)
                    .left(px(shell.rail + sidebar)),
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
                        bar.children(self.approval_chip(true, palette, cx))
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
        .children(self.file_layer(palette, cx))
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
                                row()
                                    .id(item.label())
                                    .relative()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .hover(move |r| r.bg(palette.hover))
                                    .children(probe::region(&self.probe, item.label(), None))
                                    .child(div().w(px(14.)).when(
                                        self.ui_settings.shows(item),
                                        |mark| {
                                            mark.child(crate::icons::icon(
                                                "check",
                                                palette.ink,
                                                14.,
                                            ))
                                        },
                                    ))
                                    .child(item.label())
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.ui_settings.toggle(item);
                                        app.save_ui_settings(cx);
                                        cx.notify();
                                    }))
                            }))
                            // Optional and off by default: this chat's context window.
                            .child(
                                row()
                                    .id("status-context-use")
                                    .relative()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .hover(move |r| r.bg(palette.hover))
                                    .children(probe::region(&self.probe, "Context use", None))
                                    .child(div().w(px(14.)).when(
                                        self.ui_settings.context_meter,
                                        |mark| {
                                            mark.child(crate::icons::icon(
                                                "check",
                                                palette.ink,
                                                14.,
                                            ))
                                        },
                                    ))
                                    .child("Context use")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.ui_settings.context_meter =
                                            !app.ui_settings.context_meter;
                                        if !app.ui_settings.context_meter {
                                            app.context_use.open = false;
                                        }
                                        app.save_ui_settings(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
        })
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

/// What the docks did this frame: the instant they advanced to, and whether each is still sliding.
struct DockMotion {
    now: std::time::Instant,
    right: bool,
    plugin: bool,
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_stats::Frame::begin();
        self.begin_frame(window, cx);
        self.sync_routine_window(window, cx);
        let palette = self.palette_for(window.appearance());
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
        self.run_focus_requests(width, window, cx);
        let shell = self.shell_geometry(size);
        self.follow_orientation(&shell);
        let motion = self.advance_motion(size, docks, window);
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
        // The image viewer sits above everything, outside the Workspace key context;
        // the probe publishes last so it sees the viewer's regions too.
        let viewer = self.image_viewer_layer(palette, window, cx);
        div()
            .size_full()
            .relative()
            .children(backdrop)
            .child(view)
            .children(viewer)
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

/// Cached transcript view for one tile; see [`Workspace::thread_column`].
pub(crate) struct ThreadView {
    workspace: Entity<Workspace>,
    key: u64,
    return_started: Option<std::time::Instant>,
    unseen: bool,
    last_content: (usize, usize),
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_stats::Frame::begin_named("thread");
        let key = self.key;
        let mut need_frame = false;
        let mut scroll_up = false;
        let mut palette = Palette::new(crate::workspace::Theme::Dark, window.appearance());
        let mut probe = None;
        let returning = self.return_started;
        let mut content = (0, 0);
        let element = self.workspace.clone().update(cx, |app, cx| {
            let mut deferred_resume = false;
            let element = match app.tabs.iter_mut().find(|tile| tile.key == key) {
                Some(tile) => {
                    if let Some(start) = returning {
                        let remaining = tile.list.max_offset_for_scrollbar().height
                            + tile.list.scroll_px_offset_for_scrollbar().y;
                        if start.elapsed().as_millis() >= 180 || remaining < px(1.) {
                            tile.scroll_to_bottom();
                        } else {
                            tile.list.scroll_by(remaining * 0.38);
                        }
                    }
                    scroll_up = tile.is_scrolled_up();
                    content = (tile.messages.len(), tile.stream.len());
                    need_frame = tile.advance_reveal(std::time::Instant::now());
                    deferred_resume = tile.take_deferred_resume();
                    tile.sync_list_tail();
                    let list_state = tile.list.clone();
                    let pane_focus = tile.pane_focus.clone();
                    palette = app.palette_for(window.appearance());
                    probe = app.probe.clone();
                    app.thread_column(key, list_state, pane_focus, window, cx)
                        .size_full()
                        .into_any_element()
                }
                None => div().into_any_element(),
            };
            if deferred_resume {
                app.resume(key, cx);
            }
            element
        });
        if scroll_up && content != self.last_content && self.last_content != (0, 0) {
            self.unseen = true;
        }
        if !scroll_up {
            self.unseen = false;
            self.return_started = None;
        }
        self.last_content = content;
        if need_frame || self.return_started.is_some() {
            window.request_animation_frame();
        }
        div()
            .relative()
            .size_full()
            .child(element)
            .when(scroll_up, |thread| {
                thread.child(
                    div().absolute().bottom(px(12.)).left(relative(0.5)).child(
                        div()
                            .id("transcript-bottom")
                            .relative()
                            .size(px(32.))
                            .rounded_full()
                            .border_1()
                            .border_color(palette.line)
                            .bg(palette.elevated)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(crate::theme::scaled(18.))
                            .text_color(palette.ink)
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.hover))
                            .tooltip(crate::shell_widgets::tooltip("Scroll to bottom", palette))
                            .children(probe.as_ref().map(|p| p.region("transcript-bottom", None)))
                            .child(crate::icons::icon("arrow-down", palette.ink, 16.))
                            .when(self.unseen, |button| {
                                button.child(
                                    div()
                                        .absolute()
                                        .right(px(2.))
                                        .top(px(2.))
                                        .size(px(5.))
                                        .rounded_full()
                                        .bg(palette.brand_ink),
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.return_started = Some(std::time::Instant::now());
                                cx.notify();
                            })),
                    ),
                )
            })
    }
}
