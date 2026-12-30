//! Settings → Approvals: whether commands ask first, what always asks, how long a prompt waits and what
//! was allowed for good. The mode is the footer chip's (`chrome.approval`); the rest is
//! `approvals.settings`, which an older gateway doesn't have.
use super::attention_ui::action;
use super::{Boot, Operation, Workspace};
use crate::{
    icons, probe,
    shell_widgets::{section, segmented},
    theme::{Palette, scaled},
    ui::{column, keyboard_focus, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    approvals::window,
    gateway::Reply,
    wire::{ApprovalMode, ApprovalSettings, ReadApprovalSettings, UpdateApprovalSettings},
};

pub(crate) const APPROVALS_TAB: usize = 8;

const WAITS: [(u64, &str); 4] = [
    (60, "1 min"),
    (300, "5 min"),
    (900, "15 min"),
    (3600, "1 hour"),
];
const MODES: [(ApprovalMode, &str, &str); 3] = [
    (
        ApprovalMode::Manual,
        "Manual",
        "Every risky command asks you first.",
    ),
    (
        ApprovalMode::Smart,
        "Smart",
        "A model checks risky commands and asks you when unsure.",
    ),
    (
        ApprovalMode::Off,
        "Off",
        "Auto-approve: commands run without asking.",
    ),
];

#[derive(Clone)]
pub(super) enum Action {
    Read,
    Wait(u64),
    Revoke(String),
}

#[derive(Default)]
pub(crate) struct State {
    held: Option<ApprovalSettings>,
    /// The gateway has no `approvals.settings`: only the mode can be shown.
    older: bool,
    pending: Option<Action>,
    /// The request that failed, to be tried again where it was made.
    failed: Option<Action>,
}

impl State {
    fn pinned(&self, field: &str) -> bool {
        self.held
            .as_ref()
            .is_some_and(|held| held.managed.iter().any(|name| name == field))
    }
}

impl Workspace {
    pub(crate) fn load_approval_settings(&mut self, cx: &mut Context<Self>) {
        if !self.approval_settings.older {
            self.request_approval_settings(Action::Read, cx);
        }
    }

    fn request_approval_settings(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.approval_settings.pending.is_some() {
            return;
        }
        let operation = Operation::ApprovalSettings(action.clone());
        let update = |timeout_s, revoke| UpdateApprovalSettings { timeout_s, revoke };
        let sent = match action.clone() {
            Action::Read => self.call(operation, ReadApprovalSettings {}, cx),
            Action::Wait(seconds) => self.call(operation, update(Some(seconds), None), cx),
            Action::Revoke(entry) => self.call(operation, update(None, Some(entry)), cx),
        };
        self.approval_settings.failed = (!sent).then(|| action.clone());
        self.approval_settings.pending = sent.then_some(action);
        cx.notify();
    }

    pub(super) fn finish_approval_settings(
        &mut self,
        action: Action,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.approval_settings;
        state.pending = None;
        match reply.decode::<ReadApprovalSettings>() {
            Ok(settings) => {
                if !self.chrome.saving_approval {
                    self.chrome.approval = Some(settings.mode);
                }
                state.held = Some(settings);
            }
            Err(reason) if reason.contains("unknown method") => {
                state.older = true;
                state.held = None;
            }
            Err(_) => state.failed = Some(action),
        }
        cx.notify();
    }

    /// What the page shows, for the journeys.
    pub(crate) fn approval_settings_observation(&self) -> serde_json::Value {
        let state = &self.approval_settings;
        serde_json::json!({
            "mode": self.chrome.approval, "saving": self.chrome.saving_approval,
            "wait": state.held.as_ref().map(|held| held.timeout_s),
            "allowed": state.held.as_ref().map(|held| &held.always_allowed),
            "older": state.older, "pending": state.pending.is_some(), "failed": state.failed.is_some(),
        })
    }

    pub(crate) fn approval_settings_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let state = &self.approval_settings;
        let mut rows = Vec::new();
        if let Some(mode) = self.chrome.approval {
            rows.push(self.approval_headline(mode, palette));
            rows.push(self.approval_modes(mode, palette, cx));
        }
        if let Some(failed @ Action::Read) = &state.failed {
            rows.push(self.approval_error(failed, "Couldn't read these settings.", palette, cx));
        } else if self.chrome.approval.is_none() && state.held.is_none() {
            let line = if state.pending.is_some() {
                "Loading…"
            } else {
                "The gateway didn't report its approval settings."
            };
            rows.push(note(line, palette).pt(px(10.)).into_any_element());
        }
        rows.push(section("Always asks", palette).into_any_element());
        rows.push(self.protected_row(palette));
        if let Some(held) = &state.held {
            rows.push(section("Always allowed", palette).into_any_element());
            rows.push(self.allowed_rows(held, palette, cx));
            if let Some(failed @ Action::Revoke(entry)) = &state.failed {
                let line = format!("Couldn't remove {entry}.");
                rows.push(self.approval_error(failed, line, palette, cx));
            }
            rows.push(div().h(px(14.)).into_any_element());
            rows.push(self.wait_row(held, palette, cx));
            if let Some(failed @ Action::Wait(_)) = &state.failed {
                let line = "Couldn't save the time to answer.";
                rows.push(self.approval_error(failed, line, palette, cx));
            }
        }
        rows
    }

    /// The state in one glance: is anything asked at all?
    fn approval_headline(&self, mode: ApprovalMode, palette: Palette) -> AnyElement {
        let forced = self
            .approval_settings
            .held
            .as_ref()
            .is_some_and(|held| held.started_with_yolo);
        let (icon, title) = match mode {
            _ if forced => ("zap", "Auto-approve is on"),
            ApprovalMode::Off => ("zap", "Auto-approve is on"),
            ApprovalMode::Smart => ("shield", "Pantheon asks when unsure"),
            ApprovalMode::Manual => ("shield", "Pantheon asks first"),
        };
        row()
            .relative()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .pt(px(6.))
            .pb(px(14.))
            .children(probe::region(&self.probe, "approvals-headline", None))
            .child(
                row()
                    .flex_none()
                    .size(px(36.))
                    .justify_center()
                    .rounded(px(10.))
                    .bg(palette.brand_ink.opacity(0.14))
                    .child(icons::icon(icon, palette.brand_ink, 18.)),
            )
            .child(
                column()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(scaled(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when(forced, |text| {
                        text.child(
                            muted(
                                "The gateway was started with --yolo, which skips approvals.",
                                palette,
                            )
                            .text_size(scaled(12.)),
                        )
                    }),
            )
            .into_any_element()
    }

    fn approval_modes(
        &self,
        mode: ApprovalMode,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let disabled = self.boot != Boot::Ready
            || self.chrome.saving_approval
            || self.approval_settings.pinned("mode");
        let ring = keyboard_focus();
        column()
            .mx(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(palette.hairline)
            .children(
                MODES
                    .into_iter()
                    .enumerate()
                    .map(|(index, (value, label, line))| {
                        let chosen = value == mode;
                        row()
                            .id(("approval-mode", index))
                            .relative()
                            .items_center()
                            .gap(px(12.))
                            .px(px(12.))
                            .py(px(10.))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            // Inside the card's own corners.
                            .when(index == 0, |option| option.rounded_t(px(9.)))
                            .when(index + 1 == MODES.len(), |option| option.rounded_b(px(9.)))
                            .when(chosen, |option| option.bg(palette.selected))
                            .when(!disabled, |option| {
                                option
                                    .tab_index(0)
                                    .cursor_pointer()
                                    .when(!chosen, |option| {
                                        option.hover(move |style| style.bg(palette.hover))
                                    })
                                    .when(ring, |option| {
                                        option.focus(move |style| {
                                            style.border_color(palette.ink.opacity(0.28))
                                        })
                                    })
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.write_approval(value, cx);
                                    }))
                            })
                            .children(probe::region(
                                &self.probe,
                                format!("approval-mode-{}", label.to_lowercase()),
                                None,
                            ))
                            .child(radio(chosen, palette))
                            .child(
                                column()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(div().text_size(scaled(13.)).child(label))
                                    .child(muted(line, palette).text_size(scaled(12.))),
                            )
                    }),
            )
            .when(self.approval_settings.pinned("mode"), |card| {
                card.child(note(PINNED, palette).py(px(8.)))
            })
            .into_any_element()
    }

    fn protected_row(&self, palette: Palette) -> AnyElement {
        let held = self.approval_settings.held.as_ref();
        let on = held.is_none_or(|held| held.protected_files);
        let extra = held
            .map(|held| held.protected_extra.join(", "))
            .unwrap_or_default();
        let line = if on {
            "Writing to AGENTS.md, CLAUDE.md and the like always asks, even with auto-approve on."
        } else {
            "Turned off in config.yaml, so these files follow the mode above."
        };
        row()
            .relative()
            .items_start()
            .gap(px(12.))
            .px(px(10.))
            .py(px(4.))
            .children(probe::region(&self.probe, "approvals-protected", None))
            .child(div().flex_none().pt(px(1.)).child(icons::icon(
                "shield",
                if on { palette.brand_ink } else { palette.muted },
                16.,
            )))
            .child(
                column()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(scaled(13.))
                            .child("Agent-instruction files"),
                    )
                    .child(muted(line, palette).text_size(scaled(12.)))
                    .when(!extra.is_empty(), |text| {
                        text.child(muted(format!("Also {extra}"), palette).text_size(scaled(12.)))
                    }),
            )
            .into_any_element()
    }

    fn wait_row(
        &self,
        held: &ApprovalSettings,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let shown = match self.approval_settings.pending {
            Some(Action::Wait(seconds)) => seconds,
            _ => held.timeout_s,
        };
        let listed = WAITS.iter().any(|(seconds, _)| *seconds == shown);
        let pinned = self.approval_settings.pinned("timeout_s");
        let line = if pinned {
            PINNED.to_owned()
        } else if listed {
            "Then it's blocked and stays in Needs You.".to_owned()
        } else {
            format!("Now {}.", window(shown))
        };
        row()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .px(px(10.))
            .child(
                column()
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().text_size(scaled(13.)).child("Time to answer"))
                    .child(muted(line, palette).text_size(scaled(12.))),
            )
            .when(pinned, |line| {
                line.child(div().text_size(scaled(13.)).child(window(shown)))
            })
            .when(!pinned, |line| {
                line.child(div().flex_none().w(px(300.)).child(segmented(
                    "approval-wait",
                    &WAITS,
                    shown,
                    palette,
                    |label| {
                        probe::region(
                            &self.probe,
                            format!("approval-wait-{}", label.replace(' ', "-")),
                            None,
                        )
                    },
                    move |seconds, _, cx| {
                        let _ = this.update(cx, |app, cx| {
                            let now = app.approval_settings.held.as_ref();
                            if now.is_some_and(|held| held.timeout_s != seconds) {
                                app.request_approval_settings(Action::Wait(seconds), cx);
                            }
                        });
                    },
                )))
            })
            .into_any_element()
    }

    fn allowed_rows(
        &self,
        held: &ApprovalSettings,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if held.always_allowed.is_empty() {
            return note("Nothing yet.", palette)
                .relative()
                .children(probe::region(&self.probe, "approvals-allowed-empty", None))
                .into_any_element();
        }
        let pinned = self.approval_settings.pinned("always_allowed");
        let leaving = match &self.approval_settings.pending {
            Some(Action::Revoke(entry)) => Some(entry),
            _ => None,
        };
        let last = held.always_allowed.len() - 1;
        column()
            .mx(px(10.))
            .children(
                held.always_allowed
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let gone = entry.clone();
                        row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .py(px(6.))
                            .when(index < last, |line| {
                                line.border_b_1().border_color(palette.hairline)
                            })
                            .when(leaving == Some(entry), |line| line.opacity(0.5))
                            .child(
                                div()
                                    .min_w_0()
                                    .font_family("JetBrains Mono")
                                    .text_size(scaled(12.))
                                    .child(entry.clone()),
                            )
                            .when(!pinned, |line| {
                                line.child(
                                    action(("approval-revoke", index), "Remove", false, palette)
                                        .children(probe::region(
                                            &self.probe,
                                            format!("approval-revoke-{index}"),
                                            None,
                                        ))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.request_approval_settings(
                                                Action::Revoke(gone.clone()),
                                                cx,
                                            );
                                        })),
                                )
                            })
                    }),
            )
            .when(pinned, |list| list.child(note(PINNED, palette).px(px(0.))))
            .into_any_element()
    }

    fn approval_error(
        &self,
        failed: &Action,
        line: impl Into<SharedString>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let again = failed.clone();
        row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(10.))
            .pt(px(10.))
            .child(div().min_w_0().text_size(scaled(13.)).child(line.into()))
            .child(
                action("approvals-reload", "Try again", false, palette)
                    .children(probe::region(&self.probe, "approvals-reload", None))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.request_approval_settings(again.clone(), cx);
                    })),
            )
            .into_any_element()
    }
}

const PINNED: &str = "Set by your administrator.";

fn note(text: impl Into<SharedString>, palette: Palette) -> Div {
    muted(text.into(), palette)
        .px(px(10.))
        .text_size(scaled(12.))
}

fn radio(chosen: bool, palette: Palette) -> Div {
    row()
        .flex_none()
        .size(px(16.))
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if chosen {
            palette.brand_ink
        } else {
            palette.muted
        })
        .when(chosen, |ring| {
            ring.child(div().size(px(8.)).rounded_full().bg(palette.brand_ink))
        })
}
