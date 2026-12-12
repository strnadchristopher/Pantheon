use super::{Boot, Operation, Overlay, Tile, Workspace};
use crate::{
    editor::Editor,
    probe::{self, Control},
    theme::{self, Palette},
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    landing::model_label,
    model_catalog::{ModelCatalog, ModelChoice, QuotaAccount, ReadForkQuotas, ReadModelCatalog},
    wire::{ModelChange, ModelReply, SetModel},
};

/// A guarded mid-chat pick waiting on the user: the gateway wrote nothing yet.
#[derive(Clone, Debug)]
pub struct ModelConfirm {
    pub session: String,
    pub choice: Option<ModelChoice>,
    pub token: String,
    pub message: String,
}

pub struct Picker {
    pub catalog: Option<Result<ModelCatalog, String>>,
    pub catalog_etag: Option<String>,
    pub quotas: Vec<QuotaAccount>,
    pub(super) requested: Option<std::time::Instant>,
    opened: std::cell::Cell<Option<std::time::Instant>>,
    scope: Option<String>,
    pub(super) refresh_error: Option<String>,
    pub selections: std::collections::BTreeMap<String, ModelChoice>,
    input: Entity<Editor>,
    pub(super) trigger: FocusHandle,
}

impl Picker {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| Editor::new(cx, "Search models", true));
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        Self {
            catalog: None,
            catalog_etag: None,
            quotas: Vec::new(),
            requested: None,
            opened: std::cell::Cell::new(None),
            scope: None,
            refresh_error: None,
            selections: Default::default(),
            input,
            trigger: cx.focus_handle(),
        }
    }

    pub(super) fn bind_scope(&mut self, scope: String) {
        if self.scope.as_ref() != Some(&scope) {
            self.catalog = None;
            self.catalog_etag = None;
            self.selections.clear();
            self.scope = Some(scope);
        }
    }

    pub fn reset(&mut self) {
        // bind_scope clears catalogs when the machine/profile changes; a reconnect keeps rows.
        self.requested = None;
        self.refresh_error = None;
        self.quotas.clear();
    }
}

impl Workspace {
    pub(super) fn warm_model_catalog(&mut self, cx: &mut Context<Self>) {
        if self.models.requested.is_some() {
            return;
        }
        self.models.requested = Some(std::time::Instant::now());
        let if_none_match = self
            .compact_wire_supported()
            .then(|| self.models.catalog_etag.clone().unwrap_or_default());
        if !self.call(
            Operation::ReadModelCatalog,
            ReadModelCatalog {
                explicit_only: true,
                if_none_match,
            },
            cx,
        ) {
            self.models.requested = None;
            self.models.refresh_error = Some("Models unavailable · reconnect and retry".into());
        }
        cx.notify();
    }

    pub(super) fn catalog_received(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let rpc = self.models.requested.take().map(|at| at.elapsed());
        let start = std::time::Instant::now();
        let result = reply.decode::<ReadModelCatalog>();
        if self.probe.is_some() {
            eprintln!(
                "model catalog: RPC {:?}, decode {:?}",
                rpc.unwrap_or_default(),
                start.elapsed()
            );
        }
        match result {
            Ok(mut catalog) => {
                if catalog.etag.is_some() {
                    self.models.catalog_etag = catalog.etag.clone();
                }
                if catalog.not_modified == Some(true) {
                    if matches!(self.models.catalog, Some(Ok(_))) {
                        self.models.refresh_error = None;
                        cx.notify();
                    } else {
                        // Nothing cached for that etag to stand for: read the catalog unconditionally.
                        self.models.catalog_etag = None;
                        self.warm_model_catalog(cx);
                    }
                    return;
                }
                // Preserve familiar row positions when a connection refresh discovers new models.
                if let Some(Ok(previous)) = &self.models.catalog {
                    catalog.providers.sort_by_key(|p| {
                        previous
                            .providers
                            .iter()
                            .position(|old| old.slug == p.slug)
                            .unwrap_or(usize::MAX)
                    });
                    for provider in &mut catalog.providers {
                        if let Some(old) = previous
                            .providers
                            .iter()
                            .find(|old| old.slug == provider.slug)
                        {
                            provider.models.sort_by_key(|model| {
                                old.models
                                    .iter()
                                    .position(|old| old == model)
                                    .unwrap_or(usize::MAX)
                            });
                        }
                    }
                }
                self.models.catalog = Some(Ok(catalog));
                self.models.refresh_error = None;
                self.schedule_save(cx);
            }
            Err(error) => {
                self.models.refresh_error = Some(error.clone());
                if !matches!(self.models.catalog, Some(Ok(_))) {
                    self.models.catalog = Some(Err(error));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn read_fork_quotas(&mut self, cx: &mut Context<Self>) {
        self.call(Operation::ReadForkQuotas, ReadForkQuotas {}, cx);
    }

    pub(super) fn model_choice_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|owner| {
            owner.session_create.allows("model") && owner.session_create.allows("provider")
        })
    }

    pub fn model_pill(
        &self,
        tile: &Tile,
        model: String,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let enabled = self.boot == Boot::Ready;
        // Auto before the first send; after routing, the model Auto chose with
        // a quiet wand (a manual pick sets `draft_model` and drops it).
        let routed = tile
            .draft_model
            .is_none()
            .then(|| tile.session.as_ref())
            .flatten()
            .filter(|session| session.info.auto_routed == Some(true))
            .and_then(|session| {
                let model = session
                    .info
                    .model
                    .clone()
                    .filter(|model| !model.is_empty())?;
                Some((model, session.info.route_reason.clone()))
            });
        let label = tile
            .draft_model
            .as_ref()
            .map(|choice| model_label(&choice.model))
            .or_else(|| routed.as_ref().map(|(model, _)| model_label(model)))
            .unwrap_or_else(|| "Auto".into());
        let enhancing = self.enhance_flag().is_some();
        let mut hint = format!("Models · {label}");
        if let Some((_, reason)) = &routed {
            hint = match reason.as_deref().filter(|reason| !reason.trim().is_empty()) {
                Some(reason) => format!("Auto chose {label} · {reason}"),
                None => format!("Auto chose {label}"),
            };
        }
        if enhancing {
            hint.push_str(" · Prompts enhanced");
        }
        let _ = model;
        let key = tile.key;
        button("model-pill", "", palette)
            .relative()
            .h(px(28.))
            .max_w(px(200.))
            // Room for "Auto" beside the enhancement and Auto marks.
            .min_w(px(46.
                + if enhancing { 16. } else { 0. }
                + if routed.is_some() { 15. } else { 0. }))
            .px(px(8.))
            .gap(px(4.))
            .text_size(px(12.))
            .when(enhancing, |pill| {
                pill.child(
                    div()
                        .flex_none()
                        .children(probe::region(
                            &self.probe,
                            format!("enhance-mark-{key}"),
                            None,
                        ))
                        .relative()
                        .child(crate::icons::icon("sparkle", palette.brand_ink, 12.)),
                )
            })
            .child(div().min_w_0().truncate().child(label.clone()))
            .when(routed.is_some(), |pill| {
                pill.child(
                    div()
                        .flex_none()
                        .relative()
                        .children(probe::region(&self.probe, format!("auto-mark-{key}"), None))
                        .child(crate::icons::icon("wand", palette.muted, 11.)),
                )
            })
            .child(div().flex_none().child(theme::icon(
                "chevron-down",
                "⌄",
                palette.muted,
                12.,
                self.portal_icons,
            )))
            .tooltip(move |_, cx| crate::composer_ui::hint(hint.clone(), palette, cx))
            .tab_stop(enabled)
            .when(tile.key == self.active, |pill| {
                pill.track_focus(&self.models.trigger)
                    .children(probe::region(
                        &self.probe,
                        "model-pill",
                        Some(Control {
                            role: "button",
                            name: label,
                            focus: self.models.trigger.clone(),
                            disabled: !enabled,
                        }),
                    ))
                    .children(self.chrome_menu_trigger(Overlay::ModelPicker))
            })
            .when(enabled, |pill| {
                pill.on_click(cx.listener(move |app, event, window, cx| {
                    app.activate_tile(key, cx);
                    app.show_chrome_menu(Overlay::ModelPicker, event, window, cx);
                    if app.current_overlay() != Some(Overlay::ModelPicker) {
                        return;
                    }
                    app.models.opened.set(Some(std::time::Instant::now()));
                    app.return_focus = Some(app.models.trigger.clone());
                    let probe = app.probe.clone();
                    app.models.input.update(cx, |editor, cx| {
                        editor.set_text(String::new(), cx);
                        editor.observation =
                            probe.map(|probe| (probe, "modelPicker".into(), "Search models"));
                        editor.focus.focus(window);
                    });
                    if !matches!(app.models.catalog, Some(Ok(_))) {
                        app.warm_model_catalog(cx);
                    }
                }))
            })
    }

    fn visible_models(&self, cx: &App) -> Vec<(ModelChoice, String)> {
        let Some(Ok(catalog)) = &self.models.catalog else {
            return Vec::new();
        };
        let query = self.models.input.read(cx).text.trim().to_lowercase();
        catalog
            .providers
            .iter()
            .flat_map(|provider| {
                let query = &query;
                provider.models.iter().filter_map(move |model| {
                    let label = model_label(model);
                    if !label.to_lowercase().contains(query.as_str())
                        && !model.to_lowercase().contains(query.as_str())
                        && !provider.name.to_lowercase().contains(query.as_str())
                    {
                        return None;
                    }
                    if provider
                        .unavailable_models
                        .as_ref()
                        .is_some_and(|models| models.contains(model))
                    {
                        return None;
                    }
                    Some((
                        ModelChoice {
                            model: model.clone(),
                            provider: provider.slug.clone(),
                        },
                        label,
                    ))
                })
            })
            .collect()
    }

    fn model_change_unavailable(&self, tile: &Tile) -> Option<&'static str> {
        if self.boot != Boot::Ready {
            Some("Models can be changed when connected")
        } else if tile.running {
            Some("Models can be changed after this turn")
        } else if tile.editing_effort {
            Some("Saving chat settings…")
        } else if tile.refreshing
            || tile.submission.pending().is_some()
            || tile
                .optimistic
                .as_ref()
                .is_some_and(|send| send.in_flight())
        {
            Some("Syncing chat…")
        } else {
            None
        }
    }

    fn choose_model(
        &mut self,
        model: Option<ModelChoice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.model_change_unavailable(self.tile()).is_some() {
            return;
        }
        if let Some(snapshot) = &self.tile().session {
            if snapshot.revision.is_none() {
                return;
            }
            self.send_model(model, None, cx);
        } else if self.model_choice_supported() {
            if let Some(tile) = self.tile_mut(self.active) {
                tile.draft_model = model;
            }
        } else {
            return;
        }
        self.schedule_save(cx);
        self.close_overlay();
        self.return_focus = None;
        self.focus_draft(window, cx);
        cx.notify();
    }

    /// Writes the active chat's model pick; `confirm` is the token a guarded pick handed out.
    fn send_model(
        &mut self,
        model: Option<ModelChoice>,
        confirm: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let tile = self.tile();
        let Some(snapshot) = &tile.session else {
            return false;
        };
        let Some(revision) = snapshot.revision else {
            return false;
        };
        {
            let key = tile.key;
            let session = snapshot.session_id.clone();
            let previous = tile.draft_model.clone();
            let optimistic = model.clone();
            let change = ModelChange {
                model: model
                    .as_ref()
                    .map_or("reset".to_owned(), |choice| choice.model.clone()),
                provider: model.as_ref().map(|choice| choice.provider.clone()),
                confirm,
            };
            if self.call(
                Operation::WriteModel {
                    tile: key,
                    session: session.clone(),
                    choice: model,
                },
                SetModel {
                    session_id: session,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "model",
                    expected_revision: revision,
                    expected_generation: tile.generation,
                    payload: change,
                },
                cx,
            ) && let Some(tile) = self.tile_mut(key)
            {
                tile.editing_effort = true;
                tile.model_rollback = Some(previous);
                tile.draft_model = optimistic;
                tile.model_confirm = None;
                return true;
            }
        }
        false
    }

    /// Applies the guarded pick the composer is asking about, with its one-time token.
    pub(crate) fn confirm_model(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.tile().model_confirm.clone() else {
            return;
        };
        let current = self.tile().session.as_ref().map(|s| s.session_id.as_str());
        if current != Some(ask.session.as_str())
            || self.model_change_unavailable(self.tile()).is_some()
        {
            return;
        }
        if self.send_model(ask.choice, Some(ask.token), cx) {
            self.schedule_save(cx);
        }
        cx.notify();
    }

    /// Declines the guarded pick: nothing was written, so there is nothing to undo.
    pub(crate) fn keep_model(&mut self, cx: &mut Context<Self>) {
        if let Some(tile) = self.tile_mut(self.active) {
            tile.model_confirm = None;
        }
        cx.notify();
    }

    pub(super) fn model_written(
        &mut self,
        key: u64,
        session: &str,
        choice: Option<ModelChoice>,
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
        let previous = tile.model_rollback.take();
        let result = reply.decode::<SetModel>();
        let saved = matches!(&result, Ok(ModelReply::Applied(receipt)) if receipt.session_id == session && receipt.execution_generation == tile.generation);
        if !saved && let Some(previous) = previous {
            tile.draft_model = previous;
        }
        match result {
            Ok(ModelReply::Confirm(ask)) => {
                // The guard wrote nothing: ask, and only the returned token applies the target.
                let target = ask
                    .target_model
                    .or_else(|| choice.as_ref().map(|c| c.model.clone()))
                    .unwrap_or_else(|| "this model".into());
                let message = ask.confirm_message.trim();
                tile.notice = None;
                tile.model_confirm = Some(ModelConfirm {
                    session: session.to_owned(),
                    choice,
                    token: ask.confirm,
                    message: if message.is_empty() {
                        format!("Switch this chat to {target}?")
                    } else {
                        message.to_owned()
                    },
                });
            }
            Ok(ModelReply::Unchanged(noop)) => {
                tile.notice = Some(noop.note.unwrap_or_else(|| "Model unchanged".into()))
            }
            Ok(ModelReply::Applied(receipt))
                if receipt.session_id == session
                    && receipt.execution_generation == tile.generation =>
            {
                tile.draft_model = choice.clone();
                let stored = tile.stored.clone();
                if let Some(snapshot) = &mut tile.session {
                    snapshot.info.model = Some(receipt.model);
                    snapshot.revision = Some(receipt.revision);
                }
                tile.notice = None;
                if let Some(stored) = stored {
                    if let Some(choice) = choice {
                        self.models.selections.insert(stored, choice);
                    } else {
                        self.models.selections.remove(&stored);
                    }
                }
                self.schedule_save(cx);
            }
            Ok(ModelReply::Applied(_)) => {
                tile.notice = Some(
                    "Model change returned a stale receipt. Reopen the chat to refresh.".into(),
                )
            }
            Err(reason) => tile.notice = Some(format!("Model unchanged · {reason}")),
        }
        self.settle_composer_settings(key, saved, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn choose_first_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((model, _)) = self.visible_models(cx).into_iter().next() {
            self.choose_model(Some(model), window, cx);
        }
    }

    pub fn model_picker_contents(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let built_at = std::time::Instant::now();
        let visible = self.visible_models(cx);
        if !visible.is_empty()
            && let Some(opened) = self.models.opened.take()
        {
            eprintln!(
                "model picker: open-to-row-build {:?}, filter {:?}, {} rows",
                opened.elapsed(),
                built_at.elapsed(),
                visible.len()
            );
        }
        let status = match &self.models.catalog {
            None => Some("Loading models…"),
            Some(Err(error)) => Some(error.as_str()),
            Some(Ok(_)) if visible.is_empty() => Some("No models found"),
            Some(Ok(_)) => None,
        };
        // The current choice carries a check, so the menu shows what is picked.
        let current = self.tile().draft_model.clone();
        let unavailable = self.model_change_unavailable(self.tile());
        let allowed = unavailable.is_none();
        let check = move |chosen: bool| {
            div()
                .text_size(px(12.))
                .text_color(palette.ink)
                .when(!chosen, |mark| mark.invisible())
                .child(crate::icons::icon("check", palette.ink, 13.))
        };
        column()
            .gap(px(10.))
            .when_some(self.models.refresh_error.clone(), |menu, error| {
                menu.child(muted(format!("Could not refresh · {error}"), palette))
                    .child(
                        button("retry-models", "Retry", palette)
                            .on_click(cx.listener(|app, _, _, cx| app.warm_model_catalog(cx))),
                    )
            })
            .child(
                div()
                    .px(px(4.))
                    .border_b_1()
                    .border_color(palette.line)
                    .child(self.models.input.clone()),
            )
            .when_some(unavailable, |menu, reason| {
                menu.child(muted(reason, palette).px(px(9.)).text_size(px(12.)))
            })
            .when(
                self.models.input.read(cx).text.trim().is_empty() && status.is_none(),
                |menu| {
                    menu.child(
                        button("model-auto", "", palette)
                            .justify_between()
                            .child("Auto")
                            .child(check(current.is_none()))
                            .when(!allowed, |row| row.opacity(0.6).cursor_default())
                            .when(allowed, |row| {
                                row.on_click(cx.listener(|app, _, window, cx| {
                                    app.choose_model(None, window, cx)
                                }))
                            }),
                    )
                },
            )
            .when_some(status, |menu, status| {
                menu.child(muted(status.to_owned(), palette))
            })
            .children(visible.into_iter().enumerate().scan(
                None,
                |previous, (index, (model, label))| {
                    let anchor = format!("model-option-{label}");
                    let group = (previous.as_ref() != Some(&model.provider))
                        .then(|| {
                            self.models
                                .catalog
                                .as_ref()?
                                .as_ref()
                                .ok()?
                                .providers
                                .iter()
                                .find(|provider| provider.slug == model.provider)
                                .map(|provider| provider.name.to_uppercase())
                        })
                        .flatten();
                    *previous = Some(model.provider.clone());
                    let chosen = current.as_ref().is_some_and(|choice| {
                        choice.model == model.model && choice.provider == model.provider
                    });
                    Some(
                        column()
                            .children(
                                group.map(|group| {
                                    muted(group, palette).px(px(9.)).text_size(px(12.))
                                }),
                            )
                            .child(
                                button(("model-choice", index), "", palette)
                                    .justify_between()
                                    .child(label)
                                    .child(check(chosen))
                                    .relative()
                                    .children(probe::region(&self.probe, anchor, None))
                                    .when(!allowed, |row| row.opacity(0.6).cursor_default())
                                    .when(allowed, |row| {
                                        row.on_click(cx.listener(move |app, _, window, cx| {
                                            app.choose_model(Some(model.clone()), window, cx);
                                        }))
                                    }),
                            ),
                    )
                },
            ))
            .when(self.pantheon_supported(), |menu| {
                menu.child(
                    div()
                        .border_t_1()
                        .border_color(palette.line)
                        .pt(px(4.))
                        .child(
                            crate::shell_widgets::switch(
                                "enhance-prompts",
                                "Enhance prompts",
                                self.ui_settings.enhance_prompts,
                                palette,
                            )
                            .description(
                                "Sharpen each message before it's sent. You keep what you typed.",
                            )
                            .probe(probe::region(&self.probe, "enhance-prompts", None))
                            .on_toggle(self.act(cx, |app, _, cx| {
                                app.ui_settings.enhance_prompts = !app.ui_settings.enhance_prompts;
                                app.save_ui_settings(cx);
                                cx.notify();
                            })),
                        ),
                )
            })
            .child(
                button(
                    "refresh-models",
                    if self.models.requested.is_some() {
                        "Refreshing…"
                    } else {
                        "Refresh models"
                    },
                    palette,
                )
                .text_size(px(12.))
                .text_color(palette.muted)
                .on_click(cx.listener(|app, _, _, cx| app.warm_model_catalog(cx))),
            )
    }

    /// The one compact quota set: a chip per real account. Accounts whose windows are all
    /// unknown/unsupported are left out; clicking a chip opens the Quota pane.
    pub fn fork_quota_row(&self, palette: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let chips: Vec<_> = self
            .models
            .quotas
            .iter()
            .filter(|quota| quota.has_data())
            .enumerate()
            .map(|(i, quota)| {
                row()
                    .id(SharedString::from(format!("quota-chip-{i}")))
                    .gap(px(5.))
                    .h(px(20.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .bg(palette.bubble)
                    .font_family("JetBrains Mono")
                    .cursor_pointer()
                    .hover(move |chip| chip.bg(palette.hover))
                    .on_click(cx.listener(|app, _, window, cx| app.open_quota_pane(window, cx)))
                    .child(div().text_size(px(12.)).child(quota.label.clone()))
                    .child(muted(quota.remaining(), palette).text_size(px(12.)))
            })
            .collect();
        (!chips.is_empty()).then(|| {
            row()
                .relative()
                .gap(px(8.))
                .children(probe::region(&self.probe, "quota", None))
                .children(chips)
        })
    }
}
