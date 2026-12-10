use super::{Layout, SESSION_ROW_HEIGHT, button, column, muted, probe, row, row_title};
use crate::{
    portal_background::sidebar_surface,
    shell_widgets::{tooltip, tooltip_with},
    theme::Palette,
    workspace::{Boot, Overlay, Workspace, shell_state},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    landing,
    sidebar_motion::{self, Placement},
};
use std::time::Instant;

/// Group name for a sidebar row, so its hover reveals the row's action.
pub(crate) const ROW_GROUP: &str = "sidebar-row";
const ICON_BUTTON: f32 = 28.;
const ICON: f32 = 16.;
/// Space between a sidebar row's icon and its label.
const ROW_ICON_GAP: f32 = 10.;

fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘ {key}")
    } else {
        format!("Ctrl {key}")
    }
}

impl Workspace {
    /// Where the open sidebar goes in a window of `size`: beside the
    /// sessions, or over them when the window is too narrow to share.
    pub(super) fn sidebar_placement(&self, size: Size<Pixels>) -> Placement {
        let width = f32::from(size.width);
        let mut rail =
            landing::shell_geometry(width, f32::from(size.height), 0., self.status_open).rail;
        if self.archie.is_some() && rail > 0. {
            rail = crate::theme::ARCHIE_RAIL;
        }
        sidebar_motion::placement(width - rail, self.sidebar_width, crate::theme::SIDEBAR_MIN)
    }

    /// Once per frame, before layout: follow the open state (the docked
    /// toggle, or the sheet when the sidebar overlays) and advance the slide.
    pub(super) fn advance_sidebar(&mut self, size: Size<Pixels>, window: &mut Window) {
        let placement = self.sidebar_placement(size);
        let open = if placement.pushes() {
            self.sidebar
        } else {
            self.sidebar_sheet_open()
        };
        let now = Instant::now();
        let held = self
            .probe
            .as_ref()
            .is_some_and(|probe| probe.hold_sidebar_motion());
        let motion = &mut self.shell.sidebar_motion;
        if motion.open() != open {
            motion.set(open, now, !crate::shell_widgets::reduced_motion());
        }
        let frozen = held.then(|| motion.midpoint()).flatten();
        let progress = motion.progress(frozen.unwrap_or(now));
        let moving = frozen.is_some() || motion.moving(now);
        if moving {
            window.request_animation_frame();
        } else {
            motion.settle(now);
        }
        self.shell.sidebar_placement = Some(placement);
        // Whole pixels: a fractional edge shimmers the hairline as it moves.
        self.shell.sidebar_shown = (placement.width() * progress).round();
        self.shell.sidebar_moving = moving;
    }

    /// The width the sidebar takes from the sessions right now (0 while it
    /// is closed or overlaying).
    pub(super) fn pushed_sidebar_width(&self) -> f32 {
        match self.shell.sidebar_placement {
            Some(placement) if placement.pushes() => self.shell.sidebar_shown,
            _ => 0.,
        }
    }

    /// The sidebar at its animated width. Its contents keep their full width
    /// and slide out from the left edge, so its rows never re-wrap mid-slide.
    pub(super) fn sidebar_slot(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let full = self
            .shell
            .sidebar_placement
            .map_or(self.sidebar_width, Placement::width);
        // Over the sessions (a very narrow window) the glass tint alone would
        // let the chats' text show through: lay it on the opaque window color.
        let over = self
            .shell
            .sidebar_placement
            .is_some_and(|placement| !placement.pushes());
        div()
            .relative()
            .flex_none()
            .w(px(self.shell.sidebar_shown))
            .overflow_hidden()
            .when(over, |slot| slot.bg(palette.backdrop.opacity(1.)))
            .child(
                self.sidebar(palette, px(full), cx)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0(),
            )
    }

    pub(super) fn sidebar(
        &self,
        palette: Palette,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let online = self.boot != Boot::Offline && self.identity.is_some();
        let archived_view = self.shell.archived.open;
        let visible_rows = self
            .rows
            .iter()
            .filter(|row| !shell_state::is_blank(row))
            .count();
        let no_chats = !self.listing && visible_rows == 0 && self.parked_drafts.is_empty();
        // Glass and Walglass: a veil of the backdrop's hue, deeper than the
        // stage (the window blur softens what is under it). Portal keeps its
        // painted veil.
        (if self.archie.is_some() || palette.glass {
            div().relative().overflow_hidden().bg(palette.sidebar)
        } else {
            sidebar_surface(width, self.stage_height + px(48.), palette.dark, true)
        })
        .flex()
        .flex_col()
        .id("sessions-sidebar")
        .children(probe::region(&self.probe, "sidebar", None))
        .w(width)
        .flex_none()
        .child(
            div()
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .w(px(1.))
                .bg(palette.hairline),
        )
        .child(
            row()
                .h(px(52.))
                .flex_none()
                .pl(px(16.))
                .pr(px(12.))
                .gap(px(10.))
                .child(crate::brand::mark(palette.dark, 28.))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child(crate::brand::NAME),
                )
                .child(div().flex_1())
                .child(
                    row()
                        .gap(px(2.))
                        .flex_none()
                        .when(self.update_count() > 0, |actions| {
                            actions.child(
                                update_button(
                                    self.sidebar_icon_button(
                                        "sidebar-update",
                                        "download",
                                        "↓",
                                        rgb(0x171719).into(),
                                        palette,
                                    ),
                                    palette,
                                )
                                .child(update_badge(palette))
                                .tooltip(tooltip(
                                    if self.update_count() == 1 {
                                        "Update available"
                                    } else {
                                        "Updates available"
                                    },
                                    palette,
                                ))
                                .on_click(cx.listener(
                                    |app, _, window, cx| app.show(Overlay::Updates, window, cx),
                                )),
                            )
                        })
                        .child(
                            self.sidebar_icon_button(
                                "sidebar-settings",
                                "settings",
                                "",
                                palette.ink.opacity(0.75),
                                palette,
                            )
                            .tooltip(tooltip_with("Settings", Some(shortcut(",")), palette))
                            .on_click(cx.listener(
                                |app, _, window, cx| app.show(Overlay::Appearance, window, cx),
                            )),
                        ),
                ),
        )
        .child(div().px(px(12.)).child(self.sidebar_tiling(palette, cx)))
        .child(
            column()
                .mx(px(12.))
                .mt(px(10.))
                .gap(px(12.))
                .child(
                    button("new-chat", "", palette)
                        .track_focus(&self.new_chat_focus)
                        .h(px(38.))
                        .px(px(10.))
                        .rounded(px(8.))
                        .font_weight(FontWeight::MEDIUM)
                        // Transparent with a hairline; fills only on hover.
                        .border_color(palette.line)
                        // 10px between the icon and the label, as in the other
                        // sidebar rows. A margin, not the row's gap: the gap
                        // never reached this button's children.
                        .relative()
                        .children(probe::region(&self.probe, "new-chat", None))
                        .child(crate::icons::icon("message", palette.ink, ICON))
                        .child(
                            div()
                                .relative()
                                .ml(px(ROW_ICON_GAP))
                                .children(probe::region(&self.probe, "new-chat-label", None))
                                .child("New chat"),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .font_family("JetBrains Mono")
                                .text_size(px(11.))
                                .text_color(palette.muted)
                                .child(shortcut("N")),
                        )
                        .on_click(cx.listener(|app, _, window, cx| app.new_chat(window, cx))),
                )
                .when(!online, |column| {
                    column.child(
                        row()
                            .gap(px(8.))
                            .px(px(4.))
                            .child(div().size(px(5.)).rounded_full().bg(palette.muted))
                            .child(muted(self.machine_status(), palette).text_size(px(12.))),
                    )
                }),
        )
        .child(
            column()
                .id(if archived_view {
                    "archived-rows"
                } else {
                    "session-rows"
                })
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .px(px(8.))
                .pt(px(8.))
                .pb(px(16.))
                .when(archived_view, |list| {
                    list.children(self.archived_rows(palette, cx))
                })
                .when(!archived_view, |list| {
                    list.children(self.session_rows(false, palette, cx))
                        .when(no_chats, |list| {
                            list.child(
                                muted("No chats yet", palette)
                                    .px(px(10.))
                                    .py(px(8.))
                                    .text_size(px(12.)),
                            )
                        })
                        .children(self.archived_entry(palette, cx))
                }),
        )
    }

    fn sidebar_icon_button(
        &self,
        id: &'static str,
        icon: &'static str,
        fallback: &'static str,
        ink: Hsla,
        palette: Palette,
    ) -> Stateful<Div> {
        button(id, "", palette)
            .relative()
            .size(px(ICON_BUTTON))
            .flex_none()
            .px(px(0.))
            .rounded(px(6.))
            .justify_center()
            .children(probe::region(&self.probe, id, None))
            .child(crate::theme::icon(icon, fallback, ink, ICON, true))
    }

    fn sidebar_tiling(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        // The tiling controls of Electron's features/tiling/controls.tsx, in
        // Pantheon's icon set at 16px. Fullscreen-tile, save/restore workspaces and
        // re-tile live in the command palette (Ctrl+P).
        let glyph = palette.ink.opacity(0.70);
        let icon_button = |id, icon: &str| {
            button(id, "", palette)
                .relative()
                .size(px(ICON_BUTTON))
                .flex_none()
                .px(px(0.))
                .rounded(px(6.))
                .justify_center()
                .child(crate::theme::icon(icon, "", glyph, ICON, true))
        };
        row()
            .pt(px(4.))
            .gap(px(2.))
            .children(
                [
                    (Layout::Grid, "layout-grid", "Grid"),
                    (Layout::Master, "layout-master", "Master"),
                    (Layout::Dwindle, "layout-dwindle", "Dwindle"),
                    (Layout::Columns, "layout-columns", "Columns"),
                ]
                .into_iter()
                .map(|(layout, glyph, name)| {
                    icon_button(layout.label(), glyph)
                        .children(probe::region(
                            &self.probe,
                            format!("layout-{}", layout.label()),
                            None,
                        ))
                        .when(
                            self.layout == layout && self.fullscreen.is_none(),
                            |button| button.bg(palette.selected),
                        )
                        .tooltip(tooltip(format!("{name} layout"), palette))
                        .on_click(cx.listener(move |app, _, _, cx| app.set_tile_layout(layout, cx)))
                }),
            )
            .child(div().w(px(1.)).h(px(16.)).mx(px(4.)).bg(palette.hairline))
            .child(
                icon_button("flip-layout", "swap")
                    .children(probe::region(&self.probe, "flip", None))
                    .when(self.flipped, |button| button.bg(palette.selected))
                    .tooltip(tooltip_with("Flip layout", Some("Ctrl Alt /"), palette))
                    .on_click(cx.listener(|app, _, _, cx| app.flip_tiles(cx))),
            )
    }

    /// The quiet entry at the end of the chat list that opens Archived.
    /// Hidden until the gateway proves it can list archived chats.
    fn archived_entry(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.shell.archived.supported == Some(true)).then(|| {
            button("sidebar-archived", "", palette)
                .relative()
                .mt(px(12.))
                .h(px(36.))
                .w_full()
                .flex_none()
                .rounded(px(8.))
                .text_size(px(13.))
                .text_color(palette.muted)
                .children(probe::region(&self.probe, "sidebar-archived", None))
                .child(crate::icons::icon("archive", palette.muted, ICON))
                .child(div().ml(px(ROW_ICON_GAP)).child("Archived"))
                .on_click(cx.listener(|app, _, _, cx| app.open_archived(true, cx)))
                .into_any_element()
        })
    }

    fn archived_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let archived = &self.shell.archived;
        let mut rows = vec![
            row()
                .h(px(36.))
                .flex_none()
                .gap(px(6.))
                .mb(px(4.))
                .child(
                    button("archived-back", "", palette)
                        .relative()
                        .size(px(ICON_BUTTON))
                        .px(px(0.))
                        .rounded(px(6.))
                        .justify_center()
                        .children(probe::region(&self.probe, "archived-back", None))
                        .child(crate::theme::icon(
                            "chevron-left",
                            "‹",
                            palette.ink.opacity(0.75),
                            ICON,
                            true,
                        ))
                        .tooltip(tooltip("Back to chats", palette))
                        .on_click(cx.listener(|app, _, _, cx| app.open_archived(false, cx))),
                )
                .child(
                    div()
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child("Archived"),
                )
                .into_any_element(),
        ];
        for session in &archived.rows {
            let sid = shell_state::session_id(session);
            let title = session.display_title();
            rows.push(self.session_row(sid, title, None, None, RowAction::Restore, palette, cx));
        }
        let note = |text: SharedString| {
            muted(text, palette)
                .flex_none()
                .px(px(10.))
                .py(px(8.))
                .text_size(px(12.))
                .into_any_element()
        };
        if let Some(error) = &archived.error {
            rows.push(note(
                format!("Couldn't load archived chats. {error}").into(),
            ));
            rows.push(
                button("archived-retry", "Try again", palette)
                    .flex_none()
                    .mx(px(4.))
                    .text_size(px(13.))
                    .on_click(cx.listener(|app, _, _, cx| app.list_archived(false, cx)))
                    .into_any_element(),
            );
        } else if archived.loading && archived.rows.is_empty() {
            rows.push(note("Loading…".into()));
        } else if archived.rows.is_empty() {
            rows.push(note(
                // Only promise the 24-hour sweep when the backend really runs it.
                if self.shell.auto_archive.supported == Some(true) && self.auto_archive_on() {
                    "Nothing archived. Chats you archive, or leave for 24 hours, land here."
                } else {
                    "Nothing archived. Chats you archive land here."
                }
                .into(),
            ));
        } else if archived.cursor.is_some() && !archived.loading {
            rows.push(
                button("archived-more", "Load more", palette)
                    .flex_none()
                    .text_size(px(13.))
                    .on_click(cx.listener(|app, _, _, cx| app.list_archived(true, cx)))
                    .into_any_element(),
            );
        }
        rows
    }

    /// One 40px chat row: title, optional trailing status, and hover actions
    /// (an optional `control`, then archive or restore) that replace the
    /// status while the row is hovered.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn session_row(
        &self,
        sid: String,
        title: String,
        status: Option<AnyElement>,
        control: Option<AnyElement>,
        action: RowAction,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.tile().stored.as_deref() == Some(sid.as_str());
        let busy = self.shell.archived.busy.contains(&sid);
        let (icon, label, archive) = match action {
            RowAction::Archive => ("archive", "Archive", true),
            RowAction::Restore => ("unarchive", "Restore to chats", false),
        };
        let action_id = SharedString::from(format!("{}:{sid}", icon));
        let open_sid = sid.clone();
        let open_title = title.clone();
        button(SharedString::from(format!("stored:{sid}")), "", palette)
            // A scroll column has a definite height, so shrinkable rows with
            // overflow (min-height 0) collapsed once history outgrew it.
            .h(px(SESSION_ROW_HEIGHT))
            .w_full()
            .flex_none()
            .gap(px(8.))
            .rounded(px(8.))
            .relative()
            .group(ROW_GROUP)
            .children(probe::region(&self.probe, format!("stored:{sid}"), None))
            .when(selected, |item| item.bg(palette.selected))
            .when(busy, |item| item.opacity(0.5))
            .child(row_title(title))
            .when_some(status, |item, status| {
                item.child(
                    row()
                        .flex_none()
                        .gap(px(8.))
                        .group_hover(ROW_GROUP, |style| style.invisible())
                        .child(status),
                )
            })
            .child(
                row()
                    .absolute()
                    .right(px(6.))
                    .top_0()
                    .bottom_0()
                    .gap(px(2.))
                    .invisible()
                    .group_hover(ROW_GROUP, |style| style.visible())
                    .children(control)
                    .child(
                        button(action_id.clone(), "", palette)
                            .relative()
                            .size(px(24.))
                            .px(px(0.))
                            .rounded(px(6.))
                            .justify_center()
                            .children(probe::region(&self.probe, action_id.to_string(), None))
                            .child(crate::theme::icon(
                                icon,
                                "",
                                palette.ink.opacity(0.8),
                                ICON,
                                true,
                            ))
                            .tooltip(tooltip(label, palette))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                cx.stop_propagation();
                                app.archive_session(sid.clone(), archive, cx);
                                // The row (and this button) leaves the list.
                                app.focus_draft(window, cx);
                            })),
                    ),
            )
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_stored(open_sid.clone(), open_title.clone(), window, cx)
            }))
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum RowAction {
    Archive,
    Restore,
}

/// The update button is a white key in both themes (the gear's size), so an
/// available update reads at a glance without the old brand-blue fill.
fn update_button(button: Stateful<Div>, palette: Palette) -> Stateful<Div> {
    let white = gpui::white();
    button
        .bg(white)
        .border_color(if palette.dark { white } else { palette.line })
        .hover(move |style| style.bg(white.opacity(0.86)))
}

/// A small dot on the update button's corner: there is something to install.
fn update_badge(palette: Palette) -> Div {
    div()
        .absolute()
        .top(px(-3.))
        .right(px(-3.))
        .size(px(9.))
        .rounded_full()
        .bg(palette.brand_ink)
        .border_2()
        .border_color(palette.backdrop.opacity(1.))
}
