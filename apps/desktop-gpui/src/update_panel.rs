//! Release checks and launcher handoff for the backend, and updates for the native app.
use super::{Operation, Workspace};
use crate::{
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::{Mode, Reply},
    native_update::Channel,
    wire::{BackendUpdateApply, BackendUpdateStatus, Method},
};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(2000);
// Backups, dependency repair and builds legitimately take minutes (Electron allows six).
const GIVE_UP: Duration = Duration::from_secs(6 * 60);

#[derive(serde::Serialize)]
struct ForkRuntimeCheck {
    channel: &'static str,
}

impl Method for ForkRuntimeCheck {
    const NAME: &'static str = "/api/hermes/fork-runtime/check";
    const HTTP_GET: bool = true;
    type Reply = ForkRuntimeStatus;
}

fn channel_arg(channel: Channel) -> &'static str {
    match channel {
        Channel::Stable => "stable",
        Channel::Beta => "beta",
    }
}

#[derive(serde::Deserialize)]
struct ForkRuntimeStatus {
    current: Option<String>,
    selected_commit: Option<String>,
    running_commit: Option<String>,
    running_version: Option<String>,
    available: Option<String>,
    message: String,
    update_command: Option<String>,
    #[serde(default)]
    handoff_required: bool,
    #[serde(default)]
    handoff: Vec<String>,
}

#[derive(Default)]
pub(crate) struct State {
    connection: u64,
    status: Option<Result<ForkRuntimeStatus, String>>,
    checking: bool,
    checked_channel: Option<Channel>,
    applying: bool,
    done: bool,
    progress: Option<String>,
    error: Option<String>,
    deadline: Option<Instant>,
}

impl State {
    fn checking(&self, connection: u64) -> bool {
        self.connection == connection && self.checking
    }

    fn status_for(
        &self,
        connection: u64,
        channel: Channel,
    ) -> Option<&Result<ForkRuntimeStatus, String>> {
        self.status
            .as_ref()
            .filter(|_| self.connection == connection && self.checked_channel == Some(channel))
    }
}

fn last_line(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().chars().take(160).collect())
}

impl Workspace {
    fn simulates_backend_apply(&self) -> bool {
        matches!(self.launch.mode, Mode::Fixture { .. })
            && self.launch.remote.is_none()
            && self.backend_update_channel() == Channel::Stable
    }

    /// Number shown on the rail badge: app, backend and upstream updates.
    pub(crate) fn update_count(&self) -> usize {
        usize::from(self.release_available.is_some())
            + usize::from(matches!(
                self.backend_update.status_for(self.connection, self.backend_update_channel()),
                Some(Ok(status)) if status.available.is_some() || status.handoff_required
            ))
            + usize::from(self.updates.badge().is_some())
    }

    pub(crate) fn check_backend_update(&mut self, _force: bool, cx: &mut Context<Self>) {
        if self.backend_update.connection != self.connection {
            self.backend_update = State {
                connection: self.connection,
                ..State::default()
            };
        }
        if self.backend_update.checking || self.backend_update.applying || self.gateway.is_none() {
            return;
        }
        let channel = self.backend_update_channel();
        self.backend_update.status = None;
        self.backend_update.checked_channel = Some(channel);
        let request = ForkRuntimeCheck {
            channel: channel_arg(channel),
        };
        self.backend_update.checking = self.call(Operation::BackendCheck, request, cx);
        if !self.backend_update.checking {
            self.backend_update.status =
                Some(Err("Gateway connection cannot accept the check".into()));
        }
    }

    pub(super) fn finish_backend_check(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.backend_update.checking = false;
        if self.backend_update.checked_channel == Some(self.backend_update_channel()) {
            self.backend_update.status = Some(reply.decode::<ForkRuntimeCheck>());
        } else {
            self.check_backend_update(true, cx);
        }
        cx.notify();
    }

    pub(crate) fn backend_update_channel_changed(&mut self, cx: &mut Context<Self>) {
        self.backend_update.status = None;
        self.backend_update.checked_channel = None;
        self.check_backend_update(true, cx);
    }

    pub(super) fn apply_backend_update(&mut self, cx: &mut Context<Self>) {
        // The screenshot fixture simulates the historical update progress sequence.
        if !self.simulates_backend_apply() {
            return;
        }
        let state = &mut self.backend_update;
        if state.applying || state.checking {
            return;
        }
        state.error = None;
        state.done = false;
        state.progress = Some("Starting…".into());
        state.applying = true;
        if !self.call(Operation::BackendApply, BackendUpdateApply {}, cx) {
            let state = &mut self.backend_update;
            state.applying = false;
            state.progress = None;
            state.error = Some("Not connected to the backend. Reconnect and try again.".into());
        }
        cx.notify();
    }

    pub(super) fn finish_backend_apply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        match reply.decode::<BackendUpdateApply>() {
            Ok(started) if started.ok => {
                self.backend_update.deadline = Some(Instant::now() + GIVE_UP);
                cx.spawn(async move |app, cx| {
                    loop {
                        cx.background_executor().timer(POLL).await;
                        let more = app.update(cx, |app, cx| app.poll_backend_update(cx));
                        if !matches!(more, Ok(true)) {
                            break;
                        }
                    }
                })
                .detach();
            }
            Ok(started) => self.stop_backend_update(Some(
                started
                    .message
                    .unwrap_or_else(|| "The fixture did not start its simulated update.".into()),
            )),
            Err(error) => self.stop_backend_update(Some(error)),
        }
        cx.notify();
    }

    fn stop_backend_update(&mut self, error: Option<String>) {
        let state = &mut self.backend_update;
        state.applying = false;
        state.deadline = None;
        state.done = error.is_none();
        state.error = error;
        if state.error.is_some() {
            state.progress = None;
        }
    }

    /// One tick of the fixture's simulated update progress loop.
    fn poll_backend_update(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.backend_update.applying {
            return false;
        }
        if self
            .backend_update
            .deadline
            .is_some_and(|deadline| Instant::now() > deadline)
        {
            self.stop_backend_update(Some(
                "The update is taking too long. Check the backend.".into(),
            ));
            cx.notify();
            return false;
        }
        self.call(
            Operation::BackendStatus,
            BackendUpdateStatus { lines: 40 },
            cx,
        );
        true
    }

    pub(super) fn finish_backend_status(&mut self, reply: Reply, cx: &mut Context<Self>) {
        if !self.backend_update.applying {
            return;
        }
        let Ok(progress) = reply.decode::<BackendUpdateStatus>() else {
            return;
        };
        if let Some(line) = last_line(&progress.lines) {
            self.backend_update.progress = Some(line);
        }
        if progress.running {
            return;
        }
        match progress.exit_code {
            Some(code) if code != 0 => {
                let detail = last_line(&progress.lines).unwrap_or_default();
                self.stop_backend_update(Some(format!(
                    "The update failed (exit {code}). {detail}"
                )));
            }
            _ => {
                self.stop_backend_update(None);
                self.backend_update.progress = Some("Updated".into());
                self.check_backend_update(true, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn update_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = &self.backend_update;
        let channel = self.backend_update_channel();
        let beta = channel == Channel::Beta;
        let backend_status = state.status_for(self.connection, channel);
        let checking = state.checking(self.connection);
        let refreshing = checking || self.native_update.checking;
        let card = || {
            column()
                .gap(px(6.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(palette.ink.opacity(0.03))
        };
        let header = |title: &str, current: String| {
            row()
                .justify_between()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_owned()),
                )
                .child(muted(current, palette).text_size(px(12.)))
        };
        let mut rows = Vec::new();

        // Backend.
        let status = backend_status.and_then(|reply| reply.as_ref().ok());
        let current = status
            .and_then(|status| status.running_version.as_deref())
            .unwrap_or("—");
        let mut details = Vec::new();
        match backend_status {
            Some(Ok(status)) => {
                details.push(format!(
                    "Running commit · {}",
                    status.running_commit.as_deref().unwrap_or("Unknown")
                ));
                if let Some(build) = status.current.as_deref() {
                    let selected = match status.selected_commit.as_deref() {
                        Some(commit) if commit != build => format!("{build} ({commit})"),
                        _ => build.to_owned(),
                    };
                    details.push(format!("Selected runtime · {selected}"));
                }
                if let Some(build) = &status.available {
                    details.push(if beta {
                        format!("Commit {build} is available.")
                    } else {
                        format!("Build {build} is available.")
                    });
                }
                details.push(status.message.clone());
                details.extend(status.update_command.iter().chain(&status.handoff).cloned());
            }
            Some(Err(error)) => details.push(format!(
                "Couldn't check the connected backend ({error}). On the backend host, run hermes fork-runtime --channel {} check.",
                channel_arg(channel)
            )),
            None => details.push(if checking {
                "Checking…".into()
            } else {
                "Not checked yet.".into()
            }),
        }
        let fixture_apply = self.simulates_backend_apply();
        let can_apply = !checking && status.is_some_and(|status| status.available.is_some());
        let label = if state.applying {
            "Updating…"
        } else {
            "Update backend"
        };
        rows.push(
            card()
                .child(header("Backend", current.to_owned()))
                .children(details.into_iter().map(|line| muted(line, palette)))
                .when_some(
                    state
                        .progress
                        .clone()
                        .filter(|_| state.applying || state.done),
                    |card, text| card.child(muted(text, palette).text_size(px(12.))),
                )
                .when_some(state.error.clone(), |card, error| {
                    card.child(
                        div()
                            .text_color(palette.brand_ink)
                            .text_size(px(12.))
                            .child(error),
                    )
                })
                .child(
                    row()
                        .gap(px(8.))
                        .when(fixture_apply, |row| {
                            row.child(
                                button("update-backend", label, palette)
                                    .relative()
                                    .children(crate::probe::region(
                                        &self.probe,
                                        "update-backend",
                                        None,
                                    ))
                                    .when(state.applying || !can_apply, |b| b.opacity(0.5))
                                    .when(!state.applying && can_apply, |b| {
                                        b.on_click(
                                            cx.listener(|app, _, _, cx| {
                                                app.apply_backend_update(cx)
                                            }),
                                        )
                                    }),
                            )
                        })
                        .child(
                            button(
                                "update-recheck",
                                if refreshing {
                                    "Checking…"
                                } else {
                                    "Check again"
                                },
                                palette,
                            )
                            .relative()
                            .children(crate::probe::region(&self.probe, "update-recheck", None))
                            .when(refreshing || state.applying, |b| b.opacity(0.5))
                            .when(!refreshing && !state.applying, |b| {
                                b.on_click(cx.listener(|app, _, _, cx| {
                                    app.refresh_updates(cx);
                                    cx.notify();
                                }))
                            }),
                        ),
                )
                .into_any_element(),
        );

        // This app.
        let app = &self.native_update;
        let build = hermes_desktop_gpui::native_update::installed_build_id().unwrap_or("dev");
        let ready = app.ready.is_some();
        let app_label = if app.busy
            && app
                .release
                .as_ref()
                .is_some_and(|release| release.asset.is_none())
        {
            "Building…"
        } else if app.busy {
            "Downloading…"
        } else if ready {
            "Restart to update"
        } else {
            "Update app"
        };
        rows.push(
            card()
                .child(header(
                    "App",
                    format!(
                        "{} · {build} · {}",
                        env!("CARGO_PKG_VERSION"),
                        self.update_channel().label()
                    ),
                ))
                .child(muted(
                    match &app.release {
                        Some(release) => {
                            format!("Build {} is available.", release.identity.build_id)
                        }
                        None if app.checking => "Checking…".into(),
                        None if app.check_error.is_some() => "Update status unavailable.".into(),
                        None => "Up to date.".into(),
                    },
                    palette,
                ))
                .when_some(
                    app.check_error.clone().filter(|_| app.release.is_none()),
                    |card, error| {
                        card.child(muted(
                            format!("Could not check for updates: {error}"),
                            palette,
                        ))
                    },
                )
                .when_some(app.error.clone(), |card, error| {
                    card.child(
                        div()
                            .text_color(palette.brand_ink)
                            .text_size(px(12.))
                            .child(error),
                    )
                })
                .child(
                    row().child(
                        button("update-app", app_label, palette)
                            .relative()
                            .children(crate::probe::region(&self.probe, "update-app", None))
                            .when(app.release.is_none() || app.busy, |b| b.opacity(0.5))
                            .when(app.release.is_some() && !app.busy, |b| {
                                b.on_click(
                                    cx.listener(|app, _, _, cx| app.install_native_update(cx)),
                                )
                            }),
                    ),
                )
                .into_any_element(),
        );

        // Hermes upstream changes (the existing review chat).
        if let Some(count) = self.updates.badge() {
            rows.push(
                card()
                    .child(header("Upstream", format!("{count} new")))
                    .child(muted(
                        "Changes from Nous Research's Hermes are waiting for review.",
                        palette,
                    ))
                    .child(row().child(
                        button("update-upstream", "Review changes", palette).on_click(
                            cx.listener(|app, _, window, cx| app.open_updates(window, cx)),
                        ),
                    ))
                    .into_any_element(),
            );
        }
        rows
    }
}
