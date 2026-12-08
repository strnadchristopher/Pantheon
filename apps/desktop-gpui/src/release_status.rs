use crate::workspace::Workspace;
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Mode,
    native_update::{self, Platform, PreparedUpdate, Release},
};
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub struct NativeUpdate {
    pub release: Option<Release>,
    pub ready: Option<PreparedUpdate>,
    pub busy: bool,
    pub error: Option<String>,
}

impl Workspace {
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
        let feed = if fixture {
            let Some(feed) = std::env::var("HERMES_FORK_UPDATE_FEED")
                .ok()
                .filter(|f| f.starts_with("http://127.0.0.1:"))
            else {
                return;
            };
            feed
        } else {
            std::env::var("HERMES_FORK_UPDATE_FEED")
                .unwrap_or_else(|_| native_update::RELEASE_FEED.into())
        };
        let platform = if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        };
        cx.spawn(async move |app, cx| {
            loop {
                let feed = feed.clone();
                let release = cx
                    .background_executor()
                    .spawn(async move {
                        native_update::check(&feed, platform, option_env!("HERMES_FORK_BUILD_ID"))
                    })
                    .await;
                if app
                    .update(cx, |app, cx| {
                        // A transient check failure keeps the last known offer.
                        if !app.native_update.busy
                            && app.native_update.ready.is_none()
                            && let Ok(release) = release
                        {
                            app.release_available =
                                release.as_ref().map(|r| r.identity.build_id.clone());
                            app.native_update.release = release;
                            cx.notify();
                        }
                    })
                    .is_err()
                    || fixture
                {
                    return;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        })
        .detach();
    }

    pub fn install_native_update(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(windows))]
        {
            cx.open_url(native_update::RELEASE_PAGE);
        }
        #[cfg(windows)]
        {
            if self.native_update.busy || matches!(self.launch.mode, Mode::Fixture { .. }) {
                return;
            }
            if self.native_update.ready.is_some() {
                if self.tabs.iter().any(|tile| tile.prevents_update_restart()) {
                    self.native_update.error =
                        Some("Wait for active work and queued prompts before restarting.".into());
                    cx.notify();
                    return;
                }
                if !self.flush_workspace(cx) {
                    self.native_update.error =
                        Some("Save the native workspace before restarting.".into());
                    cx.notify();
                    return;
                }
                let prepared = self.native_update.ready.as_ref().expect("prepared update");
                match native_update::windows::restart(prepared) {
                    Ok(()) => cx.quit(),
                    Err(error) => {
                        self.native_update.error = Some(error);
                        cx.notify();
                    }
                }
                return;
            }
            let Some(release) = self.native_update.release.clone() else {
                return;
            };
            self.native_update.busy = true;
            self.native_update.error = None;
            cx.notify();
            let task = cx.background_executor().spawn(async move {
                native_update::prepare_windows(&native_update::windows_root()?, &release)
            });
            cx.spawn(async move |app, cx| {
                let result = task.await;
                let _ = app.update(cx, |app, cx| {
                    app.native_update.busy = false;
                    match result {
                        Ok(prepared) => app.native_update.ready = Some(prepared),
                        Err(error) => app.native_update.error = Some(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}
