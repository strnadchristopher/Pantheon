//! Settings → System: health, logs and the gateway's own lifecycle verbs.
//!
//! Restart Hermes asks the gateway to restart after running turns finish. Recent logs reuse the
//! boot-recovery reader (local machines only: a remote gateway's
//! files are not on this computer). Reconnect redials the same machine and keeps every tile.
use super::slash::DispatchSkill;
use super::{Boot, Operation, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::gateway::Reply;

#[derive(Default)]
pub(crate) struct System {
    /// Restart Hermes was pressed once; the second press runs it.
    pub confirm_restart: bool,
    pending_restart: bool,
    pub note: Option<String>,
}

impl System {
    pub(super) fn disconnect(&mut self) {
        self.confirm_restart = false;
        if self.pending_restart {
            self.pending_restart = false;
            self.note = Some("Connection closed before the gateway confirmed the restart.".into());
        }
    }
}

impl Workspace {
    fn restart_hermes(&mut self, cx: &mut Context<Self>) {
        self.system.confirm_restart = false;
        let Some(session_id) = self
            .tile_ref(self.active)
            .and_then(|tile| tile.session.as_ref())
            .map(|session| session.session_id.clone())
        else {
            self.system.note = Some("Open a connected chat to restart Hermes.".into());
            cx.notify();
            return;
        };
        let sent = self.call(
            Operation::RestartHermes,
            DispatchSkill::new("restart", "", Some(session_id)),
            cx,
        );
        self.system.pending_restart = sent;
        self.system.note = Some(if sent {
            "Requesting restart…".into()
        } else {
            "Reconnect to restart Hermes.".into()
        });
        cx.notify();
    }

    pub(super) fn finish_restart_hermes(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.system.pending_restart = false;
        self.system.note = Some(match reply.decode::<DispatchSkill>() {
            Ok(value) => value["output"].as_str().unwrap_or("Restart requested.").to_owned(),
            Err(reason) => format!("Restart request failed. {reason}"),
        });
        cx.notify();
    }

    pub(crate) fn system_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let connected = self.boot == Boot::Ready;
        let can_restart = connected && !self.system.pending_restart;
        let machine = match &self.launch.remote {
            Some(remote) => remote.base.clone(),
            None => "This computer".to_owned(),
        };
        let line = |label: &'static str, value: String| {
            row()
                .px(px(10.))
                .py(px(4.))
                .gap(px(12.))
                .text_size(px(13.))
                .child(div().w(px(120.)).flex_none().text_color(palette.muted).child(label))
                .child(div().flex_1().min_w_0().truncate().text_color(palette.ink).child(value))
                .into_any_element()
        };
        rows.push(crate::shell_widgets::section("Health", palette).into_any_element());
        rows.push(
            line(
                "Connection",
                if connected {
                    "Connected".to_owned()
                } else {
                    self.machine_status().to_owned()
                },
            ),
        );
        rows.push(line("Machine", machine));
        if let Some(identity) = &self.identity {
            rows.push(line("Profile", identity.profile_id.clone()));
        }
        if let Some(runtime) = &self.runtime {
            rows.push(line("Capabilities", format!("{} reported", runtime.capabilities.len())));
        }
        rows.push(line(
            "Errors",
            if self.errors.is_empty() {
                "None this session".to_owned()
            } else {
                format!("{} this session (Settings → Errors)", self.errors.len())
            },
        ));

        rows.push(crate::shell_widgets::section("Logs", palette).into_any_element());
        let local = self.launch.remote.is_none();
        rows.push(
            row()
                .px(px(10.))
                .gap(px(8.))
                .child(
                    button("system-recent-logs", "Recent gateway logs", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .border_color(palette.line)
                        .when(!local, |b| b.opacity(0.45).cursor_default())
                        .children(probe::region(&self.probe, "system-recent-logs", None))
                        .when(local, |b| {
                            b.on_click(cx.listener(|app, _, _, cx| app.toggle_recent_logs(cx)))
                        }),
                )
                .child(
                    button("system-open-logs", "Open logs folder", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .border_color(palette.line)
                        .when(!local, |b| b.opacity(0.45).cursor_default())
                        .children(probe::region(&self.probe, "system-open-logs", None))
                        .when(local, |b| {
                            b.on_click(cx.listener(|app, _, _, cx| app.open_recovery_path(true, cx)))
                        }),
                )
                .into_any_element(),
        );
        if !local {
            rows.push(
                muted("Logs live on the remote machine.", palette)
                    .px(px(10.))
                    .text_size(px(12.))
                    .into_any_element(),
            );
        }
        if let Some(logs) = self.boot_recovery.recent_logs() {
            rows.push(
                div()
                    .id("system-logs")
                    .relative()
                    .mx(px(10.))
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(palette.ink.opacity(0.05))
                    .font_family("JetBrains Mono")
                    .text_size(px(11.))
                    .text_color(palette.ink.opacity(0.85))
                    .children(probe::region(&self.probe, "system-logs", None))
                    .child(logs.to_owned())
                    .into_any_element(),
            );
        }

        rows.push(crate::shell_widgets::section("Lifecycle", palette).into_any_element());
        let mut actions = row().px(px(10.)).gap(px(8.));
        if !connected {
            actions = actions.child(
                button("system-reconnect", "Reconnect", palette)
                    .relative()
                    .h(px(30.))
                    .text_size(px(13.))
                    .border_color(palette.line)
                    .children(probe::region(&self.probe, "system-reconnect", None))
                    .on_click(cx.listener(|app, _, _, cx| app.connect(cx))),
            );
        }
        actions = if self.system.confirm_restart {
            actions
                .child(
                    button("system-restart-confirm", "Restart now", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .bg(palette.error.opacity(0.14))
                        .text_color(palette.error)
                        .children(probe::region(&self.probe, "system-restart-confirm", None))
                        .on_click(cx.listener(|app, _, _, cx| app.restart_hermes(cx))),
                )
                .child(
                    button("system-restart-cancel", "Cancel", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .children(probe::region(&self.probe, "system-restart-cancel", None))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.system.confirm_restart = false;
                            cx.notify();
                        })),
                )
        } else {
            actions.child(
                button("system-restart", "Restart Hermes…", palette)
                    .relative()
                    .h(px(30.))
                    .text_size(px(13.))
                    .border_color(palette.line)
                    .when(!can_restart, |b| b.opacity(0.45).cursor_default())
                    .children(probe::region(&self.probe, "system-restart", None))
                    .when(can_restart, |b| {
                        b.on_click(cx.listener(|app, _, _, cx| {
                            app.system.confirm_restart = true;
                            app.system.note = None;
                            cx.notify();
                        }))
                    }),
            )
        };
        rows.push(actions.into_any_element());
        rows.push(
            column()
                .px(px(10.))
                .gap(px(4.))
                .child(
                    muted(
                        "Restart lets running turns finish, then restarts this machine's gateway.",
                        palette,
                    )
                    .text_size(px(12.)),
                )
                .children(self.system.note.clone().map(|note| {
                    div()
                        .relative()
                        .text_size(px(12.))
                        .text_color(palette.ink)
                        .children(probe::region(&self.probe, "system-note", None))
                        .child(note)
                }))
                .into_any_element(),
        );
        rows
    }
}
