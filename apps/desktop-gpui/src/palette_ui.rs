use crate::{
    editor::Editor,
    pages::Page,
    theme::Palette,
    ui::{column, list_row, muted},
    workspace::{Overlay, PALETTE_SEARCH_LABEL, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Area, Contribution};
use hermes_desktop_gpui::tiling::{Direction, Layout};
use hermes_desktop_gpui::ui_settings::TextSize;
use std::cell::Cell;

/// The command palette's field and highlighted row.
pub(crate) struct PaletteState {
    pub(crate) input: Entity<Editor>,
    /// The highlighted row for the query it was moved under; a new query starts at 0.
    pub(crate) cursor: (String, usize),
    pub(crate) scroll: ScrollHandle,
    /// Set by a keyboard move; the next render scrolls the highlighted row into view once.
    pub(crate) reveal: Cell<bool>,
}

impl PaletteState {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            input: cx.new(|cx| {
                let mut editor = Editor::new(cx, PALETTE_SEARCH_LABEL, true);
                editor.list_navigation = true;
                editor
            }),
            cursor: (String::new(), 0),
            scroll: ScrollHandle::new(),
            reveal: Cell::new(false),
        }
    }
}

#[derive(Clone, Copy)]
enum Command {
    New,
    Open(Overlay),
    Tile,
    Close,
    Reopen,
    Cycle,
    Flip,
    Fullscreen,
    Retile,
    Save,
    PickLayout(Layout),
    Navigate(Direction, bool),
    Promote,
    ToggleSidebar,
    ToggleStatus,
    ResetLayout,
    ArchiveCurrent,
    ShowArchived,
    /// Computer use: the agent's screen beside its chat (the header's monitor button).
    ScreenView,
    /// The sidebar's chat search field.
    SearchChats,
    /// Settings → System: health, logs, Reconnect and Restart Hermes.
    SystemSettings,
    /// Settings → Updates: channels, both updaters and patch notes.
    UpdateSettings,
    ApprovalSettings,
    SetTextSize(TextSize),
}

use Command::*;
const APPEARANCE: Command = Open(Overlay::Appearance);
const WORKSPACES: Command = Open(Overlay::Workspaces);
const fn page(page: Page) -> Option<Command> {
    Some(Open(Overlay::Page(page)))
}

/// Listed only while the gateway has a fleet to show.
const FLEET: Option<Command> = page(Page::Fleet);

type Row = (&'static str, Option<Command>);
const GROUPS: &[(&str, &[Row])] = &[
    (
        "Go to",
        &[
            ("New chat", Some(New)),
            ("New window", None),
            ("Settings", Some(APPEARANCE)),
            ("Agent avatars", Some(Open(Overlay::Avatars))),
            ("Connections", page(Page::Connections)),
            ("Capabilities", page(Page::Capabilities)),
            ("Messaging", page(Page::Connections)),
            ("Library", page(Page::Library)),
            ("Artifacts", page(Page::Artifacts)),
            ("Daily recap", page(Page::Results)),
            ("Jobs", page(Page::Routines)),
            ("Fleet", FLEET),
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
            ("Toggle sidebar", Some(ToggleSidebar)),
            ("Toggle layout edit mode", None),
            ("Reload desktop plugins", None),
            ("Reset layout", Some(ResetLayout)),
            ("Toggle status bar", Some(ToggleStatus)),
            ("Simple mode", None),
            ("Toggle tabs", None),
            ("Keyboard shortcuts", Some(WORKSPACES)),
            ("Export profile…", None),
            ("Import profile…", None),
            ("Design system", None),
            ("New bot…", page(Page::Agents)),
            ("Toggle terminal", None),
            ("Toggle logs", Some(SystemSettings)),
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
            ("Tiles: Reopen closed chat", Some(Reopen)),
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
            ("Open Screen", Some(ScreenView)),
        ],
    ),
    (
        "Command Center",
        &[
            ("Chats", Some(Open(Overlay::History))),
            ("Import chat", None),
            ("System", Some(SystemSettings)),
            ("Usage", None),
            ("Restart Hermes", Some(SystemSettings)),
            ("Update Hermes", Some(UpdateSettings)),
            ("Reload window", None),
            ("Toggle browser", None),
        ],
    ),
    (
        "Appearance",
        &[
            ("Change theme", Some(APPEARANCE)),
            ("Change color mode…", Some(APPEARANCE)),
            ("Text size: Small", Some(SetTextSize(TextSize::Small))),
            ("Text size: Default", Some(SetTextSize(TextSize::Default))),
            ("Text size: Large", Some(SetTextSize(TextSize::Large))),
            ("Text size: Larger", Some(SetTextSize(TextSize::Larger))),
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
            ("Safety", Some(ApprovalSettings)),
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
            ("About & Updates", Some(UpdateSettings)),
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
            ("Jobs", Some(Open(Overlay::Page(Page::Routines)))),
            ("Fleet", FLEET),
            ("Inbox", Some(Open(Overlay::Tray))),
            ("Approvals", Some(ApprovalSettings)),
            ("Check for updates", Some(UpdateSettings)),
            ("Archived chats", Some(ShowArchived)),
            ("Archive this chat", Some(ArchiveCurrent)),
            ("Search chats", Some(SearchChats)),
            ("Agent's screen", Some(ScreenView)),
            ("System, logs and restart", Some(SystemSettings)),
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
            ("Reopen closed chat", Some(Reopen)),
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
            ("Toggle status bar", Some(ToggleStatus)),
            ("Text size: Small", Some(SetTextSize(TextSize::Small))),
            ("Text size: Default", Some(SetTextSize(TextSize::Default))),
            ("Text size: Large", Some(SetTextSize(TextSize::Large))),
            ("Text size: Larger", Some(SetTextSize(TextSize::Larger))),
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

/// The shortcut beside a palette command, in the platform's own spelling.
fn shortcut_hint(label: &str) -> Option<String> {
    let primary = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    let keys = match label {
        "New chat" => format!("{primary} N"),
        "Settings" => format!("{primary} ,"),
        "Toggle sidebar" => format!("{primary} D"),
        "Close focused tile" | "Tiles: Close focused tile" => format!("{primary} W"),
        "Reopen closed chat" | "Tiles: Reopen closed chat" => format!("{primary} Shift T"),
        "New chat in a new tile" | "Tiles: New chat in a new tile" => "Ctrl Alt Enter".into(),
        "Flip layout" | "Tiles: Flip orientation" => "Ctrl Alt /".into(),
        "Toggle fullscreen tile" | "Tiles: Toggle fullscreen tile" => "Ctrl Alt F".into(),
        "Save workspace" | "Tiles: Save open tiles as a workspace" => "Ctrl Alt S".into(),
        "Workspaces and tiling settings…" | "Tiles: Restore workspace" => "Ctrl Alt O".into(),
        "Tiles: Next layout" => "Ctrl Alt Space".into(),
        "Open Screen" | "Agent's screen" => format!("{primary} Shift S"),
        "Search chats" => format!("{primary} Shift K"),
        _ => return None,
    };
    Some(keys)
}

/// What Enter (or a click) on a highlighted palette row does.
#[derive(Clone)]
enum Target {
    Run(Command),
    Plugin(&'static str, &'static Contribution),
    Session { sid: String, title: String },
}

/// Moves a list highlight by `delta`, wrapping at both ends.
pub(crate) fn step_cursor(current: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    (current as isize + delta).rem_euclid(count as isize) as usize
}

impl Workspace {
    pub(super) fn palette_inventory(&self) -> Vec<(&'static str, Vec<&'static str>)> {
        groups()
            .iter()
            .map(|(group, rows)| (*group, rows.iter().map(|(label, _)| *label).collect()))
            .collect()
    }

    fn palette_lists(&self, label: &str, query: &str) -> bool {
        matches(label, query) && (label != Page::Fleet.title() || self.fleet_supported())
    }

    fn palette_query(&self, cx: &App) -> String {
        self.palette.input.read(cx).text.trim().to_lowercase()
    }

    fn palette_sessions(
        &self,
        query: &str,
    ) -> Vec<(String, crate::workspace::pantheon_state::RowView)> {
        self.rows
            .iter()
            .filter(|session| {
                self.listed_chat(session) && !crate::workspace::shell_state::is_blank(session)
            })
            .filter_map(|session| {
                let view = self.row_view(session);
                // "Gimme" finds every chat in the Gimme project, "Greg" the ones Greg owns.
                let project = view.project.as_ref().map(|p| p.name.as_str()).unwrap_or("");
                let agent = view.agent.as_deref().unwrap_or("");
                if !matches(&view.title, query)
                    && ![project, agent]
                        .into_iter()
                        .any(|name| !name.is_empty() && matches(name, query))
                {
                    return None;
                }
                let sid = session
                    .resolved_id
                    .clone()
                    .unwrap_or_else(|| session.session_id.clone());
                Some((sid, view))
            })
            .collect()
    }

    /// Every row Up/Down can land on, in display order: enabled commands, then chats.
    fn palette_targets(&self, query: &str) -> Vec<Target> {
        let commands = groups()
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .filter(|(label, _)| self.palette_lists(label, query))
            .filter_map(|(_, command)| command.map(Target::Run));
        let sessions =
            self.palette_sessions(query)
                .into_iter()
                .map(|(sid, view)| Target::Session {
                    sid,
                    title: view.title,
                });
        let plugins = self
            .native
            .host
            .contributions(Area::Command)
            .into_iter()
            .filter(|(_, c)| matches(c.title, query))
            .map(|(id, c)| Target::Plugin(id, c));
        commands.chain(sessions).chain(plugins).collect()
    }

    fn palette_index(&self, query: &str, count: usize) -> usize {
        if self.palette.cursor.0 == query {
            self.palette.cursor.1.min(count.saturating_sub(1))
        } else {
            0
        }
    }

    /// Up/Down while typing in the palette: move the highlight and keep it in view.
    pub(crate) fn move_palette(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.palette_query(cx);
        let count = self.palette_targets(&query).len();
        if count == 0 {
            return;
        }
        let next = step_cursor(self.palette_index(&query, count), delta, count);
        self.palette.cursor = (query, next);
        self.palette.reveal.set(true);
        cx.notify();
    }

    /// A fresh palette: empty query, first row highlighted, list at the top.
    pub(crate) fn reset_palette(&mut self, cx: &mut Context<Self>) {
        self.palette
            .input
            .update(cx, |editor, cx| editor.set_text(String::new(), cx));
        self.palette.cursor = (String::new(), 0);
        self.palette.reveal.set(true);
    }

    pub(super) fn palette_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.palette_query(cx);
        let row_pad = px(if crate::mvp::MVP { 12. } else { 35. });
        let targets = self.palette_targets(&query);
        let selected = self.palette_index(&query, targets.len());
        let nothing_to_run = targets.is_empty();
        // Flat children, so `scroll_to_item` indices match: headers count as items.
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut target = 0usize;
        let mut reveal: Option<usize> = None;
        let header = |label: &'static str| {
            div()
                .px(px(10.))
                .pt(px(10.))
                .pb(px(4.))
                .text_size(crate::theme::scaled(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.muted)
                .child(label)
                .into_any_element()
        };
        for &(group, entries) in groups() {
            let entries: Vec<_> = entries
                .iter()
                .filter(|(label, _)| self.palette_lists(label, &query))
                .collect();
            if entries.is_empty() {
                continue;
            }
            rows.push(header(group));
            for &(label, command) in entries {
                let highlighted = command.is_some() && target == selected;
                if highlighted {
                    reveal = Some(rows.len());
                }
                if command.is_some() {
                    target += 1;
                }
                rows.push(
                    list_row(
                        SharedString::from(format!("{group}/{label}")),
                        highlighted,
                        palette,
                    )
                    .pl(row_pad)
                    .pr(px(10.))
                    .justify_between()
                    .gap(px(12.))
                    .child(div().min_w_0().truncate().child(label))
                    .children(shortcut_hint(label).map(|keys| {
                        div()
                            .flex_none()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .font_family("Geist Mono")
                            .child(keys)
                    }))
                    .when(highlighted, |row| {
                        row.children(crate::probe::region(&self.probe, "palette-selected", None))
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
                    .into_any_element(),
                );
            }
        }
        let matching_sessions = self.palette_sessions(&query);
        if !matching_sessions.is_empty() {
            rows.push(header("Chats"));
            for (sid, view) in matching_sessions {
                let highlighted = target == selected;
                if highlighted {
                    reveal = Some(rows.len());
                }
                target += 1;
                let click_sid = sid.clone();
                let click_title = view.title.clone();
                rows.push(
                    list_row(
                        SharedString::from(format!("Sessions/{sid}")),
                        highlighted,
                        palette,
                    )
                    .w_full()
                    .pl(row_pad)
                    .pr(px(10.))
                    .when(self.gateway_features.contains("session_latest"), |row| {
                        row.h(px(46.))
                    })
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(super::pantheon_ui::chat_name(
                                view.project.as_ref(),
                                view.agent.as_deref(),
                                view.title.clone(),
                                palette.ink,
                                palette,
                            ))
                            .when(self.gateway_features.contains("session_latest"), |entry| {
                                entry.child(
                                    div()
                                        .relative()
                                        .h(px(16.))
                                        .line_clamp(1)
                                        .text_ellipsis()
                                        .text_size(px(12.))
                                        .text_color(palette.muted)
                                        .children(crate::probe::region(
                                            &self.probe,
                                            format!("goto-line:{sid}"),
                                            None,
                                        ))
                                        .child(view.line.unwrap_or_default()),
                                )
                            }),
                    )
                    .when(highlighted, |row| {
                        row.children(crate::probe::region(&self.probe, "palette-selected", None))
                    })
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.dismiss(window, cx);
                        app.open_stored(click_sid.clone(), click_title.clone(), window, cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        for (index, entry) in targets.into_iter().enumerate().skip(target) {
            let Target::Plugin(id, c) = entry else {
                continue;
            };
            let anchor = format!("native-nav/{id}/{}", c.id);
            if index == selected {
                reveal = Some(rows.len());
            }
            rows.push(
                list_row(
                    SharedString::from(anchor.clone()),
                    index == selected,
                    palette,
                )
                .children(crate::probe::region(&self.probe, anchor, None))
                .when(index == selected, |r| {
                    r.children(crate::probe::region(&self.probe, "palette-selected", None))
                })
                .child(c.title)
                .on_click(cx.listener(move |app, _, w, cx| {
                    let t = c.target();
                    app.open_native(id, t.surface, t.pane, t.recent_resource, w, cx);
                }))
                .into_any_element(),
            );
        }
        if let Some(index) = reveal.filter(|_| self.palette.reveal.replace(false)) {
            // Keep the group header visible above the first row of a group.
            self.palette
                .scroll
                .scroll_to_item(index.saturating_sub(usize::from(index == 1)));
        }
        if rows.is_empty() {
            rows.push(
                muted("No matches", palette)
                    .px(px(10.))
                    .py(px(10.))
                    .into_any_element(),
            );
        }
        // Titles only match here; History searches what was said in every chat.
        // Shown whenever Enter has nothing else to run, and highlighted because Enter runs it.
        if nothing_to_run && !query.is_empty() {
            rows.push(
                list_row("palette-search-history", true, palette)
                    .pl(row_pad)
                    .pr(px(10.))
                    .justify_between()
                    .gap(px(12.))
                    .children(crate::probe::region(
                        &self.probe,
                        "palette-search-history",
                        None,
                    ))
                    .children(crate::probe::region(&self.probe, "palette-selected", None))
                    .child(div().min_w_0().truncate().child("Search all chats"))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(palette.muted)
                            .child("Enter"),
                    )
                    .on_click(cx.listener(|app, _, w, cx| app.palette_search_history(w, cx)))
                    .into_any_element(),
            );
        }

        rows
    }

    pub(super) fn select_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.palette_query(cx);
        let targets = self.palette_targets(&query);
        if let Some(target) = targets
            .get(self.palette_index(&query, targets.len()))
            .cloned()
        {
            match target {
                Target::Plugin(id, c) => {
                    let t = c.target();
                    self.open_native(id, t.surface, t.pane, t.recent_resource, window, cx);
                }
                Target::Run(command) => self.run_palette(command, window, cx),
                Target::Session { sid, title } => {
                    self.dismiss(window, cx);
                    self.open_stored(sid, title, window, cx);
                }
            }
        } else if !query.is_empty() {
            self.palette_search_history(window, cx);
        }
    }

    /// Nothing matched a title: carry the typed words into full History search.
    fn palette_search_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.palette.input.read(cx).text.trim().to_owned();
        self.search
            .update(cx, |editor, cx| editor.set_text(text, cx));
        // Opening History runs its search with the text just placed there.
        self.show(Overlay::History, window, cx);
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
            Reopen => self.reopen_closed(window, cx),
            Cycle => self.cycle_layout(cx),
            Flip => self.flip_tiles(cx),
            Fullscreen => self.fullscreen_tile(cx),
            Retile => {
                self.tiling.master_ratio = 0.55;
                self.set_tile_layout(self.tiling.layout, cx);
            }
            Save => self.save_workspace(cx),
            Navigate(direction, swap) => self.navigate_tiles(direction, swap, window, cx),
            Promote => self.promote_tile(cx),
            ToggleSidebar => self.toggle_sidebar(window, cx),
            ToggleStatus => {
                self.status_open = !self.status_open;
                self.save_ui_settings(cx);
                cx.notify();
            }
            ResetLayout => {
                self.tiling.flipped = false;
                self.tiling.master_ratio = 0.55;
                self.set_tile_layout(self.tiling.preferences.layouts[0], cx);
            }
            PickLayout(layout) => self.set_tile_layout(layout, cx),
            SetTextSize(size) => self.set_text_size(size, window, cx),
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
            ScreenView => self.toggle_screen(window, cx),
            SystemSettings => {
                self.show(Overlay::Appearance, window, cx);
                self.settings_tab = 3;
                cx.notify();
            }
            ApprovalSettings => self.show_settings_tab(
                crate::workspace::approval_settings::APPROVALS_TAB,
                window,
                cx,
            ),
            UpdateSettings => self.show_settings_tab(crate::ui::UPDATES_TAB, window, cx),
            SearchChats => {
                if !self.sidebar_docked(window.viewport_size().width) {
                    self.toggle_sidebar(window, cx);
                }
                self.sidebar_search.input.read(cx).focus.focus(window);
            }
            Open(_) => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, groups, shortcut_hint, step_cursor};
    use crate::workspace::Overlay;

    #[test]
    fn palette_highlight_wraps_and_survives_an_empty_list() {
        assert_eq!(step_cursor(0, 1, 3), 1);
        assert_eq!(step_cursor(2, 1, 3), 0);
        assert_eq!(step_cursor(0, -1, 3), 2);
        assert_eq!(step_cursor(0, 1, 0), 0);
    }

    #[test]
    fn the_sidebar_hint_matches_its_binding() {
        let hint = shortcut_hint("Toggle sidebar").unwrap();
        assert!(hint.ends_with(" D") && !hint.contains("Shift"));
        assert!(groups().iter().all(|(_, rows)| {
            rows.iter()
                .all(|(label, _)| shortcut_hint(label).is_none_or(|keys| !keys.contains(" B")))
        }));
    }

    #[test]
    fn mvp_palette_exposes_only_the_routines_and_fleet_pages() {
        let pages: Vec<_> = groups()
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .filter_map(|(_, cmd)| match cmd {
                Some(Command::Open(Overlay::Page(page))) => Some(*page),
                _ => None,
            })
            .collect();
        if crate::mvp::MVP {
            assert_eq!(
                pages,
                vec![crate::pages::Page::Routines, crate::pages::Page::Fleet]
            );
        } else {
            assert!(pages.contains(&crate::pages::Page::Routines));
        }
    }
}
