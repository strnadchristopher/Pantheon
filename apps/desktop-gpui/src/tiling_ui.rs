use crate::{
    probe,
    theme::{Palette, SIDEBAR_MAX, SIDEBAR_MIN},
    ui::{button, muted, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    landing,
    tiling::{self, Area, Direction, Layout, Rect},
};

pub(super) struct SidebarDrag {
    start: Pixels,
    sidebar_width: f32,
    master_width: Option<(f32, f32)>,
}

impl Workspace {
    pub(super) fn cycle_layout(&mut self, cx: &mut Context<Self>) {
        let layouts = &self.tiling_preferences.layouts;
        let index = layouts
            .iter()
            .position(|layout| *layout == self.layout)
            .unwrap_or(0);
        self.set_tile_layout(layouts[(index + 1) % layouts.len()], cx);
    }

    fn tile_arrangement(&self, size: Size<Pixels>) -> (tiling::Node, Area) {
        let ids = self.tabs.iter().map(|tile| tile.key).collect::<Vec<_>>();
        let shell = self.shell_geometry(size);
        let area = Area {
            width: shell.stage_width.max(1.),
            height: (shell.stage_height
                + if self.classic {
                    0.
                } else {
                    landing::CHAT_BAR_HEIGHT
                })
            .max(1.),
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
        (node, area)
    }

    pub(super) fn tile_area(
        &self,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        let (node, area) = self.tile_arrangement(size);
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
                        let header = if !self.classic && bounds.y == 0. {
                            landing::CHAT_BAR_HEIGHT
                        } else {
                            28.
                        };
                        let caption_edge = header == landing::CHAT_BAR_HEIGHT
                            && bounds.x + bounds.area.width >= area.width - 0.5;
                        Some(
                            self.chat_surface(
                                tile,
                                palette,
                                Some((index + 1, header, caption_edge)),
                                header_only,
                                cx,
                            )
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

    pub(super) fn sidebar_sash(&self, size: Size<Pixels>, cx: &mut Context<Self>) -> Stateful<Div> {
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
                cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                    let (node, area) = app.tile_arrangement(size);
                    let master_width = match node {
                        tiling::Node::Split {
                            axis: tiling::Axis::Row,
                            weights,
                            ..
                        } if app.layout == Layout::Master
                            && app.fullscreen.is_none()
                            && weights.len() == 2 =>
                        {
                            Some((
                                area.width,
                                area.width * weights[0] / weights.iter().sum::<f32>(),
                            ))
                        }
                        _ => None,
                    };
                    app.sash = Some(SidebarDrag {
                        start: event.position.x,
                        sidebar_width: app.sidebar_width,
                        master_width,
                    });
                    cx.stop_propagation();
                }),
            )
    }

    pub(super) fn drag_sidebar(&mut self, position: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = &self.sash else { return };
        self.sidebar_width =
            (drag.sidebar_width + f32::from(position - drag.start)).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        if let Some((width, master)) = drag.master_width {
            // The sidebar sash borrows from the adjacent master track.
            let delta = (self.sidebar_width - drag.sidebar_width).min((master - 320.).max(0.));
            self.sidebar_width = drag.sidebar_width + delta;
            self.master_ratio = ((master - delta) / (width - delta)).clamp(0.15, 0.85);
        }
        self.sidebar_width_dirty = true;
        cx.notify();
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

    pub(crate) fn set_tile_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        if !self.tiling_preferences.layouts.contains(&layout) {
            return;
        }
        self.layout = layout;
        self.fullscreen = None;
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn flip_tiles(&mut self, cx: &mut Context<Self>) {
        self.flipped = !self.flipped;
        self.fullscreen = None;
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn fullscreen_tile(&mut self, cx: &mut Context<Self>) {
        self.fullscreen = if self.fullscreen.is_some() {
            None
        } else {
            Some(self.active)
        };
        cx.notify();
    }

    pub(super) fn workspace_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = vec![muted("Saved workspaces", palette).into_any_element()];
        rows.extend(self.workspaces.iter().enumerate().map(|(index, _)| {
            row()
                .justify_between()
                .gap(px(8.))
                .when_some(self.workspace_names.get(index), |row, editor| {
                    row.child(
                        div()
                            .flex_1()
                            .relative()
                            .px(px(8.))
                            .bg(palette.composer)
                            .border_1()
                            .border_color(palette.line)
                            .rounded(px(4.))
                            .children(probe::region(
                                &self.probe,
                                format!("workspace-name-{index}"),
                                None,
                            ))
                            .child(editor.clone()),
                    )
                })
                .child(
                    button(("restore-layout", index), "Restore", palette)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.restore_saved_layout(index, window, cx)
                        }))
                        .relative()
                        .children(probe::region(
                            &self.probe,
                            format!("restore-workspace-{index}"),
                            None,
                        )),
                )
                .child(
                    button(("update-workspace", index), "Update", palette).on_click(
                        cx.listener(move |app, _, _, cx| app.update_workspace(index, cx)),
                    ),
                )
                .child(
                    button(("delete-workspace", index), "Delete", palette).on_click(
                        cx.listener(move |app, _, _, cx| app.delete_workspace(index, cx)),
                    ),
                )
                .into_any_element()
        }));
        rows.push(
            button("save-workspace", "Save current workspace", palette)
                .on_click(cx.listener(|app, _, _, cx| app.save_workspace(cx)))
                .into_any_element(),
        );
        rows.push(muted("Layouts", palette).py(px(8.)).into_any_element());
        rows.extend(Layout::ALL.map(|layout| {
            let on = self.tiling_preferences.layouts.contains(&layout);
            let name = match layout {
                Layout::Grid => "Grid",
                Layout::Master => "Master",
                Layout::Dwindle => "Dwindle",
                Layout::Columns => "Columns",
            };
            button(("tiling-mode", layout as usize), name, palette)
                .justify_between()
                .child(muted(if on { "On" } else { "Off" }, palette))
                .on_click(cx.listener(move |app, _, _, cx| {
                    let enabled = &app.tiling_preferences.layouts;
                    let choices: Vec<_> = Layout::ALL
                        .into_iter()
                        .filter(|candidate| {
                            if *candidate == layout {
                                !on
                            } else {
                                enabled.contains(candidate)
                            }
                        })
                        .collect();
                    if let Some(first) = choices.first().copied() {
                        app.tiling_preferences.layouts = choices;
                        if !app.tiling_preferences.layouts.contains(&app.layout) {
                            app.set_tile_layout(first, cx);
                        }
                        app.schedule_save(cx);
                        cx.notify();
                    }
                }))
                .into_any_element()
        }));
        rows.push(
            button(
                "tiling-follow-orientation",
                "Follow window orientation",
                palette,
            )
            .justify_between()
            .child(muted(
                if self.tiling_preferences.follow_orientation {
                    "On"
                } else {
                    "Off"
                },
                palette,
            ))
            .on_click(cx.listener(|app, _, _, cx| {
                app.tiling_preferences.follow_orientation =
                    !app.tiling_preferences.follow_orientation;
                app.schedule_save(cx);
                cx.notify();
            }))
            .into_any_element(),
        );
        rows.push(
            muted("Keyboard shortcuts", palette)
                .py(px(8.))
                .into_any_element(),
        );
        rows.extend(
            [
                ("New chat in a new tile", "Ctrl+Alt+Enter"),
                ("Next layout", "Ctrl+Alt+Space"),
                ("Flip orientation", "Ctrl+Alt+/"),
                ("Toggle fullscreen tile", "Ctrl+Alt+F"),
                ("Workspaces and settings", "Ctrl+Alt+O"),
            ]
            .map(|(label, shortcut)| {
                row()
                    .justify_between()
                    .px(px(8.))
                    .py(px(6.))
                    .child(label)
                    .child(muted(shortcut, palette))
                    .into_any_element()
            }),
        );
        rows
    }

    pub(super) fn navigate_tiles(
        &mut self,
        direction: Direction,
        swap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (node, area) = self.tile_arrangement(window.viewport_size());
        let mut rects = Vec::new();
        node.rects(Rect { x: 0., y: 0., area }, &mut rects);
        let Some(target) = tiling::neighbor(&rects, self.active, direction) else {
            return;
        };
        if swap {
            let from = self
                .tabs
                .iter()
                .position(|tile| tile.key == self.active)
                .expect("active tile");
            let to = self
                .tabs
                .iter()
                .position(|tile| tile.key == target)
                .expect("neighbor tile");
            self.tabs.swap(from, to);
            self.fullscreen = None;
            self.schedule_save(cx);
            cx.notify();
        } else {
            if self.fullscreen.is_some() {
                self.fullscreen = Some(target);
            }
            self.select(target, window, cx);
        }
    }

    pub(super) fn promote_tile(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tile| tile.key == self.active) {
            self.tabs[..=index].rotate_right(1);
            self.fullscreen = None;
            self.schedule_save(cx);
            cx.notify();
        }
    }
}
