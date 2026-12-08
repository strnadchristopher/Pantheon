use super::{Operation, Workspace};
use crate::{
    editor::Editor,
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{CleanupStatus, ConfigureCleanup, ReadCleanup, RunCleanup},
};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Read,
    Toggle(bool),
    Thresholds([u32; 3]),
    Run,
}

impl Action {
    pub(super) fn decode(self, reply: Reply) -> Result<CleanupStatus, String> {
        match self {
            Self::Read => reply.decode::<ReadCleanup>(),
            Self::Run => reply.decode::<RunCleanup>(),
            Self::Toggle(_) | Self::Thresholds(_) => reply.decode::<ConfigureCleanup>(),
        }
    }
}

pub(super) struct Settings {
    status: Option<CleanupStatus>,
    thresholds: [Entity<Editor>; 3],
    pending: Option<Action>,
    error: Option<String>,
}

impl Settings {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            status: None,
            thresholds: std::array::from_fn(|_| cx.new(|cx| Editor::new(cx, "", true))),
            pending: None,
            error: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.status = None;
        self.pending = None;
        self.error = None;
    }
}

impl Workspace {
    pub(super) fn request_cleanup(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.cleanup.pending.is_some() {
            return;
        }
        self.cleanup.error = None;
        let operation = Operation::Cleanup(action);
        let sent = match action {
            Action::Read => self.call(operation, ReadCleanup {}, cx),
            Action::Run => self.call(operation, RunCleanup {}, cx),
            Action::Toggle(enabled) => self.call(
                operation,
                ConfigureCleanup {
                    enabled: Some(enabled),
                    warn_mib: None,
                    act_mib: None,
                    critical_mib: None,
                },
                cx,
            ),
            Action::Thresholds([warn, act, critical]) => self.call(
                operation,
                ConfigureCleanup {
                    enabled: None,
                    warn_mib: Some(warn),
                    act_mib: Some(act),
                    critical_mib: Some(critical),
                },
                cx,
            ),
        };
        self.cleanup.pending = sent.then_some(action);
        if !sent {
            self.cleanup.error = Some("Could not reach cleanup settings on the gateway".into());
        }
        cx.notify();
    }

    pub(super) fn finish_cleanup(
        &mut self,
        action: Action,
        result: Result<CleanupStatus, String>,
        cx: &mut Context<Self>,
    ) {
        self.cleanup.pending = None;
        match result {
            Ok(status) => {
                if matches!(action, Action::Read | Action::Thresholds(_)) {
                    let settings = &status.settings;
                    for (editor, value) in self.cleanup.thresholds.iter().zip([
                        settings.warn_mib,
                        settings.act_mib,
                        settings.critical_mib,
                    ]) {
                        editor.update(cx, |editor, cx| editor.set_text(value.to_string(), cx));
                    }
                }
                self.cleanup.status = Some(status);
            }
            Err(error) => self.cleanup.error = Some(error),
        }
        cx.notify();
    }

    fn save_cleanup_thresholds(&mut self, cx: &mut Context<Self>) {
        let [warn, act, critical] = self
            .cleanup
            .thresholds
            .each_ref()
            .map(|editor| editor.read(cx).text.trim().parse::<u32>().ok());
        match (warn, act, critical) {
            (Some(warn), Some(act), Some(critical))
                if 0 < critical && critical < act && act < warn =>
            {
                self.request_cleanup(Action::Thresholds([warn, act, critical]), cx);
            }
            _ => {
                self.cleanup.error = Some(
                    "Enter positive MiB values with critical below cleanup and cleanup below warn."
                        .into(),
                );
                cx.notify();
            }
        }
    }

    pub(crate) fn cleanup_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(error) = &self.cleanup.error {
            rows.push(muted(error.clone(), palette).into_any_element());
        }
        let Some(status) = &self.cleanup.status else {
            if self.cleanup.pending.is_some() {
                rows.push(muted("Loading cleanup settings…", palette).into_any_element());
            } else {
                rows.push(
                    button("cleanup-retry", "Retry", palette)
                        .on_click(
                            cx.listener(|app, _, _, cx| app.request_cleanup(Action::Read, cx)),
                        )
                        .into_any_element(),
                );
            }
            return rows;
        };
        if let Some(disk) = &status.disk {
            rows.push(muted(disk.message.clone(), palette).into_any_element());
        }
        let enabled = status.settings.enabled;
        let busy = self.cleanup.pending.is_some();
        rows.push(
            row()
                .justify_between()
                .gap(px(8.))
                .child(column().child("Automatic cleanup").child(muted(
                    "Remove eligible agent files while idle or low on disk space.",
                    palette,
                )))
                .child(
                    button(
                        "cleanup-enabled",
                        if enabled { "On" } else { "Off" },
                        palette,
                    )
                    .relative()
                    .children(probe::region(&self.probe, "cleanup-toggle", None))
                    .when(!busy, |control| {
                        control.on_click(cx.listener(move |app, _, _, cx| {
                            app.request_cleanup(Action::Toggle(!enabled), cx)
                        }))
                    }),
                )
                .into_any_element(),
        );
        for (index, (editor, label)) in self
            .cleanup
            .thresholds
            .iter()
            .zip([
                "Warn below (MiB)",
                "Clean up below (MiB)",
                "Pause heavy work below (MiB)",
            ])
            .enumerate()
        {
            rows.push(
                row()
                    .justify_between()
                    .gap(px(8.))
                    .child(label)
                    .child(
                        div()
                            .relative()
                            .children(probe::region(
                                &self.probe,
                                format!("cleanup-threshold-{index}"),
                                None,
                            ))
                            .w(px(116.))
                            .px(px(6.))
                            .bg(palette.composer)
                            .child(editor.clone()),
                    )
                    .into_any_element(),
            );
        }
        rows.push(
            button("cleanup-save", "Save thresholds", palette)
                .relative()
                .children(probe::region(&self.probe, "cleanup-save", None))
                .when(!busy, |control| {
                    control.on_click(cx.listener(|app, _, _, cx| app.save_cleanup_thresholds(cx)))
                })
                .into_any_element(),
        );
        let last = match &status.last_run {
            Some(run) => format!(
                "{} · {} bytes freed · {} errors",
                run.at, run.bytes_freed, run.errors
            ),
            None => "No cleanup runs yet".into(),
        };
        rows.push(
            row()
                .justify_between()
                .gap(px(8.))
                .child(column().child("Last run").child(muted(last, palette)))
                .child(
                    button(
                        "cleanup-run",
                        if busy { "Working…" } else { "Run now" },
                        palette,
                    )
                    .relative()
                    .children(probe::region(&self.probe, "cleanup-run", None))
                    .when(!busy, |control| {
                        control.on_click(
                            cx.listener(|app, _, _, cx| app.request_cleanup(Action::Run, cx)),
                        )
                    }),
                )
                .into_any_element(),
        );
        rows
    }
}
