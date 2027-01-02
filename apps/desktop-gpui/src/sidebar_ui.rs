use super::{
    Layout, SESSION_ROW_HEIGHT, SESSION_ROW_PILLS, SESSION_ROW_TWO_LINE_HEIGHT, button, column,
    muted, probe, row,
};
use crate::{
    portal_background::sidebar_surface,
    scrollbar::Scrolls,
    shell_widgets::{tooltip, tooltip_with},
    theme::Palette,
    workspace::{Boot, Overlay, Workspace, shell_state},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    landing,
    sidebar_groups::GoalState,
    sidebar_motion::{self, Placement},
};
use std::time::Instant;

/// Group name for a sidebar row, so its hover reveals the row's action.
pub(crate) const ROW_GROUP: &str = "sidebar-row";
const ICON_BUTTON: f32 = 28.;
const ICON: f32 = 16.;
/// The update key's visible chip, centred in an ICON_BUTTON target.
const UPDATE_KEY: f32 = 20.;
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
        let online = (self.boot != Boot::Offline || self.link_lost())
            && self.identity.is_some()
            && !self.machines.sign_in_required;
        let archived_view = self.shell.archived.open;
        let visible_rows = self
            .rows
            .iter()
            .filter(|row| {
                !shell_state::is_blank(row) && !self.home_session(&shell_state::session_id(row))
            })
            .count();
        let no_chats = !self.listing
            && visible_rows == 0
            && !self.parked_drafts.iter().any(|draft| draft.listed());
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
                .child(crate::brand::wordmark(palette.dark, 28.))
                .child(div().flex_1())
                .child(
                    row().gap(px(2.)).flex_none().child(
                        self.sidebar_icon_button(
                            "hide-sidebar",
                            "sidebar-collapse",
                            palette.ink.opacity(0.75),
                            palette,
                        )
                        .tooltip(tooltip_with("Hide sidebar", Some(shortcut("D")), palette))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.toggle_sidebar(window, cx);
                        })),
                    ),
                ),
        )
        .child(div().px(px(12.)).child(self.sidebar_tiling(palette, cx)))
        .child(
            column()
                .mx(px(12.))
                .mt(px(10.))
                .gap(px(12.))
                .relative()
                .children(probe::region(&self.probe, "sidebar-fixed-header", None))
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
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .size(px(ICON))
                                .children(probe::region(&self.probe, "new-chat-icon", None))
                                .child(crate::icons::icon("message", palette.ink, ICON)),
                        )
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
                                .text_size(crate::theme::scaled(11.))
                                .text_color(palette.muted)
                                .child(shortcut("N")),
                        )
                        .on_click(cx.listener(|app, _, window, cx| app.new_chat(window, cx))),
                )
                // Search sits directly above Home; render order is also Tab order.
                .when(online && !archived_view, |column| {
                    column.child(self.sidebar_search_field(palette, cx))
                })
                .when(!online, |column| {
                    column.child(
                        row()
                            .gap(px(8.))
                            .px(px(4.))
                            .child(div().size(px(5.)).rounded_full().bg(palette.muted))
                            .child(
                                muted(self.machine_status(), palette)
                                    .text_size(crate::theme::scaled(12.)),
                            ),
                    )
                })
                .children(self.home_sidebar(palette, cx))
                .child(self.routines_navigation(palette, cx))
                .child(self.artifacts_navigation(palette, cx))
                .children(self.fleet_navigation(palette, cx))
                .children(self.projects_menu(palette, cx))
                // Above the list, not in it: scrolled chats must not carry Undo out of sight.
                .children(self.undo_row(palette, cx)),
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
                .when(!archived_view && self.sidebar_searching(), |list| {
                    list.children(self.sidebar_search_rows(palette, cx))
                })
                .when(!archived_view && !self.sidebar_searching(), |list| {
                    list.children(self.session_rows(false, palette, cx))
                        .when(no_chats, |list| {
                            list.child(
                                muted("No chats yet", palette)
                                    .px(px(10.))
                                    .py(px(8.))
                                    .text_size(crate::theme::scaled(12.)),
                            )
                        })
                        .children(self.archived_entry(palette, cx))
                })
                .scrollbar(palette),
        )
    }

    #[track_caller]
    fn sidebar_icon_button(
        &self,
        id: &'static str,
        icon: &'static str,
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
            .child(crate::theme::icon(icon, ink, ICON))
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
                .child(crate::theme::icon(icon, glyph, ICON))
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
                            self.tiling.layout == layout && self.tiling.fullscreen.is_none(),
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
                    .when(self.tiling.flipped, |button| button.bg(palette.selected))
                    .tooltip(tooltip_with("Flip layout", Some("Ctrl Alt /"), palette))
                    .on_click(cx.listener(|app, _, _, cx| app.flip_tiles(cx))),
            )
            .child(div().flex_1())
            .when_some(self.update_key_hint(), |row, hint| {
                row.child(
                    button("sidebar-update", "", palette)
                        .relative()
                        .size(px(ICON_BUTTON))
                        .flex_none()
                        .mr(px(6.))
                        .px(px(0.))
                        .rounded(px(6.))
                        .justify_center()
                        .children(probe::region(&self.probe, "sidebar-update", None))
                        .child(update_key(palette))
                        .tooltip(tooltip(hint, palette))
                        // Checks the offered channel again and downloads; restart stays a
                        // separate choice on Settings → Updates.
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.download_offered_updates(window, cx)
                        })),
                )
            })
            .child(
                self.sidebar_icon_button(
                    "sidebar-settings",
                    "settings",
                    palette.ink.opacity(0.75),
                    palette,
                )
                .when(self.errors.has_unread(), |gear| {
                    gear.child(error_dot(palette).children(probe::region(
                        &self.probe,
                        "settings-error-dot",
                        None,
                    )))
                })
                .tooltip(tooltip_with(
                    if self.errors.has_unread() {
                        "Settings · new errors"
                    } else {
                        "Settings"
                    },
                    Some(shortcut(",")),
                    palette,
                ))
                .on_click(
                    cx.listener(|app, _, window, cx| app.show(Overlay::Appearance, window, cx)),
                ),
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
                .text_size(crate::theme::scaled(13.))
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
                            palette.ink.opacity(0.75),
                            ICON,
                        ))
                        .tooltip(tooltip("Back to chats", palette))
                        .on_click(cx.listener(|app, _, _, cx| app.open_archived(false, cx))),
                )
                .child(
                    div()
                        .text_size(crate::theme::scaled(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child("Archived"),
                )
                .into_any_element(),
        ];
        for session in &archived.rows {
            let sid = shell_state::session_id(session);
            let view = self.row_view(session);
            rows.push(self.session_row(sid, view, None, None, RowAction::Restore, palette, cx));
        }
        let note = |text: SharedString| {
            muted(text, palette)
                .flex_none()
                .px(px(10.))
                .py(px(8.))
                .text_size(crate::theme::scaled(12.))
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
                    .text_size(crate::theme::scaled(13.))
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
                    .text_size(crate::theme::scaled(13.))
                    .on_click(cx.listener(|app, _, _, cx| app.list_archived(true, cx)))
                    .into_any_element(),
            );
        }
        rows
    }

    /// A section's heading: press it to fold the section away and again to bring it back.
    pub(crate) fn section_heading(
        &self,
        key: &str,
        label: &str,
        name: Div,
        first: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folded = self.ui_settings.section_collapsed(key);
        let section = key.to_owned();
        // Groups breathe: more air above a heading than below it.
        div()
            .w_full()
            .flex_none()
            .pt(px(if first { 0. } else { 12. }))
            .child(
                button(SharedString::from(format!("section:{key}")), "", palette)
                    .relative()
                    .w_full()
                    .h(px(28.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .children(probe::region(&self.probe, format!("group-{label}"), None))
                    .child(name.flex_1().min_w_0())
                    .child(crate::icons::icon(
                        if folded {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        palette.muted,
                        14.,
                    ))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.ui_settings.toggle_section(&section);
                        app.save_ui_settings(cx);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// A goal inside In Progress: its name, how many chats sit under it and the one state those
    /// chats add up to. A press folds it to this line.
    pub(crate) fn goal_heading(
        &self,
        key: &str,
        goal: &str,
        state: GoalState,
        count: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let small = |text: String| {
            div()
                .flex_none()
                .text_size(crate::theme::scaled(12.))
                .child(text)
        };
        let tone = match state {
            GoalState::Stalled => palette.ink,
            GoalState::Working | GoalState::Waiting => palette.muted,
        };
        let name = row()
            .gap(px(8.))
            .child(
                crate::ui::row_title(goal.to_owned())
                    .text_size(crate::theme::scaled(13.))
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(small(state.label().to_owned()).text_color(tone))
            .child(small(count.to_string()).text_color(palette.muted));
        self.section_heading(key, goal, name, true, palette, cx)
    }

    /// A project section's name, and how many of its chats are unread.
    pub(crate) fn project_group_name(
        &self,
        project: Option<&hermes_desktop_gpui::wire::ProjectRef>,
        label: &str,
        unread: usize,
        palette: Palette,
    ) -> Div {
        row()
            .gap(px(10.))
            .children(
                project.map(|project| {
                    self.project_badge(&project.id, &project.color, 7., 16., palette)
                }),
            )
            .child(
                crate::ui::row_title(label.to_owned())
                    .text_size(crate::theme::scaled(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.ink),
            )
            .when(unread > 0, |name| {
                name.child(
                    muted(format!("{unread} new"), palette).text_size(crate::theme::scaled(12.)),
                )
            })
    }

    /// One chat row: its project's and agent's pills over the title, optional trailing status, and hover actions
    /// (an optional `control`, then archive or restore) that replace the
    /// status while the row is hovered.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn session_row(
        &self,
        sid: String,
        view: crate::workspace::pantheon_state::RowView,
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
        let open_title = view.title.clone();
        let menu_open = self
            .pantheon
            .menu
            .as_ref()
            .is_some_and(|menu| menu.sid == sid);
        let renaming = self
            .pantheon
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.sid == sid);
        // Only live chats get the menu; archived rows keep Restore alone.
        let has_menu = archive;
        let note = self.pantheon.note(&sid).map(str::to_owned);
        let pills = (view.project.is_some() || view.agent.is_some()).then(|| {
            crate::ui::pantheon_ui::owner_pills(
                view.project.as_ref(),
                view.agent.as_deref(),
                palette,
            )
            .children(probe::region(&self.probe, format!("pills:{sid}"), None))
        });
        let has_pills = pills.is_some();
        let name = self.row_label(&sid, &view, selected, palette, cx);
        // The chat's newest action or message under its title (`session_latest`). Every row
        // keeps the second line's room once the gateway sends lines, so a line that arrives
        // or changes never moves a row.
        let two_lines = self.gateway_features.contains("session_latest");
        let line = view.line.clone().filter(|_| two_lines && !renaming);
        let bounds_store = self.pantheon.row_bounds.clone();
        let bounds_sid = sid.clone();
        let menu_sid = sid.clone();
        let key_sid = sid.clone();
        let right_sid = sid.clone();
        let more_id = SharedString::from(format!("more:{sid}"));
        let has_control = control.is_some();
        // Live chats get Pin beside Archive: the same optimistic, revision-fenced
        // change as the row menu's Pin, so the two can never disagree.
        let pinned = view.pinned;
        let pin_id = SharedString::from(format!("pin:{sid}"));
        let pin_sid = sid.clone();
        // Hover actions sit over the row's end; the title runs under them and
        // fades out just before the first one, rather than ellipsizing early.
        let actions = 1 + 2 * usize::from(has_menu) + usize::from(has_control);
        let clear = 6. + 26. * actions as f32 + 2.;
        let hovered = self.pantheon.hovered.as_deref() == Some(sid.as_str());
        let fade = (!renaming && (hovered || menu_open)).then_some(clear);
        let hover_sid = sid.clone();
        let drag = (!renaming && !busy && archive)
            .then(|| self.session_drag(&sid, &view.title, None, palette))
            .flatten();
        let row = button(SharedString::from(format!("stored:{sid}")), "", palette)
            .when_some(drag, |item, drag| {
                item.on_drag(drag, crate::composer_ui::session_drag_preview)
            })
            // A scroll column has a definite height, so shrinkable rows with
            // overflow (min-height 0) collapsed once history outgrew it.
            .h(px(if two_lines {
                SESSION_ROW_TWO_LINE_HEIGHT
            } else {
                SESSION_ROW_HEIGHT
            } + if has_pills { SESSION_ROW_PILLS } else { 0. }))
            .w_full()
            .flex_none()
            .gap(px(8.))
            .rounded(px(8.))
            .relative()
            .group(ROW_GROUP)
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(12.))
                    .right(px(10.))
                    .h(px(1.))
                    .bg(palette.ink.opacity(0.065)),
            )
            .children(probe::region(&self.probe, format!("stored:{sid}"), None))
            .when(selected, |item| item.bg(palette.selected))
            .when(busy, |item| item.opacity(0.5))
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_store.borrow_mut().insert(bounds_sid, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_hover(cx.listener(move |app, hovered: &bool, _, cx| {
                let now = hovered.then(|| hover_sid.clone());
                if *hovered || app.pantheon.hovered.as_deref() == Some(hover_sid.as_str()) {
                    if app.pantheon.hovered != now {
                        app.pantheon.hovered = now;
                        if *hovered {
                            app.peek_hovered(hover_sid.clone(), cx);
                        }
                        cx.notify();
                    }
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(1.))
                    .children(pills.map(|pills| pills.mb(px(3.))))
                    .child(div().w_full().flex().items_center().min_w_0().child(name))
                    .children(two_lines.then(|| {
                        div()
                            .relative()
                            .w_full()
                            .h(px(16.))
                            .pr(px(6.))
                            .min_w_0()
                            .line_clamp(1)
                            .text_ellipsis()
                            .line_height(px(16.))
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .when_some(line, |preview, line| {
                                preview
                                    .children(probe::region(
                                        &self.probe,
                                        format!("row-line:{sid}"),
                                        None,
                                    ))
                                    .child(line)
                            })
                    })),
            )
            .when_some(note, |item, note| {
                // A refused change: quiet, on the row it concerns, then gone.
                item.child(
                    div()
                        .flex_shrink()
                        .min_w_0()
                        .max_w(relative(0.55))
                        .line_clamp(1)
                        .text_ellipsis()
                        .text_size(crate::theme::scaled(11.5))
                        .text_color(palette.error)
                        .child(note),
                )
            })
            // The status yields its room to the actions (and the fading title).
            .when_some(
                status.filter(|_| fade.is_none() && !renaming),
                |item, status| item.child(row().flex_none().gap(px(8.)).child(status)),
            )
            .when(has_menu, |item| {
                item.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        app.open_row_menu(right_sid.clone(), event.position, window, cx);
                    }),
                )
                .on_key_down(cx.listener(
                    move |app, event: &KeyDownEvent, window, cx| {
                        let key = event.keystroke.key.as_str();
                        let shift = event.keystroke.modifiers.shift;
                        match key {
                            "f2" => app.start_rename(key_sid.clone(), window, cx),
                            "f10" if shift => app.row_menu_from_keys(key_sid.clone(), window, cx),
                            "menu" | "contextmenu" => {
                                app.row_menu_from_keys(key_sid.clone(), window, cx)
                            }
                            "delete" => app.delete_row(key_sid.clone(), window, cx),
                            // A focused row pins/unpins with one key, like the hover button.
                            "p" if !(event.keystroke.modifiers.control
                                || event.keystroke.modifiers.platform
                                || event.keystroke.modifiers.alt) =>
                            {
                                app.toggle_pin(key_sid.clone(), cx)
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    },
                ))
            })
            .when(!renaming, |item| {
                item.child(
                    row()
                        .absolute()
                        .right(px(6.))
                        // Beside the title, clear of the pills.
                        .top(px(if has_pills { SESSION_ROW_PILLS } else { 0. }))
                        .bottom_0()
                        .gap(px(2.))
                        .invisible()
                        .group_hover(ROW_GROUP, |style| style.visible())
                        .when(menu_open, |actions| actions.visible())
                        .children(control)
                        .when(has_menu, |actions| {
                            actions.child(
                                button(pin_id.clone(), "", palette)
                                    .relative()
                                    .size(px(24.))
                                    .px(px(0.))
                                    .rounded(px(6.))
                                    .justify_center()
                                    .children(probe::region(&self.probe, pin_id.to_string(), None))
                                    .child(crate::theme::icon(
                                        if pinned { "unpin" } else { "pin" },
                                        palette.ink.opacity(0.8),
                                        ICON,
                                    ))
                                    .tooltip(tooltip_with(
                                        if pinned { "Unpin" } else { "Pin to top" },
                                        Some("P"),
                                        palette,
                                    ))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.stop_propagation();
                                        app.toggle_pin(pin_sid.clone(), cx);
                                    })),
                            )
                        })
                        .child(
                            button(action_id.clone(), "", palette)
                                .relative()
                                .size(px(24.))
                                .px(px(0.))
                                .rounded(px(6.))
                                .justify_center()
                                .children(probe::region(&self.probe, action_id.to_string(), None))
                                .child(crate::theme::icon(icon, palette.ink.opacity(0.8), ICON))
                                .tooltip(tooltip(label, palette))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.archive_session(sid.clone(), archive, cx);
                                    // The row (and this button) leaves the list.
                                    app.focus_draft(window, cx);
                                })),
                        )
                        .when(has_menu, |actions| {
                            actions.child(
                                button(more_id.clone(), "", palette)
                                    .relative()
                                    .size(px(24.))
                                    .px(px(0.))
                                    .rounded(px(6.))
                                    .justify_center()
                                    .when(menu_open, |button| button.bg(palette.hover))
                                    .children(probe::region(&self.probe, more_id.to_string(), None))
                                    .child(crate::theme::icon(
                                        "more",
                                        palette.ink.opacity(0.8),
                                        ICON,
                                    ))
                                    .tooltip(tooltip_with(
                                        "Chat actions",
                                        Some("Shift F10"),
                                        palette,
                                    ))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(
                                        move |app, event: &ClickEvent, window, cx| {
                                            cx.stop_propagation();
                                            if app
                                                .pantheon
                                                .menu
                                                .as_ref()
                                                .is_some_and(|m| m.sid == menu_sid)
                                            {
                                                app.close_row_menu(window, cx);
                                            } else if event.is_keyboard() {
                                                app.row_menu_from_keys(
                                                    menu_sid.clone(),
                                                    window,
                                                    cx,
                                                );
                                            } else {
                                                app.open_row_menu(
                                                    menu_sid.clone(),
                                                    event.position(),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                            )
                        }),
                )
            })
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_stored(open_sid.clone(), open_title.clone(), window, cx)
            }));
        crate::ui::row_fade::Scope {
            content: row.into_any_element(),
            clear: fade,
        }
        .into_any_element()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum RowAction {
    Archive,
    Restore,
}

/// The update key: a white chip in both themes, so an available update reads
/// at a glance. It is drawn at the gear glyph's optical size inside the same
/// 28px target as its neighbours, with a dot on its corner.
fn update_key(palette: Palette) -> Div {
    let white = gpui::white();
    div()
        .relative()
        .size(px(UPDATE_KEY))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .bg(white)
        .border_1()
        .border_color(if palette.dark { white } else { palette.line })
        .child(crate::theme::icon("download", rgb(0x171719).into(), 13.))
        .child(
            div()
                .absolute()
                .top(px(-3.))
                .right(px(-3.))
                .size(px(8.))
                .rounded_full()
                .bg(palette.brand_ink)
                .border_2()
                .border_color(palette.backdrop.opacity(1.)),
        )
}

/// Unread errors: the update key's corner dot, on the gear, in the error ink.
fn error_dot(palette: Palette) -> Div {
    div()
        .absolute()
        .top(px(3.))
        .right(px(3.))
        .size(px(8.))
        .rounded_full()
        .bg(palette.error)
        .border_2()
        .border_color(palette.backdrop.opacity(1.))
}
