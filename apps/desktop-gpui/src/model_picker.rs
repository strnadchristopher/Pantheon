use super::{Boot, Operation, Overlay, Tile, Workspace};
use crate::{
    editor::Editor,
    probe::{self, Control},
    scrollbar::Scrolls,
    theme::{self, Palette},
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    landing::model_label,
    model_catalog::{ModelCatalog, ModelChoice, QuotaAccount, ReadForkQuotas, ReadModelCatalog},
    model_routing::{self, ModelRow},
    wire::{Event, ModelChange, ModelReply, SessionInfo, SetModel},
};
use std::cell::Cell;

use super::model_switch_confirm::{ModelConfirm, ModelConfirmPhase};

pub struct Picker {
    pub catalog: Option<Result<ModelCatalog, String>>,
    pub catalog_etag: Option<String>,
    pub quotas: Vec<QuotaAccount>,
    /// The last quota read failed; `quotas` still holds the one before it.
    pub(super) quota_failed: bool,
    pub(super) requested: Option<std::time::Instant>,

    scope: Option<String>,
    pub(super) refresh_error: Option<String>,
    pub selections: std::collections::BTreeMap<String, ModelChoice>,
    /// Starred rows for this profile (`model_routing::favorite_key`), shown first.
    pub favorites: Vec<String>,
    pub pins: std::collections::BTreeSet<String>,
    input: Entity<Editor>,
    pub(super) trigger: FocusHandle,
    /// Highlighted row for the query it was moved under (index 0 is Auto when shown).
    cursor: (String, usize),
    scroll: ScrollHandle,
    reveal: Cell<bool>,
}

impl Picker {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let input = cx.new(|cx| {
            let mut editor = Editor::new(cx, "Search models", true);
            editor.list_navigation = true;
            editor
        });
        cx.observe(&input, |app, editor, cx| {
            let query = editor.read(cx).text.trim().to_lowercase();
            if app.models.cursor.0 != query {
                app.models.cursor = (query, 0);
                app.models.reveal.set(true);
            }
            cx.notify()
        })
        .detach();
        Self {
            catalog: None,
            catalog_etag: None,
            quotas: Vec::new(),
            quota_failed: false,
            requested: None,
            scope: None,
            refresh_error: None,
            selections: Default::default(),
            favorites: Vec::new(),
            pins: Default::default(),
            input,
            trigger: cx.focus_handle(),
            cursor: (String::new(), 0),
            scroll: ScrollHandle::new(),
            reveal: Cell::new(false),
        }
    }

    pub(super) fn bind_scope(&mut self, scope: String) {
        if self.scope.as_ref() != Some(&scope) {
            self.catalog = None;
            self.catalog_etag = None;
            self.selections.clear();
            self.favorites.clear();
            self.pins.clear();
            self.quotas.clear();
            self.quota_failed = false;
            self.scope = Some(scope);
        }
    }

    pub fn reset(&mut self) {
        // bind_scope clears catalogs when the machine/profile changes; a reconnect keeps rows.
        self.requested = None;
        self.refresh_error = None;
        self.quotas.clear();
        self.quota_failed = false;
    }
}

impl Tile {
    pub(crate) fn composer_route(&self) -> (Option<&str>, Option<&str>) {
        // An attached chat displays its route without opting into client-side seat routing.
        if self.model_rollback.is_none()
            && let Some(session) = &self.session
            && let Some(model) = session.info.model.as_deref().filter(|m| !m.is_empty())
        {
            return (Some(model), session.info.provider.as_deref());
        }
        self.draft_model.as_ref().map_or((None, None), |choice| {
            (Some(choice.model.as_str()), Some(choice.provider.as_str()))
        })
    }

    pub(super) fn apply_model_info(&mut self, event: &Event) {
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some(revision) = event.payload["revision"].as_u64() {
            if session.revision.is_some_and(|current| revision < current) {
                return;
            }
            session.revision = Some(revision);
        }
        if let Some(model) = event.text("model").filter(|model| !model.is_empty()) {
            session.info.model = Some(model.to_owned());
            session.info.provider = event.text("provider").map(str::to_owned);
        } else if let Some(provider) = event.payload.get("provider") {
            session.info.provider = provider.as_str().map(str::to_owned);
        }
        if let Some(routed) = event.payload["auto_routed"].as_bool() {
            session.info.auto_routed = Some(routed);
            session.info.route_reason = event.text("route_reason").map(str::to_owned);
        }
        if self.model_rollback.is_none() {
            reconcile_model_choice(
                &mut self.draft_model,
                &mut self.subscription_pinned,
                &session.info,
            );
        }
    }
}

pub(super) fn reconcile_model_choice(
    choice: &mut Option<ModelChoice>,
    pinned: &mut bool,
    info: &SessionInfo,
) {
    if let Some(current) = choice
        && let (Some(model), Some(provider)) = (&info.model, &info.provider)
        && info.auto_routed != Some(true)
        && (current.model != *model || current.provider != *provider)
    {
        *pinned = false;
        *current = ModelChoice {
            model: model.clone(),
            provider: provider.clone(),
        };
    }
}

impl Workspace {
    /// Open the model picker for the active chat: the pill's click, `/model` and the palette.
    pub(super) fn open_model_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_overlay() != Some(Overlay::ModelPicker) {
            self.show(Overlay::ModelPicker, window, cx);
        }
        self.model_picker_opened(window, cx);
    }

    /// The picker just opened: a fresh search, focus in it, and current catalog and quotas.
    fn model_picker_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_overlay() != Some(Overlay::ModelPicker) {
            return;
        }
        self.models.cursor = (String::new(), 0);
        self.models.reveal.set(true);
        self.return_focus = Some(self.models.trigger.clone());
        let probe = self.probe.clone();
        self.models.input.update(cx, |editor, cx| {
            editor.set_text(String::new(), cx);
            editor.observation = probe.map(|probe| (probe, "modelPicker".into(), "Search models"));
            editor.focus.focus(window);
        });
        self.warm_model_catalog(cx);
        if matches!(&self.models.catalog, Some(Ok(catalog)) if catalog.providers.iter().any(|p| model_routing::is_seat(&p.slug)))
        {
            // Refresh the preview without blocking first paint.
            // Admission always reads again for subscription Auto.
            self.read_fork_quotas(cx);
        }
    }

    pub(super) fn warm_model_catalog(&mut self, cx: &mut Context<Self>) {
        self.request_model_catalog(false, cx);
    }

    fn request_model_catalog(&mut self, force: bool, cx: &mut Context<Self>) {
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
                refresh: force.then_some(true),
                if_none_match: if force { None } else { if_none_match },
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
                for tile in &mut self.tabs {
                    if tile.subscription_open
                        && tile.draft_model.as_ref().is_none_or(|c| {
                            model_routing::eligible_seats(&catalog, &c.model).len() < 2
                        })
                    {
                        tile.subscription_open = false;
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
        self.models.quota_failed = !self.call(Operation::ReadForkQuotas, ReadForkQuotas {}, cx);
    }

    pub(super) fn model_choice_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|owner| {
            owner.session_create.allows("model") && owner.session_create.allows("provider")
        })
    }

    pub fn model_pill(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let enabled = self.boot == Boot::Ready;
        let (model, provider) = tile.composer_route();
        let routed = tile.session.as_ref().filter(|session| {
            tile.model_rollback.is_none() && session.info.auto_routed == Some(true)
        });
        let auto = model.is_none() || routed.is_some();
        let label = model.map(model_label).unwrap_or_else(|| "Auto".into());
        let enhancing = self.enhance_flag().is_some();
        let mut hint = if model.is_none() {
            model_routing::AUTO_MODEL_HINT.to_owned()
        } else {
            format!("Models · {label}")
        };
        if let Some(session) = routed.filter(|_| model.is_some()) {
            hint = match session
                .info
                .route_reason
                .as_deref()
                .filter(|reason| !reason.trim().is_empty())
            {
                Some(reason) => format!("Auto chose {label} · {reason}"),
                None => format!("Auto chose {label}"),
            };
        }
        if let Some(provider) = provider.filter(|provider| !provider.is_empty()) {
            hint.push_str(" · ");
            hint.push_str(provider);
        }
        if enhancing && !auto {
            hint.push_str(" · Prompts enhanced");
        }

        let key = tile.key;
        button(("model-pill", key), "", palette)
            .relative()
            .h(px(32.))
            .max_w(px(200.))
            // Room for "Auto" beside the enhancement and Auto marks.
            .min_w(px(68.
                + if enhancing { 16. } else { 0. }
                + if auto { 15. } else { 0. }))
            .px(px(8.))
            .gap(px(4.))
            .text_size(crate::theme::scaled(12.))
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
            .when(auto, |pill| {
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
                    app.model_picker_opened(window, cx);
                }))
            })
    }

    fn model_query(&self, cx: &App) -> String {
        self.models.input.read(cx).text.trim().to_lowercase()
    }

    fn visible_models(&self, cx: &App) -> Vec<ModelRow> {
        let Some(Ok(catalog)) = &self.models.catalog else {
            return Vec::new();
        };
        model_routing::model_rows(catalog, &self.model_query(cx), &self.models.favorites)
    }

    /// Include Auto for an empty query and when searching for it.
    fn model_targets(&self, cx: &App) -> Vec<Option<ModelRow>> {
        let query = self.model_query(cx);
        let auto = "auto".starts_with(&query) && matches!(self.models.catalog, Some(Ok(_)));
        auto.then_some(None)
            .into_iter()
            .chain(self.visible_models(cx).into_iter().map(Some))
            .collect()
    }

    fn model_index(&self, query: &str, count: usize) -> usize {
        if self.models.cursor.0 == query {
            self.models.cursor.1.min(count.saturating_sub(1))
        } else {
            0
        }
    }

    /// Up/Down in a list search field: the palette or the model picker.
    pub(crate) fn step_list(&mut self, delta: isize, cx: &mut Context<Self>) {
        match self.current_overlay() {
            Some(Overlay::Palette) => self.move_palette(delta, cx),
            Some(Overlay::ModelPicker) => {
                let query = self.model_query(cx);
                let count = self.model_targets(cx).len();
                if count == 0 {
                    return;
                }
                let next = crate::ui::step_cursor(self.model_index(&query, count), delta, count);
                self.models.cursor = (query, next);
                self.models.reveal.set(true);
                cx.notify();
            }
            _ => {}
        }
    }

    /// The concrete choice for a picked row. A shared Claude row keeps the
    /// tile's pinned seat when it can, else asks subscription Auto for one.
    fn row_choice(&self, row: &ModelRow) -> ModelChoice {
        let tile = self.tile();
        let current = tile
            .draft_model
            .as_ref()
            .map(|choice| choice.provider.as_str())
            .filter(|provider| row.providers.iter().any(|p| p == provider));
        let provider = if row.providers.len() > 1 {
            match current {
                Some(seat) if tile.subscription_pinned => seat.to_owned(),
                _ => model_routing::pick_seat(&row.providers, &self.models.quotas, current)
                    .unwrap_or_else(|| row.providers[0].clone()),
            }
        } else {
            row.providers[0].clone()
        };
        ModelChoice {
            model: row.model.clone(),
            provider,
        }
    }

    pub(crate) fn toggle_favorite(&mut self, key: String, cx: &mut Context<Self>) {
        model_routing::toggle_favorite(&mut self.models.favorites, key.clone());
        if let Some(index) = self
            .model_targets(cx)
            .iter()
            .position(|row| row.as_ref().is_some_and(|r| r.favorite_key() == key))
        {
            self.models.cursor = (self.model_query(cx), index);
            self.models.reveal.set(true);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn model_change_unavailable(&self, tile: &Tile) -> Option<&'static str> {
        if self.boot != Boot::Ready {
            Some("Models can be changed when connected")
        } else if tile.running {
            Some("Models can be changed after this turn")
        } else if tile.editing_effort {
            Some("Saving chat settings…")
        } else if tile.model_confirm.is_some() {
            Some("Finish confirming the model change")
        } else if tile.create_pending
            || tile.routing
            || tile.refreshing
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

    /// Applies a model (and whether its subscription is pinned) to the active
    /// chat: written through the session when one exists, else kept for create.
    pub(super) fn apply_model(
        &mut self,
        model: Option<ModelChoice>,
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.model_change_unavailable(self.tile()).is_some() {
            return false;
        }
        let unchanged = self.tile().draft_model == model
            && self.tile().session.as_ref().is_none_or(|session| {
                model.as_ref().is_none_or(|c| {
                    model_routing::seat_matches(
                        c,
                        session.info.model.as_deref(),
                        session.info.provider.as_deref(),
                    )
                })
            });
        if let Some(snapshot) = &self.tile().session {
            if snapshot.revision.is_none() {
                return false;
            }
            if !unchanged && !self.send_model(model, None, cx) {
                return false;
            }
        } else if self.model_choice_supported() {
            if let Some(tile) = self.tile_mut(self.active) {
                tile.draft_model = model;
            }
        } else {
            return false;
        }
        if let Some(tile) = self.tile_mut(self.active) {
            tile.subscription_pinned = pinned;
        }
        if self.tile().model_rollback.is_none()
            && let Some(id) = self.tile().stored.clone()
        {
            if pinned {
                self.models.pins.insert(id);
            } else {
                self.models.pins.remove(&id);
            }
        }
        if self.tile().session.is_none()
            && let Some(level) = self.tile().draft_effort
            && !self.supported_efforts(self.tile()).contains(&level)
        {
            self.tile_mut(self.active).unwrap().draft_effort = None;
        }
        self.schedule_save(cx);
        true
    }

    fn choose_model(
        &mut self,
        model: Option<ModelChoice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A pin survives a model change only while the pinned seat offers the new model.
        let pinned = self.tile().subscription_pinned
            && model.as_ref().is_some_and(|next| {
                self.tile()
                    .draft_model
                    .as_ref()
                    .is_some_and(|now| now.provider == next.provider)
            });
        if !self.apply_model(model, pinned, cx) {
            return;
        }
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
        self.send_model_for(self.active, model, confirm, cx)
    }

    /// Writes one tile's model pick through the existing fenced session switch.
    pub(super) fn send_model_for(
        &mut self,
        key: u64,
        model: Option<ModelChoice>,
        confirm: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.tile_ref(key) else {
            return false;
        };
        let Some(snapshot) = &tile.session else {
            return false;
        };
        let Some(revision) = snapshot.revision else {
            return false;
        };
        {
            let session = snapshot.session_id.clone();
            let previous = tile.draft_model.clone();
            let optimistic = model.clone();
            // The gateway commits the effort and provider under one revision.
            let reasoning = model.as_ref().and_then(|next| {
                let old = tile.draft_model.as_ref()?;
                if !model_routing::is_seat(&next.provider)
                    || !model_routing::is_seat(&old.provider)
                    || old.model != next.model
                {
                    return None;
                }
                let current = tile.session.as_ref()?.info.reasoning_effort.as_ref()?;
                let level = serde_json::from_value(serde_json::json!(current)).ok()?;
                let catalog = self.models.catalog.as_ref()?.as_ref().ok()?;
                model_routing::reasoning_efforts(catalog, &next.model, Some(&next.provider))?
                    .contains(&level)
                    .then_some(level)
            });
            let change = ModelChange {
                reasoning,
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
                tile.model_rollback = Some((previous, tile.subscription_pinned));
                tile.draft_model = optimistic;
                return true;
            }
        }
        false
    }

    pub(super) fn model_written(
        &mut self,
        key: u64,
        session: &str,
        choice: Option<ModelChoice>,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        // Seat names for a possible "Switched to …" line, read before the tile borrow.
        let seat_catalog = choice
            .as_ref()
            .filter(|c| model_routing::is_seat(&c.provider))
            .and_then(|_| self.models.catalog.as_ref()?.as_ref().ok().cloned());
        let Some(tile) = self.tile_mut(key).filter(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|snapshot| snapshot.session_id == session)
        }) else {
            return;
        };
        tile.editing_effort = false;
        let previous = tile.model_rollback.take();
        let draft = tile.model_confirm.take().and_then(|ask| match ask.phase {
            ModelConfirmPhase::Switching(draft) => Some(draft),
            _ => None,
        });
        let result = reply.decode::<SetModel>();
        let applied_now = !matches!(&result, Ok(ModelReply::Applied(receipt))
            if receipt.status.as_deref() == Some("deferred"));
        let saved = match &result {
            Ok(ModelReply::Applied(receipt)) => {
                receipt.session_id == session
                    && receipt.execution_generation >= tile.generation
                    && tile
                        .session
                        .as_ref()
                        .and_then(|snapshot| snapshot.revision)
                        .is_none_or(|revision| receipt.revision >= revision)
                    && choice.as_ref().is_none_or(|c| {
                        model_routing::seat_matches(
                            c,
                            Some(&receipt.model),
                            receipt.provider.as_deref(),
                        ) || model_routing::seat_moved(
                            c,
                            Some(&receipt.model),
                            receipt.provider.as_deref(),
                        )
                        .is_some()
                    })
            }
            _ => false,
        };
        let pinned = tile.subscription_pinned;
        if !saved && let Some((previous, pin)) = &previous {
            tile.subscription_pinned = *pin;
            tile.draft_model = previous.clone();
        }
        match result {
            Ok(ModelReply::Confirm(ask)) => {
                // The guard wrote nothing: ask, and only the returned token applies the target.
                let can_compact = ask.offers_compaction();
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
                    pinned,
                    can_compact,
                    phase: ModelConfirmPhase::Ready,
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
            Ok(ModelReply::Applied(receipt)) if saved => {
                tile.generation = receipt.execution_generation;
                // The gateway moved a seat that cannot run the model: adopt its seat, say so once.
                let moved = choice.as_ref().and_then(|c| {
                    model_routing::seat_moved(c, Some(&receipt.model), receipt.provider.as_deref())
                });
                let choice = choice.map(|mut c| {
                    if let Some(seat) = &moved {
                        c.provider = seat.clone();
                    }
                    c
                });
                let note = moved.as_ref().map(|seat| {
                    model_routing::seat_move_note(seat_catalog.as_ref(), seat, &receipt.model)
                });
                let choice = choice.or_else(|| {
                    Some(ModelChoice {
                        provider: receipt.provider.clone().unwrap_or_default(),
                        model: receipt.model.clone(),
                    })
                });
                tile.draft_model = choice.clone();
                let stored = tile.stored.clone();
                if let Some(snapshot) = &mut tile.session {
                    snapshot.info.model = Some(receipt.model);
                    snapshot.info.provider = choice.as_ref().map(|c| c.provider.clone());
                    // Only the gateway can say Auto actually routed this session.
                    snapshot.info.auto_routed = None;
                    snapshot.info.route_reason = None;
                    snapshot.revision = Some(receipt.revision);
                    snapshot.execution_generation = receipt.execution_generation;
                }
                tile.quiet_notice = note.clone();
                tile.notice = note;
                if let Some(stored) = stored {
                    if pinned {
                        self.models.pins.insert(stored.clone());
                    } else {
                        self.models.pins.remove(&stored);
                    }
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
        if saved {
            self.read_media_modes(key, cx);
        }
        self.settle_composer_settings(key, saved, cx);
        if saved && let Some(draft) = draft {
            if applied_now {
                self.send_confirmed_draft(key, draft, cx);
            } else if let Some(tile) = self.tile_mut(key) {
                tile.notice =
                    Some("Model change deferred. Your draft is still in the composer.".into());
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub(crate) fn choose_highlighted_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.models.input.read(cx).is_composing() {
            return;
        }
        let rows = self.model_targets(cx);
        if let Some(row) = rows.get(self.model_index(&self.model_query(cx), rows.len())) {
            self.choose_model(row.as_ref().map(|r| self.row_choice(r)), window, cx);
        }
    }

    pub(crate) fn star_highlighted_model(&mut self, cx: &mut Context<Self>) {
        let rows = self.model_targets(cx);
        if let Some(Some(row)) = rows.get(self.model_index(&self.model_query(cx), rows.len())) {
            self.toggle_favorite(row.favorite_key(), cx);
        }
    }

    pub fn model_picker_contents(
        &self,
        palette: Palette,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Div {
        crate::ui::tint_editor(&self.models.input, palette, cx);
        let rows = self.model_targets(cx);
        let query = self.model_query(cx);
        let selected = self.model_index(&query, rows.len());
        // Section headings before each row: "Favorites" once, then a provider
        // family heading whenever the (favorite, group) block changes.
        let mut headings: Vec<Vec<(SharedString, bool)>> = Vec::with_capacity(rows.len());
        let mut block: Option<(bool, String)> = None;
        for item in &rows {
            let mut here = Vec::new();
            if let Some(r) = item {
                let key = (r.favorite, r.group.clone());
                if block.as_ref() != Some(&key) {
                    if r.favorite && block.as_ref().is_none_or(|(fav, _)| !fav) {
                        here.push(("Favorites".into(), true));
                    }
                    here.push((r.group.clone().into(), !r.favorite));
                    block = Some(key);
                }
            }
            headings.push(here);
        }
        if self.models.reveal.replace(false) && !rows.is_empty() {
            let before: usize = headings[..=selected].iter().map(Vec::len).sum();
            self.models.scroll.scroll_to_item(selected + before);
        }
        let (model, provider) = self.tile().composer_route();
        let unavailable = self.model_change_unavailable(self.tile());
        let allowed = unavailable.is_none()
            && (self.tile().session.is_some() || self.model_choice_supported());
        let status = match &self.models.catalog {
            None => Some("Loading models…"),
            Some(Err(e)) => Some(e.as_str()),
            _ if rows.is_empty() => Some("No models found"),
            _ => unavailable,
        };
        let input = self.models.input.clone();
        let live = self.tile().session.is_some();
        let items = rows
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                let label = item.as_ref().map_or_else(
                    || if live { "Profile default" } else { "Auto" }.into(),
                    |r| r.label.clone(),
                );
                let chosen = item.as_ref().map_or(model.is_none(), |r| {
                    model == Some(r.model.as_str())
                        && r.providers.iter().any(|p| Some(p.as_str()) == provider)
                });
                let star = item.as_ref().map(|r| (r.favorite_key(), r.favorite));
                let hint = item.as_ref().map_or_else(
                    || {
                        if live {
                            "Reset this chat to the profile default."
                        } else {
                            model_routing::AUTO_MODEL_HINT
                        }
                        .to_owned()
                    },
                    |r| r.model.clone(),
                );
                let input = input.clone();
                let row = crate::ui::list_row(("model-choice", i), selected == i, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("model-option-{label}"),
                        None,
                    ))
                    .when(selected == i, |r| {
                        r.children(probe::region(&self.probe, "model-selected", None))
                    })
                    .when(item.is_none(), |r| {
                        r.child(crate::icons::icon("wand", palette.muted, 14.))
                    })
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(div().flex_none().size(px(14.)).when(chosen, |d| {
                        d.child(crate::icons::icon("check", palette.brand_ink, 14.))
                    }))
                    .when_some(star, |r, (key, on)| {
                        r.child(
                            button(("star", i), "", palette)
                                .size(px(28.))
                                .px_0()
                                .justify_center()
                                .relative()
                                .children(probe::region(&self.probe, format!("star-{i}"), None))
                                .tooltip(crate::shell_widgets::tooltip_with(
                                    if on { "Remove favorite" } else { "Favorite" },
                                    Some("Ctrl Shift F"),
                                    palette,
                                ))
                                .child(crate::icons::icon(
                                    "star",
                                    if on {
                                        palette.brand_ink
                                    } else {
                                        palette.muted.opacity(if i == selected { 1. } else { 0.58 })
                                    },
                                    15.,
                                ))
                                .on_click(cx.listener(move |app, _, w, cx| {
                                    cx.stop_propagation();
                                    app.toggle_favorite(key.clone(), cx);
                                    input.read(cx).focus.focus(w);
                                })),
                        )
                    })
                    .tooltip(crate::shell_widgets::tooltip(hint, palette))
                    .when(!allowed, |r| r.cursor_default().opacity(0.65))
                    .when(allowed, |r| {
                        r.on_click(cx.listener(move |app, _, w, cx| {
                            app.choose_model(item.as_ref().map(|r| app.row_choice(r)), w, cx);
                        }))
                    });
                let titles = std::mem::take(&mut headings[i]);
                titles
                    .into_iter()
                    .map(|(title, top)| {
                        div()
                            .flex_none()
                            .px(px(10.))
                            .pt(px(if top && i > 0 { 10. } else { 4. }))
                            .pb(px(2.))
                            .text_size(crate::theme::scaled(11.))
                            .font_weight(if top {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(palette.muted.opacity(if top { 1. } else { 0.8 }))
                            .when(!top, |d| d.pl(px(14.)))
                            .children(probe::region(
                                &self.probe,
                                if top {
                                    format!("model-section-{title}")
                                } else {
                                    format!("model-section-Favorites/{title}")
                                },
                                None,
                            ))
                            .child(title)
                            .into_any_element()
                    })
                    .chain(std::iter::once(row.into_any_element()))
                    .collect::<Vec<_>>()
            })
            .flatten()
            .collect::<Vec<_>>();
        column()
            .min_h_0()
            .when(self.pantheon_supported(), |menu| {
                menu.child(
                    div().flex_none().px(px(6.)).pt(px(4.)).child(
                        crate::shell_widgets::switch(
                            "enhance-prompts",
                            "Enhance Prompt",
                            self.ui_settings.enhance_prompts,
                            palette,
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
            .child(crate::ui::search_strip(self.models.input.clone(), palette))
            .when_some(status, |m, s| {
                m.child(muted(s.to_owned(), palette).px(px(16.)).py(px(4.)))
            })
            .child(
                column()
                    .id("model-results")
                    .relative()
                    .min_h_0()
                    .overflow_y_scroll()
                    .max_h((height - px(176.)).clamp(px(36.), px(224.)))
                    .px(px(6.))
                    .py(px(4.))
                    .children(items)
                    .scrollbar_on(&self.models.scroll, palette),
            )
            .when_some(self.models.refresh_error.clone(), |m, e| {
                m.child(muted(e, palette).px(px(12.)))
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
                .flex_none()
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.muted)
                .px(px(16.))
                .on_click(cx.listener(|app, _, _, cx| app.request_model_catalog(true, cx))),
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
                    .tooltip(crate::shell_widgets::tooltip(
                        SharedString::from(format!("{}: {}", quota.label, quota.describe())),
                        palette,
                    ))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .child(quota.label.clone()),
                    )
                    .child(muted(quota.remaining(), palette).text_size(crate::theme::scaled(12.)))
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
