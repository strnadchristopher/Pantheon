use crate::{
    pages::Page,
    theme::Palette,
    ui::{button, column, muted},
    workspace::{Overlay, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::tiling::Layout;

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
            ("Profiles", page(Page::Agents)),
            ("Starmap", None),
        ],
    ),
    ("Projects", &[("Open folder as project…", None)]),
    (
        "Commands",
        &[
            ("Tiles: Focus left", None),
            ("Tiles: Move tile left", None),
            ("Tiles: Focus right", None),
            ("Tiles: Move tile right", None),
            ("Tiles: Focus up", None),
            ("Tiles: Move tile up", None),
            ("Tiles: Focus down", None),
            ("Tiles: Move tile down", None),
            ("Tiles: New chat in a new tile", Some(Tile)),
            ("Tiles: Close focused tile", Some(Close)),
            ("Tiles: Next layout", Some(Cycle)),
            ("Tiles: Flip orientation", Some(Flip)),
            ("Tiles: Toggle fullscreen tile", Some(Fullscreen)),
            ("Tiles: Make focused tile the master", None),
            ("Tiles: Re-tile and reset sizes", Some(Retile)),
            ("Tiles: Save open tiles as a workspace", Some(Save)),
            ("Tiles: Restore workspace", Some(WORKSPACES)),
            ("Tiles: Show shortcuts", Some(WORKSPACES)),
            ("Tiles: Move focused session to main", None),
            ("Tiles: Layout: grid", Some(PickLayout(Layout::Grid))),
            ("Tiles: Layout: master", Some(PickLayout(Layout::Master))),
            ("Tiles: Layout: dwindle", Some(PickLayout(Layout::Dwindle))),
            ("Tiles: Layout: columns", Some(PickLayout(Layout::Columns))),
        ],
    ),
    (
        "Command Center",
        &[
            ("Sessions", Some(Open(Overlay::History))),
            ("Import sessions", None),
            ("System", None),
            ("Usage", None),
            ("Restart gateway", None),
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
            ("Provider accounts", None),
            ("Provider API keys", None),
            ("Machines", page(Page::Connections)),
            ("Tool keys", None),
            ("Settings keys", None),
            ("Chats & History", Some(Open(Overlay::History))),
            ("Plugins", page(Page::Capabilities)),
            ("About & Updates", Some(Open(Overlay::Tray))),
        ],
    ),
];

fn matches(label: &str, query: &str) -> bool {
    let label = label.to_lowercase();
    query.split_whitespace().all(|part| label.contains(part))
}

impl Workspace {
    pub(super) fn palette_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = self.palette_input.read(cx).text.trim().to_lowercase();
        GROUPS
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
                            button(SharedString::from(format!("{group}/{label}")), label, palette)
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
            .collect()
    }

    pub(super) fn select_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).text.trim().to_lowercase();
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
            PickLayout(layout) => self.set_tile_layout(layout, cx),
            Open(_) => unreachable!(),
        }
    }
}
