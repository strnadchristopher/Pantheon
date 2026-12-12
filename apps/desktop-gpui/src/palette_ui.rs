use crate::{
    pages::Page,
    theme::Palette,
    ui::{button, column, muted},
    workspace::{Overlay, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::tiling::{Direction, Layout};

#[derive(Clone, Copy)]
enum Command {
    New,
    Open(Overlay),
    Tile,
    Close,
    Cycle,
    Flip,
    Fullscreen,
    Retile,
    Save,
    PickLayout(Layout),
    Navigate(Direction, bool),
    Promote,
    ToggleSidebar,
    ToggleRightSidebar,
    ToggleStatus,
    ResetLayout,
    ArchiveCurrent,
    ShowArchived,
}

use Command::*;
const APPEARANCE: Command = Open(Overlay::Appearance);
const WORKSPACES: Command = Open(Overlay::Workspaces);
const fn page(page: Page) -> Option<Command> {
    Some(Open(Overlay::Page(page)))
}

type Row = (&'static str, Option<Command>);
const GROUPS: &[(&str, &[Row])] = &[
    (
        "Go to",
        &[
            ("New chat", Some(New)),
            ("New window", None),
            ("Settings", Some(APPEARANCE)),
            ("Connections", page(Page::Connections)),
            ("Capabilities", page(Page::Capabilities)),
            ("Messaging", page(Page::Connections)),
            ("Library", page(Page::Library)),
            ("Routines", page(Page::Routines)),
            ("Agents", page(Page::Agents)),
            ("Spawn tree", None),
            ("Memory Graph", None),
        ],
    ),
    (
        "Projects",
        &[("Open folder as project…", None), ("Home", Some(New))],
    ),
    (
        "Commands",
        &[
            ("Toggle layout edit mode", None),
            ("Reload desktop plugins", None),
            ("Reset layout", Some(ResetLayout)),
            ("Toggle status bar", Some(ToggleStatus)),
            ("Toggle right sidebar", Some(ToggleRightSidebar)),
            ("Simple mode", None),
            ("Toggle tabs", None),
            ("Keyboard shortcuts", Some(WORKSPACES)),
            ("Export profile…", None),
            ("Import profile…", None),
            ("Design system", None),
            ("New bot…", page(Page::Agents)),
            ("Toggle terminal", None),
            ("Toggle logs", None),
            ("Toggle Chats tab", Some(Open(Overlay::History))),
            ("Toggle yolo", None),
            ("Tiles: Focus left", Some(Navigate(Direction::Left, false))),
            (
                "Tiles: Move tile left",
                Some(Navigate(Direction::Left, true)),
            ),
            (
                "Tiles: Focus right",
                Some(Navigate(Direction::Right, false)),
            ),
            (
                "Tiles: Move tile right",
                Some(Navigate(Direction::Right, true)),
            ),
            ("Tiles: Focus up", Some(Navigate(Direction::Up, false))),
            ("Tiles: Move tile up", Some(Navigate(Direction::Up, true))),
            ("Tiles: Focus down", Some(Navigate(Direction::Down, false))),
            (
                "Tiles: Move tile down",
                Some(Navigate(Direction::Down, true)),
            ),
            ("Tiles: New chat in a new tile", Some(Tile)),
            ("Tiles: Close focused tile", Some(Close)),
            ("Tiles: Next layout", Some(Cycle)),
            ("Tiles: Flip orientation", Some(Flip)),
            ("Tiles: Toggle fullscreen tile", Some(Fullscreen)),
            ("Tiles: Make focused tile the master", Some(Promote)),
            ("Tiles: Re-tile and reset sizes", Some(Retile)),
            ("Tiles: Save open tiles as a workspace", Some(Save)),
            ("Tiles: Restore workspace", Some(WORKSPACES)),
            ("Tiles: Show shortcuts", Some(WORKSPACES)),
            ("Tiles: Move focused session to main", Some(Promote)),
            ("Tiles: Layout: grid", Some(PickLayout(Layout::Grid))),
            ("Tiles: Layout: master", Some(PickLayout(Layout::Master))),
            ("Tiles: Layout: dwindle", Some(PickLayout(Layout::Dwindle))),
            ("Tiles: Layout: columns", Some(PickLayout(Layout::Columns))),
            ("Open Screen", None),
        ],
    ),
    (
        "Command Center",
        &[
            ("Chats", Some(Open(Overlay::History))),
            ("Import chat", None),
            ("System", None),
            ("Usage", None),
            ("Restart Hermes", None),
            ("Update Hermes", Some(Open(Overlay::Updates))),
            ("Reload window", None),
            ("Toggle browser", None),
        ],
    ),
    (
        "Appearance",
        &[
            ("Change theme", Some(APPEARANCE)),
            ("Change color mode…", Some(APPEARANCE)),
            ("Pets", None),
            ("Generate a pet", None),
        ],
    ),
    (
        "Settings",
        &[
            ("Model", None),
            ("Chat", None),
            ("Appearance", Some(APPEARANCE)),
            ("Workspace", Some(WORKSPACES)),
            ("Safety", None),
            ("Browser", None),
            ("Memory & Context", None),
            ("Voice", None),
            ("Advanced", None),
            ("Account & Plan", None),
            ("Accounts", None),
            ("API keys", None),
            ("Machines", page(Page::Machines)),
            ("Tools", None),
            ("Settings", None),
            ("Chats & History", Some(Open(Overlay::History))),
            ("Plugins", page(Page::Capabilities)),
            ("About & Updates", Some(Open(Overlay::Updates))),
            ("Back up this agent", None),
            ("Transfer to Hermes Cloud", None),
        ],
    ),
];

const MVP_GROUPS: &[(&str, &[Row])] = &[
    (
        "Go to",
        &[
            ("New chat", Some(New)),
            ("Settings", Some(APPEARANCE)),
            ("Routines", Some(Open(Overlay::Page(Page::Routines)))),
            ("Inbox", Some(Open(Overlay::Tray))),
            ("Check for updates", Some(Open(Overlay::Updates))),
            ("Archived chats", Some(ShowArchived)),
            ("Archive this chat", Some(ArchiveCurrent)),
        ],
    ),
    (
        "Layout",
        &[
            ("Layout: grid", Some(PickLayout(Layout::Grid))),
            ("Layout: master", Some(PickLayout(Layout::Master))),
            ("Layout: dwindle", Some(PickLayout(Layout::Dwindle))),
            ("Layout: columns", Some(PickLayout(Layout::Columns))),
            ("Flip layout", Some(Flip)),
            ("New chat in a new tile", Some(Tile)),
            ("Close focused tile", Some(Close)),
            ("Toggle fullscreen tile", Some(Fullscreen)),
            ("Re-tile", Some(Retile)),
            ("Save workspace", Some(Save)),
            ("Workspaces and tiling settings…", Some(WORKSPACES)),
        ],
    ),
    (
        "Window",
        &[
            ("Toggle sidebar", Some(ToggleSidebar)),
            ("Toggle right sidebar", Some(ToggleRightSidebar)),
            ("Toggle status bar", Some(ToggleStatus)),
        ],
    ),
];

fn groups() -> &'static [(&'static str, &'static [Row])] {
    if crate::mvp::MVP { MVP_GROUPS } else { GROUPS }
}

fn matches(label: &str, query: &str) -> bool {
    let label = label.to_lowercase();
    query.split_whitespace().all(|part| label.contains(part))
}

impl Workspace {
    pub(super) fn palette_inventory(&self) -> Vec<(&'static str, Vec<&'static str>)> {
        groups()
            .iter()
            .map(|(group, rows)| (*group, rows.iter().map(|(label, _)| *label).collect()))
            .collect()
    }

    pub(super) fn palette_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.palette_input.read(cx).text.trim().to_lowercase();
        let row_pad = px(if crate::mvp::MVP { 12. } else { 35. });
        let mut native = self.native_nav(
            hermes_desktop_gpui::native_plugins::Area::Command,
            palette,
            cx,
        );
        let mut rows: Vec<AnyElement> = groups()
            .iter()
            .filter_map(|(group, rows)| {
                let rows = rows
                    .iter()
                    .filter(|(label, _)| matches(label, &query))
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    return None;
                }
                Some(
                    column()
                        .child(
                            muted(group.to_uppercase(), palette)
                                .px(px(10.))
                                .py(px(4.))
                                .text_size(px(12.)),
                        )
                        .children(rows.into_iter().map(|&(label, command)| {
                            button(
                                SharedString::from(format!("{group}/{label}")),
                                label,
                                palette,
                            )
                            .h(px(32.))
                            .pl(row_pad)
                            .when(label == "New chat" && query.is_empty(), |button| {
                                button.bg(palette.selected)
                            })
                            .when_some(command, |button, command| {
                                button.on_click(cx.listener(move |app, _, window, cx| {
                                    app.run_palette(command, window, cx);
                                }))
                            })
                            .when(command.is_none(), |button| {
                                button
                                    .tab_stop(false)
                                    .cursor(CursorStyle::Arrow)
                                    .text_color(palette.muted)
                            })
                        }))
                        .into_any_element(),
                )
            })
            .collect();
        let matching_sessions: Vec<(String, crate::workspace::pantheon_state::RowView)> = self
            .rows
            .iter()
            .filter(|session| !crate::workspace::shell_state::is_blank(session))
            .filter_map(|session| {
                let view = self.row_view(session);
                // "Gimme" finds every chat in the Gimme project.
                let project = view.project.as_ref().map(|p| p.name.as_str()).unwrap_or("");
                if !matches(&view.title, &query)
                    && !(!project.is_empty() && matches(project, &query))
                {
                    return None;
                }
                let sid = session
                    .resolved_id
                    .clone()
                    .unwrap_or_else(|| session.session_id.clone());
                Some((sid, view))
            })
            .collect();
        if !matching_sessions.is_empty() {
            rows.push(
                column()
                    .child(
                        muted("SESSIONS", palette)
                            .px(px(10.))
                            .py(px(4.))
                            .text_size(px(12.)),
                    )
                    .children(matching_sessions.into_iter().map(|(sid, view)| {
                        let click_sid = sid.clone();
                        let click_title = view.title.clone();
                        button(SharedString::from(format!("Sessions/{sid}")), "", palette)
                            .h(px(32.))
                            .w_full()
                            .pl(row_pad)
                            .child(super::pantheon_ui::chat_name(
                                view.project.as_ref(),
                                view.title.clone(),
                                palette.ink,
                                palette,
                            ))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.dismiss(window, cx);
                                app.open_stored(click_sid.clone(), click_title.clone(), window, cx);
                            }))
                    }))
                    .into_any_element(),
            );
        }
        rows.append(&mut native);
        rows
    }

    pub(super) fn select_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).text.trim().to_lowercase();
        if let Some(command) = groups()
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .find_map(|(label, command)| command.filter(|_| matches(label, &query)))
        {
            self.run_palette(command, window, cx);
            return;
        }
        if let Some((id, contribution)) = self
            .native
            .host
            .contributions(hermes_desktop_gpui::native_plugins::Area::Command)
            .into_iter()
            .find(|(_, c)| !query.is_empty() && matches(c.title, &query))
        {
            let target = contribution.target();
            self.open_native(
                id,
                target.surface,
                target.pane,
                target.recent_resource,
                window,
                cx,
            );
            return;
        }
        if let Some((sid, title)) = self.rows.iter().find_map(|session| {
            let view = self.row_view(session);
            let title = view.title;
            let project = view.project.map(|p| p.name).unwrap_or_default();
            (matches(&title, &query) || (!project.is_empty() && matches(&project, &query))).then(
                || {
                    let sid = session
                        .resolved_id
                        .clone()
                        .unwrap_or_else(|| session.session_id.clone());
                    (sid, title)
                },
            )
        }) {
            self.dismiss(window, cx);
            self.open_stored(sid, title, window, cx);
        }
    }

    fn run_palette(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if let Open(overlay) = command {
            self.show(overlay, window, cx);
            return;
        }
        self.dismiss(window, cx);
        match command {
            New => self.new_chat(window, cx),
            Tile => self.new_tile(window, cx),
            Close => self.close_tile(self.active, window, cx),
            Cycle => self.cycle_layout(cx),
            Flip => self.flip_tiles(cx),
            Fullscreen => self.fullscreen_tile(cx),
            Retile => {
                self.master_ratio = 0.55;
                self.set_tile_layout(self.layout, cx);
            }
            Save => self.save_workspace(cx),
            Navigate(direction, swap) => self.navigate_tiles(direction, swap, window, cx),
            Promote => self.promote_tile(cx),
            ToggleSidebar => self.toggle_sidebar(window, cx),
            ToggleRightSidebar => self.toggle_right_sidebar(cx),
            ToggleStatus => {
                self.status_open = !self.status_open;
                self.save_ui_settings(cx);
                cx.notify();
            }
            ResetLayout => {
                self.flipped = false;
                self.master_ratio = 0.55;
                self.set_tile_layout(self.tiling_preferences.layouts[0], cx);
            }
            PickLayout(layout) => self.set_tile_layout(layout, cx),
            ArchiveCurrent => {
                if let Some(sid) = self.tile().stored.clone() {
                    self.archive_session(sid, true, cx);
                }
            }
            ShowArchived => {
                if !self.sidebar_docked(window.viewport_size().width) {
                    self.toggle_sidebar(window, cx);
                }
                self.open_archived(true, cx);
            }
            Open(_) => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, groups};
    use crate::workspace::Overlay;

    #[test]
    fn mvp_palette_exposes_only_the_routines_page() {
        let pages: Vec<_> = groups()
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .filter_map(|(_, cmd)| match cmd {
                Some(Command::Open(Overlay::Page(page))) => Some(*page),
                _ => None,
            })
            .collect();
        if crate::mvp::MVP {
            assert_eq!(pages, vec![crate::pages::Page::Routines]);
        } else {
            assert!(pages.contains(&crate::pages::Page::Routines));
        }
    }
}
