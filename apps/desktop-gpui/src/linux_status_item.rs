//! Pantheon in the Linux system tray: a StatusNotifierItem and its menu, served by the app on
//! the session bus, so it works the same under Wayland and X11. It never touches what closing
//! the window does. With no tray host nothing happens, and a bar that starts later gets the icon.
use crate::workspace::{Overlay, Workspace};
use gpui::{App, WindowHandle};
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};
use zbus::{
    blocking::{Proxy, connection::Builder},
    zvariant::{ObjectPath, Value},
};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/StatusNotifierItem/Menu";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Command {
    Open,
    Notifications,
    Quit,
}

/// The macOS and Windows tray's menu. An entry's id is its place here, from 1.
const MENU: [(&str, Command); 3] = [
    ("Show Pantheon", Command::Open),
    ("Notifications", Command::Notifications),
    ("Quit Pantheon", Command::Quit),
];

/// Width, height, ARGB bytes.
type Pixmap = (i32, i32, Vec<u8>);

struct Item {
    icon: Vec<Pixmap>,
    commands: async_channel::Sender<Command>,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.commands.try_send(Command::Open);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.commands.try_send(Command::Open);
    }

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        crate::brand::APP_ID
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        crate::brand::NAME
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    /// Empty: a host would look a name up in its icon theme before using the pixels.
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        self.icon.clone()
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        (
            String::new(),
            Vec::new(),
            crate::brand::NAME.into(),
            String::new(),
        )
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU_PATH)
    }
}

struct Menu {
    commands: async_channel::Sender<Command>,
}

type Properties = HashMap<&'static str, Value<'static>>;
type Node = (i32, Properties, Vec<Value<'static>>);

fn properties(id: i32) -> Option<Properties> {
    if id == 0 {
        return Some(HashMap::from([("children-display", "submenu".into())]));
    }
    let (label, _) = MENU.get(usize::try_from(id).ok()?.checked_sub(1)?)?;
    Some(HashMap::from([("label", (*label).into())]))
}

fn ids() -> impl Iterator<Item = i32> {
    (1..).take(MENU.len())
}

fn unknown(id: i32) -> zbus::fdo::Error {
    zbus::fdo::Error::InvalidArgs(format!("no menu entry {id}"))
}

impl Menu {
    fn clicked(&self, id: i32, event: &str) -> bool {
        let entry = usize::try_from(id)
            .ok()
            .and_then(|id| id.checked_sub(1))
            .and_then(|at| MENU.get(at));
        if let (Some((_, command)), "clicked") = (entry, event) {
            let _ = self.commands.try_send(*command);
        }
        id == 0 || entry.is_some()
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    fn get_layout(
        &self,
        parent: i32,
        depth: i32,
        _names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, Node)> {
        let own = properties(parent).ok_or_else(|| unknown(parent))?;
        let children = if parent == 0 && depth != 0 {
            ids()
                .filter_map(|id| Some((id, properties(id)?, Vec::<Value<'static>>::new()).into()))
                .collect()
        } else {
            Vec::new()
        };
        Ok((1, (parent, own, children)))
    }

    fn get_group_properties(
        &self,
        wanted: Vec<i32>,
        _names: Vec<String>,
    ) -> Vec<(i32, Properties)> {
        let wanted = if wanted.is_empty() {
            ids().collect()
        } else {
            wanted
        };
        wanted
            .into_iter()
            .filter_map(|id| Some((id, properties(id)?)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<Value<'static>> {
        properties(id)
            .and_then(|mut own| own.remove(name))
            .ok_or_else(|| unknown(id))
    }

    fn event(&self, id: i32, event: &str, _data: Value<'_>, _time: u32) {
        self.clicked(id, event);
    }

    fn event_group(&self, events: Vec<(i32, String, Value<'_>, u32)>) -> Vec<i32> {
        events
            .into_iter()
            .filter(|(id, event, ..)| !self.clicked(*id, event))
            .map(|(id, ..)| id)
            .collect()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Serve the icon and hand it to every tray host that comes up, for as long as the app runs.
fn serve(icon: Vec<Pixmap>, commands: async_channel::Sender<Command>) -> zbus::Result<()> {
    let menu = Menu {
        commands: commands.clone(),
    };
    let connection = Builder::session()?
        .serve_at(MENU_PATH, menu)?
        .serve_at(ITEM_PATH, Item { icon, commands })?
        .build()?;
    // The unique name: Waybar reads items there, whatever name they register.
    let name = connection
        .unique_name()
        .map(ToString::to_string)
        .unwrap_or_default();
    let watcher = Proxy::new(&connection, WATCHER, WATCHER_PATH, WATCHER)?;
    let register = || {
        // No host is fine: its arrival is the next owner change.
        let _: zbus::Result<()> = watcher.call("RegisterStatusNotifierItem", &(name.as_str(),));
    };
    // Subscribed before the first try, so a host starting in between is not missed.
    let hosts = watcher.receive_owner_changed()?;
    register();
    for owner in hosts {
        if owner.is_some() {
            register();
        }
    }
    Ok(())
}

/// Hyprland only marks a window urgent when it asks for focus itself (`focus_on_activate` is off
/// by default), so ask the compositor. Its Lua and classic configurations take different words.
fn focus_on_hyprland() -> bool {
    let (Some(runtime), Some(instance)) = (
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE"),
    ) else {
        return false;
    };
    let socket = PathBuf::from(runtime)
        .join("hypr")
        .join(instance)
        .join(".socket.sock");
    let pid = std::process::id();
    [
        format!("dispatch hl.dsp.focus({{ window = \"pid:{pid}\" }})"),
        format!("dispatch focuswindow pid:{pid}"),
    ]
    .iter()
    .any(|request| {
        let ask = || -> std::io::Result<String> {
            let mut stream = UnixStream::connect(&socket)?;
            stream.set_read_timeout(Some(Duration::from_secs(1)))?;
            stream.set_write_timeout(Some(Duration::from_secs(1)))?;
            stream.write_all(request.as_bytes())?;
            let mut reply = String::new();
            stream.read_to_string(&mut reply)?;
            Ok(reply)
        };
        ask().is_ok_and(|reply| reply.trim() == "ok")
    })
}

pub fn install(window: WindowHandle<Workspace>, cx: &mut App) -> gpui::Result<()> {
    let icon = [24, 32, 48, 64]
        .into_iter()
        .map(|size| Ok((size as i32, size as i32, crate::brand::tray_argb(size)?)))
        .collect::<gpui::Result<Vec<_>>>()?;
    let (send, receive) = async_channel::bounded(16);
    std::thread::Builder::new()
        .name("pantheon-tray".into())
        .spawn(move || {
            if let Err(error) = serve(icon, send) {
                eprintln!("Pantheon has no tray icon: {error}");
            }
        })?;
    cx.spawn(async move |cx| {
        while let Ok(command) = receive.recv().await {
            if command == Command::Quit {
                let _ = cx.update(|cx| cx.quit());
                break;
            }
            let focused = cx
                .background_executor()
                .spawn(async { focus_on_hyprland() })
                .await;
            let shown = window.update(cx, |app, window, cx| {
                if !focused {
                    window.activate_window();
                }
                if command == Command::Notifications && app.current_overlay() != Some(Overlay::Tray)
                {
                    app.show(Overlay::Tray, window, cx);
                }
            });
            if shown.is_err() {
                break;
            }
        }
    })
    .detach();
    Ok(())
}
