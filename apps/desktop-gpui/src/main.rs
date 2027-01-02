#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod activity_rows;
mod activity_ui;
mod agent_avatar_ui;
mod agent_message_ui;
mod boot_recovery;
mod brand;
mod classic;
#[cfg(any(feature = "click-to-source", debug_assertions))]
mod click_to_source;
mod composer_ui;
mod discovery;
mod editor;
mod highlighting;
mod icons;
mod library_ui;
#[cfg(target_os = "linux")]
mod linux_status_item;
#[cfg(target_os = "linux")]
mod linux_tray;
mod pages;
mod paint_swatches;
mod plugin_images;
mod portal_background;
mod probe;
mod release_status;
mod scrollbar;
mod shell_widgets;
mod status_stack_ui;
mod subagents_ui;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod system_tray;
mod task_notice_ui;
mod theme;
mod tiling_ui;
mod transcript_media;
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

/// Parity fixtures only: `--portal-assets` may stand Electron's Pixelarticons
/// in for these names. Normal builds draw Pantheon's own set (`icons.rs`).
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
            .chain(["default-orb.png".to_owned()])
            .map(|name| std::fs::read(directory.join(&name)).map(|bytes| (name, bytes)))
            .collect::<std::io::Result<_>>()?;
        Ok(Self { prepared })
    }
}

impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "pantheon-ink.png" => include_bytes!("../assets/brand/pantheon-ink.png"),
            "pantheon-light.png" => include_bytes!("../assets/brand/pantheon-light.png"),
            brand::WORDMARK_ON_LIGHT => brand::WORDMARK_ON_LIGHT_BYTES,
            brand::WORDMARK_ON_DARK => brand::WORDMARK_ON_DARK_BYTES,
            "hermes.png" => include_bytes!("../assets/brand/hermes-frame-0.png"),
            "sidebar-noise-dark.png" => {
                include_bytes!("../assets/textures/portal-noise-dark.png")
            }
            "sidebar-noise-light.png" => {
                include_bytes!("../assets/textures/portal-noise-light.png")
            }
            _ => {
                if let Some(bytes) = icons::asset(path) {
                    return Ok(Some(Cow::Borrowed(bytes)));
                }
                if let Some(bytes) = self.prepared.get(path) {
                    return Ok(Some(Cow::Owned(bytes.clone())));
                }
                return Ok(portal_background::backdrop_asset(path).map(Cow::Borrowed));
            }
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok([
            "pantheon-ink.png",
            "pantheon-light.png",
            brand::WORDMARK_ON_LIGHT,
            brand::WORDMARK_ON_DARK,
            "hermes.png",
            "sidebar-noise-dark.png",
            "sidebar-noise-light.png",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain(icons::SET.iter().map(|(name, _)| format!("{name}.svg")))
        .chain(
            portal_background::BACKDROPS
                .iter()
                .map(|(name, _)| (*name).to_owned()),
        )
        .chain(
            self.prepared
                .keys()
                .filter(|name| icons::asset(name).is_none())
                .cloned(),
        )
        .map(Into::into)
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
    hermes_desktop_gpui::kpi::mark("start", "");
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
    // A pin or shortcut aimed at an old `releases\<build>` would run stale code that update
    // checks (relative to `current`) call up to date. Start the selected release instead.
    if matches!(launch.mode, Mode::Attach { .. })
        && hermes_desktop_gpui::native_update::redirect_stale_launch()
    {
        return ExitCode::SUCCESS;
    }
    // Pin the installed build id while this release directory is certainly present: an
    // update that runs while the app is open may later prune it from disk.
    let _ = hermes_desktop_gpui::native_update::installed_build_id();
    // One taskbar button: the window and the pinned Start menu shortcut share this ID.
    #[cfg(windows)]
    {
        hermes_desktop_gpui::windows_identity::adopt();
        hermes_desktop_gpui::native_update::retire_legacy_windows_root();
        hermes_desktop_gpui::windows_identity::stamp_shortcut_in_background();
    }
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
                Cow::Borrowed(include_bytes!("../assets/fonts/MonaSans.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/Oswald.ttf").as_slice()),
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
    let freezes = state_dir.as_ref().map(|dir| dir.join("freezes.log"));
    // Start attaching to the local gateway immediately in parallel with Vulkan/font/window setup
    // so the connection is ready before the first frame even finishes painting.
    let mut preconnect = (matches!(launch.mode, Mode::Attach { .. }) && launch.remote.is_none())
        .then(|| hermes_desktop_gpui::gateway::Gateway::launch(&launch));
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
            #[cfg(any(feature = "click-to-source", debug_assertions))]
            click_to_source::install(cx);
            cx.on_action(|_: &ui::Quit, cx| cx.quit());
            cx.set_menus(vec![Menu {
                name: brand::NAME.into(),
                items: vec![MenuItem::action("Quit Pantheon", ui::Quit)],
            }]);
            editor::register_fonts(cx);
            if let Some(probe) = &probe {
                cx.set_global(scrollbar::Observer(probe.clone()));
            }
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
                    let preconnect = preconnect.take();
                    let workspace = cx.new(|cx| {
                        Workspace::new(
                            launch,
                            state_dir,
                            probe,
                            portal_art,
                            highlight_worker,
                            preconnect,
                            cx,
                        )
                    });
                    workspace.read(cx).focus.focus(window);
                    workspace.update(cx, |_, cx| {
                        cx.observe_window_activation(window, |app, window, cx| {
                            app.sync_routine_window(window, cx);
                            app.sync_notices(window, cx);
                            if !window.is_window_active() {
                                app.release_screen_input(cx);
                            }
                        })
                        .detach();
                    });
                    window.on_window_should_close(cx, |window, cx| {
                        if let Some(Some(app)) = window.root::<Workspace>() {
                            app.update(cx, |app, cx| {
                                app.end_voice(None);
                                app.persist_workspace(cx);
                            });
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
            if let Some(path) = freezes {
                let (asked, answer) = hermes_desktop_gpui::freeze_log::watch(path);
                cx.spawn(
                    async move |_| {
                        while asked.recv().await.is_ok() && answer.send(()).is_ok() {}
                    },
                )
                .detach();
            }
            cx.on_app_quit(move |cx| {
                let _ = window.update(cx, |app, _, cx| {
                    app.end_voice(None);
                    app.persist_workspace(cx);
                });
                hermes_desktop_gpui::saves::settle_all(std::time::Duration::from_secs(10));
                std::future::ready(())
            })
            .detach();
            #[cfg(target_os = "linux")]
            if let Some(path) = &tray_helper {
                if linux_tray::install(path, window, cx).is_err() {
                    eprintln!("Hermes could not open the X11 tray helper");
                }
            } else if let Err(error) = linux_status_item::install(window, cx) {
                eprintln!("Pantheon has no tray icon: {error}");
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
