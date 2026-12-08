use super::{Boot, Operation, Overlay, Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{drafts::UsageOffer, gateway::Reply, landing, wire::*};
use uuid::Uuid;

const APPROVAL_CHOICES: [(ApprovalMode, &str); 3] = [
    (
        ApprovalMode::Manual,
        "Ask before actions that require approval",
    ),
    (
        ApprovalMode::Smart,
        "Automatically assess actions and ask when needed",
    ),
    (ApprovalMode::Off, "Run without approval prompts"),
];
const EFFORT_CHOICES: [Effort; 7] = [
    Effort::None,
    Effort::Minimal,
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::Xhigh,
    Effort::Max,
];

#[derive(Default)]
pub struct Controls {
    pub approval: Option<ApprovalMode>,
    pub default_effort: Option<Effort>,
    pub metrics: Option<MetricsConsent>,
    pub writing_style: Option<Result<WritingStyle, String>>,
    pub(super) writing_style_request: WritingStyleRequest,
    pub usage_offer: UsageOffer,
    pub saving_approval: bool,
    saving_metrics: bool,
    pub focus_new_chat: bool,
    pub focus_notifications: bool,
    pub restore_usage_card_focus: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum WritingStyleRequest {
    #[default]
    Idle,
    Reading,
    Saving,
}

#[derive(Clone, Copy)]
pub(super) enum MetricsOrigin {
    Card,
    Details,
    Settings,
}

impl Controls {
    pub fn reset_connection(&mut self) {
        *self = Self {
            usage_offer: self.usage_offer,
            ..Self::default()
        };
    }

    fn offer_pending(&self) -> bool {
        self.metrics
            .as_ref()
            .is_some_and(|consent| !consent.decided)
    }
}

fn approval_label(mode: ApprovalMode) -> &'static str {
    match mode {
        ApprovalMode::Manual => "Manual",
        ApprovalMode::Smart => "Smart",
        ApprovalMode::Off => "Off",
    }
}

fn effort_label(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "Off",
        Effort::Minimal => "Min",
        Effort::Low => "Low",
        Effort::Medium => "Med",
        Effort::High => "High",
        Effort::Xhigh => "XHigh",
        Effort::Max => "Ultra",
    }
}

impl Workspace {
    pub(super) fn load_chrome_controls(&mut self, cx: &mut Context<Self>) {
        self.read_fork_quotas(cx);
        self.call(
            Operation::ReadApproval,
            ReadApprovalMode {
                key: ApprovalKey::Mode,
            },
            cx,
        );
        self.call(
            Operation::ReadEffort,
            ReadReasoning {
                key: ReasoningKey::Reasoning,
            },
            cx,
        );
        self.call(Operation::ReadMetrics, ReadMetrics {}, cx);
    }

    fn choose_approval(&mut self, mode: ApprovalMode, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(window, cx);
        if self.boot == Boot::Ready
            && self.chrome.approval.is_some_and(|current| current != mode)
            && !self.chrome.saving_approval
        {
            self.chrome.saving_approval = self.call(
                Operation::WriteApproval,
                SetApprovalMode {
                    key: ApprovalKey::Mode,
                    value: mode,
                },
                cx,
            );
        }
    }

    fn can_edit_effort(&self, tile: &Tile) -> bool {
        self.boot == Boot::Ready
            && !tile.running
            && !tile.refreshing
            && !tile.editing_effort
            && tile.submission.pending().is_none()
            && match &tile.session {
                Some(snapshot) => snapshot.revision.is_some(),
                None => {
                    tile.stored.is_none()
                        && self
                            .runtime
                            .as_ref()
                            .is_some_and(|runtime| runtime.session_create.allows("reasoning"))
                }
            }
    }

    fn choose_effort(&mut self, key: u64, effort: Effort, cx: &mut Context<Self>) {
        let Some(tile) = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .filter(|tile| self.can_edit_effort(tile))
        else {
            return;
        };
        let Some(snapshot) = &tile.session else {
            if let Some(tile) = self.tile_mut(key) {
                tile.draft_effort = Some(effort);
            }
            self.schedule_save(cx);
            cx.notify();
            return;
        };
        let Some(revision) = snapshot.revision else {
            return;
        };
        let session = snapshot.session_id.clone();
        if self.call(
            Operation::WriteEffort {
                tile: key,
                session: session.clone(),
            },
            SetReasoning {
                session_id: session,
                request_id: Uuid::new_v4().to_string(),
                operation: ReasoningKey::Reasoning,
                expected_revision: revision,
                expected_generation: tile.generation,
                payload: ReasoningChange { effort },
            },
            cx,
        ) && let Some(tile) = self.tile_mut(key)
        {
            tile.editing_effort = true;
        }
        cx.notify();
    }

    pub(super) fn effort_written(
        &mut self,
        key: u64,
        session: &str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key).filter(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|snapshot| snapshot.session_id == session)
        }) else {
            return;
        };
        tile.editing_effort = false;
        match reply.decode::<SetReasoning>() {
            Ok(receipt)
                if receipt.session_id == session
                    && receipt.execution_generation >= tile.generation =>
            {
                self.resume(key, cx);
            }
            Ok(_) => tile.notice = Some("Gateway returned a stale reasoning receipt".into()),
            Err(reason) => tile.notice = Some(reason),
        }
    }

    fn show_usage_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from_tray = self.current_overlay() == Some(Overlay::Tray);
        self.show(Overlay::UsageDetails, window, cx);
        // Review closes the tray. The removed row cannot take focus back.
        self.return_focus = Some(if from_tray {
            self.notifications_focus.clone()
        } else {
            self.usage_details_focus.clone()
        });
    }

    fn answer_usage(&mut self, share: bool, origin: MetricsOrigin, cx: &mut Context<Self>) {
        if self.boot == Boot::Ready && self.chrome.metrics.is_some() && !self.chrome.saving_metrics
        {
            self.chrome.saving_metrics = self.call(
                Operation::WriteMetrics(origin),
                SetMetrics {
                    enabled: share,
                    send: share,
                    first_run: self.chrome.offer_pending(),
                },
                cx,
            );
        }
    }

    pub(super) fn metrics_written(&mut self, origin: MetricsOrigin, reply: Reply) {
        self.chrome.saving_metrics = false;
        match reply.decode::<SetMetrics>() {
            Ok(consent) if consent.decided => {
                self.chrome.metrics = Some(consent);
                match origin {
                    MetricsOrigin::Details if self.current_overlay() == Some(Overlay::UsageDetails) => {
                        let from_tray =
                            self.return_focus.as_ref() == Some(&self.notifications_focus);
                        self.close_overlay();
                        self.return_focus = None;
                        self.chrome.focus_notifications = from_tray;
                        self.chrome.focus_new_chat = !from_tray;
                    }
                    MetricsOrigin::Card | MetricsOrigin::Details if self.current_overlay().is_none() => {
                        self.chrome.restore_usage_card_focus = true;
                    }
                    _ => {}
                }
            }
            Ok(_) => self.banner = Some("The gateway did not record a usage-stats answer".into()),
            Err(reason) => self.banner = Some(reason),
        }
    }

    pub fn approval_chip(
        &self,
        footer: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let label = approval_label(self.chrome.approval?);
        let disabled = self.boot != Boot::Ready || self.chrome.saving_approval;
        let id = if footer {
            "footer-approval"
        } else {
            "composer-approval"
        };
        let (overlay, focus) = if footer {
            (Overlay::FooterApproval, &self.footer_approval_focus)
        } else {
            (Overlay::Approval, &self.composer_approval_focus)
        };
        let chip = button(id, "", palette)
            .relative()
            .h(px(24.))
            .px(px(4.))
            .gap(px(4.))
            .text_size(px(12.))
            .child(crate::theme::icon(
                "zap",
                "ϟ",
                palette.ink,
                12.,
                self.portal_icons,
            ))
            .child(div().child(label))
            .when(!footer, |chip| {
                chip.child(crate::theme::icon(
                    "chevron-down",
                    "⌄",
                    palette.ink.opacity(0.5),
                    10.,
                    self.portal_icons,
                ))
            })
            .when(footer, |chip| {
                chip.h(px(20.))
                    .bg(palette.elevated)
                    .font_family("JetBrains Mono")
            })
            .track_focus(focus)
            .children(probe::region(
                &self.probe,
                id,
                Some(probe::Control {
                    role: "button",
                    name: format!("Approval mode: {label}"),
                    focus: focus.clone(),
                    disabled,
                }),
            ))
            .children(self.chrome_menu_trigger(overlay))
            .tab_stop(!disabled)
            .when(!disabled, |chip| {
                chip.on_click(cx.listener(move |app, event, window, cx| {
                    app.show_chrome_menu(overlay, event, window, cx);
                }))
            });
        Some(chip.into_any_element())
    }

    pub fn shown_effort(&self, tile: &Tile) -> Option<Effort> {
        tile.draft_effort
            .or_else(|| {
                tile.session
                    .as_ref()
                    .and_then(|snapshot| snapshot.info.reasoning_effort.as_ref())
                    .and_then(|value| {
                        serde_json::from_value(serde_json::Value::String(value.clone())).ok()
                    })
            })
            .or(self.chrome.default_effort)
    }

    pub fn effort_chip(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let effort = self.shown_effort(tile)?;
        let key = tile.key;
        let enabled = self.can_edit_effort(tile);
        Some(
            button(("effort", key), effort_label(effort), palette)
                .relative()
                .track_focus(&tile.effort_focus)
                .h(px(24.))
                .px(px(4.))
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(palette.ink.opacity(0.64))
                .child(crate::theme::icon(
                    "chevron-down",
                    "⌄",
                    palette.ink.opacity(0.5),
                    10.,
                    self.portal_icons,
                ))
                .when(key == self.active, |chip| {
                    chip.children(probe::region(
                        &self.probe,
                        "composer-effort",
                        Some(probe::Control {
                            role: "button",
                            name: format!("Reasoning effort: {}", effort_label(effort)),
                            focus: tile.effort_focus.clone(),
                            disabled: !enabled,
                        }),
                    ))
                    .children(self.chrome_menu_trigger(Overlay::Reasoning))
                })
                .tab_stop(enabled)
                .when(enabled, |chip| {
                    chip.on_click(cx.listener(move |app, event, window, cx| {
                        app.activate_tile(key, cx);
                        app.show_chrome_menu(Overlay::Reasoning, event, window, cx);
                    }))
                })
                .into_any_element(),
        )
    }

    pub(super) fn show_chrome_menu(
        &mut self,
        mode: Overlay,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(mode, window, cx);
        if self.current_overlay() == Some(mode) && matches!(event, ClickEvent::Keyboard(_)) {
            self.chrome_choice_focus[0].focus(window);
        }
    }

    pub fn chrome_menu_has_focus(&self, window: &Window) -> bool {
        self.overlay_focus.is_focused(window)
            || self
                .chrome_choice_focus
                .iter()
                .any(|focus| focus.is_focused(window))
    }

    pub(super) fn chrome_menu_trigger(&self, mode: Overlay) -> Option<Canvas<()>> {
        (self.current_overlay() == Some(mode)).then(|| {
            let anchor = self.chrome_menu_anchor.clone();
            canvas(
                move |bounds, _, _| anchor.set(Some(bounds)),
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
        })
    }

    pub fn tiling_menu_button(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        button("tiling-menu-trigger", "⋯", palette)
            .relative()
            .size(px(28.))
            .px(px(0.))
            .justify_center()
            .track_focus(&self.tiling_menu_focus)
            .children(probe::region(&self.probe, "tiling-menu-trigger", Some(probe::Control {
                role: "button",
                name: "Workspaces and tiling settings".into(),
                focus: self.tiling_menu_focus.clone(),
                disabled: false,
            })))
            .children(self.chrome_menu_trigger(Overlay::TilingMenu))
            .on_click(cx.listener(|app, event, window, cx| {
                app.show_chrome_menu(Overlay::TilingMenu, event, window, cx);
                if app.current_overlay() == Some(Overlay::TilingMenu) {
                    app.return_focus = Some(app.tiling_menu_focus.clone());
                }
            }))
    }

    fn tiling_menu_rows(&self, palette: Palette, cx: &mut Context<Self>) -> [AnyElement; 3] {
        ["Save workspace", "Workspaces and settings…", "Re-tile"].map(|label| {
            let (index, id) = match label {
                "Save workspace" => (0, "tiling-save"),
                "Re-tile" => (2, "tiling-retile"),
                _ => (1, "tiling-workspaces"),
            };
            self.menu_choice(index, id.into(), label, false, palette)
                .on_click(cx.listener(move |app, _, window, cx| {
                    match index {
                        0 => app.save_workspace(cx),
                        1 => {
                            app.show(Overlay::Workspaces, window, cx);
                            return;
                        }
                        _ => app.set_tile_layout(app.layout, cx),
                    }
                    app.dismiss(window, cx);
                }))
                .into_any_element()
        })
    }

    pub fn chrome_menu(
        &self,
        mode: Overlay,
        palette: Palette,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let reasoning = mode == Overlay::Reasoning;
        let tiling = mode == Overlay::TilingMenu;
        let models = mode == Overlay::ModelPicker;
        let padding = px(landing::DROPDOWN_PADDING);
        let width = px(if models { 336. } else if reasoning || tiling { 208. } else { 288. });
        let menu = column()
            .id("chrome-menu")
            .track_focus(&self.overlay_focus)
            .relative()
            .occlude()
            .w(width.min((viewport.width - padding * 2.).max(px(0.))))
            .max_h((viewport.height - padding * 2.).max(px(0.)))
            .overflow_y_scroll()
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .rounded(px(8.))
            .shadow_lg()
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, _| {
                if models {
                    return;
                }
                let choices = if reasoning {
                    EFFORT_CHOICES.len()
                } else {
                    APPROVAL_CHOICES.len()
                };
                let choices = &app.chrome_choice_focus[..choices];
                let focused = choices.iter().position(|focus| focus.is_focused(window));
                let last = choices.len() - 1;
                let next = match event.keystroke.key.as_str() {
                    "down" => focused.map_or(0, |index| (index + 1).min(last)),
                    "up" => focused.map_or(last, |index| index.saturating_sub(1)),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                choices[next].focus(window);
            }))
            .when(reasoning, |menu| {
                menu.child(muted("Effort", palette).px(px(9.)).py(px(4.)))
                    .children(self.effort_rows(palette, cx))
            })
            .when(tiling, |menu| menu.p(px(4.)).children(self.tiling_menu_rows(palette, cx)))
            .when(models, |menu| menu.p(px(8.)).child(self.model_picker_contents(palette, cx)))
            .when(!reasoning && !tiling && !models, |menu| {
                menu.p(px(4.)).children(self.approval_rows(palette, cx))
            });

        let anchor = self.chrome_menu_anchor.clone();
        let probe = self.probe.clone();
        div()
            .id("chrome-menu-layer")
            .absolute()
            .inset_0()
            // The modal dropdown consumes the outside press before another trigger can open.
            .child(
                div()
                    .id("chrome-menu-outside")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_any_mouse_down(cx.listener(|app, _, window, cx| {
                        cx.stop_propagation();
                        app.dismiss(window, cx);
                    })),
            )
            .child(
                // The trigger records its bounds earlier in this same layout pass.
                canvas(
                    move |_, window, cx| {
                        let anchor = anchor.take()?;
                        let mut menu = menu.into_any_element();
                        let size = menu.layout_as_root(AvailableSpace::min_size(), window, cx);
                        let (mut x, mut y) = landing::dropdown_origin(
                            (viewport.width.into(), viewport.height.into()),
                            [anchor.left(), anchor.top(), anchor.right(), anchor.bottom()]
                                .map(f32::from),
                            (size.width.into(), size.height.into()),
                            mode != Overlay::Approval && !tiling,
                        );
                        if models {
                            x = (x + 15.).min(f32::from((viewport.width - size.width - padding).max(padding)));
                        }
                        if tiling && anchor.bottom() + size.height + px(12.) <= viewport.height {
                            y = f32::from(anchor.bottom() + px(4.));
                        }
                        let origin = point(px(x), px(y));
                        menu.prepaint_at(origin, window, cx);
                        Some((menu, Bounds::new(origin, size)))
                    },
                    move |_, menu, window, cx| {
                        if let Some((mut menu, bounds)) = menu {
                            menu.paint(window, cx);
                            if let Some(probe) = probe {
                                probe.record("dialog".into(), bounds, None, None);
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    fn approval_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let choices = APPROVAL_CHOICES
            .into_iter()
            .enumerate()
            .map(|(index, (mode, detail))| {
                let label = approval_label(mode);
                self.menu_choice(
                    index,
                    format!("approval-choice-{label}"),
                    "",
                    self.chrome.approval == Some(mode),
                    palette,
                )
                .h(Length::Auto)
                .py(px(4.))
                .child(
                    column()
                        .child(label)
                        .child(muted(detail, palette).text_size(px(11.))),
                )
                .on_click(
                    cx.listener(move |app, _, window, cx| app.choose_approval(mode, window, cx)),
                )
                .into_any_element()
            });
        std::iter::once(
            muted("Approval mode", palette)
                .px(px(9.))
                .py(px(4.))
                .into_any_element(),
        )
        .chain(choices)
        .collect()
    }

    fn effort_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let key = self.active;
        let selected = self.shown_effort(self.tile());
        EFFORT_CHOICES
            .into_iter()
            .enumerate()
            .map(|(index, effort)| {
                let label = effort_label(effort);
                self.menu_choice(
                    index,
                    format!("effort-choice-{label}"),
                    label,
                    selected == Some(effort),
                    palette,
                )
                .h(px(24.))
                .on_click(cx.listener(move |app, _, _, cx| app.choose_effort(key, effort, cx)))
                .into_any_element()
            })
            .collect()
    }

    fn menu_choice(
        &self,
        index: usize,
        id: String,
        label: &'static str,
        selected: bool,
        palette: Palette,
    ) -> Stateful<Div> {
        let focus = self.chrome_choice_focus[index].clone();
        button(SharedString::from(id.clone()), label, palette)
            .relative()
            .flex_shrink_0()
            .text_size(px(12.))
            .track_focus(&focus)
            .children(probe::region(&self.probe, id, None))
            .when(selected, |choice| choice.bg(palette.selected))
            .on_mouse_move(move |_, window, _| focus.focus(window))
    }

    pub fn usage_details_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![
            muted("Share usage stats so we can find bugs and see what works. Your chats and files are never shared.", palette).into_any_element(),
            muted("Sent once a day with a random ID. Turn it off anytime in Settings.", palette).into_any_element(),
            self.usage_actions(MetricsOrigin::Details, palette, cx).into_any_element(),
        ]
    }

    fn usage_actions(
        &self,
        origin: MetricsOrigin,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        row().gap(px(10.)).children(
            [(true, "Share with Nous"), (false, "No thanks")]
                .into_iter()
                .map(|(share, label)| {
                    button(label, label, palette)
                        .relative()
                        .children(probe::region(
                            &self.probe,
                            if share {
                                "usage-share"
                            } else {
                                "usage-decline"
                            },
                            None,
                        ))
                        .px(px(0.))
                        .h(px(20.))
                        .text_color(if share { palette.ink } else { palette.muted })
                        .when(share, |link| link.underline())
                        .tab_stop(!self.chrome.saving_metrics)
                        .when(!self.chrome.saving_metrics, |link| {
                            link.on_click(
                                cx.listener(move |app, _, _, cx| {
                                    app.answer_usage(share, origin, cx)
                                }),
                            )
                        })
                }),
        )
    }

    pub fn usage_offer_waiting(&self) -> bool {
        self.boot == Boot::Ready
            && self.chrome.offer_pending()
            && self.chrome.usage_offer != UsageOffer::Cleared
    }

    pub(super) fn load_writing_style(&mut self, cx: &mut Context<Self>) {
        if self.chrome.writing_style_request == WritingStyleRequest::Idle {
            if self.call(
                Operation::ReadWritingStyle,
                ReadWritingStyle { key: WRITING_STYLE_KEY },
                cx,
            ) {
                self.chrome.writing_style_request = WritingStyleRequest::Reading;
            } else if self.chrome.writing_style.is_none() {
                self.chrome.writing_style = Some(Err("Gateway disconnected".into()));
            }
        }
    }

    pub fn writing_style_rows(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let status = self.chrome.writing_style.as_ref();
        let preference = column().gap(px(4.)).p(px(8.))
            .child("Talk like me")
            .child(muted(
                "Learn from messages you type. Changes to reply style apply to new chats.",
                palette,
            ));
        match status {
            Some(Ok(style)) => {
                let enabled = style.value;
                let toggle = button(
                    "settings-writing-style",
                    if enabled { "On" } else { "Off" },
                    palette,
                )
                .relative()
                .children(probe::region(&self.probe, "settings-writing-style", None))
                .tab_stop(self.chrome.writing_style_request == WritingStyleRequest::Idle)
                .when(enabled, |control| control.bg(palette.selected))
                .when(self.chrome.writing_style_request == WritingStyleRequest::Idle, |control| {
                    control.on_click(cx.listener(move |app, _, _, cx| {
                        if app.call(
                            Operation::WriteWritingStyle,
                            SetWritingStyle { key: WRITING_STYLE_KEY, value: !enabled },
                            cx,
                        ) {
                            app.chrome.writing_style_request = WritingStyleRequest::Saving;
                        }
                        cx.notify();
                    }))
                });

                preference.child(toggle).when(enabled, |row| {
                    let mut rules = style.rules().peekable();
                    if rules.peek().is_none() {
                        row.child(muted("The profile appears here after Hermes has enough examples.", palette))
                    } else {
                        row.children(rules.map(|rule| muted(format!("• {rule}"), palette)))
                    }
                })
            }
            Some(Err(_)) => preference.child(muted("Could not load the writing style settings.", palette)),
            None => preference.child(muted("Loading writing style…", palette)),
        }
        .into_any_element()
    }

    pub fn usage_preference(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let consent = self.chrome.metrics.as_ref()?;
        let shared = consent.enabled && consent.send;
        let label = if shared {
            "Turn off usage sharing"
        } else {
            "Share usage stats with Nous"
        };
        let control = button("settings-usage", label, palette)
            .tab_stop(!self.chrome.saving_metrics)
            .when(!self.chrome.saving_metrics, |control| {
                control.on_click(cx.listener(move |app, _, _, cx| {
                    app.answer_usage(!shared, MetricsOrigin::Settings, cx)
                }))
            });
        Some(control.into_any_element())
    }

    pub fn classic_usage_strip(&self, palette: Palette, cx: &mut Context<Self>) -> Option<Div> {
        self.usage_offer_waiting().then(|| {
            row().px(px(8.)).gap(px(8.)).justify_between()
                .child(muted("Share usage stats? Counts only. Never your messages or files.", palette))
                .child(row().gap(px(8.))
                    .child(self.usage_actions(MetricsOrigin::Card, palette, cx))
                    .child(button("classic-usage-details", "Details", palette)
                        .h(px(20.))
                        .on_click(cx.listener(|app, _, window, cx| app.show(Overlay::UsageDetails, window, cx)))))
        })
    }

    pub fn usage_card(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.usage_offer_waiting() || self.chrome.usage_offer != UsageOffer::Card {
            return None;
        }
        Some(
            column()
                .relative()
                .track_focus(&self.usage_card_focus)
                .mx(px(20.))
                .mb(px(20.))
                .pl(px(32.))
                .pr(px(16.))
                .py(px(16.))
                .rounded(px(12.))
                .bg(if palette.dark {
                    Hsla::from(rgb(0x12122a))
                } else {
                    palette.elevated
                })
                .overflow_hidden()
                .shadow_sm()
                .gap(px(6.))
                .children(probe::region(&self.probe, "usage-offer", None))
                .when(palette.dark && self.portal_icons, |card| {
                    card.child(
                        row()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w(px(66.))
                            .overflow_hidden()
                            .child(
                                img(ImageSource::Resource(Resource::Embedded(
                                    "usage-lattice.png".into(),
                                )))
                                .w(px(66.))
                                .h(px(291.))
                                .flex_none(),
                            ),
                    )
                })
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .child("Share usage stats?"),
                )
                .child(
                    column()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .text_color(palette.muted)
                        .child("Help improve your experience by")
                        .child(
                            row().gap(px(4.)).child("sharing Hermes usage.").child(
                                button("usage-details", "Details", palette)
                                    .relative()
                                    .track_focus(&self.usage_details_focus)
                                    .children(probe::region(
                                        &self.probe,
                                        "usage-details",
                                        Some(probe::Control {
                                            role: "button",
                                            name: "Details".into(),
                                            focus: self.usage_details_focus.clone(),
                                            disabled: false,
                                        }),
                                    ))
                                    .px(px(0.))
                                    .h(px(20.))
                                    .underline()
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.show_usage_details(window, cx)
                                    })),
                            ),
                        ),
                )
                .child(self.usage_actions(MetricsOrigin::Card, palette, cx))
                .child(
                    button("usage-later", "×", palette)
                        .absolute()
                        .top(px(8.))
                        .right(px(8.))
                        .size(px(22.))
                        .px(px(0.))
                        .justify_center()
                        .children(probe::region(&self.probe, "usage-later", None))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.chrome.usage_offer = UsageOffer::Tray;
                            app.schedule_save(cx);
                            app.chrome.focus_new_chat = true;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    pub fn usage_tray_entry(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.usage_offer_waiting() && self.chrome.usage_offer == UsageOffer::Tray).then(|| {
            row()
                .child(
                    button("usage-review", "Share usage stats? · Review", palette)
                        .relative()
                        .children(probe::region(&self.probe, "usage-review", None))
                        .on_click(
                            cx.listener(|app, _, window, cx| app.show_usage_details(window, cx)),
                        ),
                )
                .child(button("usage-clear", "×", palette).on_click(cx.listener(
                    |app, _, window, cx| {
                        app.chrome.usage_offer = UsageOffer::Cleared;
                        app.schedule_save(cx);
                        app.dismiss(window, cx);
                    },
                )))
                .into_any_element()
        })
    }
}
