use hermes_desktop_gpui::workspace_lifecycle::OverlayAction;
#[path = "palette_ui.rs"]
mod palette_ui;
#[path = "sidebar_ui.rs"]
mod sidebar_ui;

use crate::discovery;
use crate::{
    editor::Editor,
    theme::*,
    workspace::{Boot, Overlay, Theme, Workspace},
};
use crate::{
    pages::Page,
    probe::{self, Control},
    transcript_text,
    workspace::Tile,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::landing::{self, Place};
use hermes_desktop_gpui::tiling::{self, Area, Layout};
use hermes_desktop_gpui::transcript::{self, Block, CodePaint, HighlightRequest};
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
        Sidebar,
        PaletteOpen,
        HistoryOpen,
        AppearanceOpen,
        Notifications,
        Cancel,
        Compose,
        Expand,
        Send,
        Back,
        Forward,
        NextTab,
        PreviousTab,
        NextFocus,
        PreviousFocus,
        Quit
    ]
);

pub fn bind(cx: &mut App, primary: &str) {
    cx.bind_keys([
        KeyBinding::new("ctrl-alt-enter", NewTile, Some("Workspace")),
        KeyBinding::new("ctrl-alt-w", CloseChat, Some("Workspace")),
        KeyBinding::new("ctrl-alt-space", CycleLayout, Some("Workspace")),
        KeyBinding::new("ctrl-alt-/", FlipLayout, Some("Workspace")),
        KeyBinding::new("ctrl-alt-f", FullscreenTile, Some("Workspace")),
        KeyBinding::new("ctrl-alt-o", WorkspacePicker, Some("Workspace")),
        KeyBinding::new("ctrl-alt-s", SaveWorkspace, Some("Workspace")),
        KeyBinding::new(&format!("{primary}-n"), NewChat, Some("Workspace")),
        KeyBinding::new(&format!("{primary}-w"), CloseChat, Some("Workspace")),
        KeyBinding::new(&format!("{primary}-b"), Sidebar, Some("Workspace")),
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

pub(crate) fn column() -> Div {
    div().flex().flex_col()
}
pub(crate) fn row() -> Div {
    div().flex().items_center()
}

fn heading(label: impl Into<SharedString>, size: f32) -> Div {
    div()
        .font_family("Oswald")
        .font_weight(FontWeight::LIGHT)
        .text_size(px(size))
        .child(label.into())
}

pub(crate) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: Palette,
) -> Stateful<Div> {
    row()
        .id(id)
        .tab_index(0)
        .h(px(30.))
        .px(px(9.))
        .rounded(px(3.))
        .text_size(px(14.))
        .cursor_pointer()
        // GPUI accepts one hover refinement per element. Callers can set its base style.
        .hover(move |style| style.bg(palette.hover))
        .focus(move |style| style.bg(palette.selected).border_color(palette.brand_ink))
        .border_1()
        .border_color(gpui::transparent_black())
        .child(label.into())
}

/// DESIGN.md: an agent's chats are 40px rows.
pub(crate) const SESSION_ROW_HEIGHT: f32 = 40.;

/// A one-line list title that yields width to its row's fixed decorations.
/// Sidebar group for a chat. Age-based so it needs no time-zone data.
fn session_group(session: &SessionRow, now: f64) -> &'static str {
    if session.pinned == Some(true) {
        return "Pinned";
    }
    match session.last_active_at.map(|at| (now - at) / 86_400.) {
        Some(days) if days < 1. => "Today",
        Some(days) if days < 2. => "Yesterday",
        Some(days) if days < 7. => "Last 7 days",
        Some(_) => "Older",
        None => "Recent",
    }
}

pub(crate) fn row_title(title: impl Into<SharedString>) -> Div {
    // GPUI's nowrap measurement can reuse the unconstrained text layout after
    // the flex row gets its final width. A one-line clamp measures at that width.
    div()
        .flex_1()
        .min_w_0()
        .line_clamp(1)
        .text_ellipsis()
        .child(title.into())
}

pub(crate) fn muted(text: impl Into<SharedString>, palette: Palette) -> Div {
    div()
        .text_color(palette.muted)
        .text_size(px(13.))
        .child(text.into())
}

fn tint_editor(entity: &Entity<Editor>, palette: Palette, cx: &mut Context<Workspace>) {
    if entity.read(cx).accent != palette.brand_ink || entity.read(cx).muted != palette.muted {
        entity.update(cx, |editor, cx| {
            editor.accent = palette.brand_ink;
            editor.muted = palette.muted;
            cx.notify();
        });
    }
}

impl Workspace {
    fn sidebar_docked(&self, width: Pixels) -> bool {
        self.sidebar && width >= px(WIDE)
    }

    pub(super) fn shell_geometry(&self, size: Size<Pixels>) -> landing::ShellGeometry {
        let sidebar = if self.sidebar_docked(size.width) {
            self.sidebar_width
        } else {
            0.
        };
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
        shell
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.viewport_size().width >= px(WIDE) {
            self.sidebar = !self.sidebar;
        } else {
            self.transition_overlay(OverlayAction::ToggleSidebarSheet);
        }
        cx.notify();
    }

    fn cycle_tab(&mut self, direction: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_overlay().is_some() {
            return;
        }
        let index = self
            .tabs
            .iter()
            .position(|tile| tile.key == self.active)
            .unwrap_or(0);
        let next = (index as isize + direction).rem_euclid(self.tabs.len() as isize) as usize;
        self.select(self.tabs[next].key, window, cx);
    }

    fn workspace(&self, palette: Palette, size: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let width = size.width;
        let docked = self.sidebar_docked(width);
        let shell = self.shell_geometry(size);
        let sheet_panel = px(SIDEBAR).min(width - px(RAIL + 56.));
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
                    .when(docked, |frame| {
                        frame.child(self.sidebar(palette, px(self.sidebar_width), cx))
                    })
                    .child(self.stage(palette, size, cx))
                    .children(self.native_pane(palette, cx))
                    .when(docked, |frame| frame.child(self.sidebar_sash(size, cx)))
                    .when(self.sidebar_sheet_open() && !docked, |frame| {
                        frame
                            .child(
                                div()
                                    .id("sidebar-scrim")
                                    .absolute()
                                    .inset_0()
                                    .occlude()
                                    .bg(gpui::black().opacity(0.45))
                                    .on_click(
                                        cx.listener(|app, _, window, cx| app.dismiss(window, cx)),
                                    ),
                            )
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
                                    .child(self.sidebar(palette, sheet_panel, cx).h_full()),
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
            .bg(palette.elevated)
            .hover(move |view| view.bg(palette.hover))
            .cursor_pointer()
            .child(
                svg()
                    .path("status-toggle.svg")
                    .size(px(13.))
                    .text_color(palette.ink),
            )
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
            (Page::Agents, "rail-robot", "♙", Some(Place::Agents)),
            (
                Page::Connections,
                "circle-square",
                "⌁",
                Some(Place::Connections),
            ),
            (Page::Capabilities, "plug", "▦", None),
            (Page::Library, "file", "▤", None),
            (Page::Routines, "clock", "◷", Some(Place::Routines)),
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
                    "▤",
                    !welcome && self.current_overlay().is_none() && !self.tile().is_updates(),
                    self.welcome_rail_spot(Place::Chats),
                )
                .children(probe::region(&self.probe, "rail-chat", None))
                .on_click(cx.listener(|app, _, window, cx| {
                    if app.tile().is_updates() {
                        if let Some(key) = app
                            .tabs
                            .iter()
                            .find(|tile| !tile.is_updates())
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
                            key.plugin == plugin && self.current_overlay() == Some(Overlay::NativePlugin)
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
                                "▦",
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
                    "↓",
                    self.current_overlay() == Some(Overlay::Updates),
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
                            .text_size(px(9.))
                            .children(probe::region(&self.probe, "updateBadge", None))
                            .child(self.update_count().to_string()),
                    )
                })
                .on_click(cx.listener(|app, _, window, cx| app.show(Overlay::Updates, window, cx))),
            )
            .child(div().flex_1())
            .child(
                icon_button(
                    "rail-tray",
                    "bell",
                    "🔔︎",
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
                icon_button("rail-status", "status-toggle", "▥", false, false)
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
                    "⚙",
                    self.current_overlay() == Some(Overlay::Appearance),
                    false,
                )
                .children(probe::region(&self.probe, "rail-settings", None))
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
        if !history {
            rows.extend(
                self.parked_drafts
                    .iter()
                    .rev()
                    .filter(|draft| {
                        draft
                            .stored
                            .as_ref()
                            .is_none_or(|id| !sessions.iter().any(|row| &row.session_id == id))
                    })
                    .map(|draft| {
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
                    }),
            );
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0., |elapsed| elapsed.as_secs_f64());
        // Pinned chats first, then by how recently they were active.
        let mut ordered: Vec<_> = sessions.iter().collect();
        if !history {
            ordered.sort_by_key(|session| session.pinned != Some(true));
        }
        let mut group = "";
        for session in ordered {
            if !history {
                let label = session_group(session, now);
                if label != group {
                    group = label;
                    rows.push(
                        muted(label, palette)
                            .flex_none()
                            .h(px(28.))
                            .px(px(10.))
                            .pt(px(10.))
                            .text_size(px(12.))
                            .into_any_element(),
                    );
                }
            }
            let sid = session
                .resolved_id
                .clone()
                .unwrap_or_else(|| session.session_id.clone());
            let title = session.display_title();
            let selected = self.tile().stored.as_deref() == Some(sid.as_str());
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
            rows.push(
                button(SharedString::from(format!("stored:{sid}")), "", palette)
                    // A scroll column has a definite height, so shrinkable rows with
                    // overflow (min-height 0) collapsed once history outgrew it.
                    .h(px(SESSION_ROW_HEIGHT))
                    .w_full()
                    .flex_none()
                    .gap(px(8.))
                    .relative()
                    .children(probe::region(&self.probe, format!("stored:{sid}"), None))
                    .when(selected, |item| item.bg(palette.selected))
                    .child(row_title(title.clone()))
                    .children(self.native_session_control(
                        &sid,
                        state == ActivityState::Idle,
                        palette,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .size(px(5.))
                            .rounded_full()
                            .bg(crate::activity_ui::activity_color(state, palette)),
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.open_stored(sid.clone(), title.clone(), window, cx)
                    }))
                    .into_any_element(),
            );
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

    pub(crate) fn stage(
        &self,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        let tile = self.tile();
        let tiled = self.tabs.len() > 1;
        column()
            .relative()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .bg(
                if !self.classic
                    && self.archie.is_none()
                    && (self.boot == Boot::Welcome || tile.messages.is_empty())
                {
                    crate::theme::portal_paint(landing::stage_veil(palette.dark))
                } else {
                    palette.stage
                },
            )
            .when(!tiled || self.classic, |stage| {
                stage.child(self.band(palette, size.width, cx))
            })
            .when_some(self.banner.clone(), |stage, banner| {
                stage.child(
                    muted(banner, palette)
                        .px(px(CONTENT_PAD))
                        .py(px(6.))
                        .text_color(palette.error),
                )
            })
            .child(match (self.opened_chat, self.boot) {
                (true, Boot::Ready | Boot::Reconnecting | Boot::Offline) if tiled => {
                    self.tile_area(palette, size, cx).into_any_element()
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
        header: Option<(usize, f32, bool)>,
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
            .when(!has_thread && self.tabs.len() > 1, |body| {
                body.bg(palette.landing)
            })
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
            .when_some(header, |body, (index, _, _)| {
                body.children(probe::region(&self.probe, format!("tile{index}"), None))
            })
            .child(self.activity_bar(tile, palette, cx))
            .child(if has_thread {
                self.conversation(tile, palette, cx)
            } else {
                self.landing(tile, header.map(|(index, _, _)| index), palette, cx)
            })
            .when(self.activity_open == Some(key), |body| {
                body.child(self.activity_popover(tile, palette, cx))
            });
        column()
            .id(("chat-surface", key))
            .track_focus(&tile.pane_focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |app, _, _, cx| app.activate_tile(key, cx)))
            .when_some(header, |tile_view, (index, height, caption_edge)| {
                tile_view.child(
                    row()
                        .flex_none()
                        .h(px(height))
                        .relative()
                        .children(probe::region(
                            &self.probe,
                            format!("tileHeader{index}"),
                            None,
                        ))
                        .pl(px(8.))
                        .pr(px(4.))
                        .when(
                            !self.classic && self.tight_composer && index == 1,
                            |strip| strip.pl(px(46.)),
                        )
                        .bg(palette.panel)
                        .border_b_1()
                        .border_color(if key == self.active {
                            palette.brand_ink
                        } else {
                            palette.line
                        })
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(px(12.))
                                .child(tile.title.clone()),
                        )
                        .child(
                            button(("tile-header-close", key), "×", palette)
                                .h(px(24.))
                                .on_click(
                                    cx.listener(move |app, _, w, cx| app.close_tile(key, w, cx)),
                                ),
                        )
                        .when(caption_edge, |strip| {
                            strip.child(
                                div()
                                    .w(px(if cfg!(target_os = "macos") { 8. } else { 0. }))
                                    .flex_none(),
                            )
                        }),
                )
            })
            .when(!header_only, |view| view.child(body))
    }

    fn band(&self, palette: Palette, width: Pixels, cx: &mut Context<Self>) -> Div {
        let tile = self.tile();
        if self.classic {
            return self.classic_band(tile, palette, cx);
        }
        if self.tabs.len() == 1 && self.sidebar_docked(width) {
            let key = tile.key;
            return row()
                .h(px(landing::CHAT_BAR_HEIGHT))
                .flex_none()
                .pl(px(8.))
                .pr(px(4.))
                .border_b_1()
                .border_color(palette.line)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(px(8.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_ellipsis()
                        .child(tile.title.clone()),
                )
                .child(
                    button(("close", key as usize), "×", palette)
                        .size(px(24.))
                        .px(px(0.))
                        .justify_center()
                        .text_color(palette.ink.opacity(0.6))
                        .on_click(
                            cx.listener(move |app, _, window, cx| app.close_tile(key, window, cx)),
                        ),
                )
                .child(
                    div()
                        .w(px(if cfg!(target_os = "macos") { 8. } else { 0. }))
                        .flex_none(),
                );
        }
        row()
            .h(px(landing::CHAT_BAR_HEIGHT))
            .flex_none()
            .gap(px(4.))
            .px(px(12.))
            .when(width < px(COMPACT), |band| band.pl(px(46.)))
            .bg(palette.canvas)
            .child(
                button("sidebar", "☰", palette)
                    .on_click(cx.listener(|app, _, w, cx| app.toggle_sidebar(w, cx))),
            )
            .when(width >= px(COMPACT), |bar| {
                bar.child(
                    button("back", "‹", palette)
                        .when(self.route_back.is_empty(), |b| b.text_color(palette.muted))
                        .on_click(cx.listener(|app, _, w, cx| app.navigate(false, w, cx))),
                )
                .child(
                    button("forward", "›", palette)
                        .when(self.route_forward.is_empty(), |b| {
                            b.text_color(palette.muted)
                        })
                        .on_click(cx.listener(|app, _, w, cx| app.navigate(true, w, cx))),
                )
            })
            .child(
                row()
                    .id("tabs")
                    .min_w_0()
                    .flex_1()
                    .overflow_x_scroll()
                    .gap(px(4.))
                    .children(
                        self.tabs
                            .iter()
                            .filter(|tile| width >= px(COMPACT) || tile.key == self.active)
                            .map(|tile| {
                                let key = tile.key;
                                let active = key == self.active;
                                row()
                                    .id(("tile", key as usize))
                                    .flex_none()
                                    .max_w(px(228.))
                                    .rounded(px(3.))
                                    .when(active, |tab| {
                                        tab.bg(palette.selected)
                                            .border_b_1()
                                            .border_color(palette.brand)
                                    })
                                    .child(
                                        button(
                                            ("select", key as usize),
                                            tile.title.clone(),
                                            palette,
                                        )
                                        .max_w(px(196.))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .on_click(
                                            cx.listener(move |app, _, w, cx| {
                                                app.select(key, w, cx)
                                            }),
                                        ),
                                    )
                                    .when(active || self.tabs.len() > 1, |tab| {
                                        tab.child(
                                            button(("close", key as usize), "×", palette)
                                                .px(px(5.))
                                                .on_click(cx.listener(move |app, _, w, cx| {
                                                    app.close_tile(key, w, cx)
                                                })),
                                        )
                                    })
                            }),
                    ),
            )
            .when(self.tabs.len() > 1 && !self.sidebar_docked(width), |bar| {
                bar.children(
                    self.tiling_preferences
                        .layouts
                        .iter()
                        .copied()
                        .map(|layout| {
                            button(layout.label(), layout.label(), palette)
                                .relative()
                                .children(probe::region(
                                    &self.probe,
                                    format!("layout-{}", layout.label()),
                                    None,
                                ))
                                .when(layout == self.layout && self.fullscreen.is_none(), |b| {
                                    b.bg(palette.selected)
                                })
                                .on_click(
                                    cx.listener(move |app, _, _, cx| {
                                        app.set_tile_layout(layout, cx)
                                    }),
                                )
                        }),
                )
                .child(
                    button("flip-layout", "⇄", palette)
                        .relative()
                        .children(probe::region(&self.probe, "flip", None))
                        .when(self.flipped, |b| b.bg(palette.selected))
                        .on_click(cx.listener(|app, _, _, cx| app.flip_tiles(cx))),
                )
                .child(
                    button("fullscreen-tile", "⛶", palette)
                        .relative()
                        .children(probe::region(&self.probe, "fullscreen", None))
                        .when(self.fullscreen.is_some(), |b| b.bg(palette.selected))
                        .on_click(cx.listener(|app, _, _, cx| app.fullscreen_tile(cx))),
                )
                .child(self.tiling_menu_button(palette, cx))
            })
            .child(
                button("new-tile", "+", palette)
                    .on_click(cx.listener(|app, _, w, cx| app.new_tile(w, cx))),
            )
    }

    fn startup(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let (title, subtitle) = match self.boot {
            Boot::Connecting => ("Opening Hermes", "Connecting to the gateway…"),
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
                landing::conversation_dock_width(f32::MAX),
            )
        } else {
            (landing::LANDING_GUTTER, landing::dock_width(f32::MAX))
        };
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
            .child(
                column()
                    .relative()
                    .w_full()
                    .when(!crate::mvp::MVP, |dock| dock.max_w(px(width)))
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
                    .when(self.newcomer && !tiled, |dock| {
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
                                                .line_height(px(if first {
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
                    .when(tile.refreshing, |dock| {
                        dock.child(muted("Opening chat…", palette))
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
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(("thread", key as usize))
            .w_full()
            .flex_1()
            .min_h_0()
            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                pane_focus.focus(window)
            })
            .child(
                gpui::list(
                    list_state,
                    cx.processor(move |app, ix, window, cx| {
                        app.render_thread_item(key, ix, window, cx)
                    }),
                )
                .size_full(),
            )
    }

    fn render_thread_item(
        &mut self,
        key: u64,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette_for(window.appearance());
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
            return div().into_any_element();
        };
        let Some(entry) = tile.thread_item_at(ix) else {
            return div().into_any_element();
        };
        let probe = (tile.key == self.active)
            .then_some(self.probe.as_ref())
            .flatten();
        let inner = match entry {
            crate::workspace::ThreadItem::Updates => self.upstream_briefing(key, palette, cx),
            crate::workspace::ThreadItem::Message(msg_ix) => {
                let item = &tile.messages[msg_ix];
                if hermes_desktop_gpui::activity_state::machine_notice(item) {
                    return div()
                        .relative()
                        .w_full()
                        .px(px(16.))
                        .children(probe.map(|probe| probe.region("activity-result", None)))
                        .child(crate::activity_rows::render_background_result(
                            item, &palette, cx,
                        ))
                        .into_any_element();
                }
                if item.role == "tool" {
                    return div()
                        .relative()
                        .w_full()
                        .px(px(16.))
                        .children(probe.map(|probe| probe.region("activity-tools", None)))
                        .child(crate::activity_rows::render_tool_rows(
                            &tile.messages, msg_ix, tile.running, palette, cx,
                        ))
                        .into_any_element();
                }
                let animate = msg_ix >= tile.animated_from
                    && matches!(item.role.as_str(), "user" | "assistant");
                let rendered = self
                    .native_directive(item, key, palette, cx)
                    .unwrap_or_else(|| {
                        let cached = matches!(item.role.as_str(), "assistant" | "user")
                            .then(|| tile.parsed_blocks(msg_ix));
                        render_message(
                            item,
                            cached.as_deref().map(Vec::as_slice),
                            palette,
                            probe,
                            self.highlighting.as_ref().map(|model| (model, &**cx)),
                            tile.running,
                        )
                    });
                if animate {
                    div().w_full().child(rendered.with_animation(
                        ("msg-in", msg_ix),
                        Animation::new(std::time::Duration::from_millis(180))
                            .with_easing(ease_out_quint()),
                        |el, t| el.opacity(t).mt(px(6. * (1. - t))),
                    ))
                } else {
                    rendered
                }
            }
            crate::workspace::ThreadItem::PendingSubmission => {
                let Some(sent) = tile.submission.pending() else {
                    return div().into_any_element();
                };
                render_message(
                    &Message::plain("user", sent.text.clone()),
                    None,
                    palette,
                    None,
                    None,
                    tile.running,
                )
            }
            crate::workspace::ThreadItem::Stream => {
                let visible = tile.revealed_stream().to_owned();
                let fade = tile.running || !tile.reveal.done(&tile.stream);
                render_stream_message(
                    &visible,
                    fade,
                    palette,
                    probe,
                    self.highlighting.as_ref().map(|model| (model, &**cx)),
                )
            }
            crate::workspace::ThreadItem::Outbox(index) => {
                use hermes_desktop_gpui::drafts::OutboxDelivery;
                let Some(entry) = tile.outbox.get(index) else {
                    return div().into_any_element();
                };
                let status = match entry.delivery {
                    OutboxDelivery::Queued => "Queued",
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
                                        button(("outbox-retry", index), "Retry", palette)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                app.drain_outbox(key, true, cx)
                                            })),
                                    )
                                },
                            )
                            .when(entry.delivery != OutboxDelivery::Sending, |actions| {
                                actions.child(
                                    button(("outbox-cancel", index), "Cancel", palette)
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.cancel_outbox(key, index, cx)
                                        })),
                                )
                            }),
                    )
            }
            crate::workspace::ThreadItem::Working => muted(
                tile.tool
                    .as_ref()
                    .map(|tool| format!("Working on {tool}…"))
                    .unwrap_or_else(|| "Working…".into()),
                palette,
            )
            .text_color(palette.brand_ink),
        };
        column()
            .w_full()
            .items_center()
            .px(px(if self.classic { 4. } else { 16. }))
            .pb(px(if self.classic {
                12.
            } else {
                landing::TURN_GAP
            }))
            .child(
                column()
                    .w_full()
                    .max_w(px(if self.classic { 1000. } else { CHAT_WIDTH }))
                    .px(px(if self.classic { 19. } else { CONTENT_PAD }))
                    .child(inner),
            )
            .into_any_element()
    }

    fn thread_view(&self, tile: &Tile, cx: &mut Context<Self>) -> Entity<ThreadView> {
        tile.thread
            .get_or_init(|| {
                let workspace = cx.entity();
                cx.new(|cx| {
                    cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
                    ThreadView {
                        workspace,
                        key: tile.key,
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
                    div().w_full().flex_1().min_h_0().child(view).into_any_element()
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
                            .when(!self.classic && !crate::mvp::MVP, |dock| {
                                dock.max_w(px(landing::conversation_dock_width(f32::MAX)))
                            })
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
                            .child(if self.classic {
                                self.classic_composer(tile, palette, cx)
                            } else {
                                self.composer(tile, palette, false, cx)
                            }),
                    ),
            )
    }

    fn render_state(&self, dark: bool, window: &Window, cx: &App) -> serde_json::Value {
        let tile = self.tile();
        let editor = tile.draft.read(cx);
        let selection = editor.selection();
        json!({"boot": match self.boot {
            Boot::Connecting => "connecting", Boot::Setup => "setup", Boot::Welcome => "welcome",
            Boot::Ready => "ready", Boot::Reconnecting => "reconnecting", Boot::Offline => "offline",
        }, "overlay": self.current_overlay().map(|overlay| match overlay {
            Overlay::NativePlugin => "native-plugin",
            Overlay::Page(page) => page.id(), Overlay::Palette => "palette", Overlay::History => "history",
            Overlay::Appearance => "appearance", Overlay::Cleanup => "cleanup", Overlay::Updates => "updates", Overlay::Tray => "tray", Overlay::Workspaces => "workspaces",
            Overlay::TilingMenu => "tiling-menu",
            Overlay::ModelPicker => "model-picker",
            Overlay::Approval | Overlay::FooterApproval => "approval",
            Overlay::Reasoning => "reasoning",
        }), "session": tile.stored, "draft": editor.text, "compact": !editor.expanded && editor.text.is_empty(),
            "draftSelectionBytes": [selection.start, selection.end], "windowActive": window.is_window_active(),
            "archieGlass": self.archie.is_some(),
            "activityStack": {
                "subagents": tile.live_activity.subagents.values().filter(|child| !child.terminal()).count(),
                "goals": tile.live_activity.subagents.values().map(|child| &child.goal).collect::<Vec<_>>(),
                "todos": tile.live_activity.todos.len(),
                "processes": tile.live_activity.processes.len(),
                "runningProcesses": tile.live_activity.processes.iter().filter(|process| process.running()).count(),
                "expanded": tile.live_activity.expanded,
                "git": tile.live_activity.git.is_some(),
            },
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
            "running": tile.running, "messages": tile.messages.iter().map(|msg| [msg.role.clone(), msg.text()]).collect::<Vec<_>>(),
            "stream": tile.stream, "layout": self.layout.label(), "flipped": self.flipped, "fullscreen": self.fullscreen,
            "tabs": self.tabs.len(), "workspaceNames": self.workspaces.iter().map(|saved| &saved.name).collect::<Vec<_>>(), "dark": dark, "portal": !self.classic, "pageLoaded": match self.current_overlay() {
                Some(Overlay::Page(Page::Machines)) => true,
                Some(Overlay::Page(Page::Library | Page::Routines)) => self.current_overlay().is_some_and(|overlay| {
                    matches!(overlay, Overlay::Page(page) if matches!(self.page_data.0.get(&page), Some(Ok(content)) if content.warning.is_none()))
                }),
                Some(Overlay::Page(_)) => self.management.loaded,
                _ => false,
            }, "bootDetails": self.boot_recovery.expanded.then(|| self.banner.as_deref()).flatten()})
    }

    pub(crate) fn page_overlay(
        &self,
        page: Page,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let close = button("close-page", "×", palette)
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
            .bg(if self.archie.is_some() {
                palette.elevated
            } else {
                palette.stage
            })
            .children(probe::region(&self.probe, "page", None))
            .when(page == Page::Library, |overlay| {
                overlay.pt(px(58.)).child(self.library_page(palette, cx))
            })
            .when(page != Page::Library, |overlay| {
                let top = if matches!(page, Page::Agents | Page::Routines) {
                    7.
                } else {
                    56.
                };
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

    pub(crate) fn workflow_body(
        &self,
        page: Page,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let retry = || {
            button("page-retry", "Retry", palette).on_click(cx.listener(
                move |app, _, window, cx| {
                    app.overlay_focus.focus(window);
                    app.load_page(page, cx);
                    cx.notify();
                },
            ))
        };
        let text = |key: String, value: String| transcript_text::TranscriptText {
            value,
            code: false,
            highlighting: None,
            paint: None,
            observe: self.probe.clone().map(|probe| (probe, key)),
            spans: Vec::new(),
            size: None,
            accent: None,
            fade_tail: 0,
            fade_alphas: Vec::new(),
        };
        match self.page_data.0.get(&page) {
            None => column().child(text("page-status".into(), "Loading…".into())),
            Some(Err(error)) => column()
                .gap(px(8.))
                .items_start()
                .child(text("page-status".into(), page.read_error().into()))
                .child(muted(error.clone(), palette))
                .child(retry()),
            Some(Ok(content)) if content.rows.is_empty() => {
                column().child(text("page-status".into(), page.empty().into()))
            }
            Some(Ok(content)) => column()
                .when_some(content.warning.as_ref(), |body, warning| {
                    body.child(text("page-status".into(), warning.clone()))
                        .child(retry())
                })
                .children(
                    content
                        .rows
                        .iter()
                        .enumerate()
                        .map(|(index, (title, detail))| {
                            column()
                                .w_full()
                                .py(px(8.))
                                .border_b_1()
                                .border_color(palette.line)
                                .child(text(format!("page-row-{index}-title"), title.clone()))
                                .child(div().text_color(palette.muted).child(text(
                                    format!("page-row-{index}-detail"),
                                    detail.clone(),
                                )))
                        }),
                ),
        }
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
            Overlay::Appearance => "Settings / Appearance",
            Overlay::Cleanup => "Settings / Disk cleanup",
            Overlay::Updates => "Updates",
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
                .border_1()
                .border_color(palette.line)
                .rounded(px(8.))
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
                        card.child(
                            row()
                                .justify_between()
                                .p(px(20.))
                                .child(heading(label, 30.))
                                .child(
                                    button("close-overlay", "×", palette)
                                        .on_click(cx.listener(|app, _, w, cx| app.dismiss(w, cx))),
                                ),
                        )
                    },
                )
                .when(mode == Overlay::Palette, |card| {
                    card.child(
                        row()
                            .h(px(44.))
                            .flex_none()
                            .gap(px(8.))
                            .border_b_1()
                            .border_color(palette.line)
                            .px(px(12.))
                            .child(crate::theme::icon(
                                "search",
                                "⌕",
                                palette.muted,
                                15.,
                                self.portal_icons,
                            ))
                            .child(div().flex_1().child(self.palette_input.clone())),
                    )
                })
                .when(mode == Overlay::History, |card| {
                    card.child(
                        row()
                            .mx(px(20.))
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
                .child(
                    column()
                        .id("overlay-content")
                        .min_h_0()
                        .when(mode == Overlay::NativePlugin, |list| list.flex_1())
                        .when(mode != Overlay::NativePlugin, |list| {
                            list.overflow_y_scroll().px(px(20.)).pb(px(20.))
                        })
                        .when(mode == Overlay::Tray, |list| {
                            list.px(px(12.)).pt(px(12.)).pb(px(12.))
                        })
                        .when(mode == Overlay::Palette, |list| {
                            list.max_h(px(320.)).px(px(5.)).pb(px(0.))
                        })
                        .gap(px(4.))
                        .children(match mode {
                            Overlay::NativePlugin => vec![self.native_page(palette, cx)],
                            Overlay::Palette => self.palette_rows(palette, cx),
                            Overlay::History => self.session_rows(true, palette, cx),
                            Overlay::Appearance => self.appearance_rows(palette, cx),
                            Overlay::Cleanup => self.cleanup_rows(palette, cx),
                            Overlay::Updates => self.update_rows(palette, cx),
                            Overlay::Tray => self.tray_rows(palette, cx),
                            Overlay::Workspaces => self.workspace_rows(palette, cx),
                            Overlay::Approval
                            | Overlay::FooterApproval
                            | Overlay::Reasoning
                            | Overlay::TilingMenu
                            | Overlay::ModelPicker
                            | Overlay::Page(_) => Vec::new(),
                        }),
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

    fn appearance_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut options = vec![div().p(px(8.)).child("Theme").into_any_element()];
        for (label, mode) in [
            ("System", Theme::System),
            ("Light", Theme::Light),
            ("Dark", Theme::Dark),
        ] {
            options.push(
                button(label, label, palette)
                    .relative()
                    .children(probe::region(
                        &self.probe,
                        format!("theme-{}", label.to_lowercase()),
                        None,
                    ))
                    .when(self.theme == mode, |button| {
                        button.bg(palette.selected).border_color(palette.brand_ink)
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.theme = mode;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        options.extend(self.archie_theme_rows(palette, cx));
        options.push(self.classic_setting(palette, cx));
        if !crate::mvp::MVP {
            options.extend(self.native_nav(
                hermes_desktop_gpui::native_plugins::Area::Settings,
                palette,
                cx,
            ));
        }
        options.push(self.writing_style_rows(palette, cx));
        options.push(
            div()
                .p(px(8.))
                .pt(px(14.))
                .child("Connection")
                .into_any_element(),
        );
        options.push(
            button("settings-machines", "Machines", palette)
                .on_click(cx.listener(|app, _, window, cx| {
                    app.show(Overlay::Page(Page::Machines), window, cx)
                }))
                .into_any_element(),
        );
        options.push(
            button("use-electron", "Use Electron app instead", palette)
                .relative()
                .children(probe::region(&self.probe, "use-electron", None))
                .on_click(cx.listener(|app, _, _, cx| app.use_electron_instead(cx)))
                .into_any_element(),
        );
        options.push(
            button("open-cleanup-settings", "Disk cleanup", palette)
                .relative()
                .children(probe::region(&self.probe, "cleanup-settings", None))
                .on_click(cx.listener(|app, _, window, cx| app.show(Overlay::Cleanup, window, cx)))
                .into_any_element(),
        );
        options.push(
            row()
                .gap(px(10.))
                .p(px(8.))
                .child(crate::brand::mark(palette.dark, 32.))
                .child(
                    column()
                        .child("About Pantheon")
                        .child(muted(env!("CARGO_PKG_VERSION"), palette)),
                )
                .into_any_element(),
        );
        options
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

pub(crate) fn render_transcript_block(
    block: Block<'_>,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
) -> Div {
    render_transcript_block_with_fade(block, palette, probe, highlighting, 0, Vec::new())
}

fn render_transcript_block_with_fade(
    block: Block<'_>,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    fade_tail: usize,
    fade_alphas: Vec<f32>,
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
                .font_family("JetBrains Mono")
                .bg(palette.bubble)
                .rounded(px(0.))
                .px(px(12.))
                .py(px(10.))
                .text_color(palette.ink.opacity(0.9))
        })
        .child(transcript_text::TranscriptText {
            value: value.into(),
            code,
            highlighting: request.map(|(model, _, key)| (model.clone(), key)),
            paint,
            observe: probe.cloned().zip(target.map(str::to_owned)),
            spans: Vec::new(),
            size: None,
            accent: None,
            fade_tail,
            fade_alphas,
        })
}

fn bold_spans(inline: &crate::markdown::Inline) -> Vec<(std::ops::Range<usize>, crate::markdown::Style)> {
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

pub(crate) fn render_md_block(
    block: &crate::markdown::MdBlock,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    fade_tail: bool,
) -> Div {
    let observe_inline = |text: &str| {
        probe
            .filter(|probe| probe.reply_target(text))
            .map(|probe| (probe.clone(), "reply".to_owned()))
    };
    let fade_for = |text: &str| {
        if fade_tail {
            crate::reveal::Reveal::tail_fade(text)
        } else {
            (0, Vec::new())
        }
    };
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
                        .text_size(px(landing::CHAT_TEXT))
                        .line_height(px(landing::CHAT_LINE))
                        .text_color(palette.muted)
                        .child(marker.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(transcript_text::TranscriptText {
                            value: body.text.clone(),
                            code: false,
                            highlighting: None,
                            paint: None,
                            observe: observe_inline(&body.text),
                            spans: body.spans.clone(),
                            size: None,
                            accent: Some(palette.brand_ink),
                            fade_tail,
                            fade_alphas,
                        }),
                )
        }
        crate::markdown::MdBlock::Quote(inline) => {
            let (fade_tail, fade_alphas) = fade_for(&inline.text);
            div()
                .w_full()
                .border_l_2()
                .border_color(palette.line)
                .pl(px(12.))
                .text_color(palette.ink.opacity(0.8))
                .child(transcript_text::TranscriptText {
                    value: inline.text.clone(),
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
            )
        }
        crate::markdown::MdBlock::Rule => div().w_full().h(px(1.)).bg(palette.line).my(px(8.)),
    }
}

fn render_stream_message(
    visible: &str,
    fade: bool,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
) -> Div {
    if visible.is_empty() {
        return div();
    }
    let blocks = crate::markdown::parse(visible);
    if blocks.is_empty() {
        return div();
    }
    let last_text = fade.then(|| {
        blocks
            .iter()
            .rposition(|block| !matches!(block, crate::markdown::MdBlock::Rule))
    }).flatten();
    column()
        .w_full()
        .gap(px(10.))
        .children(blocks.iter().enumerate().map(|(ix, block)| {
            render_md_block(block, palette, probe, highlighting, last_text == Some(ix))
        }))
}

fn render_message(
    message: &Message,
    cached_blocks: Option<&[crate::markdown::MdBlock]>,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    running: bool,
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
            row()
                .justify_end()
                .py(px(if running || palette.classic {
                    1.
                } else {
                    landing::PROMPT_CLEARANCE
                }))
                .child(
                    column()
                        .max_w(relative(0.60))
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
                        .bg(palette.bubble)
                        .rounded(px(6.))
                        .text_size(px(landing::CHAT_TEXT))
                        .line_height(px(landing::CHAT_LINE))
                        .children(blocks.iter().map(|block| {
                            render_md_block(block, palette, None, highlighting, false)
                        })),
                )
        }
        "assistant" => {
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
            let body = column().w_full().gap(px(10.)).children(
                blocks
                    .iter()
                    .map(|block| render_md_block(block, palette, probe, highlighting, false)),
            );
            column()
                .w_full()
                .child(body)
                .when_some(message.duration_s, |turn, duration| {
                    turn.child(
                        row()
                            .relative()
                            .children(probe.map(|probe| probe.region("turn-duration", None)))
                            // The footer centers the timer next to 14 px action icons with 6 px block padding.
                            .h(px(26.))
                            .px(px(2.))
                            .text_size(px(12.))
                            .line_height(px(20.))
                            .text_color(palette.muted)
                            .child(format!("⏱ {}", transcript::elapsed_label(duration))),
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
                    .text_size(px(13.))
                    .text_color(palette.muted)
                    .child(text),
            ),
        _ => div(),
    }
}

impl Workspace {
    pub(crate) fn palette_for(&self, appearance: WindowAppearance) -> Palette {
        let palette = Palette::new(self.theme, appearance);
        let palette = if self.classic {
            palette.classic()
        } else {
            palette
        };
        self.archie.map_or(palette, |colors| colors.apply(palette))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_stats::Frame::begin();
        let palette = self.palette_for(window.appearance());
        let mut size = window.viewport_size();
        let top_inset = px(window_chrome::titlebar_inset(
            cfg!(target_os = "macos"),
            window.is_fullscreen(),
        ));
        size.height = (size.height - top_inset).max(px(0.));
        let width = size.width;
        let status_available = !self.classic && width >= px(COMPACT) && size.height > px(480.);
        if !self.classic
            && self.current_overlay() == Some(Overlay::FooterApproval)
            && (!status_available || !self.status_open)
        {
            self.close_overlay();
            if self.current_overlay().is_none() {
                self.focus_on_landing = true;
            }
        }
        self.stage_height = px(self.shell_geometry(size).stage_height);
        self.tight_composer = width < px(COMPACT) || size.height <= px(480.);
        self.landing_focus = self.tile().draft.read(cx).focus.is_focused(window);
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
        let shell = self.shell_geometry(size);
        self.portrait = self.tiling_preferences.follow_orientation
            && tiling::portrait(
                self.portrait,
                Area {
                    width: shell.stage_width,
                    height: shell.stage_height + landing::CHAT_BAR_HEIGHT,
                },
            );
        if let Some(probe) = &self.probe {
            probe.begin();
        }
        for tile in &mut self.tabs {
            tile.pane_focused = tile.pane_focus.contains_focused(window, cx);
        }
        for tile in &self.tabs {
            tint_editor(&tile.draft, palette, cx);
            tint_editor(&tile.clarify, palette, cx);
            let hint: SharedString = if self.boot == Boot::Reconnecting {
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
            let compact = self.composer_compact(tile, cx);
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
        if self.current_overlay() == Some(Overlay::Palette) {
            tint_editor(&self.palette_input.clone(), palette, cx);
            if let Some(probe) = &self.probe {
                self.palette_input.update(cx, |editor, cx| {
                    if editor.observation.is_none() {
                        editor.observation =
                            Some((probe.clone(), "paletteInput".into(), "Search commands"));
                        cx.notify();
                    }
                });
            }
        }
        let observation = self
            .probe
            .clone()
            .map(|probe| (probe, self.render_state(palette.dark, window, cx)));
        if self.current_overlay() == Some(Overlay::History) {
            tint_editor(&self.search.clone(), palette, cx);
        }
        let backdrop = self.archie.map_or(palette.canvas, |theme| theme.backdrop());
        let canvas = div()
            .id("workspace")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(backdrop)
            .font_family("Mona Sans")
            .text_size(px(14.))
            .text_color(palette.ink)
            .track_focus(&self.focus)
            .key_context("Workspace")
            .tab_group()
            .on_action(cx.listener(|a, _: &NewChat, w, cx| a.new_chat(w, cx)))
            .on_action(cx.listener(|a, _: &NewTile, w, cx| a.new_tile(w, cx)))
            .on_action(cx.listener(|a, _: &CloseChat, w, cx| {
                if a.current_overlay().is_some() {
                    a.dismiss(w, cx);
                } else {
                    a.close_tile(a.active, w, cx);
                }
            }))
            .on_action(cx.listener(|a, _: &Sidebar, w, cx| a.toggle_sidebar(w, cx)))
            .on_action(cx.listener(|a, _: &PaletteOpen, w, cx| a.show(Overlay::Palette, w, cx)))
            .on_action(cx.listener(|a, _: &HistoryOpen, w, cx| a.show(Overlay::History, w, cx)))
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
            .on_action(cx.listener(|a, _: &Send, w, cx| {
                if a.current_overlay() == Some(Overlay::ModelPicker) {
                    a.choose_first_model(w, cx);
                } else if a.current_overlay() == Some(Overlay::Palette) {
                    a.select_palette(w, cx);
                } else {
                    a.send_draft(w, cx);
                }
            }))
            .on_action(cx.listener(|a, _: &Back, w, cx| a.navigate(false, w, cx)))
            .on_action(cx.listener(|a, _: &Forward, w, cx| a.navigate(true, w, cx)))
            .on_action(cx.listener(|a, _: &NextTab, w, cx| a.cycle_tab(1, w, cx)))
            .on_action(cx.listener(|a, _: &PreviousTab, w, cx| a.cycle_tab(-1, w, cx)))
            .on_action(cx.listener(|a, _: &NextFocus, w, cx| {
                if a.current_overlay().is_some_and(Overlay::is_chrome_menu) {
                    return;
                }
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
                w.focus_prev();
                if a.current_overlay().is_some() && !a.overlay_focus.contains_focused(w, cx) {
                    a.overlay_focus.focus(w);
                    w.focus_next();
                }
                cx.notify();
            }))
            .child(if self.boot_recovery.visible {
                self.boot_recovery_panel(palette, window, cx)
                    .into_any_element()
            } else if self.classic {
                self.classic_workspace(palette, size, cx).into_any_element()
            } else {
                self.workspace(palette, size, cx).into_any_element()
            })
            .on_action(cx.listener(|app, _: &FlipLayout, _, cx| app.flip_tiles(cx)))
            .on_action(cx.listener(|app, _: &FullscreenTile, _, cx| app.fullscreen_tile(cx)))
            .on_action(
                cx.listener(|app, _: &WorkspacePicker, w, cx| app.show(Overlay::Workspaces, w, cx)),
            )
            .on_action(cx.listener(|app, _: &SaveWorkspace, _, cx| app.save_workspace(cx)))
            .on_action(cx.listener(|app, _: &CycleLayout, _, cx| {
                app.cycle_layout(cx);
            }))
            .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                app.drag_sidebar(event.position.x, cx);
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
                cx.listener(|app, _, _, cx| {
                    if app.sash.take().is_some() | app.master_drag.take().is_some() {
                        app.schedule_save(cx);
                        cx.notify();
                    }
                }),
            )
            .when(!self.classic, |root| {
                if let Some(page) = self.visible_page() {
                    root.child(
                        self.page_overlay(page, palette, cx)
                            .left(px(self.shell_geometry(size).rail)),
                    )
                } else {
                    root
                }
            })
            .when(self.classic, |root| {
                root.child(
                    div()
                        .absolute()
                        .left(px(14.))
                        .top(px(7.))
                        .children(probe::region(&self.probe, "windowMark", None))
                        .child(crate::brand::mark(palette.dark, 20.)),
                )
            })
            .when(status_available && !self.boot_recovery.visible, |root| {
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
                                    bar.children(self.session_cwd_chip(self.tile(), palette).map(
                                        |chip| {
                                            chip.relative()
                                                .h(px(20.))
                                                .px(px(6.))
                                                .rounded(px(6.))
                                                .bg(palette.elevated)
                                                .font_family("JetBrains Mono")
                                                .children(probe::region(
                                                    &self.probe,
                                                    "statusWorkspace",
                                                    None,
                                                ))
                                        },
                                    ))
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
                                }),
                        )
                    })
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
                                        .text_size(px(12.))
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
                                                .children(probe::region(
                                                    &self.probe,
                                                    item.label(),
                                                    None,
                                                ))
                                                .child(div().w(px(14.)).child(
                                                    if self.ui_settings.shows(item) {
                                                        "✓"
                                                    } else {
                                                        ""
                                                    },
                                                ))
                                                .child(item.label())
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.ui_settings.toggle(item);
                                                    app.save_ui_settings(cx);
                                                    cx.notify();
                                                }))
                                        })),
                                ),
                        )
                    })
            })
            .when_some(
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
            .when_some(observation, |view, (probe, state)| {
                view.child(
                    canvas(
                        |_, _, _| (),
                        move |_, (), window, _| probe.publish(state, window),
                    )
                    .absolute()
                    .inset_0(),
                )
            });
        if top_inset > px(0.) {
            div()
                .size_full()
                .pt(top_inset)
                .bg(backdrop)
                .child(canvas)
                .into_any_element()
        } else {
            canvas.into_any_element()
        }
    }
}

/// Cached transcript view for one tile; see [`Workspace::thread_column`].
pub(crate) struct ThreadView {
    workspace: Entity<Workspace>,
    key: u64,
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_stats::Frame::begin_named("thread");
        let key = self.key;
        let mut need_frame = false;
        let element = self.workspace.clone().update(cx, |app, cx| {
            let mut deferred_resume = false;
            let element = match app.tabs.iter_mut().find(|tile| tile.key == key) {
                Some(tile) => {
                    need_frame = tile.advance_reveal(std::time::Instant::now());
                    deferred_resume = tile.take_deferred_resume();
                    tile.sync_list_tail();
                    let list_state = tile.list.clone();
                    let pane_focus = tile.pane_focus.clone();
                    app.thread_column(key, list_state, pane_focus, cx)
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
        if need_frame {
            window.request_animation_frame();
        }
        element
    }
}
