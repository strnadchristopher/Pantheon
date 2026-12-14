use crate::workspace::Workspace;
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Mode,
    native_update::{self, Channel, Platform, PreparedUpdate, Release},
};
use native_update::next_check_delay;

#[derive(Default)]
pub struct NativeUpdate {
    pub release: Option<Release>,
    pub ready: Option<PreparedUpdate>,
    pub busy: bool,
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
            && !self.native_update.busy
            && self.native_update.ready.is_none()
        {
            self.restart_release_watch(cx);
        }
    }

    fn restart_release_watch(&mut self, cx: &mut Context<Self>) {
        self.release_watch += 1;
        self.watch_release_status(cx);
    }

    pub fn watch_release_status(&self, cx: &mut Context<Self>) {
        let fixture = matches!(self.launch.mode, Mode::Fixture { .. });
        if !fixture
            && !cfg!(all(
                target_arch = "x86_64",
                any(target_os = "linux", target_os = "windows")
            ))
        {
            return;
        }
        let pinned = fixture
            .then(|| std::env::var("HERMES_FORK_UPDATE_FEED").ok())
            .flatten();
        if fixture
            && !pinned
                .as_deref()
                .is_some_and(|feed| feed.starts_with("http://127.0.0.1:"))
        {
            return;
        }
        let platform = if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        };
        // A refresh retires this loop by advancing the watch generation.
        let generation = self.release_watch;
        cx.spawn(async move |app, cx| {
            loop {
                let Ok(Some(channel)) = app.update(cx, |app, cx| {
                    if app.release_watch != generation {
                        return None;
                    }
                    app.native_update.checking = true;
                    if app.current_overlay() == Some(crate::workspace::Overlay::Updates) {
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
                        if !app.native_update.busy && app.native_update.ready.is_none() {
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
                                    let found = release.is_some();
                                    app.native_update.release = release;
                                    app.native_update.check_error = None;
                                    // Download at once, leaving activation for Update app.
                                    if found && !fixture {
                                        app.download_native_update(cx);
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

    /// Activate the download once client work is safe.
    pub fn install_native_update(&mut self, cx: &mut Context<Self>) {
        let app = &mut self.native_update;
        if app.waiting || matches!(self.launch.mode, Mode::Fixture { .. }) {
            return;
        }
        if app.ready.is_none() {
            if app.error.as_deref() == Some(native_update::UPDATE_BUSY) {
                self.download_native_update(cx);
            }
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

    /// Download and stage the detected release in the background.
    fn download_native_update(&mut self, cx: &mut Context<Self>) {
        if self.native_update.busy || self.native_update.ready.is_some() {
            return;
        }
        let Some(release) = self.native_update.release.clone() else {
            return;
        };
        self.native_update.busy = true;
        self.native_update.error = None;
        self.native_update.details = false;
        cx.notify();
        let generation = self.release_watch;
        let task = cx
            .background_executor()
            .spawn(async move { native_update::prepare_update(&release) });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| {
                app.native_update.busy = false;
                if generation == app.release_watch {
                    match result {
                        Ok(prepared) => app.native_update.ready = Some(prepared),
                        Err(error) => app.native_update.error = Some(error),
                    }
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
