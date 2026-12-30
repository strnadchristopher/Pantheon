use crate::{
    probe::{self, Control},
    scrollbar::Scrolls,
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::local_runtime::command;
use std::path::PathBuf;

const DESKTOP_DOCS: &str = "https://github.com/strnadchristopher/Pantheon#install-pantheon";

pub struct BootRecovery {
    pub visible: bool,
    pub expanded: bool,
    needs_focus: bool,
    recent_logs: Option<String>,
    dialog: FocusHandle,
    close: FocusHandle,
    details: FocusHandle,
    retry: FocusHandle,
}

impl BootRecovery {
    pub fn new(cx: &App) -> Self {
        Self {
            visible: false,
            expanded: false,
            needs_focus: false,
            recent_logs: None,
            dialog: cx.focus_handle(),
            close: cx.focus_handle(),
            details: cx.focus_handle(),
            retry: cx.focus_handle(),
        }
    }

    pub fn reset(&mut self) {
        self.visible = false;
        self.expanded = false;
        self.needs_focus = false;
        self.recent_logs = None;
    }

    pub fn open(&mut self) {
        self.reset();
        self.visible = true;
        self.needs_focus = true;
    }

    /// The recent gateway log tail, while it is shown (Settings → System reads it too).
    pub fn recent_logs(&self) -> Option<&str> {
        self.recent_logs.as_deref()
    }

    pub fn dismiss(&mut self, window: &mut Window, fallback: &FocusHandle, cx: &mut App) {
        self.reset();
        fallback.focus(window);
        cx.refresh_windows();
    }
}

impl Workspace {
    pub(crate) fn toggle_recent_logs(&mut self, cx: &mut Context<Self>) {
        if self.boot_recovery.recent_logs.take().is_some() {
            cx.notify();
            return;
        }
        let python = self.launch.python.clone();
        self.boot_recovery.recent_logs = Some("Loading recent logs…".into());
        let task = cx.background_spawn(async move {
            command(python)
                .args([
                    "-I",
                    "-B",
                    "-c",
                    r#"
from hermes_constants import get_hermes_home
path = get_hermes_home() / "logs" / "gateway.log"
with path.open("rb") as stream:
    stream.seek(max(0, path.stat().st_size - 16_384))
    print("\n".join(stream.read(16_384).decode("utf-8", "replace").splitlines()[-60:]))
"#,
                ])
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
                .filter(|output| !output.is_empty())
        });
        cx.spawn(async move |app, cx| {
            let logs = task.await;
            let _ = app.update(cx, |app, cx| {
                if app.boot_recovery.recent_logs.is_some() {
                    app.boot_recovery.recent_logs =
                        Some(logs.unwrap_or_else(|| "No recent gateway logs.".into()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_recovery_path(&mut self, logs: bool, cx: &mut Context<Self>) {
        let python = self.launch.python.clone();
        let task = cx.background_spawn(async move {
            let output = command(python)
                .args([
                    "-I",
                    "-B",
                    "-c",
                    "from hermes_constants import get_hermes_home; print(get_hermes_home())",
                ])
                .output()
                .map_err(|error| error.to_string())?;
            if !output.status.success() {
                return Err("Could not locate the Hermes profile".to_string());
            }
            let home = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
            Ok(home.join(if logs { "logs" } else { "config.yaml" }))
        });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| match result {
                Ok(path) if path.exists() => {
                    if logs {
                        cx.reveal_path(&path);
                    } else {
                        cx.open_with_system(&path);
                    }
                }
                Ok(path) => {
                    app.report_error(format!("{} does not exist yet", path.display()));
                    cx.notify();
                }
                Err(error) => {
                    app.report_error(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn boot_recovery_panel(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if let Some(remote) = &self.launch.remote {
            let diagnostics = remote.diagnostics.clone();
            return column()
                .id("remote-connection-error")
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .bg(palette.stage)
                .child(
                    div()
                        .text_size(crate::theme::scaled(24.))
                        .child("Could not connect to the remote machine"),
                )
                .child(muted(
                    self.banner
                        .clone()
                        .unwrap_or_else(|| "Gateway disconnected".into()),
                    palette,
                ))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            button("remote-retry", "Reconnect", palette)
                                .on_click(cx.listener(|app, _, _, cx| app.connect(cx))),
                        )
                        .child(button("remote-machines", "Machines", palette).on_click(
                            cx.listener(|app, _, window, cx| {
                                app.boot_recovery.reset();
                                app.show(
                                    crate::workspace::Overlay::Page(crate::pages::Page::Machines),
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .when_some(diagnostics, |actions, path| {
                            actions.child(
                                button("remote-diagnostics", "Open connection log", palette)
                                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            )
                        }),
                );
        }
        let title = "Hermes couldn't start";
        let reason = self
            .banner
            .as_deref()
            .unwrap_or("Gateway connection failed");
        let details = reason.contains('\n');
        if std::mem::take(&mut self.boot_recovery.needs_focus) {
            let first = self.boot_recovery.close.clone();
            window.on_next_frame(move |window, _| first.focus(window));
            window.request_animation_frame();
        }

        let action = |id: &'static str, label: &'static str, focus: &FocusHandle| {
            button(id, label, palette)
                .track_focus(focus)
                .relative()
                .children(probe::region(
                    &self.probe,
                    id,
                    Some(Control {
                        role: "button",
                        name: if id == "boot-close" {
                            "Close".into()
                        } else {
                            label.into()
                        },
                        focus: focus.clone(),
                        disabled: false,
                    }),
                ))
        };
        let close = action("boot-close", "", &self.boot_recovery.close)
            .w(px(30.))
            .px_0()
            .justify_center()
            .child(crate::icons::icon("close", palette.ink.opacity(0.75), 14.))
            .tooltip(crate::shell_widgets::tooltip("Close", palette))
            .on_click(
                cx.listener(|app, _, window, cx| app.boot_recovery.dismiss(window, &app.focus, cx)),
            );
        let retry = action("retry", "Retry", &self.boot_recovery.retry)
            .w(px(71.))
            .h(px(28.))
            .justify_center()
            .bg(palette.brand)
            .text_color(palette.on_brand)
            .on_click(cx.listener(|app, _, window, cx| {
                app.focus.focus(window);
                app.connect(cx);
            }));
        let toggle = action("boot-details", "Details", &self.boot_recovery.details)
            .h(px(20.))
            .px_0()
            .text_size(crate::theme::scaled(12.))
            .on_click(cx.listener(|app, _, _, cx| {
                app.boot_recovery.expanded = !app.boot_recovery.expanded;
                cx.notify();
            }));

        column()
            .id("boot-error")
            .size_full()
            .relative()
            .track_focus(&self.boot_recovery.dialog)
            .bg(palette.stage)
            .items_center()
            .justify_center()
            .px(px(24.))
            .children(probe::region(&self.probe, "error", Some(Control {
                role: "dialog", name: title.into(),
                focus: self.boot_recovery.dialog.clone(), disabled: false,
            })))
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                if !matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    return;
                }
                if app.boot_recovery.close.is_focused(window) {
                    app.boot_recovery.dismiss(window, &app.focus, cx);
                } else if app.boot_recovery.details.is_focused(window) {
                    app.boot_recovery.expanded = !app.boot_recovery.expanded;
                    cx.notify();
                } else if app.boot_recovery.retry.is_focused(window) {
                    app.focus.focus(window);
                    app.connect(cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
            .child(column()
                .w_full()
                .max_w(px(640.))
                .px(px(20.))
                .pt(px(12.))
                .pb(px(16.))
                .gap(px(10.))
                .rounded(px(12.))
                .border_1()
                .border_color(palette.line)
                .bg(palette.bubble)
                .child(row().justify_between().child(div().font_weight(FontWeight::SEMIBOLD).child(title)).child(close))
                .child(muted("Hermes' background service didn't come up. Try one of the recovery steps below. Nothing here deletes your chats or settings.", palette))
                .child(column()
                    .gap(px(5.))
                    .items_start()
                    .p(px(12.))
                    .border_1()
                    .border_color(palette.error.opacity(0.30))
                    .rounded(px(12.))
                    .child(div().text_color(palette.error).text_size(crate::theme::scaled(12.)).child(reason.lines().next().unwrap_or("").to_owned()))
                    .when(details, |body| body.child(toggle))
                    .when(details && self.boot_recovery.expanded, |body| {
                        body.child(div().id("boot-output").max_h(px(128.)).overflow_y_scroll()
                            .font_family("JetBrains Mono").text_size(crate::theme::scaled(11.)).child(reason.to_owned())
.scrollbar(palette))
                    }))
                .child(row().gap(px(8.)).flex_wrap()
                    .child(retry)
                    .child(button("repair-guide", "Install guide", palette)
                        .on_click(|_, _, cx| cx.open_url(DESKTOP_DOCS)))
                    .child(button("machine-settings", "Machine settings", palette)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.boot_recovery.reset();
                            app.show(crate::workspace::Overlay::Page(crate::pages::Page::Machines), window, cx);
                        })))
                    .child(button("open-logs", "Open logs", palette)
                        .on_click(cx.listener(|app, _, _, cx| app.open_recovery_path(true, cx)))))
                .child(muted("Running the install command again repairs a broken install.", palette).text_size(crate::theme::scaled(12.)))
                .child(row().justify_center().child(
                    button("recent-logs", if self.boot_recovery.recent_logs.is_some() { "Hide recent logs" } else { "Show recent logs" }, palette)
                        .text_size(crate::theme::scaled(12.))
                        .on_click(cx.listener(|app, _, _, cx| app.toggle_recent_logs(cx))),
                ))
                .when_some(self.boot_recovery.recent_logs.clone(), |card, logs| {
                    card.child(div().id("recent-gateway-logs").max_h(px(128.)).overflow_y_scroll()
                        .font_family("JetBrains Mono").text_size(crate::theme::scaled(11.)).child(logs)
.scrollbar(palette))
                }))
    }
}
