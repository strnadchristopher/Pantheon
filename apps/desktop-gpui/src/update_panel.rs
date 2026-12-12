//! The Updates panel: one place to update the connected backend and this native app.
use super::{Operation, Workspace};
use crate::{
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{BackendUpdate, BackendUpdateApply, BackendUpdateCheck, BackendUpdateStatus},
};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(2000);
// Backups, dependency repair and builds legitimately take minutes (Electron allows six).
const GIVE_UP: Duration = Duration::from_secs(6 * 60);

#[derive(Default)]
pub(crate) struct State {
    status: Option<Result<BackendUpdate, String>>,
    checking: bool,
    applying: bool,
    done: bool,
    progress: Option<String>,
    error: Option<String>,
    deadline: Option<Instant>,
}

impl State {
    pub(super) fn available(&self) -> bool {
        matches!(&self.status, Some(Ok(status)) if status.update_available)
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
    /// Number shown on the rail badge: app, backend and upstream updates.
    pub(crate) fn update_count(&self) -> usize {
        usize::from(self.release_available.is_some())
            + usize::from(self.backend_update.available())
            + usize::from(self.updates.badge().is_some())
    }

    pub(super) fn check_backend_update(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.backend_update.checking || self.backend_update.applying || self.gateway.is_none() {
            return;
        }
        self.backend_update.checking =
            self.call(Operation::BackendCheck, BackendUpdateCheck { force }, cx);
    }

    pub(super) fn finish_backend_check(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.backend_update.checking = false;
        self.backend_update.status = Some(reply.decode::<BackendUpdateCheck>());
        cx.notify();
    }

    pub(super) fn apply_backend_update(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.backend_update;
        if state.applying {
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
            Ok(started) => self.stop_backend_update(Some(started.message.unwrap_or_else(|| {
                "This backend can't update itself from here. Run `hermes update` on it.".into()
            }))),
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

    /// One tick of the progress loop. The update restarts the gateway, so a missed poll while
    /// the backend is down is expected: keep ticking until the deadline.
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
        let (current, line) = match &state.status {
            Some(Ok(status)) => (
                status
                    .current_version
                    .clone()
                    .unwrap_or_else(|| "unknown".into()),
                if status.update_available {
                    match status.source_version.as_deref() {
                        Some(next) => format!("Version {next} is available."),
                        None => "An update is available.".into(),
                    }
                } else if status.behind.is_none() && status.can_apply {
                    status
                        .message
                        .clone()
                        .unwrap_or_else(|| "Couldn't check for updates.".into())
                } else if !status.can_apply {
                    status
                        .message
                        .clone()
                        .unwrap_or_else(|| "This backend updates outside Pantheon.".into())
                } else {
                    "Up to date.".into()
                },
            ),
            Some(Err(error)) => ("—".into(), format!("Couldn't check: {error}")),
            None => (
                "—".into(),
                if state.checking {
                    "Checking…".into()
                } else {
                    "Not checked yet.".into()
                },
            ),
        };
        let can_apply = !matches!(&state.status, Some(Ok(status)) if !status.can_apply);
        let label = if state.applying {
            "Updating…"
        } else {
            "Update backend"
        };
        rows.push(
            card()
                .child(header("Backend", current))
                .child(muted(line, palette))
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
                        .child(
                            button("update-backend", label, palette)
                                .relative()
                                .children(crate::probe::region(&self.probe, "update-backend", None))
                                .when(state.applying || !can_apply, |b| b.opacity(0.5))
                                .when(!state.applying && can_apply, |b| {
                                    b.on_click(
                                        cx.listener(|app, _, _, cx| app.apply_backend_update(cx)),
                                    )
                                }),
                        )
                        .child(
                            button(
                                "update-recheck",
                                if state.checking {
                                    "Checking…"
                                } else {
                                    "Check again"
                                },
                                palette,
                            )
                            .when(state.checking || state.applying, |b| b.opacity(0.5))
                            .when(
                                !state.checking && !state.applying,
                                |b| {
                                    b.on_click(cx.listener(|app, _, _, cx| {
                                        app.check_backend_update(true, cx);
                                        cx.notify();
                                    }))
                                },
                            ),
                        ),
                )
                .into_any_element(),
        );

        // This app.
        let app = &self.native_update;
        let build = hermes_desktop_gpui::native_update::installed_build_id().unwrap_or("dev");
        let ready = app.ready.is_some();
        let app_label = if app.busy {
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
