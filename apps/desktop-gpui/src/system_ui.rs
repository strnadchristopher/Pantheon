//! Settings → System: health, logs and the gateway's own lifecycle verbs.
//!
//! Restart Hermes asks the gateway to restart after running turns finish. Force restart (`/restart
//! --force`) stops them now, after a confirmation that names the running chats; the gateway refuses it
//! while an update installs, and each interrupted chat continues from its saved transcript once the
//! new gateway is up (`gateway/session_restart_resume.py`). Recent logs reuse the
//! boot-recovery reader (local machines only: a remote gateway's
//! files are not on this computer). Reconnect redials the same machine and keeps every tile.
use super::slash::DispatchSkill;
use super::{Boot, Operation, Workspace};
use crate::{
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::gateway::Reply;

#[derive(Default)]
pub(crate) struct System {
    /// Restart Hermes was pressed once; the second press runs it.
    pub confirm_restart: bool,
    /// Force restart was pressed once; the confirmation lists the chats it interrupts.
    pub confirm_force: bool,
    pending_restart: bool,
    pub note: Option<String>,
}

impl System {
    pub(super) fn disconnect(&mut self) {
        self.confirm_restart = false;
        self.confirm_force = false;
        if self.pending_restart {
            self.pending_restart = false;
            self.note = Some("Connection closed before the gateway confirmed the restart.".into());
        }
    }
}

impl Workspace {
    /// Running chats a force restart would interrupt: open tabs (with their current tool and queued
    /// messages) first, then running sidebar rows that are not open.
    fn restart_affected(&self) -> Vec<Affected> {
        let mut affected: Vec<Affected> = Vec::new();
        for tile in &self.tabs {
            let Some(session) = tile.session.as_ref() else {
                continue;
            };
            if tile.running {
                affected.push(Affected {
                    session_id: session.session_id.clone(),
                    title: tile.title.clone(),
                    tool: tile.tool.clone(),
                    queued: tile.pending.len(),
                });
            }
        }
        for row in self.rows.iter().filter(|row| row.running) {
            if !affected
                .iter()
                .any(|item| item.session_id == row.session_id)
            {
                affected.push(Affected {
                    session_id: row.session_id.clone(),
                    title: row.title.clone(),
                    tool: None,
                    queued: 0,
                });
            }
        }
        affected
    }

    fn restart_hermes(&mut self, force: bool, cx: &mut Context<Self>) {
        self.system.confirm_restart = false;
        self.system.confirm_force = false;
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
            DispatchSkill::new(
                "restart",
                if force { "--force" } else { "" },
                Some(session_id),
            ),
            cx,
        );
        self.system.pending_restart = sent;
        self.system.note = Some(if sent && force {
            "Requesting force restart…".into()
        } else if sent {
            "Requesting restart…".into()
        } else {
            "Reconnect to restart Hermes.".into()
        });
        cx.notify();
    }

    pub(super) fn finish_restart_hermes(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.system.pending_restart = false;
        self.system.note = Some(match reply.decode::<DispatchSkill>() {
            Ok(value) => value["output"]
                .as_str()
                .unwrap_or("Restart requested.")
                .to_owned(),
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
                .child(
                    div()
                        .w(px(120.))
                        .flex_none()
                        .text_color(palette.muted)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(palette.ink)
                        .child(value),
                )
                .into_any_element()
        };
        rows.push(crate::shell_widgets::section("Health", palette).into_any_element());
        rows.push(line(
            "Connection",
            if connected {
                "Connected".to_owned()
            } else {
                self.machine_status().to_owned()
            },
        ));
        rows.push(line("Machine", machine));
        if let Some(identity) = &self.identity {
            rows.push(line("Profile", identity.profile_id.clone()));
        }
        if let Some(runtime) = &self.runtime {
            rows.push(line(
                "Capabilities",
                format!("{} reported", runtime.capabilities.len()),
            ));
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
                            b.on_click(
                                cx.listener(|app, _, _, cx| app.open_recovery_path(true, cx)),
                            )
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
                    .scrollbar(palette)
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
        let affected = if self.system.confirm_force {
            self.restart_affected()
        } else {
            Vec::new()
        };
        actions = if self.system.confirm_force {
            actions
                .child(
                    button("system-force-restart-confirm", "Force restart now", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .bg(palette.error.opacity(0.14))
                        .text_color(palette.error)
                        .children(probe::region(
                            &self.probe,
                            "system-force-restart-confirm",
                            None,
                        ))
                        .on_click(cx.listener(|app, _, _, cx| app.restart_hermes(true, cx))),
                )
                .child(
                    button("system-force-restart-cancel", "Cancel", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .children(probe::region(
                            &self.probe,
                            "system-force-restart-cancel",
                            None,
                        ))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.system.confirm_force = false;
                            cx.notify();
                        })),
                )
        } else if self.system.confirm_restart {
            actions
                .child(
                    button("system-restart-confirm", "Restart now", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .bg(palette.error.opacity(0.14))
                        .text_color(palette.error)
                        .children(probe::region(&self.probe, "system-restart-confirm", None))
                        .on_click(cx.listener(|app, _, _, cx| app.restart_hermes(false, cx))),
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
            actions
                .child(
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
                .child(
                    button("system-force-restart", "Force restart…", palette)
                        .relative()
                        .h(px(30.))
                        .text_size(px(13.))
                        .border_color(palette.line)
                        .when(!can_restart, |b| b.opacity(0.45).cursor_default())
                        .children(probe::region(&self.probe, "system-force-restart", None))
                        .when(can_restart, |b| {
                            b.on_click(cx.listener(|app, _, _, cx| {
                                app.system.confirm_force = true;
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
                        "Restart lets running turns finish, then restarts this machine's gateway. \
                         Force restart stops them now; each picks up where it left off.",
                        palette,
                    )
                    .text_size(px(12.)),
                )
                .when(self.system.confirm_force, |col| {
                    col.child(
                        div()
                            .relative()
                            .text_size(px(12.))
                            .text_color(palette.error)
                            .children(probe::region(
                                &self.probe,
                                "system-force-restart-affected",
                                None,
                            ))
                            .child(force_summary(&affected)),
                    )
                })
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

/// One running chat a force restart interrupts.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Affected {
    pub session_id: String,
    pub title: String,
    pub tool: Option<String>,
    pub queued: usize,
}

/// The confirmation's account of what a force restart interrupts.
pub(crate) fn force_summary(affected: &[Affected]) -> String {
    if affected.is_empty() {
        return "Nothing is running in the chats this window knows about. Background jobs on the \
                gateway still stop; the gateway refuses while an update installs."
            .to_owned();
    }
    let names: Vec<String> = affected
        .iter()
        .map(|item| {
            let title = if item.title.trim().is_empty() {
                "Untitled chat"
            } else {
                item.title.trim()
            };
            let mut line = title.to_owned();
            if let Some(tool) = item.tool.as_deref().filter(|tool| !tool.is_empty()) {
                line.push_str(&format!(" (running {tool})"));
            }
            if item.queued > 0 {
                line.push_str(&format!(", {} queued", item.queued));
            }
            line
        })
        .collect();
    let count = affected.len();
    format!(
        "Stops {count} running chat{}: {}. Each chat picks up where it left off once Hermes is back, \
         and queued messages still send. A chat cut off mid-command asks you before running it again.",
        if count == 1 { "" } else { "s" },
        names.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::{Affected, force_summary};

    fn chat(title: &str, tool: Option<&str>, queued: usize) -> Affected {
        Affected {
            session_id: title.to_owned(),
            title: title.to_owned(),
            tool: tool.map(str::to_owned),
            queued,
        }
    }

    #[test]
    fn force_summary_names_each_running_chat_its_tool_and_queue() {
        let text = force_summary(&[chat("Build site", Some("terminal"), 2), chat(" ", None, 0)]);
        assert!(text.starts_with(
            "Stops 2 running chats: Build site (running terminal), 2 queued; Untitled chat."
        ));
        assert!(text.contains("picks up where it left off"));
    }

    #[test]
    fn force_summary_with_nothing_running_still_names_the_install_guard() {
        assert!(force_summary(&[]).contains("refuses while an update installs"));
    }
}
