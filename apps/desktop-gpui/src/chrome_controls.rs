use super::{Boot, Operation, Overlay, Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted},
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
    pub writing_style: Option<Result<WritingStyle, String>>,
    pub(super) writing_style_request: WritingStyleRequest,
    /// Pantheon native never offers usage-stats sharing: it neither reads nor
    /// writes `shared_metrics.*`, so the gateway's consent stays exactly as the
    /// user left it elsewhere. The saved placement is carried through unchanged
    /// so the workspace file round-trips without inventing a decision.
    pub usage_offer: UsageOffer,
    pub saving_approval: bool,
    pub focus_new_chat: bool,
    pub focus_notifications: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum WritingStyleRequest {
    #[default]
    Idle,
    Reading,
    Saving,
}

impl Controls {
    pub fn reset_connection(&mut self) {
        *self = Self {
            usage_offer: self.usage_offer,
            ..Self::default()
        };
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
        Effort::Max => "Max",
    }
}

impl Workspace {
    pub(super) fn load_chrome_controls(&mut self, cx: &mut Context<Self>) {
        self.read_fork_quotas(cx);
        self.call(
            Operation::ReadModelCatalog,
            hermes_desktop_gpui::model_catalog::ReadModelCatalog {
                explicit_only: true,
            },
            cx,
        );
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
                    12.,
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

    fn supported_efforts(&self, tile: &Tile) -> Vec<Effort> {
        let model = tile
            .draft_model
            .as_ref()
            .map(|pick| pick.model.as_str())
            .or_else(|| {
                tile.session
                    .as_ref()
                    .and_then(|session| session.info.model.as_deref())
            })
            .or(self.landing_model.as_deref());
        if let Some(caps) = self
            .models
            .catalog
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|catalog| {
                catalog
                    .providers
                    .iter()
                    .filter(|provider| {
                        tile.draft_model
                            .as_ref()
                            .is_none_or(|pick| pick.provider == provider.slug)
                    })
                    .find_map(|provider| provider.capabilities.get(model.unwrap_or_default()))
            })
        {
            if !caps.reasoning {
                return Vec::new();
            }
            if !caps.reasoning_efforts.is_empty() {
                return caps.reasoning_efforts.clone();
            }
        }
        vec![Effort::Low, Effort::Medium, Effort::High, Effort::Max]
    }

    pub fn effort_chip(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let effort = self.shown_effort(tile)?;
        let mut levels = self.supported_efforts(tile);
        if levels.is_empty() {
            return None;
        }
        if !levels.contains(&effort) {
            levels.push(effort);
        }
        let current = levels
            .iter()
            .position(|level| *level == effort)
            .unwrap_or(0);
        let key = tile.key;
        let enabled = self.can_edit_effort(tile);
        let keyboard = levels.clone();
        Some(
            crate::ui::row()
                .id(("effort-slider", key))
                .relative()
                .gap(px(6.))
                .track_focus(&tile.effort_focus)
                .tab_stop(enabled)
                .tooltip(move |_, cx| {
                    crate::composer_ui::hint(
                        if enabled {
                            "Reasoning effort · drag or use arrow keys"
                        } else {
                            "Effort can be changed after this turn"
                        },
                        palette,
                        cx,
                    )
                })
                .children(probe::region(
                    &self.probe,
                    "composer-effort",
                    Some(probe::Control {
                        role: "slider",
                        name: format!("Reasoning effort: {}", effort_label(effort)),
                        focus: tile.effort_focus.clone(),
                        disabled: !enabled,
                    }),
                ))
                .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
                    let next = match event.keystroke.key.as_str() {
                        "left" | "down" => current.saturating_sub(1),
                        "right" | "up" => (current + 1).min(keyboard.len() - 1),
                        _ => return,
                    };
                    app.choose_effort(key, keyboard[next], cx);
                    cx.stop_propagation();
                }))
                .child(
                    crate::ui::row()
                        .gap(px(0.))
                        .children(levels.into_iter().enumerate().map(|(index, level)| {
                            div()
                                .id(("effort-step", index))
                                .relative()
                                .w(px(17.))
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .opacity(if enabled { 1. } else { 0.4 })
                                .tooltip(move |_, cx| {
                                    crate::composer_ui::hint(effort_label(level), palette, cx)
                                })
                                .hover(move |step| step.bg(palette.hover).rounded(px(4.)))
                                .child(
                                    div()
                                        .absolute()
                                        .h(px(1.))
                                        .w_full()
                                        .bg(palette.ink.opacity(0.2)),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .size(px(if current == index { 8. } else { 4. }))
                                        .rounded_full()
                                        .bg(palette.ink.opacity(if index <= current {
                                            0.9
                                        } else {
                                            0.3
                                        })),
                                )
                                .when(enabled, |step| {
                                    step.on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |app, _, window, cx| {
                                            app.activate_tile(key, cx);
                                            if let Some(tile) = app.tile_mut(key) {
                                                tile.effort_focus.focus(window);
                                            }
                                            app.choose_effort(key, level, cx);
                                        }),
                                    )
                                    .on_mouse_move(
                                        cx.listener(move |app, event: &MouseMoveEvent, _, cx| {
                                            if event.dragging()
                                                && app
                                                    .tabs
                                                    .iter()
                                                    .find(|tile| tile.key == key)
                                                    .and_then(|tile| app.shown_effort(tile))
                                                    != Some(level)
                                            {
                                                app.choose_effort(key, level, cx);
                                            }
                                        }),
                                    )
                                })
                        })),
                )
                .child(
                    muted(effort_label(effort), palette)
                        .text_size(px(12.))
                        .w(px(30.)),
                )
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

    /// The sidebar's ⋯ tiling menu. Removed from the shell (its commands —
    /// save workspace, workspaces and settings, re-tile — are in Ctrl+P);
    /// kept compiled so it can return without archaeology.
    #[allow(dead_code)]
    pub fn tiling_menu_button(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        button("tiling-menu-trigger", "", palette)
            .relative()
            .size(px(28.))
            .flex_none()
            .px(px(0.))
            .justify_center()
            .child(crate::theme::icon(
                "ellipsis",
                "",
                palette.ink.opacity(0.70),
                16.,
                true,
            ))
            .track_focus(&self.tiling_menu_focus)
            .children(probe::region(
                &self.probe,
                "tiling-menu-trigger",
                Some(probe::Control {
                    role: "button",
                    name: "Workspaces and tiling settings".into(),
                    focus: self.tiling_menu_focus.clone(),
                    disabled: false,
                }),
            ))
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
        let width = px(if models {
            336.
        } else if reasoning || tiling {
            208.
        } else {
            288.
        });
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
            .when(tiling, |menu| {
                menu.p(px(4.)).children(self.tiling_menu_rows(palette, cx))
            })
            .when(models, |menu| {
                menu.p(px(8.))
                    .child(self.model_picker_contents(palette, cx))
            })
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
                            x = (x + 15.).min(f32::from(
                                (viewport.width - size.width - padding).max(padding),
                            ));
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

    pub(super) fn load_writing_style(&mut self, cx: &mut Context<Self>) {
        if self.chrome.writing_style_request == WritingStyleRequest::Idle {
            if self.call(
                Operation::ReadWritingStyle,
                ReadWritingStyle {
                    key: WRITING_STYLE_KEY,
                },
                cx,
            ) {
                self.chrome.writing_style_request = WritingStyleRequest::Reading;
            } else if self.chrome.writing_style.is_none() {
                self.chrome.writing_style = Some(Err("Gateway disconnected".into()));
            }
        }
    }

    pub fn writing_style_rows(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        const LABEL: &str = "Talk like me";
        const DETAIL: &str =
            "Learn from messages you type. Reply style changes apply to new chats.";
        let status = self.chrome.writing_style.as_ref();
        let note = |text: SharedString| {
            muted(text, palette)
                .px(px(10.))
                .pb(px(4.))
                .text_size(px(12.))
                .line_height(px(17.))
        };
        match status {
            Some(Ok(style)) => {
                let enabled = style.value;
                let idle = self.chrome.writing_style_request == WritingStyleRequest::Idle;
                let toggle =
                    crate::shell_widgets::switch("settings-writing-style", LABEL, enabled, palette)
                        .description(DETAIL)
                        .disabled(!idle)
                        .probe(probe::region(&self.probe, "settings-writing-style", None))
                        .on_toggle(self.act(cx, move |app, _, cx| {
                            if app.call(
                                Operation::WriteWritingStyle,
                                SetWritingStyle {
                                    key: WRITING_STYLE_KEY,
                                    value: !enabled,
                                },
                                cx,
                            ) {
                                app.chrome.writing_style_request = WritingStyleRequest::Saving;
                            }
                            cx.notify();
                        }));
                column()
                    .child(toggle)
                    .when(enabled, |column| {
                        let mut rules = style.rules().peekable();
                        if rules.peek().is_none() {
                            column.child(note(
                                "Your style appears here once Hermes has enough examples.".into(),
                            ))
                        } else {
                            column.children(rules.map(|rule| note(format!("· {rule}").into())))
                        }
                    })
                    .into_any_element()
            }
            Some(Err(_)) => {
                crate::shell_widgets::switch("settings-writing-style", LABEL, false, palette)
                    .description("Couldn't load this setting. Reopen Settings to retry.")
                    .disabled(true)
                    .into_any_element()
            }
            None => crate::shell_widgets::switch("settings-writing-style", LABEL, false, palette)
                .description("Loading…")
                .disabled(true)
                .into_any_element(),
        }
    }
}
