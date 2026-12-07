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
use hermes_desktop_gpui::tiling::{self, Area, Layout, Rect};
use hermes_desktop_gpui::transcript::{self, Block, CodePaint, HighlightRequest};
use hermes_desktop_gpui::wire::Message;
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
    fn cycle_layout(&mut self, cx: &mut Context<Self>) {
        let index = Layout::ALL
            .iter()
            .position(|layout| *layout == self.layout)
            .unwrap_or(0);
        self.set_tile_layout(Layout::ALL[(index + 1) % Layout::ALL.len()], cx);
    }

    fn sidebar_docked(&self, width: Pixels) -> bool {
        self.sidebar && (width >= px(WIDE) || (self.tabs.len() > 1 && width >= px(COMPACT)))
    }

    fn shell_geometry(&self, size: Size<Pixels>) -> landing::ShellGeometry {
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
        if window.viewport_size().width >= px(WIDE)
            || (self.tabs.len() > 1 && window.viewport_size().width >= px(COMPACT))
        {
            self.sidebar = !self.sidebar;
        } else {
            self.sheet = !self.sheet;
            if self.sheet {
                self.overlay = None;
            }
        }
        cx.notify();
    }

    fn cycle_tab(&mut self, direction: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.is_some() {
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
                            .shadow(vec![BoxShadow {
                                color,
                                offset: point(px(0.), px(y)),
                                // GPUI's shadow shader accepts Gaussian sigma. CSS uses twice sigma.
                                blur_radius: px(blur * 0.5),
                                spread_radius: px(0.),
                            }])
                    })
                    .when(docked, |frame| {
                        frame.child(self.sidebar(palette, px(self.sidebar_width), cx))
                    })
                    .child(self.stage(palette, size, cx))
                    .when(docked, |frame| frame.child(self.sidebar_sash(cx)))
                    .when(self.sheet && !docked, |frame| {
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
                                    .when(width < px(COMPACT), |sheet| {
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
                cx.notify();
            }))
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
            .pt(px(79.))
            .pb(px(40.))
            .bg(palette.canvas)
            .relative()
            .children(probe::region(&self.probe, "rail", None))
            .child(
                icon_button(
                    "rail-chat",
                    "message",
                    "▤",
                    !welcome && self.overlay.is_none(),
                    self.welcome_rail_spot(Place::Chats),
                )
                .on_click(cx.listener(|app, _, window, cx| app.dismiss(window, cx))),
            )
            .children(nav.into_iter().map(|(page, glyph, fallback, place)| {
                icon_button(
                    page.id(),
                    glyph,
                    fallback,
                    self.overlay == Some(Overlay::Page(page)),
                    place.is_some_and(|place| self.welcome_rail_spot(place)),
                )
                .track_focus(&self.page_nav_focus[page.index()])
                .children(probe::region(
                    &self.probe,
                    format!("nav-{}", page.id()),
                    None,
                ))
                .on_click(
                    cx.listener(move |app, _, window, cx| {
                        app.page_nav_focus[page.index()].focus(window);
                        app.show(Overlay::Page(page), window, cx)
                    }),
                )
            }))
            .child(div().flex_1())
            .child(
                icon_button(
                    "rail-tray",
                    "bell",
                    "🔔︎",
                    self.overlay == Some(Overlay::Tray),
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
                .when(self.unread > 0 || self.usage_offer_waiting(), |bell| {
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
                    if app.overlay == Some(Overlay::Tray) {
                        app.set_notification_return_focus();
                    }
                })),
            )
            .child(
                icon_button(
                    "rail-settings",
                    "settings-cog",
                    "⚙",
                    self.overlay == Some(Overlay::Appearance),
                    false,
                )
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
                        button(("open-draft", id), title, palette)
                            .relative()
                            .w_full()
                            .truncate()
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
        for session in sessions {
            let sid = session
                .resolved_id
                .clone()
                .unwrap_or_else(|| session.session_id.clone());
            let title = session.title.clone();
            let selected = self.tile().stored.as_deref() == Some(sid.as_str());
            rows.push(
                button(
                    SharedString::from(format!("stored:{sid}")),
                    title.clone(),
                    palette,
                )
                .h(px(40.))
                .w_full()
                .overflow_hidden()
                .text_ellipsis()
                .when(selected, |item| item.bg(palette.selected))
                .when(session.running, |item| {
                    item.child(
                        div()
                            .ml_auto()
                            .size(px(5.))
                            .rounded_full()
                            .bg(palette.online),
                    )
                })
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.open_stored(sid.clone(), title.clone(), window, cx)
                }))
                .into_any_element(),
            );
        }
        if history && let Some(error) = &self.history_error {
            rows.push(muted(error.clone(), palette).px(px(10.)).into_any_element());
        } else if loading {
            rows.push(
                muted("Loading chats…", palette)
                    .px(px(10.))
                    .into_any_element(),
            );
        } else if history && sessions.is_empty() {
            rows.push(
                muted("No sessions yet.", palette)
                    .px(px(10.))
                    .into_any_element(),
            );
        }
        if cursor.is_some() && !loading {
            rows.push(
                button("load-more", "Load more", palette)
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

    pub(crate) fn stage(&self, palette: Palette, size: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let tile = self.tile();
        let tiled = self.tabs.len() > 1;
        column()
            .relative()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .bg(if !self.classic && self.archie.is_none() && (self.boot == Boot::Welcome || tile.messages.is_empty()) {
                crate::theme::portal_paint(landing::stage_veil(palette.dark))
            } else {
                palette.stage
            })
            .child(self.band(palette, size.width, cx))
            .when_some(self.banner.clone(), |stage, banner| {
                stage.child(
                    muted(banner, palette)
                        .px(px(CONTENT_PAD))
                        .py(px(6.))
                        .text_color(palette.error),
                )
            })
            .when(self.opened_chat && self.boot == Boot::Offline, |stage| {
                stage.child(button("reconnect", "Reconnect now", palette)
                    .on_click(cx.listener(|app, _, _, cx| app.connect(cx))))
            })
            .child(match (self.opened_chat, self.boot) {
                (true, Boot::Ready | Boot::Reconnecting | Boot::Offline) if tiled =>
                    self.tile_area(palette, size, cx).into_any_element(),
                (true, Boot::Ready | Boot::Reconnecting | Boot::Offline) => self
                    .chat_surface(tile, palette, None, false, cx)
                    .into_any_element(),
                (_, Boot::Welcome) => self.welcome_surface(palette, cx).into_any_element(),
                _ => self.startup(palette, cx).into_any_element(),
            })
    }

    fn tile_area(&self, palette: Palette, size: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let ids = self.tabs.iter().map(|tile| tile.key).collect::<Vec<_>>();
        let shell = self.shell_geometry(size);
        let area = Area {
            width: shell.stage_width.max(1.),
            height: shell.stage_height.max(1.),
        };
        let node = if let Some(key) = self.fullscreen {
            tiling::fullscreen(&ids, key, area)
        } else {
            tiling::arrangement(
                self.layout,
                &ids,
                area,
                self.portrait,
                self.flipped,
                self.master_ratio,
            )
        };
        let mut rects = Vec::new();
        node.rects(Rect { x: 0., y: 0., area }, &mut rects);
        let master_sash = if self.fullscreen.is_none() && self.layout == Layout::Master {
            if let tiling::Node::Split { axis, weights, .. } = &node {
                Some(self.master_sash(*axis, weights[0] / weights.iter().sum::<f32>(), area, cx))
            } else {
                None
            }
        } else {
            None
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .children(
                rects
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, (key, bounds))| {
                        let tile = self.tabs.iter().find(|tile| tile.key == key)?;
                        let header_only = self.fullscreen.is_some_and(|focused| key != focused);
                        Some(
                            self.chat_surface(tile, palette, Some(index + 1), header_only, cx)
                                .absolute()
                                .left(px(bounds.x))
                                .top(px(bounds.y))
                                .w(px(bounds.area.width))
                                .h(px(bounds.area.height))
                                .into_any_element(),
                        )
                    }),
            )
            .children(master_sash)
    }

    fn chat_surface(
        &self,
        tile: &Tile,
        palette: Palette,
        index: Option<usize>,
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
            .when(key == self.active, |body| {
                body.children(probe::region(&self.probe, "chat", None))
            })
            .when_some(index, |body, index| {
                body.children(probe::region(&self.probe, format!("tile{index}"), None))
            })
            .child(if has_thread {
                self.conversation(tile, palette, cx)
            } else {
                self.landing(tile, palette, cx)
            });
        column()
            .id(("chat-surface", key))
            .track_focus(&tile.pane_focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |app, _, _, cx| app.activate_tile(key, cx)))
            .when(index.is_some(), |tile_view| {
                tile_view.child(
                    row()
                        .flex_none()
                        .h(px(34.))
                        .px(px(8.))
                        .bg(palette.canvas)
                        .border_b_1()
                        .border_color(if key == self.active {
                            palette.brand_ink
                        } else {
                            palette.line
                        })
                        .child(div().flex_1().truncate().child(tile.title.clone()))
                        .child(button(("tile-header-close", key), "×", palette).on_click(
                            cx.listener(move |app, _, w, cx| app.close_tile(key, w, cx)),
                        )),
                )
            })
            .when(!header_only, |view| view.child(body))
    }

    fn sidebar_sash(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("sidebar-sash")
            .absolute()
            .left(px(self.sidebar_width - 4.))
            .top_0()
            .bottom_0()
            .w(px(8.))
            .cursor(CursorStyle::ResizeLeftRight)
            .children(probe::region(&self.probe, "sidebar-sash", None))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, event: &MouseDownEvent, _, cx| {
                    app.sash = Some((event.position.x, app.sidebar_width));
                    cx.stop_propagation();
                }),
            )
    }

    fn master_sash(
        &self,
        axis: tiling::Axis,
        ratio: f32,
        area: Area,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sash = div().id("master-sash").absolute();
        match axis {
            tiling::Axis::Row => sash
                .cursor(CursorStyle::ResizeLeftRight)
                .top_0()
                .bottom_0()
                .left(px(area.width * ratio - 2.))
                .w(px(4.)),
            tiling::Axis::Column => sash
                .cursor(CursorStyle::ResizeUpDown)
                .left_0()
                .right_0()
                .top(px(area.height * ratio - 2.))
                .h(px(4.)),
        }
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                let (position, dimension) = match axis {
                    tiling::Axis::Row => (event.position.x, area.width),
                    tiling::Axis::Column => (event.position.y, area.height),
                };
                app.master_drag = Some((axis, position, ratio, dimension));
                cx.stop_propagation();
            }),
        )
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
                .px(px(8.))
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
                        .w(px(if cfg!(target_os = "macos") {
                            8.
                        } else {
                            landing::CAPTION_RESERVE + 12.
                        }))
                        .flex_none(),
                );
        }
        row()
            .h(px(landing::CHAT_BAR_HEIGHT))
            .flex_none()
            .gap(px(4.))
            .px(px(12.))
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
                bar.children(Layout::ALL.into_iter().map(|layout| {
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
                        .on_click(cx.listener(move |app, _, _, cx| app.set_tile_layout(layout, cx)))
                }))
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

    fn landing(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        let first = self.newcomer && self.rows.is_empty();
        let height = f32::from(self.stage_height);
        let docked = height < landing::LANDING_TALL;
        // At wide sizes the pane has at least 650px, so this is the max inline dock size.
        // Two 16px shell gutters become the stage width fence in narrower panes.
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .px(px(landing::LANDING_GUTTER))
            .when(docked, |view| view.justify_end().pb(px(COMPOSER_FLOOR)))
            .when(!docked, |view| {
                view.justify_center()
                    .pb(px(2. * landing::LANDING_CENTER_RISE))
            })
            .child(
                column()
                    .relative()
                    .w_full()
                    .max_w(px(landing::dock_width(f32::MAX)))
                    .when(tile.key == self.active, |dock| {
                        dock.children(probe::region(&self.probe, "composer", None))
                    })
                    .when(self.newcomer, |dock| {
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
                            .px(px(landing::DOCK_GRAB_MARGIN))
                            .child(self.composer(tile, palette, true, cx)),
                    ),
            )
    }

    fn conversation(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        let compact = self.composer_compact(tile, cx);
        let pane_focus = tile.pane_focus.clone();
        let (fade, floor) = if self.classic { (0., 10.) } else {
            landing::conversation_dock_insets(compact, self.tight_composer)
        };
        column()
            .min_h_0()
            .flex_1()
            .items_center()
            .child(
                column()
                    .id(("thread", tile.key as usize))
                    .track_scroll(&tile.scroll)
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .on_mouse_down(
                        MouseButton::Left,
                        move |_, window, _| pane_focus.focus(window),
                    )
                    .items_center()
                    .px(px(16.))
                    .child(
                        column()
                            .w_full()
                            .max_w(px(CHAT_WIDTH))
                            .px(px(CONTENT_PAD))
                            .gap(px(landing::TURN_GAP))
                            .children(
                                tile.messages
                                    .iter()
                                    .filter(|item| item.display_kind.as_deref() != Some("hidden"))
                                    .map(|item| {
                                        render_message(
                                            item,
                                            palette,
                                            (tile.key == self.active)
                                                .then_some(self.probe.as_ref())
                                                .flatten(),
                                            self.highlighting.as_ref().map(|model| (model, &**cx)),
                                            tile.running,
                                        )
                                    }),
                            )
                            .when_some(
                                tile.sending
                                    .as_ref()
                                    .filter(|_| !tile.submission_completed())
                                    .map(|sent| sent.text.clone()),
                                |thread, text| {
                                    thread.child(render_message(
                                        &Message::plain("user", text),
                                        palette,
                                        None,
                                        None,
                                        tile.running,
                                    ))
                                },
                            )
                            .when(!tile.stream.is_empty(), |thread| {
                                thread.child(render_message(
                                    &Message::plain("assistant", tile.stream.clone()),
                                    palette,
                                    (tile.key == self.active)
                                        .then_some(self.probe.as_ref())
                                        .flatten(),
                                    None,
                                    true,
                                ))
                            })
                            .when(tile.running && (tile.stream.is_empty() || tile.tool.is_some()), |thread| {
                                thread.child(
                                    muted(
                                        tile.tool
                                            .as_ref()
                                            .map(|tool| format!("Working on {tool}…"))
                                            .unwrap_or_else(|| "Working…".into()),
                                        palette,
                                    )
                                    .text_color(palette.brand_ink),
                                )
                            }),
                    ),
            )
            .child(
                column()
                    .w_full()
                    .items_center()
                    .px(px(landing::LANDING_GUTTER - landing::DOCK_GRAB_MARGIN))
                    .child(
                        column()
                            .relative()
                            .w_full()
                            .max_w(px(landing::conversation_dock_width(f32::MAX)))
                            .px(px(landing::DOCK_GRAB_MARGIN))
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
        }, "overlay": self.overlay.map(|overlay| match overlay {
            Overlay::Page(page) => page.id(), Overlay::Palette => "palette", Overlay::History => "history",
            Overlay::Appearance => "appearance", Overlay::Tray => "tray", Overlay::Workspaces => "workspaces",
            Overlay::TilingMenu => "tiling-menu",
            Overlay::ModelPicker => "model-picker",
            Overlay::Approval | Overlay::FooterApproval => "approval",
            Overlay::Reasoning => "reasoning", Overlay::UsageDetails => "usage-details",
        }), "session": tile.stored, "draft": editor.text, "compact": !editor.expanded && editor.text.is_empty(),
            "draftSelectionBytes": [selection.start, selection.end], "windowActive": window.is_window_active(),
            "archieGlass": self.archie.is_some(),
            "libraryCollection": self.library.collection(),
            "quotaRows": self.models.quotas.iter().map(|quota| [&quota.label, &quota.remaining()].map(String::to_owned)).collect::<Vec<_>>(),
            "overlayFocused": self.overlay.is_some_and(|mode| {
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
            "usageDecided": self.chrome.metrics.as_ref().map(|value| value.decided),
            "usageSend": self.chrome.metrics.as_ref().map(|value| value.send),
            "running": tile.running, "messages": tile.messages.iter().map(|msg| [msg.role.clone(), msg.text()]).collect::<Vec<_>>(),
            "stream": tile.stream, "layout": self.layout.label(), "flipped": self.flipped, "fullscreen": self.fullscreen,
            "tabs": self.tabs.len(), "dark": dark, "portal": !self.classic, "pageLoaded": match self.overlay {
                Some(Overlay::Page(page)) => matches!(self.page_data.0.get(&page), Some(Ok(content)) if content.warning.is_none()),
                _ => false,
            }, "bootDetails": self.boot_recovery.expanded.then(|| self.banner.as_deref()).flatten()})
    }

    pub(crate) fn set_tile_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.layout = layout;
        self.fullscreen = None;
        self.schedule_save(cx);
        cx.notify();
    }

    fn flip_tiles(&mut self, cx: &mut Context<Self>) {
        self.flipped = !self.flipped;
        self.fullscreen = None;
        self.schedule_save(cx);
        cx.notify();
    }

    fn fullscreen_tile(&mut self, cx: &mut Context<Self>) {
        self.fullscreen = if self.fullscreen.is_some() {
            None
        } else {
            Some(self.active)
        };
        cx.notify();
    }

    pub(crate) fn page_overlay(&self, page: Page, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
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
            .bg(palette.stage)
            .children(probe::region(&self.probe, "page", None))
            .child(
                row()
                    .flex_none()
                    .h(px(if self.classic { 40. } else { 58. }))
                    .justify_end()
                    .pr(px(if self.classic || cfg!(target_os = "macos") {
                        14.
                    } else {
                        landing::CAPTION_RESERVE + 6.
                    }))
                    .child(close),
            )
            .when(page == Page::Library, |overlay| overlay.child(self.library_page(palette, cx)))
            .when(page != Page::Library, |overlay| overlay.child(
                column()
                    .id("page-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .items_center()
                    .child(
                        column()
                            .w_full()
                            .max_w(px(980.))
                            .px(px(20.))
                            .pt(px(30.))
                            .gap(px(20.))
                            .child(heading(page.title(), 40.))
                            .child(if matches!(page, Page::Library | Page::Routines) {
                                self.workflow_body(page, palette, cx)
                            } else { match self.page_data.0.get(&page) {
                                None => muted("Loading…", palette),
                                Some(Err(message)) => muted(message.clone(), palette),
                                Some(Ok(content)) if content.rows.is_empty() => muted(page.empty(), palette),
                                Some(Ok(content)) => {
                                    column().children(content.rows.iter().map(|(title, detail)| {
                                        row()
                                            .min_h(px(40.))
                                            .justify_between()
                                            .gap(px(12.))
                                            .border_b_1()
                                            .border_color(palette.line)
                                            .child(div().child(title.clone()))
                                            .child(muted(detail.clone(), palette))
                                    }))
                                }
                            }}),
                    ),
            ))
    }

    fn workflow_body(&self, page: Page, palette: Palette, cx: &mut Context<Self>) -> Div {
        let retry = || {
            button("page-retry", "Retry", palette).on_click(cx.listener(move |app, _, window, cx| {
                app.overlay_focus.focus(window);
                app.load_page(page, cx);
                cx.notify();
            }))
        };
        let text = |key: String, value: String| transcript_text::TranscriptText {
            value,
            code: false,
            highlighting: None,
            paint: None,
            observe: self.probe.clone().map(|probe| (probe, key)),
        };
        match self.page_data.0.get(&page) {
            None => column().child(text("page-status".into(), "Loading…".into())),
            Some(Err(error)) => column().gap(px(8.)).items_start()
                .child(text("page-status".into(), page.read_error().into()))
                .child(muted(error.clone(), palette))
                .child(retry()),
            Some(Ok(content)) if content.rows.is_empty() => {
                column().child(text("page-status".into(), page.empty().into()))
            }
            Some(Ok(content)) => column()
                .when_some(content.warning.as_ref(), |body, warning| {
                    body.child(text("page-status".into(), warning.clone())).child(retry())
                })
                .children(content.rows.iter().enumerate().map(|(index, (title, detail))| {
                    column().w_full().py(px(8.)).border_b_1().border_color(palette.line)
                        .child(text(format!("page-row-{index}-title"), title.clone()))
                        .child(div().text_color(palette.muted)
                            .child(text(format!("page-row-{index}-detail"), detail.clone())))
                })),
        }
    }

    fn workspace_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![muted("Saved workspaces", palette).into_any_element()];
        rows.extend(
            self.workspaces
                .iter()
                .enumerate()
                .map(|(index, workspace)| {
                    row()
                        .justify_between()
                        .child(div().child(workspace.name.clone()))
                        .child(
                            button(("restore-layout", index), "Restore", palette).on_click(
                                cx.listener(move |app, _, window, cx| {
                                    app.restore_saved_layout(index, window, cx)
                                }),
                            ).relative().children(probe::region(&self.probe, format!("restore-workspace-{index}"), None)),
                        )
                        .into_any_element()
                }),
        );
        rows.push(
            button("save-workspace", "Save current workspace", palette)
                .on_click(cx.listener(|app, _, _, cx| app.save_workspace(cx)))
                .into_any_element(),
        );
        rows
    }

    fn overlay(&self, mode: Overlay, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = match mode {
            Overlay::Palette => "Command palette",
            Overlay::History => "History",
            Overlay::Appearance => "Settings / Appearance",
            Overlay::Tray => "Notifications",
            Overlay::Workspaces => "Session tiling",
            Overlay::Approval | Overlay::FooterApproval | Overlay::Reasoning | Overlay::TilingMenu | Overlay::ModelPicker => unreachable!(),
            Overlay::UsageDetails => "Help improve Hermes",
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
                .occlude()
                .min_h_0()
                .w(px(if mode == Overlay::Palette { 544. } else { 520. }))
                .max_w_full()
                .max_h(relative(0.86))
                .bg(palette.elevated)
                .border_1()
                .border_color(palette.line)
                .rounded(px(8.))
                .shadow_lg()
                .when(mode != Overlay::Palette, |card| card.child(
                    row()
                        .justify_between()
                        .p(px(20.))
                        .child(heading(label, 30.))
                        .child(
                            button("close-overlay", "×", palette)
                                .on_click(cx.listener(|app, _, w, cx| app.dismiss(w, cx))),
                        ),
                ))
                .when(mode == Overlay::Palette, |card| {
                    card.child(
                        div()
                            .ml(px(36.))
                            .mr(px(12.))
                            .mt(px(2.))
                            .child(self.palette_input.clone()),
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
                        .overflow_y_scroll()
                        .px(px(20.))
                        .pb(px(20.))
                        .when(mode == Overlay::Palette, |list| list.max_h(px(320.)).pb(px(0.)))
                        .gap(px(4.))
                        .children(match mode {
                            Overlay::Palette => self.palette_rows(palette, cx),
                            Overlay::History => self.session_rows(true, palette, cx),
                            Overlay::Appearance => self.appearance_rows(palette, cx),
                            Overlay::Tray => self.tray_rows(palette, cx),
                            Overlay::Workspaces => self.workspace_rows(palette, cx),
                            Overlay::UsageDetails => self.usage_details_rows(palette, cx),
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
                frame.items_end().justify_start().pl(px(RAIL))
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
                    .bg(gpui::black().opacity(0.42))
                    .on_click(cx.listener(|app, _, w, cx| app.dismiss(w, cx))),
            )
            .child(card)
    }

    fn palette_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.palette_input.read(cx).text.trim().to_lowercase();
        let mut items = Vec::new();
        if "new chat".contains(&query) {
            items.push(
                button("palette-new", "New chat", palette)
                    .on_click(cx.listener(|app, _, w, cx| app.new_chat(w, cx)))
                    .into_any_element(),
            );
        }
        for (label, route) in palette_pages()
            .into_iter()
            .filter(|(label, _)| label.to_lowercase().contains(&query))
        {
            items.push(
                button(label, label, palette)
                    .on_click(cx.listener(move |app, _, w, cx| app.show(route, w, cx)))
                    .into_any_element(),
            );
        }
        items
    }

    fn appearance_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut options = vec![div().p(px(8.)).child("Theme").into_any_element()];
        options.extend(self.archie_theme_rows(palette, cx));
        options.push(self.classic_setting(palette, cx));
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
        options.extend(self.usage_preference(palette, cx));
        options
    }

    fn tray_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut items = self
            .usage_tray_entry(palette, cx)
            .into_iter()
            .collect::<Vec<_>>();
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

fn palette_pages() -> Vec<(&'static str, Overlay)> {
    [
        ("History", Overlay::History),
        ("Appearance", Overlay::Appearance),
        ("Notifications", Overlay::Tray),
        ("Session tiling", Overlay::Workspaces),
    ]
    .into_iter()
    .chain(
        Page::ALL
            .into_iter()
            .map(|page| (page.title(), Overlay::Page(page))),
    )
    .collect()
}

fn render_message(
    message: &Message,
    palette: Palette,
    probe: Option<&probe::Probe>,
    highlighting: Option<(&Entity<crate::highlighting::Highlighting>, &App)>,
    running: bool,
) -> Div {
    let text = message.text();
    if text.is_empty() {
        return div();
    }
    match message.role.as_str() {
        "user" => row().justify_end().py(px(if running { 1. } else { landing::PROMPT_CLEARANCE })).child(
            div()
                .max_w(relative(0.60))
                .when(palette.classic, |bubble| bubble.w_full().max_w_full())
                .px(px(10.))
                .py(px(6.))
                .bg(palette.bubble)
                .rounded(px(6.))
                .text_size(px(landing::CHAT_TEXT))
                .line_height(px(landing::CHAT_LINE))
                .child(text),
        ),
        "assistant" => {
            let blocks = transcript::blocks(&text);
            if blocks.is_empty() {
                return div();
            }
            let body = column()
                .w_full()
                .gap(px(12.))
                .children(blocks.into_iter().map(|block| {
                    let (value, language) = match block {
                        Block::Paragraph(value) => (value, None),
                        Block::Code { text, language } => (text, Some(language)),
                    };
                    let request = highlighting
                        .zip(language)
                        .and_then(|((model, cx), language)| {
                            HighlightRequest::bounded(value, language, palette.dark)
                                .map(|key| (model, cx, key))
                        });
                    let paint = request
                        .as_ref()
                        .and_then(|(model, cx, key)| model.read(*cx).paint(key));
                    let code =
                        language.is_some() && !matches!(paint.as_deref(), Some(CodePaint::Prose));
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
                                .rounded(px(6.))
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
                        })
                }));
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

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::new(self.theme, window.appearance());
        let palette = if self.classic { palette.classic() } else { palette };
        let palette = self.archie.map_or(palette, |colors| colors.apply(palette));
        let size = window.viewport_size();
        let width = size.width;
        let status_available = !self.classic && width >= px(COMPACT) && size.height > px(480.);
        if !self.classic && self.overlay == Some(Overlay::FooterApproval) && (!status_available || !self.status_open)
        {
            self.overlay = None;
            self.focus_on_landing = true;
        }
        self.stage_height = px(self.shell_geometry(size).stage_height);
        self.tight_composer = width < px(COMPACT) || size.height <= px(480.);
        self.landing_focus = self.tile().draft.read(cx).focus.is_focused(window);
        if self.focus_on_landing {
            self.focus_on_landing = false;
            let focus = self.tile().draft.read(cx).focus.clone();
            window.on_next_frame(move |window, _| focus.focus(window));
            window.request_animation_frame();
        }
        let notifications = std::mem::take(&mut self.chrome.focus_notifications);
        let new_chat = std::mem::take(&mut self.chrome.focus_new_chat);
        let restore_card = std::mem::take(&mut self.chrome.restore_usage_card_focus);
        if self.overlay.is_none()
            && (notifications
                || new_chat
                || (restore_card && self.usage_card_focus.contains_focused(window, cx)))
        {
            let focus = if notifications && (width >= px(COMPACT) || self.sheet) {
                self.notifications_focus.clone()
            } else if !notifications && (self.sidebar_docked(width) || self.sheet) {
                self.new_chat_focus.clone()
            } else {
                self.tile().draft.read(cx).focus.clone()
            };
            window.on_next_frame(move |window, _| focus.focus(window));
            window.request_animation_frame();
        }
        self.portrait = tiling::portrait(
            self.portrait,
            Area {
                width: f32::from(width),
                height: f32::from(size.height),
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
            let hint = if self.boot == Boot::Reconnecting {
                "Reconnecting to Hermes…"
            } else if self.classic {
                "Start with a goal"
            } else if self.newcomer && tile.stored.is_none() {
                if self.rows.is_empty() {
                    landing::FIRST_PLACEHOLDER
                } else {
                    landing::RETURNING_PLACEHOLDER
                }
            } else {
                "Ask Hermes"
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
        if self.overlay == Some(Overlay::Palette) {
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
        if self.overlay == Some(Overlay::History) {
            tint_editor(&self.search.clone(), palette, cx);
        }
        div()
            .id("workspace")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(palette.canvas)
            .font_family("Mona Sans")
            .text_size(px(14.))
            .text_color(palette.ink)
            .track_focus(&self.focus)
            .key_context("Workspace")
            .tab_group()
            .on_action(cx.listener(|a, _: &NewChat, w, cx| a.new_chat(w, cx)))
            .on_action(cx.listener(|a, _: &NewTile, w, cx| a.new_tile(w, cx)))
            .on_action(cx.listener(|a, _: &CloseChat, w, cx| {
                if a.overlay.is_some() {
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
            .on_action(cx.listener(|a, _: &Notifications, w, cx| a.show(Overlay::Tray, w, cx)))
            .on_action(cx.listener(|a, _: &Cancel, w, cx| {
                if a.boot_recovery.visible {
                    a.boot_recovery.dismiss(w, &a.focus, cx);
                } else {
                    a.dismiss(w, cx);
                }
            }))
            .on_action(cx.listener(|a, _: &Compose, w, cx| {
                if a.overlay.is_none() && a.boot == Boot::Ready {
                    a.focus_draft(w, cx);
                }
            }))
            .on_action(cx.listener(|a, _: &Expand, w, cx| a.toggle_expanded(w, cx)))
            .on_action(cx.listener(|a, _: &Send, w, cx| {
                if a.overlay == Some(Overlay::ModelPicker) {
                    a.choose_first_model(w, cx);
                } else if a.overlay == Some(Overlay::Palette) {
                    let query = a.palette_input.read(cx).text.trim().to_lowercase();
                    if let Some((_, route)) = palette_pages()
                        .into_iter()
                        .find(|(label, _)| label.to_lowercase().contains(&query))
                    {
                        a.show(route, w, cx);
                    } else if "new chat".contains(&query) {
                        a.new_chat(w, cx);
                    }
                } else {
                    a.send_draft(w, cx);
                }
            }))
            .on_action(cx.listener(|a, _: &Back, w, cx| a.navigate(false, w, cx)))
            .on_action(cx.listener(|a, _: &Forward, w, cx| a.navigate(true, w, cx)))
            .on_action(cx.listener(|a, _: &NextTab, w, cx| a.cycle_tab(1, w, cx)))
            .on_action(cx.listener(|a, _: &PreviousTab, w, cx| a.cycle_tab(-1, w, cx)))
            .on_action(cx.listener(|a, _: &NextFocus, w, cx| {
                if a.overlay.is_some_and(Overlay::is_chrome_menu) {
                    return;
                }
                w.focus_next();
                if a.overlay.is_some() && !a.overlay_focus.contains_focused(w, cx) {
                    a.overlay_focus.focus(w);
                    w.focus_next();
                }
            }))
            .on_action(cx.listener(|a, _: &PreviousFocus, w, cx| {
                if a.overlay.is_some_and(Overlay::is_chrome_menu) {
                    return;
                }
                w.focus_prev();
                if a.overlay.is_some() && !a.overlay_focus.contains_focused(w, cx) {
                    a.overlay_focus.focus(w);
                    w.focus_next();
                }
            }))
            .child(if self.boot_recovery.visible {
                self.boot_recovery_panel(palette, window, cx).into_any_element()
            } else if self.classic {
                self.classic_workspace(palette, size, cx).into_any_element()
            } else {
                self.workspace(palette, size, cx).into_any_element()
            })
            .when(status_available && !self.boot_recovery.visible, |root| {
                root.child(self.status_bar_toggle(palette, cx))
                    .when(self.status_open, |view| {
                        view.child(
                            row()
                                .absolute()
                                .bottom(px(12.))
                                .right(px(35.))
                                .gap(px(9.))
                                .children(self.fork_quota_row(palette))
                                .children(self.session_cwd_chip(self.tile(), palette).map(|chip| {
                                    chip.h(px(20.))
                                        .px(px(4.))
                                        .rounded(px(6.))
                                        .bg(palette.elevated)
                                }))
                                .children(self.approval_chip(true, palette, cx)),
                        )
                    })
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
                if let Some((start, width)) = app.sash {
                    app.sidebar_width = (width + f32::from(event.position.x - start))
                        .clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                    cx.notify();
                }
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
                if let Some(Overlay::Page(page)) = self.overlay {
                    root.child(self.page_overlay(page, palette, cx).left(px(self.shell_geometry(size).rail)))
                } else {
                    root
                }
            })
            .when_some(
                self.overlay
                    .filter(|mode| !matches!(mode, Overlay::Page(_))),
                |root, mode| {
                    if mode.is_chrome_menu() {
                        root.child(self.chrome_menu(mode, palette, size, cx))
                    } else {
                        root.child(self.overlay(mode, palette, cx))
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
            })
    }
}
