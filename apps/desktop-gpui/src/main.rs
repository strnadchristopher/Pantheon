#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod activity_rows;
mod activity_ui;
mod boot_recovery;
mod brand;
mod classic;
mod composer_ui;
mod discovery;
mod editor;
mod highlighting;
mod library_ui;
#[cfg(target_os = "linux")]
mod linux_tray;
mod pages;
mod paint_swatches;
mod plugin_images;
mod portal_background;
mod probe;
mod release_status;
mod shell_widgets;
mod status_stack_ui;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod system_tray;
mod theme;
mod tiling_ui;
mod transcript_selection;
mod transcript_text;
mod ui;
mod workspace;

use gpui::{prelude::*, *};
use hermes_desktop_gpui::gateway::{Launch, Mode};
// Re-exported so UI modules can say `crate::mvp::MVP`.
#[allow(unused_imports)]
use hermes_desktop_gpui::frame_stats;
#[allow(unused_imports)]
use hermes_desktop_gpui::markdown;
#[allow(unused_imports)]
use hermes_desktop_gpui::mvp;
#[allow(unused_imports)]
use hermes_desktop_gpui::reveal;
use hermes_desktop_gpui::window_chrome::MACOS_TRAFFIC_LIGHT_TOP;
use std::{borrow::Cow, ffi::OsStr, path::PathBuf, process::ExitCode};
use workspace::Workspace;

const PORTAL_ICONS: &[&str] = &[
    "message",
    "robot",
    "circle-square",
    "clock",
    "download",
    "plug",
    "chart",
    "file",
    "folder",
    "bell",
    "settings-cog",
    "search",
    "plus",
    "mic",
    "zap",
    "corner-down-left",
    "chevron-left",
    "chevron-right",
    "chevron-down",
];

/// Every glyph the shell asks for, shipped in normal builds. These are the
/// reviewed Pixelarticons (MIT) used by Electron's pixel-icon-registry and the
/// Codicons (CC BY 4.0) used by its tiling controls, at their pinned versions.
/// `--portal-assets` may still replace the Pixelarticons for parity fixtures.
macro_rules! bundled_icons {
    ($($dir:literal / $name:literal),* $(,)?) => {
        &[$((
            concat!($name, ".svg"),
            include_bytes!(concat!("../assets/icons/", $dir, "/", $name, ".svg")) as &[u8],
        )),*]
    };
}
const BUNDLED_ICONS: &[(&str, &[u8])] = bundled_icons![
    "transcript" / "transcript-copy",
    "transcript" / "transcript-check",
    "transcript" / "transcript-retry",
    "transcript" / "transcript-edit",
    "transcript" / "transcript-fork",
    "pixelarticons" / "message",
    "pixelarticons" / "robot",
    "pixelarticons" / "circle-square",
    "pixelarticons" / "clock",
    "pixelarticons" / "download",
    "pixelarticons" / "plug",
    "pixelarticons" / "chart",
    "pixelarticons" / "file",
    "pixelarticons" / "folder",
    "pixelarticons" / "bell",
    "pixelarticons" / "settings-cog",
    "pixelarticons" / "search",
    "pixelarticons" / "plus",
    "pixelarticons" / "mic",
    "pixelarticons" / "zap",
    "pixelarticons" / "corner-down-left",
    "pixelarticons" / "chevron-left",
    "pixelarticons" / "chevron-right",
    "pixelarticons" / "chevron-down",
    "codicons" / "layout",
    "codicons" / "layout-sidebar-left",
    "codicons" / "layout-sidebar-right",
    "codicons" / "split-horizontal",
    "codicons" / "three-bars",
    "codicons" / "arrow-swap",
    "codicons" / "screen-full",
    "codicons" / "ellipsis",
    "shell" / "archive",
    "shell" / "unarchive",
    "shell" / "close",
];

const PORTAL_FONTS: &[&str] = &[
    "Oswald-300.ttf",
    "MonaSans-400.ttf",
    "MonaSans-500.ttf",
    "MonaSans-600.ttf",
    "JetBrainsMono-Regular.ttf",
];

#[derive(Default)]
struct DesktopAssets {
    prepared: std::collections::BTreeMap<String, Vec<u8>>,
}

impl DesktopAssets {
    fn from_directory(directory: &std::path::Path) -> std::io::Result<Self> {
        let prepared = PORTAL_ICONS
            .iter()
            .map(|icon| format!("{icon}.svg"))
            .chain(["default-orb.png", "usage-lattice.png"].map(str::to_owned))
            .map(|name| std::fs::read(directory.join(&name)).map(|bytes| (name, bytes)))
            .collect::<std::io::Result<_>>()?;
        Ok(Self { prepared })
    }
}

impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "pantheon-ink.png" => include_bytes!("../../desktop/public/pantheon-ink.png"),
            "pantheon-light.png" => include_bytes!("../../desktop/public/pantheon-light.png"),
            "agent.svg" => include_bytes!("../../desktop/src/assets/figma-agent-robot.svg"),
            "hermes.png" => include_bytes!("../../desktop/public/hermes-frames/hermes-frame-0.png"),
            "rail-robot.svg" => include_bytes!("../../desktop/src/assets/figma-rail-robot.svg"),
            "status-toggle.svg" => {
                include_bytes!("../../desktop/src/assets/portal-status-bar-toggle.svg")
            }
            "sidebar-noise-dark.png" => {
                include_bytes!("../../desktop/src/assets/portal-noise-dark.png")
            }
            "sidebar-noise-light.png" => {
                include_bytes!("../../desktop/src/assets/portal-noise-light.png")
            }
            _ => {
                if let Some(bytes) = self.prepared.get(path) {
                    return Ok(Some(Cow::Owned(bytes.clone())));
                }
                return Ok(BUNDLED_ICONS
                    .iter()
                    .find(|(name, _)| *name == path)
                    .map(|(_, bytes)| Cow::Borrowed(*bytes)));
            }
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok([
            "pantheon-ink.png",
            "pantheon-light.png",
            "agent.svg",
            "hermes.png",
            "rail-robot.svg",
            "status-toggle.svg",
            "sidebar-noise-dark.png",
            "sidebar-noise-light.png",
        ]
        .into_iter()
        .chain(BUNDLED_ICONS.iter().map(|(name, _)| *name))
        .chain(
            self.prepared
                .keys()
                .map(String::as_str)
                .filter(|name| BUNDLED_ICONS.iter().all(|(bundled, _)| bundled != name)),
        )
        .map(|name| name.to_owned().into())
        .collect())
    }
}

const USAGE: &str = "hermes-desktop-gpui [--python PATH] [--state-dir DIR] [--tray-helper PATH] [--portal-assets DIR] [--start | --fixture | --fixture-first-run] [--observe-fixture FILE]\nhermes-desktop-gpui --paint-swatches";

struct Options {
    launch: Launch,
    state_dir: Option<PathBuf>,
    observation: Option<PathBuf>,
    tray_helper: Option<PathBuf>,
    portal_assets: Option<PathBuf>,
}

fn launch_arguments() -> std::result::Result<Option<Options>, &'static str> {
    let mut args = std::env::args_os().skip(1);
    let mut python = None;
    let mut mode = None;
    let mut state_dir = None;
    let mut observation = None;
    let mut tray_helper = None;
    let mut portal_assets = None;
    while let Some(arg) = args.next() {
        if arg == OsStr::new("--help") || arg == OsStr::new("-h") {
            return Ok(None);
        }
        if arg == OsStr::new("--python") && python.is_none() {
            python = Some(PathBuf::from(args.next().ok_or("--python needs a path")?));
            continue;
        }
        if arg == OsStr::new("--state-dir") {
            state_dir = Some(PathBuf::from(
                args.next().ok_or("--state-dir needs a directory")?,
            ));
            continue;
        }
        if arg == OsStr::new("--observe-fixture") {
            observation = Some(PathBuf::from(
                args.next().ok_or("--observe-fixture needs a file")?,
            ));
            continue;
        }
        if arg == OsStr::new("--tray-helper") {
            tray_helper = Some(PathBuf::from(
                args.next().ok_or("--tray-helper needs an executable")?,
            ));
            continue;
        }
        if arg == OsStr::new("--portal-assets") {
            portal_assets = Some(PathBuf::from(
                args.next().ok_or("--portal-assets needs a directory")?,
            ));
            continue;
        }
        if mode.is_some() {
            return Err("Choose one launch mode");
        }
        mode = Some(match arg.to_str() {
            Some("--start") => Mode::Attach { start: true },
            Some("--fixture") => Mode::Fixture { first_run: false },
            Some("--fixture-first-run") => Mode::Fixture { first_run: true },
            _ => return Err("Unknown launch argument"),
        });
    }
    let mode = mode.unwrap_or(Mode::Attach { start: false });
    if observation.is_some() && (!matches!(mode, Mode::Fixture { .. }) || state_dir.is_none()) {
        return Err(
            "--observe-fixture requires a synthetic fixture and an explicit state directory",
        );
    }
    if state_dir.is_none() && matches!(mode, Mode::Attach { .. }) {
        state_dir = hermes_desktop_gpui::drafts::app_directory();
    }
    Ok(Some(Options {
        launch: Launch {
            python: python.unwrap_or_else(|| match mode {
                Mode::Fixture { .. } => if cfg!(windows) { "python" } else { "python3" }.into(),
                Mode::Attach { .. } => hermes_desktop_gpui::local_runtime::resolve_python(),
            }),
            mode,
            remote: None,
        },
        state_dir,
        observation,
        tray_helper,
        portal_assets,
    }))
}

fn main() -> ExitCode {
    if std::env::args_os()
        .skip(1)
        .eq([OsStr::new("--paint-swatches")])
    {
        return paint_swatches::run();
    }
    let Options {
        launch,
        state_dir,
        observation,
        tray_helper,
        portal_assets,
    } = match launch_arguments() {
        Ok(Some(launch)) => launch,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(reason) => {
            eprintln!("{reason}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let fixture_label = match launch.mode {
        Mode::Fixture { .. } => "Pantheon · Synthetic fixture",
        Mode::Attach { .. } => brand::NAME,
    };
    let probe = if let Some(path) = observation {
        let Some(content) = std::env::var_os("PARITY_CONTENT") else {
            eprintln!("Observed fixture requires PARITY_CONTENT");
            return ExitCode::FAILURE;
        };
        match probe::Probe::new(path, std::path::Path::new(&content)) {
            Ok(probe) => Some(probe),
            Err(_) => {
                eprintln!("Could not read observed fixture content");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let highlight_worker = portal_assets
        .as_ref()
        .and_then(|path| path.join("transcript-highlight.mjs").canonicalize().ok());
    let (assets, fonts) = match portal_assets {
        Some(path) => match (
            DesktopAssets::from_directory(&path),
            PORTAL_FONTS
                .iter()
                .map(|name| std::fs::read(path.join(name)).map(Cow::Owned))
                .collect::<std::io::Result<Vec<_>>>(),
        ) {
            (Ok(assets), Ok(fonts)) => (assets, fonts),
            _ => {
                eprintln!("The supplied Portal assets directory is incomplete");
                return ExitCode::FAILURE;
            }
        },
        None => (
            DesktopAssets::default(),
            vec![
                Cow::Borrowed(include_bytes!("../../desktop/src/fonts/MonaSans.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../../desktop/src/fonts/Oswald.ttf").as_slice()),
            ],
        ),
    };
    // Icons are always bundled. Only the fixture's prepared Portal art (fonts,
    // default orb) makes a font registration failure fatal.
    let portal_art = !assets.prepared.is_empty();
    // The first frame already wears the saved look (Archie Glass by default);
    // the workspace re-applies it once the profile's settings arrive.
    let look = hermes_desktop_gpui::ui_settings::WindowLook::load(state_dir.as_deref());
    let window_background = match (look.transparent, look.blur) {
        (false, _) => WindowBackgroundAppearance::Opaque,
        (true, false) => WindowBackgroundAppearance::Transparent,
        (true, true) => WindowBackgroundAppearance::Blurred,
    };
    let image_client = std::sync::Arc::new(plugin_images::Images::new(
        launch.python.clone(),
        matches!(launch.mode, Mode::Fixture { .. }),
    ));
    Application::new()
        .with_http_client(image_client)
        .with_assets(assets)
        .run(move |cx: &mut App| {
            let primary = if cfg!(target_os = "macos") {
                "cmd"
            } else {
                "ctrl"
            };
            editor::bind(cx, primary);
            ui::bind(cx, primary);
            cx.on_action(|_: &ui::Quit, cx| cx.quit());
            cx.set_menus(vec![Menu {
                name: brand::NAME.into(),
                items: vec![MenuItem::action("Quit Pantheon", ui::Quit)],
            }]);
            editor::register_fonts(cx);
            if cx.text_system().add_fonts(fonts).is_err() {
                eprintln!("Hermes fonts could not be registered");
                if portal_art {
                    cx.quit();
                    return;
                }
            }
            let bounds = Bounds::centered(None, size(px(1240.), px(800.)), cx);
            let result = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(400.), px(620.))),
                    window_background,
                    titlebar: Some(TitlebarOptions {
                        title: Some(fixture_label.into()),
                        appears_transparent: cfg!(target_os = "macos"),
                        traffic_light_position: cfg!(target_os = "macos")
                            .then(|| point(px(12.), px(MACOS_TRAFFIC_LIGHT_TOP))),
                    }),
                    app_id: Some(brand::APP_ID.into()),
                    ..Default::default()
                },
                move |window, cx| {
                    if let Err(error) = brand::set_window_icon(window) {
                        eprintln!("Could not set the Pantheon window icon: {error}");
                    }
                    let workspace = cx.new(|cx| {
                        Workspace::new(launch, state_dir, probe, portal_art, highlight_worker, cx)
                    });
                    workspace.read(cx).focus.focus(window);
                    workspace.update(cx, |_, cx| {
                        cx.observe_window_activation(window, |app, window, cx| {
                            if window.is_window_active() {
                                app.refresh_right_sidebar(cx);
                            }
                        })
                        .detach();
                    });
                    window.on_window_should_close(cx, |window, cx| {
                        if let Some(Some(app)) = window.root::<Workspace>() {
                            app.update(cx, |app, cx| app.flush_workspace(cx));
                        }
                        true
                    });
                    window
                        .observe_window_appearance(|window, _| window.refresh())
                        .detach();
                    workspace
                },
            );
            let _window = match result {
                Ok(window) => window,
                Err(error) => {
                    eprintln!("Could not open the GPUI window: {error}");
                    cx.quit();
                    return;
                }
            };
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            if system_tray::install(_window, cx).is_err() {
                eprintln!("Hermes could not open the system tray");
            }
            let window = _window;
            cx.on_app_quit(move |cx| {
                let _ = window.update(cx, |app, _, cx| app.flush_workspace(cx));
                std::future::ready(())
            })
            .detach();
            #[cfg(target_os = "linux")]
            if let Some(path) = &tray_helper
                && linux_tray::install(path, window, cx).is_err()
            {
                eprintln!("Hermes could not open the X11 tray helper");
            }
            #[cfg(not(target_os = "linux"))]
            let _ = tray_helper;
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
    ExitCode::SUCCESS
}
