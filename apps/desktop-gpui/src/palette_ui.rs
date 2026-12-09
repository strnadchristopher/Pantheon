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
    ToggleStatus,
    ResetLayout,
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

fn matches(label: &str, query: &str) -> bool {
    let label = label.to_lowercase();
    query.split_whitespace().all(|part| label.contains(part))
}

impl Workspace {
    pub(super) fn palette_inventory(&self) -> Vec<(&'static str, Vec<&'static str>)> {
        GROUPS
            .iter()
            .map(|(group, rows)| (*group, rows.iter().map(|(label, _)| *label).collect()))
            .collect()
    }

    pub(super) fn palette_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.palette_input.read(cx).text.trim().to_lowercase();
        let mut native = self.native_nav(
            hermes_desktop_gpui::native_plugins::Area::Command,
            palette,
            cx,
        );
        let mut rows: Vec<AnyElement> = GROUPS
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
                            .pl(px(35.))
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
        rows.append(&mut native);
        rows
    }

    pub(super) fn select_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).text.trim().to_lowercase();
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
        if let Some(command) = GROUPS
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .find_map(|(label, command)| command.filter(|_| matches(label, &query)))
        {
            self.run_palette(command, window, cx);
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
            ToggleStatus => {
                self.status_open = !self.status_open;
                cx.notify();
            }
            ResetLayout => {
                self.flipped = false;
                self.master_ratio = 0.55;
                self.set_tile_layout(self.tiling_preferences.layouts[0], cx);
            }
            PickLayout(layout) => self.set_tile_layout(layout, cx),
            Open(_) => unreachable!(),
        }
    }
}
