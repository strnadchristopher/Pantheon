use crate::{
    probe,
    shell_widgets::tooltip_with,
    theme::{Palette, SIDEBAR_MAX, SIDEBAR_MIN},
    ui::{button, column, muted, row, row_title},
    workspace::{TILE_LIMIT_NOTICE, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    landing,
    tiling::{self, Area, Direction, Layout, Rect},
};

/// Header height for tiles below the top row (the top row uses the full
/// chat bar height so titles line up with the sidebar header).
const LOWER_HEADER: f32 = 36.;

/// 1px separators wherever tiles meet. Each tile paints only its right and
/// bottom edges, and only where another tile continues past them, so every
/// internal seam is drawn exactly once and the stage's outer edge never is.
fn seams(rects: &[(u64, Rect)], area: Area) -> Vec<Div> {
    seam_lines(rects, area)
        .into_iter()
        .map(|[left, top, width, height]| {
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
        })
        .collect()
}

/// `[left, top, width, height]` of every seam, in whole pixels.
fn seam_lines(rects: &[(u64, Rect)], area: Area) -> Vec<[f32; 4]> {
    let mut lines = Vec::new();
    for (_, bounds) in rects {
        let (left, top) = (bounds.x.round(), bounds.y.round());
        let right = (bounds.x + bounds.area.width).round();
        let bottom = (bounds.y + bounds.area.height).round();
        if right <= left || bottom <= top {
            continue;
        }
        if right < area.width.round() {
            lines.push([right - 1., top, 1., bottom - top]);
        }
        if bottom < area.height.round() {
            lines.push([left, bottom - 1., right - left, 1.]);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that would bring gpui's `test` macro over `#[test]`.
    use super::{Area, Layout, Rect, seam_lines, tiling};

    fn rects(layout: Layout, count: u64) -> (Vec<(u64, Rect)>, Area) {
        let area = Area {
            width: 900.,
            height: 760.,
        };
        let ids = (1..=count).collect::<Vec<_>>();
        let node = tiling::arrangement(layout, &ids, area, false, false, 0.55);
        let mut out = Vec::new();
        node.rects(Rect { x: 0., y: 0., area }, &mut out);
        (out, area)
    }

    #[test]
    fn one_tile_has_no_seams() {
        let (r, area) = rects(Layout::Grid, 1);
        assert!(seam_lines(&r, area).is_empty());
    }

    #[test]
    fn every_internal_edge_is_painted_once_and_outer_edges_never() {
        for layout in Layout::ALL {
            for count in 2..=4 {
                let (r, area) = rects(layout, count);
                let lines = seam_lines(&r, area);
                assert!(!lines.is_empty(), "{layout:?} x{count}");
                for [left, top, width, height] in &lines {
                    assert!(*width == 1. || *height == 1.);
                    assert!(*left >= 0. && *top >= 0.);
                    assert!(left + width <= area.width && top + height <= area.height);
                    // Never on the stage's outer right/bottom edge.
                    assert!(left + width < area.width || *width > 1.);
                    assert!(top + height < area.height || *height > 1.);
                }
                // No two seams of the same orientation overlap.
                for (i, a) in lines.iter().enumerate() {
                    for b in &lines[i + 1..] {
                        let same_axis = (a[2] == 1.) == (b[2] == 1.);
                        let overlap = a[0] < b[0] + b[2]
                            && b[0] < a[0] + a[2]
                            && a[1] < b[1] + b[3]
                            && b[1] < a[1] + a[3];
                        assert!(!(same_axis && overlap), "{layout:?} x{count}: {a:?} {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn two_columns_share_one_vertical_seam() {
        let (r, area) = rects(Layout::Columns, 2);
        assert_eq!(seam_lines(&r, area), vec![[449., 0., 1., 760.]]);
    }
}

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
        let ids = self.layout_keys();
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

    pub(super) fn advance_panes(&mut self, size: Size<Pixels>, now: std::time::Instant) -> bool {
        if self.classic
            || !self.shows_session_stage()
            || self.board_covers()
            || self.screen.open
            || self.layout_count() == 0
        {
            self.shell.pane_layout = None;
            self.shell.pane_reflow = Default::default();
            return false;
        }
        let (node, area) = self.tile_arrangement(size);
        let mut target = Vec::new();
        node.rects(
            Rect {
                x: 0.,
                y: 0.,
                area: Area {
                    width: 1.,
                    height: 1.,
                },
            },
            &mut target,
        );
        self.shell.pane_layout = Some((node, area));
        let animate = !crate::shell_widgets::reduced_motion()
            && self.fullscreen.is_none()
            && self.sash.is_none()
            && self.master_drag.is_none()
            && self.right_sidebar.drag.is_none();
        self.shell.pane_reflow.update(target, now, animate);
        self.shell.pane_reflow.moving()
    }

    pub(super) fn tile_area(
        &self,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        let fallback;
        let (node, area) = if let Some(layout) = &self.shell.pane_layout {
            layout
        } else {
            fallback = self.tile_arrangement(size);
            &fallback
        };
        let area = *area;
        let mut rects = Vec::new();
        if self.classic {
            node.rects(Rect { x: 0., y: 0., area }, &mut rects);
        } else {
            rects.extend(self.shell.pane_reflow.shown().iter().map(|(key, bounds)| {
                (
                    *key,
                    Rect {
                        x: bounds.x * area.width,
                        y: bounds.y * area.height,
                        area: Area {
                            width: bounds.area.width * area.width,
                            height: bounds.area.height * area.height,
                        },
                    },
                )
            }));
        }
        let tiled = self.layout_count() > 1;
        self.shell.leading_tile.set(
            rects
                .iter()
                .find(|(_, bounds)| bounds.x < 0.5 && bounds.y < 0.5)
                .map(|(key, _)| *key),
        );
        let seams = seams(&rects, area)
            .into_iter()
            .map(|seam| seam.bg(palette.hairline))
            .collect::<Vec<_>>();
        let master_sash = if self.fullscreen.is_none()
            && self.layout == Layout::Master
            && !self.shell.pane_reflow.moving()
        {
            if let tiling::Node::Split { axis, weights, .. } = node {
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
                        let tile = self.tile_ref(key)?;
                        let header_only = self.fullscreen.is_some_and(|focused| key != focused);
                        let header = if self.classic {
                            LOWER_HEADER
                        } else {
                            landing::CHAT_BAR_HEIGHT
                                - bounds.y.clamp(0., landing::CHAT_BAR_HEIGHT - LOWER_HEADER)
                        };
                        let caption_edge = header == landing::CHAT_BAR_HEIGHT
                            && bounds.x + bounds.area.width >= area.width - 0.5;
                        if !header_only && self.is_home(tile) && self.oracle_view() {
                            // Oracle alone on the stage: its header over its conversation and
                            // the overview pane (`home-overview-v1`).
                            return Some(
                                column()
                                    .absolute()
                                    .left(px(bounds.x))
                                    .top(px(bounds.y))
                                    .w(px(bounds.area.width))
                                    .h(px(bounds.area.height))
                                    .child(self.chat_header(
                                        tile,
                                        header,
                                        caption_edge,
                                        palette,
                                        cx,
                                    ))
                                    .child(self.oracle_body(tile, palette, bounds.area.width, cx))
                                    .children(probe::region(
                                        &self.probe,
                                        format!("session-pane/{key}"),
                                        None,
                                    ))
                                    .into_any_element(),
                            );
                        }
                        Some(
                            self.chat_surface(
                                tile,
                                palette,
                                Some((tiled.then_some(index + 1), header, caption_edge)),
                                header_only,
                                cx,
                            )
                            .absolute()
                            .left(px(bounds.x))
                            .top(px(bounds.y))
                            .w(px(bounds.area.width))
                            .h(px(bounds.area.height))
                            .children(probe::region(
                                &self.probe,
                                format!("session-pane/{key}"),
                                None,
                            ))
                            .into_any_element(),
                        )
                    }),
            )
            .children(seams)
            .children(master_sash)
    }

    /// The one chat header: transparent, the chat's name and a close button.
    /// A lone chat and every tile wear it; the top-left one also offers the
    /// sidebar while it is hidden.
    pub(super) fn chat_header(
        &self,
        tile: &crate::workspace::Tile,
        height: f32,
        caption_edge: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = tile.key;
        let title = self.tile_title(tile);
        // The header carries the chat into any composer as `@session:`.
        let drag = tile
            .session
            .as_ref()
            .map(|session| session.stored_session_id.as_str())
            .or(tile.stored.as_deref())
            .and_then(|sid| {
                let profile = tile
                    .session
                    .as_ref()
                    .and_then(|session| session.info.profile_name.as_deref());
                self.session_drag(sid, &title, profile, palette)
            });
        let project = self.tile_project(tile);
        let bot = tile.canonical_bot_chat || self.is_home(tile);
        let active = key == self.stage_key() || self.layout_keys().len() == 1;
        let leading = !self.classic
            && !self.shell.sidebar_docked
            && self.shell.leading_tile.get() == Some(key);
        let name = crate::ui::pantheon_ui::chat_name(
            project.as_ref(),
            if bot && (self.is_home(tile) || title == "Bot Chat") {
                String::new()
            } else {
                title
            },
            if active { palette.ink } else { palette.muted },
            palette,
        )
        .when(project.is_some(), |name| {
            name.children(probe::region(
                &self.probe,
                format!("project-header/{key}"),
                None,
            ))
        })
        .text_size(crate::theme::scaled(13.))
        .font_weight(FontWeight::MEDIUM);
        let identity = if self.layout_full_notice == Some(key) && self.layout_count() >= 8 {
            // The notice shares the title's flexible space, leaving the actions their full size.
            row()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(18.))
                .line_height(px(18.))
                .overflow_hidden()
                .children(probe::region(&self.probe, "layout-full-notice", None))
                .child(
                    row_title(format!("Full · {TILE_LIMIT_NOTICE}"))
                        .id(("layout-full-notice", key as usize))
                        .text_size(crate::theme::scaled(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .tooltip(tooltip_with(TILE_LIMIT_NOTICE, None::<&str>, palette)),
                )
        } else {
            name
        };
        let icon_button = |id: ElementId, icon: &'static str| {
            button(id, "", palette)
                .relative()
                .size(px(28.))
                .flex_none()
                .px(px(0.))
                .rounded(px(6.))
                .justify_center()
                .child(crate::theme::icon(
                    icon,
                    "",
                    palette.ink.opacity(0.6),
                    16.,
                    true,
                ))
        };
        row()
            .id(("chat-header", key as usize))
            .when_some(drag, |header, drag| {
                header
                    .cursor(CursorStyle::OpenHand)
                    .on_drag(drag, crate::composer_ui::session_drag_preview)
            })
            .flex_none()
            .h(px(height))
            .relative()
            .children(probe::region(
                &self.probe,
                format!("chat-header/{key}"),
                None,
            ))
            .gap(px(6.))
            .pl(px(if leading { 8. } else { 16. }))
            .pr(px(8.))
            .when(bot, |header| {
                let ink = palette.brand_ink;
                header
                    .children(probe::region(
                        &self.probe,
                        format!("bot-chat-header/{key}"),
                        None,
                    ))
                    .child(div().absolute().inset_0().bg(linear_gradient(
                        90.,
                        linear_color_stop(ink.opacity(if palette.dark { 0.12 } else { 0.09 }), 0.),
                        linear_color_stop(ink.opacity(0.0), 1.),
                    )))
                    .child(div().absolute().left_0().right_0().bottom_0().h(px(1.)).bg(
                        linear_gradient(
                            90.,
                            linear_color_stop(ink.opacity(0.28), 0.),
                            linear_color_stop(ink.opacity(0.025), 1.),
                        ),
                    ))
            })
            .when(leading, |header| {
                header.child(
                    icon_button("show-sidebar".into(), "layout-sidebar-left")
                        // The only way back to the sidebar by mouse: give it a
                        // resting fill so it reads as a button, not decoration.
                        .bg(palette.ink.opacity(if palette.dark { 0.08 } else { 0.06 }))
                        .track_focus(&self.show_sidebar_focus)
                        .children(probe::region(
                            &self.probe,
                            "show-sidebar",
                            Some(probe::Control {
                                role: "button",
                                name: "Show sidebar".into(),
                                focus: self.show_sidebar_focus.clone(),
                                disabled: false,
                            }),
                        ))
                        .tooltip(tooltip_with(
                            "Show sidebar",
                            Some(if cfg!(target_os = "macos") {
                                "⌘ D"
                            } else {
                                "Ctrl D"
                            }),
                            palette,
                        ))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.toggle_sidebar(window, cx);
                            // The button goes away with the click; keep typing.
                            app.focus_draft(window, cx);
                        })),
                )
            })
            .when(active && self.linked_to_home(tile), |header| {
                header.child(
                    icon_button("back-to-home".into(), "chevron-left")
                        .children(probe::region(&self.probe, "back-to-home", None))
                        .tooltip(tooltip_with("Back to Oracle", None::<&str>, palette))
                        .on_click(cx.listener(|app, _, window, cx| app.open_home(window, cx))),
                )
            })
            .when(bot, |header| {
                header.child(
                    row()
                        .relative()
                        .flex_none()
                        .gap(px(7.))
                        .children(probe::region(
                            &self.probe,
                            format!("bot-chat-identity/{key}"),
                            None,
                        ))
                        .child(crate::brand::eye(palette.ink, 24.))
                        .child(
                            div()
                                .text_size(crate::theme::scaled(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.ink)
                                .child(self.home_name().to_owned()),
                        )
                        .child(div().ml(px(5.)).w(px(34.)).h(px(1.)).bg(linear_gradient(
                            90.,
                            linear_color_stop(palette.ink.opacity(0.42), 0.),
                            linear_color_stop(palette.ink.opacity(0.), 1.),
                        ))),
                )
            })
            .children(self.subagent_lineage(tile, palette, cx))
            .child(identity)
            .when(active, |header| {
                header.children(self.screen_button(palette, cx))
            })
            // Oracle's overview pane (`home-overview-v1`), with a dot while it is away and
            // something needs the person.
            .when(self.is_home(tile) && self.oracle_view(), |header| {
                header.child(self.pane_toggle(
                    crate::workspace::manager::Pane::Oracle,
                    self.oracle_needs_you(),
                    palette,
                    cx,
                ))
            })
            .child(
                icon_button(("tile-header-close", key as usize).into(), "close")
                    .track_focus(&tile.close_focus)
                    .children(probe::region(
                        &self.probe,
                        format!("tile-close-{key}"),
                        Some(probe::Control {
                            role: "button",
                            name: "Close chat".into(),
                            focus: tile.close_focus.clone(),
                            disabled: false,
                        }),
                    ))
                    .tooltip(tooltip_with("Close chat", Some("Ctrl W"), palette))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        app.close_tile(key, w, cx);
                        // The clicked button is gone; hand focus to the draft.
                        app.focus_draft(w, cx);
                    })),
            )
            // The right sidebar has no closed rail; the top-right header opens
            // it. Rightmost, where the panel's own close button was, so a
            // second click after closing reopens it instead of closing the chat.
            .when(
                caption_edge && !self.classic && !self.right_sidebar.prefs.open,
                |header| {
                    header.child(
                        icon_button("rightbar-toggle".into(), "layout-sidebar-right")
                            .track_focus(&self.rightbar_toggle_focus)
                            .children(probe::region(
                                &self.probe,
                                "rightbar-toggle",
                                Some(probe::Control {
                                    role: "button",
                                    name: "Show right sidebar".into(),
                                    focus: self.rightbar_toggle_focus.clone(),
                                    disabled: false,
                                }),
                            ))
                            .tooltip(tooltip_with(
                                "Artifacts, changes and routines",
                                Some(if cfg!(target_os = "macos") {
                                    "⌘ Shift D"
                                } else {
                                    "Ctrl Shift D"
                                }),
                                palette,
                            ))
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.toggle_right_sidebar(cx);
                                // The opener goes away with the click; keep typing.
                                app.focus_draft(window, cx);
                            })),
                    )
                },
            )
            .when(caption_edge && cfg!(target_os = "macos"), |header| {
                header.child(div().w(px(8.)).flex_none())
            })
    }

    /// A Thrall (subagent) session's header names its parent, quietly, before the
    /// title: "Thrall of Release notes /". The parent's name opens (or
    /// focuses) the parent session. Read from the session itself, so it shows
    /// however the tile was opened, restored or reopened.
    fn subagent_lineage(
        &self,
        tile: &crate::workspace::Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let info = &tile.session.as_ref()?.info;
        let parent = hermes_desktop_gpui::activity_state::subagent_parent(
            info.source.as_deref(),
            info.parent_session_id.as_deref(),
        )?
        .to_owned();
        let known = info
            .parent_title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .or_else(|| self.known_session_title(&parent));
        let (lead, name) = hermes_desktop_gpui::activity_state::parent_label(known);
        let key = tile.key;
        let openable = !parent.is_empty();
        // The parent's tab is titled by its own resume; until then, its name.
        let title = known.unwrap_or("Parent session").trim().to_owned();
        Some(
            row()
                .relative()
                .flex_shrink()
                .min_w(px(0.))
                .max_w(relative(0.5))
                .gap(px(4.))
                .text_size(crate::theme::scaled(12.))
                .children(probe::region(
                    &self.probe,
                    format!("subagent-header/{key}"),
                    None,
                ))
                .child(
                    div()
                        .flex_none()
                        .text_color(palette.muted.opacity(0.8))
                        .child(lead),
                )
                .child(
                    div()
                        .id(("subagent-parent", key as usize))
                        .relative()
                        .flex_shrink()
                        .min_w_0()
                        .line_clamp(1)
                        .text_ellipsis()
                        .text_color(palette.muted)
                        .children(probe::region(
                            &self.probe,
                            format!("subagent-parent/{key}"),
                            None,
                        ))
                        .child(name)
                        .when(openable, |link| {
                            link.cursor_pointer()
                                .hover(move |s| s.text_color(palette.ink))
                                .tooltip(tooltip_with(
                                    "Open the parent session",
                                    None::<&str>,
                                    palette,
                                ))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.open_stored(parent.clone(), title.clone(), window, cx);
                                    app.focus_draft(window, cx);
                                }))
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(2.))
                        .text_color(palette.muted.opacity(0.8))
                        .child("/"),
                )
                .into_any_element(),
        )
    }

    pub(super) fn sidebar_sash(&self, size: Size<Pixels>, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("sidebar-sash")
            .absolute()
            .left(px(self.shell.sidebar_shown - 4.))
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
            Some(self.stage_key())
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
            crate::shell_widgets::switch(("tiling-mode", layout as usize), name, on, palette)
                .on_toggle(self.act(cx, move |app, _, cx| {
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
            crate::shell_widgets::switch(
                "tiling-follow-orientation",
                "Follow window orientation",
                self.tiling_preferences.follow_orientation,
                palette,
            )
            .description("Stack tiles vertically when the window is taller than wide.")
            .on_toggle(self.act(cx, |app, _, cx| {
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
                ("Toggle sidebar", "Ctrl+D"),
                ("Toggle right sidebar", "Ctrl+Shift+D"),
                ("New chat in a new tile", "Ctrl+Alt+Enter"),
                ("Reopen closed chat", "Ctrl+Shift+T"),
                ("Next layout", "Ctrl+Alt+Space"),
                ("Flip orientation", "Ctrl+Alt+/"),
                ("Toggle fullscreen tile", "Ctrl+Alt+F"),
                ("Move between chats", "Ctrl+Alt+Arrows"),
                ("Move the tile", "Ctrl+Alt+Shift+Arrows"),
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
        let target = if swap {
            tiling::neighbor(&rects, self.active, direction)
        } else {
            let order = self.layout_keys();
            tiling::step(&rects, &order, self.active, direction)
        };
        let Some(target) = target else {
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
            // Typing in one chat's composer and moving on keeps the hands on
            // the keys: the next chat's composer takes focus (each tile keeps
            // its own draft).
            let typing = self.tile().draft.read(cx).focus.is_focused(window);
            if self.fullscreen.is_some() {
                self.fullscreen = Some(target);
            }
            self.select(target, window, cx);
            if typing {
                self.focus_draft(window, cx);
            }
        }
    }

    /// Ctrl+Alt+Arrow (and with Shift, move the tile). Inert under a sheet
    /// such as Settings or the palette, like Ctrl+Tab.
    pub(super) fn move_between_tiles(
        &mut self,
        direction: Direction,
        swap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_overlay().is_some() {
            return;
        }
        self.navigate_tiles(direction, swap, window, cx);
    }

    pub(super) fn promote_tile(&mut self, cx: &mut Context<Self>) {
        let key = self.stage_key();
        if let Some(index) = self.tabs.iter().position(|tile| tile.key == key) {
            self.tabs[..=index].rotate_right(1);
            self.fullscreen = None;
            self.schedule_save(cx);
            cx.notify();
        }
    }
}
