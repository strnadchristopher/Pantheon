use crate::workspace::Workspace;
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Mode,
    native_update::{self, Channel, Platform, PreparedUpdate, Release},
};
use native_update::{Phase, next_check_delay};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use std::time::Duration;

#[derive(Default)]
pub struct NativeUpdate {
    pub release: Option<Release>,
    pub ready: Option<PreparedUpdate>,
    pub busy: bool,
    /// The real preparation stage while `busy`, written by the background task.
    pub phase: Option<Phase>,
    /// The stage the last preparation failed in, so the bar can show where it stopped.
    pub failed_at: Option<Phase>,
    /// Update app was pressed: the current channel is being checked before any download.
    pub preflight: bool,
    pub checking: bool,
    pub error: Option<String>,
    /// Last failed check, shown in the Updates panel instead of a silent "Up to date".
    pub check_error: Option<String>,
    /// Update app was pressed; it restarts once client work is safe.
    pub waiting: bool,
    /// The Updates panel's failure details are open.
    pub details: bool,
}

impl Workspace {
    /// The channel this app updates from: the Settings choice, else the installed build's own.
    pub fn update_channel(&self) -> Channel {
        self.ui_settings
            .update_channel
            .unwrap_or_else(native_update::installed_channel)
    }

    /// The channel the backend's runtime follows (stable until chosen).
    pub fn backend_update_channel(&self) -> Channel {
        self.ui_settings.backend_update_channel.unwrap_or_default()
    }

    /// Settings → Release channel → Desktop app. Drops an offer from the old channel and checks
    /// the new one at once.
    pub fn set_update_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        if self.ui_settings.update_channel == Some(channel) {
            return;
        }
        let changed = self.update_channel() != channel;
        self.ui_settings.update_channel = Some(channel);
        self.save_ui_settings(cx);
        if changed {
            self.native_release_channel_changed(cx);
        }
        cx.notify();
    }

    /// Settings → Release channel → Backend. Refresh the connected backend's offer immediately.
    pub fn set_backend_update_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        if self.ui_settings.backend_update_channel == Some(channel) {
            return;
        }
        self.ui_settings.backend_update_channel = Some(channel);
        self.save_ui_settings(cx);
        self.backend_update_channel_changed(cx);
        cx.notify();
    }

    /// The saved channel changed. A prepared download from the previous channel is obsolete.
    pub fn native_release_channel_changed(&mut self, cx: &mut Context<Self>) {
        let busy = self.native_update.busy;
        self.native_update = NativeUpdate {
            busy,
            ..NativeUpdate::default()
        };
        self.release_available = None;
        self.restart_release_watch(cx);
    }

    /// Explicit refresh keeps the last offer until a successful response replaces it.
    pub fn refresh_updates(&mut self, cx: &mut Context<Self>) {
        self.check_backend_update(true, cx);
        if !self.native_update.checking
            && !self.native_update.preflight
            && !self.native_update.busy
            && self.native_update.ready.is_none()
        {
            self.restart_release_watch(cx);
        }
    }

    pub(crate) fn restart_release_watch(&mut self, cx: &mut Context<Self>) {
        self.release_watch += 1;
        self.watch_release_status_after(None, cx);
    }

    /// Where this build checks for releases: the real feeds, or a loopback fixture feed.
    /// None when this platform (or fixture) has no native updates.
    fn release_source(&self) -> Option<(Platform, Option<String>)> {
        let fixture = matches!(self.launch.mode, Mode::Fixture { .. });
        if !fixture
            && !cfg!(all(
                target_arch = "x86_64",
                any(target_os = "linux", target_os = "windows")
            ))
        {
            return None;
        }
        let pinned = fixture
            .then(|| std::env::var("HERMES_FORK_UPDATE_FEED").ok())
            .flatten();
        if fixture
            && !pinned
                .as_deref()
                .is_some_and(|feed| feed.starts_with("http://127.0.0.1:"))
        {
            return None;
        }
        let platform = if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        };
        Some((platform, pinned))
    }

    pub fn watch_release_status(&self, cx: &mut Context<Self>) {
        self.watch_release_status_after(None, cx);
    }

    /// The background watch only discovers releases; Update app checks again and downloads.
    fn watch_release_status_after(&self, first: Option<Duration>, cx: &mut Context<Self>) {
        let fixture = matches!(self.launch.mode, Mode::Fixture { .. });
        let Some((platform, pinned)) = self.release_source() else {
            return;
        };
        // A refresh retires this loop by advancing the watch generation.
        let generation = self.release_watch;
        cx.spawn(async move |app, cx| {
            if let Some(first) = first {
                cx.background_executor().timer(first).await;
            }
            loop {
                let Ok(Some(channel)) = app.update(cx, |app, cx| {
                    if app.release_watch != generation {
                        return None;
                    }
                    app.native_update.checking = true;
                    if app.updates_page_shown() {
                        cx.notify();
                    }
                    Some(app.update_channel())
                }) else {
                    return;
                };
                let pinned = pinned.clone();
                let release = cx
                    .background_executor()
                    .spawn(async move {
                        native_update::check_channel(channel, platform, pinned.as_deref())
                    })
                    .await;
                let failed = release.is_err();
                if !matches!(
                    app.update(cx, |app, cx| {
                        if app.release_watch != generation {
                            return false;
                        }
                        app.native_update.checking = false;
                        // A transient check failure keeps the last known offer.
                        if !app.native_update.busy
                            && !app.native_update.preflight
                            && app.native_update.ready.is_none()
                        {
                            match release {
                                Ok(release) => {
                                    app.release_available =
                                        release.as_ref().map(|r| r.identity.build_id.clone());
                                    let previous = app
                                        .native_update
                                        .release
                                        .as_ref()
                                        .map(|r| r.identity.build_id.as_str());
                                    if previous != app.release_available.as_deref() {
                                        app.native_update.error = None;
                                        app.native_update.details = false;
                                    }
                                    app.native_update.release = release;
                                    app.native_update.check_error = None;
                                    if app.updates_page_shown() {
                                        app.load_patch_notes(cx);
                                    }
                                }
                                Err(error) => app.native_update.check_error = Some(error),
                            }
                            cx.notify();
                        }
                        true
                    }),
                    Ok(true)
                ) || fixture
                {
                    return;
                }
                cx.background_executor()
                    .timer(next_check_delay(channel, failed))
                    .await;
            }
        })
        .detach();
    }

    /// Settings → "Use Electron app instead": point the launcher at the Electron app, start it
    /// and quit. When it is not installed, open the release page that carries its archive.
    pub fn use_electron_instead(&mut self, cx: &mut Context<Self>) {
        use hermes_desktop_gpui::frontend_switch::{Layout, switch_to_electron};
        let layout = match Layout::current() {
            Ok(layout) => layout,
            Err(error) => {
                self.report_error(error);
                cx.notify();
                return;
            }
        };
        if !layout.electron_installed() {
            cx.open_url(native_update::RELEASE_PAGE);
            self.report_error(
                "The Electron app is not installed. Opened the release page: download the Electron archive for your system and extract it, then try again."
                    .into(),
            );
            cx.notify();
            return;
        }
        if self.tabs.iter().any(|tile| tile.prevents_update_restart()) {
            self.report_error("Wait for active work and queued prompts before switching.".into());
            cx.notify();
            return;
        }
        if !self.flush_workspace(cx) {
            self.report_error("Save the native workspace before switching.".into());
            cx.notify();
            return;
        }
        let task = cx
            .background_executor()
            .spawn(async move { switch_to_electron(&layout) });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| match result {
                Ok(()) => cx.quit(),
                Err(error) => {
                    app.report_error(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Update app. Its action follows the real state: a prepared update restarts into it;
    /// anything else checks the current channel first and downloads only what that finds.
    /// Clicks while checking, preparing or waiting do nothing, so a double click starts one run.
    pub fn update_native_app(&mut self, cx: &mut Context<Self>) {
        let app = &self.native_update;
        if app.waiting || app.preflight || app.busy {
            return;
        }
        if app.ready.is_some() {
            self.install_native_update(cx);
        } else {
            self.preflight_native_update(cx);
        }
    }

    /// Check the selected channel now, ignoring the last displayed offer, then download the
    /// release it resolves. Up to date and check failures end here, without downloading.
    fn preflight_native_update(&mut self, cx: &mut Context<Self>) {
        let Some((platform, pinned)) = self.release_source() else {
            return;
        };
        // Retire the background watch so an older answer cannot overwrite this one.
        self.release_watch += 1;
        let generation = self.release_watch;
        let channel = self.update_channel();
        let app = &mut self.native_update;
        app.preflight = true;
        app.error = None;
        app.check_error = None;
        app.failed_at = None;
        app.details = false;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            native_update::check_channel(channel, platform, pinned.as_deref())
        });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| {
                if app.release_watch != generation {
                    // A channel switch or another check replaced this one.
                    return;
                }
                let update = &mut app.native_update;
                update.preflight = false;
                let failed = result.is_err();
                match result {
                    Ok(Some(release)) => {
                        app.release_available = Some(release.identity.build_id.clone());
                        app.native_update.release = Some(release);
                        app.download_native_update(cx);
                    }
                    Ok(None) => {
                        app.release_available = None;
                        app.native_update.release = None;
                    }
                    Err(error) => app.native_update.check_error = Some(error),
                }
                if !app.native_update.busy {
                    app.watch_release_status_after(Some(next_check_delay(channel, failed)), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Activate the download once client work is safe.
    pub fn install_native_update(&mut self, cx: &mut Context<Self>) {
        let app = &mut self.native_update;
        // Fixture runs stop at Restart needed: they never switch an install or relaunch.
        if app.waiting || app.ready.is_none() || matches!(self.launch.mode, Mode::Fixture { .. }) {
            return;
        }
        app.details = false;
        app.error = None;
        app.waiting = true;
        cx.notify();
        if !self.restart_native_update(cx) {
            return;
        }
        let generation = self.release_watch;
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                if !matches!(
                    app.update(cx, |app, cx| {
                        app.release_watch == generation && app.restart_native_update(cx)
                    }),
                    Ok(true)
                ) {
                    return;
                }
            }
        })
        .detach();
    }

    /// One restart attempt. True while it still waits for active work to finish.
    fn restart_native_update(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.native_update.waiting || self.native_update.ready.is_none() {
            return false;
        }
        let remote = self.launch.remote.is_some();
        let tiles = || self.tabs.iter().chain(&self.closing);
        if tiles().any(|tile| {
            hermes_desktop_gpui::workspace_lifecycle::app_restart_blocked(
                remote,
                tile.running,
                tile.submission.pending().is_some()
                    || tile.creating.is_some()
                    || tile.busy_input
                    || tile.routing
                    || tile.staging
                    || tile.recorder.is_some()
                    || tile.transcribing,
                &tile.outbox,
            )
        }) {
            return true;
        }
        self.native_update.waiting = false;
        cx.notify();
        if tiles().any(|tile| !tile.images.is_empty() || !tile.clarify.read(cx).text.is_empty()) {
            self.native_update.error =
                Some("Send or clear pending attachments and answers before restarting.".into());
            return false;
        }
        if !self.save_workspace_for_restart(cx) {
            self.native_update.error = Some("Save the native workspace before restarting.".into());
            return false;
        }
        let prepared = self.native_update.ready.as_mut().expect("prepared update");
        match native_update::install_and_restart(prepared) {
            Ok(()) => cx.quit(),
            Err(error) => {
                if error == native_update::PREPARED_UPDATE_EXPIRED {
                    self.native_update.ready = None;
                    self.restart_release_watch(cx);
                }
                self.native_update.error = Some(error);
            }
        }
        false
    }

    /// Download and stage the release the preflight resolved, reporting each real stage.
    fn download_native_update(&mut self, cx: &mut Context<Self>) {
        if self.native_update.busy || self.native_update.ready.is_some() {
            return;
        }
        let Some(release) = self.native_update.release.clone() else {
            return;
        };
        let fixture = matches!(self.launch.mode, Mode::Fixture { .. });
        // A fixture prepares into a disposable root, never the real install.
        if fixture && std::env::var_os("PANTHEON_GPUI_ROOT").is_none() {
            self.native_update.error = Some("Fixture updates need PANTHEON_GPUI_ROOT".into());
            cx.notify();
            return;
        }
        // Acceptance holds each stage briefly so its screenshot can be taken.
        let hold = fixture
            .then(|| std::env::var("PARITY_UPDATE_STAGE_MS").ok())
            .flatten()
            .and_then(|ms| ms.parse().ok())
            .map(Duration::from_millis);
        let update = &mut self.native_update;
        update.busy = true;
        update.phase = Some(Phase::Downloading);
        update.failed_at = None;
        update.error = None;
        update.details = false;
        cx.notify();
        let generation = self.release_watch;
        let shared = Arc::new(AtomicU8::new(Phase::Downloading as u8));
        let reported = shared.clone();
        let finished = shared.clone();
        let task = cx.background_executor().spawn(async move {
            let report = move |phase: Phase| {
                reported.store(phase as u8, Ordering::Release);
                if let Some(hold) = hold {
                    std::thread::sleep(hold);
                }
            };
            let prepared = native_update::prepare_update_with(&release, &report);
            if let (Some(hold), Ok(_)) = (hold, &prepared) {
                std::thread::sleep(hold);
            }
            prepared
        });
        let reached = |shared: &AtomicU8| match shared.load(Ordering::Acquire) {
            2 => Phase::Installing,
            _ => Phase::Downloading,
        };
        // Follow the stage the task reports; the bar moves only when the work does.
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let phase = reached(&shared);
                let more = app.update(cx, |app, cx| {
                    let update = &mut app.native_update;
                    if !update.busy {
                        return false;
                    }
                    if update.phase != Some(phase) {
                        update.phase = Some(phase);
                        cx.notify();
                    }
                    true
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| {
                let update = &mut app.native_update;
                update.busy = false;
                update.phase = None;
                // The stage the task itself last reported, not the last one drawn.
                let stage = Some(reached(&finished));
                if generation == app.release_watch {
                    match result {
                        Ok(prepared) => update.ready = Some(prepared),
                        Err(error) => {
                            update.failed_at = stage;
                            update.error = Some(error);
                        }
                    }
                    let channel = app.update_channel();
                    app.watch_release_status_after(Some(next_check_delay(channel, false)), cx);
                } else {
                    drop(result);
                    app.restart_release_watch(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
