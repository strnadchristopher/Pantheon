//! Feature-owned native contribution surfaces and their GPUI controls.
use super::{Operation, Overlay, Workspace};
use crate::{
    editor::Editor,
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    markdown::MdBlock,
    native_inventory_sync::{Failure, InventorySync},
    native_plugins::{self as plugins, *},
    sidebar_motion::Motion,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Full width of the native plugin dock; it slides between 0 and this.
const NATIVE_PANE_WIDTH: f32 = 330.;

#[derive(Default)]
pub(crate) struct Native {
    pub host: Host,
    pub selected: Option<ViewKey>,
    pub pane: Option<ViewKey>,
    pane_motion: Option<Motion>,
    pane_shown: f32,
    painted_pane: Option<ViewKey>,
    closed_docks: BTreeSet<String>,
    pub(super) editors: BTreeMap<(ViewKey, String), Entity<Editor>>,
    editor_models: BTreeMap<(ViewKey, String), String>,
    editor_sync: BTreeMap<(ViewKey, String), String>,
    pub(super) controls: BTreeMap<(ViewKey, String), FocusHandle>,
    saving: BTreeSet<ViewKey>,
    dirty: BTreeSet<ViewKey>,
    polled: BTreeMap<ViewKey, std::time::Instant>,
    /// Each inline directive's occurrence count at the last transcript scan.
    directives: BTreeMap<ViewKey, usize>,
    pub(super) inventory: InventorySync,
}
pub(super) struct Pending {
    pub key: ViewKey,
    pub scope: plugins::Scope,
    pub slot: String,
    pub request: Request,
    pub revision: u64,
}
impl Workspace {
    pub(super) fn bind_native(&mut self, cx: &mut Context<Self>) {
        let (Some(identity), Some(source)) = (&self.identity, self.prompt_scope()) else {
            return;
        };
        let scope = plugins::Scope {
            connection: identity.instance_id.clone(),
            profile: identity.profile_id.clone(),
            epoch: self.connection,
        };
        let kept = self.native.host.bind(scope, source);
        let native = std::mem::take(&mut self.native);
        self.native = if kept {
            // The same gateway again: open surfaces stay as they are, and each is read anew.
            Native {
                saving: BTreeSet::new(),
                dirty: BTreeSet::new(),
                polled: BTreeMap::new(),
                directives: BTreeMap::new(),
                inventory: InventorySync::default(),
                ..native
            }
        } else {
            Native {
                host: native.host,
                ..Native::default()
            }
        };
        self.load_native_storage();
        self.refresh_native_inventory(cx);
        self.poll_native(self.connection, cx);
    }
    /// Background or first-load fetch; a no-op while one is outstanding or not yet due.
    fn refresh_native_inventory(&mut self, cx: &mut Context<Self>) {
        if self.native.inventory.begin(std::time::Instant::now())
            && !self.call(Operation::NativeInventory, ReadInventory::default(), cx)
        {
            let _ = self.native.inventory.failed(std::time::Instant::now());
        }
    }
    /// Explicit reload after a toggle or install: at once, or straight after the outstanding reply.
    pub(super) fn reload_native_inventory(&mut self, cx: &mut Context<Self>) {
        if self.native.inventory.reload(std::time::Instant::now())
            && !self.call(Operation::NativeInventory, ReadInventory::default(), cx)
        {
            let _ = self.native.inventory.failed(std::time::Instant::now());
        }
    }
    fn poll_native(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let _ = app.update(cx, |app, cx| {
                if app.connection != generation || app.native.host.scope().is_none() {
                    return;
                }
                app.refresh_native_inventory(cx);
                let now = std::time::Instant::now();
                let keys: Vec<_> = app.native.host.views.keys().cloned().collect();
                for key in keys {
                    let Some(plugin) = app.native.host.plugin(&key.plugin) else {
                        continue;
                    };
                    let directive = plugin
                        .contributions()
                        .iter()
                        .any(|c| c.area == Area::Directive && c.id == key.surface)
                        && key.session == app.tile().stored;
                    let status = app.status_open
                        && plugin
                            .contributions()
                            .iter()
                            .any(|c| c.area == Area::Status && c.id == key.surface);
                    let selected = app.current_overlay() == Some(Overlay::NativePlugin)
                        && app.native.selected.as_ref() == Some(&key);
                    if !directive && !status && !selected && app.native.pane.as_ref() != Some(&key)
                    {
                        continue;
                    }
                    if !app.native.polled.contains_key(&key) {
                        // Kept through a reconnect and not read since.
                        app.reload_native_key(&key, cx);
                        continue;
                    }
                    let surface = &app.native.host.views[&key];
                    let Some(interval) = plugin.poll_interval(&surface.view) else {
                        continue;
                    };
                    if !app.native.host.poll_due(
                        &key,
                        app.native.polled.get(&key).copied(),
                        now,
                        interval,
                    ) {
                        continue;
                    }
                    app.native.polled.insert(key.clone(), now);
                    if let Ok(rpc) = app.native.host.handle(&key.plugin) {
                        if let Ok(effects) = plugin.poll(&surface.view, &rpc) {
                            for effect in effects {
                                if let Effect::Request { slot, request } = effect {
                                    app.native_request(&key, slot, request, true, cx);
                                }
                            }
                        }
                    }
                }
                app.poll_native(generation, cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn open_quota_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = ViewKey::new("quota", "status", "", None);
        if self.native.host.plugin("quota").is_some() {
            self.native_action(
                &key,
                &plugins::Action::new("open-pane", Value::Null),
                window,
                cx,
            );
        }
    }
    pub(crate) fn native_status(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let groups: Vec<_> = self
            .native
            .host
            .contributions(Area::Status)
            .into_iter()
            .filter_map(|(id, contribution)| {
                let key = ViewKey::new(id, contribution.id, "", None);
                if !self.native.host.views.contains_key(&key) {
                    return None;
                }
                let chips: Vec<_> = self
                    .native
                    .host
                    .render(&key)
                    .children
                    .into_iter()
                    .filter_map(|node| self.native_status_chip(&key, node, palette, cx))
                    .collect();
                Some(
                    row()
                        .relative()
                        .flex_none()
                        .gap(px(6.))
                        .children(probe::region(
                            &self.probe,
                            format!("native-status/{id}"),
                            None,
                        ))
                        .children(chips),
                )
            })
            .collect();
        (!groups.is_empty()).then(|| {
            row()
                .flex_none()
                .gap(px(6.))
                .children(groups)
                .into_any_element()
        })
    }
    fn native_status_chip(
        &self,
        key: &ViewKey,
        node: Node,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let chip = div()
            .id(SharedString::from(format!(
                "native-status/{}/{}",
                key.plugin, node.key
            )))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(px(20.))
            .max_w(px(240.))
            .px(px(6.))
            .rounded(px(6.))
            .bg(palette.chip())
            .font_family("JetBrains Mono")
            .text_size(crate::theme::scaled(12.))
            .truncate()
            .children(probe::region(
                &self.probe,
                format!("plugin-control/{}", node.key),
                None,
            ));
        // An unreadable reply stays visible and opens the pane, which carries
        // the full error and the explicit Retry; no value is invented here.
        let action = match node.kind {
            Kind::Button => node.action.clone(),
            Kind::Error if key.plugin == "quota" => {
                Some(plugins::Action::new("open-pane", Value::Null))
            }
            Kind::Error => {
                let surface = self
                    .native
                    .host
                    .plugin(&key.plugin)?
                    .contributions()
                    .iter()
                    .find(|c| c.area == Area::Pane)
                    .map(|c| c.id)
                    .unwrap_or(&key.surface);
                Some(plugins::Action::new("host-open-surface", json!(surface)))
            }
            Kind::Muted => None,
            Kind::Column
            | Kind::Row
            | Kind::Heading
            | Kind::Text
            | Kind::Json
            | Kind::Callout
            | Kind::Divider
            | Kind::Metric
            | Kind::Check(_)
            | Kind::Swatch { .. }
            | Kind::Input { .. }
            | Kind::Image { .. }
            | Kind::Progress { .. }
            | Kind::Chart { .. }
            | Kind::TableRow
            | Kind::Cell
            | Kind::Title
            | Kind::Label
            | Kind::Group
            | Kind::Card
            | Kind::TableHead
            | Kind::Num
            | Kind::Ghost
            | Kind::Badge { .. }
            | Kind::Note { .. }
            | Kind::Stat { .. }
            | Kind::Item { .. }
            | Kind::Meter { .. }
            | Kind::Streak { .. }
            | Kind::Week { .. }
            | Kind::Heat { .. }
            | Kind::Weather { .. }
            | Kind::Readout { .. }
            | Kind::Tile { .. }
            | Kind::Chips
            | Kind::Scene(_)
            | Kind::Mock(_)
            | Kind::Table { .. }
            | Kind::Tab(_)
            | Kind::Primary
            | Kind::Control { .. } => return None,
        };
        let text = if node.kind == Kind::Error {
            format!(
                "{} unavailable",
                self.native
                    .host
                    .plugin(&key.plugin)
                    .map(|p| p.name())
                    .unwrap_or("Plugin")
            )
        } else {
            node.text.clone()
        };
        let chip = chip
            .gap(px(6.))
            .text_color(match node.kind {
                Kind::Error => palette.brand_ink,
                Kind::Muted => palette.muted,
                _ => palette.ink,
            })
            .children(
                node.icon
                    .as_deref()
                    .and_then(crate::icons::canonical)
                    .map(|name| crate::icons::icon(name, palette.muted, 12.)),
            )
            .when_some(node.tooltip.clone(), |chip, tip| {
                chip.tooltip(crate::shell_widgets::tooltip(tip, palette))
            })
            .child(text);
        let Some(action) = action else {
            return Some(chip.into_any_element());
        };
        let focus = self
            .native
            .controls
            .get(&(key.clone(), node.key.clone()))
            .cloned();
        let owner = key.clone();
        Some(
            chip.tab_index(0)
                .cursor_pointer()
                .hover(move |chip| chip.bg(palette.hover))
                .when_some(focus.clone(), |chip, focus| chip.track_focus(&focus))
                .on_click(cx.listener(move |app, _, window, cx| {
                    if let Some(focus) = &focus {
                        focus.focus(window);
                    }
                    app.native_action(&owner, &action, window, cx);
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }
    pub(super) fn native_inventory(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        match reply.decode::<ReadInventory>() {
            Ok(i) => {
                self.native.inventory.succeeded(now);
                self.native.host.inventory(i);
            }
            // A slow or busy gateway is not a reason to drop the plugins already on screen.
            Err(e) => match self.native.inventory.failed(now) {
                Failure::KeepLastGood => {
                    eprintln!("Native plugin inventory refresh failed; keeping the last one: {e}");
                    return;
                }
                Failure::Retry => {
                    eprintln!("Native plugin inventory load failed; retrying: {e}");
                    return;
                }
                Failure::Surface => {
                    self.native.host.inventory(Inventory::default());
                    self.banner = Some(format!("Native plugins: {e}"));
                }
            },
        }
        let selected_stale = self
            .native
            .selected
            .as_ref()
            .is_some_and(|k| self.native.host.plugin(&k.plugin).is_none());
        let pane_stale = self
            .native
            .pane
            .as_ref()
            .is_some_and(|k| self.native.host.plugin(&k.plugin).is_none());
        if selected_stale {
            self.native.selected = None;
            if self.current_overlay() == Some(Overlay::NativePlugin) {
                self.transition_overlay(
                    hermes_desktop_gpui::workspace_lifecycle::OverlayAction::DismissOverlay,
                );
                self.focus_on_landing = true;
            }
        }
        if pane_stale {
            self.native.pane = None;
        }
        self.native
            .editors
            .retain(|(k, _), _| self.native.host.plugin(&k.plugin).is_some());
        self.native
            .editor_models
            .retain(|(k, _), _| self.native.host.plugin(&k.plugin).is_some());
        self.native
            .editor_sync
            .retain(|(k, _), _| self.native.host.plugin(&k.plugin).is_some());
        self.native
            .controls
            .retain(|(k, _), _| self.native.host.plugin(&k.plugin).is_some());
        for (id, c) in self.native.host.contributions(Area::Status) {
            let key = ViewKey::new(id, c.id, "", None);
            if !self.native.host.views.contains_key(&key) {
                self.open_native_key(key, cx);
            }
        }
        self.sync_native_docks(cx);
        self.scan_native(cx);
    }
    fn sync_native_docks(&mut self, cx: &mut Context<Self>) {
        let docks: Vec<_> = self
            .native
            .host
            .contributions(Area::Pane)
            .into_iter()
            .filter_map(|(id, c)| c.dock.map(|d| (id, c.id, d)))
            .collect();
        for (id, surface, dock) in docks {
            let enabled = self
                .native
                .host
                .storage
                .get(id)
                .and_then(|v| v.get(dock.preference))
                .and_then(Value::as_bool)
                .unwrap_or(dock.default);
            if !enabled {
                if self
                    .native
                    .pane
                    .as_ref()
                    .is_some_and(|k| k.plugin == id && k.surface == surface)
                {
                    self.native.pane = None;
                }
            } else if self.native.pane.is_none() && !self.native.closed_docks.contains(id) {
                let key = ViewKey::new(id, surface, "", None);
                if !self.native.host.views.contains_key(&key) {
                    self.open_native_key(key.clone(), cx);
                }
                self.native.pane = Some(key);
            }
        }
    }
    pub(super) fn scan_native(&mut self, cx: &mut Context<Self>) {
        if self.native.host.scope().is_none() {
            return;
        }
        let mut now = BTreeMap::<ViewKey, usize>::new();
        for tile in &self.tabs {
            for (ix, message) in tile.messages.iter().enumerate() {
                if message.role != "assistant" || !message.text_str().contains("::") {
                    continue;
                }
                for block in tile.parsed_blocks(ix).iter() {
                    if let MdBlock::NativeDirective { name, resource, .. } = block
                        && let Some(key) =
                            self.native_directive_key(name, resource, tile.stored.clone())
                    {
                        *now.entry(key).or_default() += 1;
                    }
                }
            }
            // A streaming reply's finished lines: a pasted tag refetches before the reply settles.
            // The partial last line is skipped so a half-typed address never opens a view.
            let settled = &tile.stream[..tile.stream.rfind('\n').map_or(0, |end| end + 1)];
            if settled.contains("::") {
                for block in crate::markdown::parse_assistant(settled) {
                    if let MdBlock::NativeDirective { name, resource, .. } = block
                        && let Some(key) =
                            self.native_directive_key(&name, &resource, tile.stored.clone())
                    {
                        *now.entry(key).or_default() += 1;
                    }
                }
            }
        }
        let views = &self.native.host.views;
        let (open, refetch) =
            plugins::directive_scan(&self.native.directives, &now, |k| views.contains_key(k));
        self.native.directives = now;
        for key in open {
            self.open_native_key(key, cx);
        }
        for key in refetch {
            self.reload_native_key(&key, cx);
        }
        self.prepare_native_inputs(cx);
    }
    /// Fetch an open view again, as a first open would: a later reply pasted its address.
    fn reload_native_key(&mut self, key: &ViewKey, cx: &mut Context<Self>) {
        let (Some(p), Ok(rpc), Some(surface)) = (
            self.native.host.plugin(&key.plugin),
            self.native.host.handle(&key.plugin),
            self.native.host.views.get(key),
        ) else {
            return;
        };
        if let Ok(effects) = p.load(&surface.view, &rpc) {
            self.native
                .polled
                .insert(key.clone(), std::time::Instant::now());
            self.native_background_effects(key, effects, cx);
        }
    }
    /// A load nobody asked for on screen (a re-pasted address, the reload after a tick):
    /// its requests are background checks, so the board does not flash "Refreshing…".
    fn native_background_effects(
        &mut self,
        key: &ViewKey,
        effects: Vec<Effect>,
        cx: &mut Context<Self>,
    ) {
        let (requests, rest): (Vec<_>, Vec<_>) = effects
            .into_iter()
            .partition(|effect| matches!(effect, Effect::Request { .. }));
        for effect in requests {
            if let Effect::Request { slot, request } = effect {
                self.native_request(key, slot, request, true, cx);
            }
        }
        if !rest.is_empty() {
            self.native_effects(key, rest, None, cx);
        }
    }
    fn open_native_key(&mut self, key: ViewKey, cx: &mut Context<Self>) {
        self.native
            .polled
            .insert(key.clone(), std::time::Instant::now());
        match self.native.host.open(key.clone()) {
            Ok(effects) => self.native_effects(&key, effects, None, cx),
            Err(e) => self.banner = Some(e),
        }
        self.prepare_native_inputs(cx);
    }
    pub(crate) fn open_native(
        &mut self,
        plugin: &str,
        surface: &str,
        pane: bool,
        recent_resource: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.tile().stored.clone();
        let resource = if recent_resource {
            self.native
                .host
                .views
                .keys()
                .find(|k| k.plugin == plugin && !k.resource.is_empty() && k.session == session)
                .map(|k| k.resource.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let key = ViewKey::new(plugin, surface, &resource, session);
        if !self.native.host.views.contains_key(&key) {
            self.open_native_key(key.clone(), cx);
        } else if self.native.host.is_python(plugin) {
            if let (Some(p), Ok(rpc)) = (
                self.native.host.plugin(plugin),
                self.native.host.handle(plugin),
            ) {
                if let Ok(effects) = p.load(&self.native.host.views[&key].view, &rpc) {
                    self.native_effects(&key, effects, None, cx);
                }
            }
        }
        if !self.native.host.views.contains_key(&key) {
            return;
        }
        if pane {
            self.native.pane = Some(key);
            self.dismiss(window, cx);
        } else {
            self.native.selected = Some(key);
            self.show(Overlay::NativePlugin, window, cx);
        }
        cx.notify();
    }
    fn native_request(
        &mut self,
        key: &ViewKey,
        slot: String,
        request: Request,
        background: bool,
        cx: &mut Context<Self>,
    ) {
        let started = if background {
            self.native.host.start_background(key, &slot, &request)
        } else {
            self.native.host.start(key, &slot, &request)
        };
        let Some(revision) = started else {
            return;
        };
        let pending = Pending {
            key: key.clone(),
            scope: request.scope().clone(),
            slot,
            request: request.clone(),
            revision,
        };
        self.call(Operation::Native(pending), Call(request), cx);
    }
    pub(super) fn finish_native(&mut self, pending: Pending, reply: Reply, cx: &mut Context<Self>) {
        let result = reply
            .decode::<Call>()
            .and_then(|value| pending.request.decode(value));
        let refresh = pending.slot == "refresh" && result.is_ok();
        let saved = pending.slot == "save";
        if result.is_err() {
            // A read can fail long after it was sent; the wait before the next runs from here.
            self.native
                .polled
                .insert(pending.key.clone(), std::time::Instant::now());
        }
        let before = self.native.host.views.get(&pending.key).map(|s| {
            (
                s.view.data["blocks"].clone(),
                s.view.data["version"].clone(),
            )
        });
        self.native.host.finish_revision(
            &pending.key,
            &pending.scope,
            &pending.slot,
            pending.revision,
            result,
        );
        let mut effects = self.native.host.take_effects(&pending.key);
        // An asynchronous Python action still owns the user's explicit link click.
        // Loading/polling cannot open a URL just by returning a render tree.
        if matches!(pending.request.route(), Route::Python { body } if body["operation"] == "act") {
            effects.retain(|effect| {
                if let Effect::External(url) = effect {
                    cx.open_url(url);
                    false
                } else {
                    true
                }
            });
        }
        if !effects.is_empty() {
            self.native_effects(&pending.key, effects, None, cx);
        }
        let after = self.native.host.views.get(&pending.key).map(|s| {
            (
                s.view.data["blocks"].clone(),
                s.view.data["version"].clone(),
            )
        });
        if pending.key.plugin == "hermes-genui" && pending.slot == "data" && before != after {
            // Swapped in place: inputs and controls of blocks still drawn keep their editor,
            // caret and focus; only those of blocks that went away are dropped.
            let drawn: std::collections::BTreeSet<String> = self
                .native
                .host
                .render(&pending.key)
                .walk()
                .map(|n| n.key.clone())
                .collect();
            let gone = |(k, node): &(ViewKey, String)| k == &pending.key && !drawn.contains(node);
            let lost_editor = self.native.editors.keys().any(gone);
            self.native.editors.retain(|k, _| !gone(k));
            self.native.editor_models.retain(|k, _| !gone(k));
            self.native.editor_sync.retain(|k, _| !gone(k));
            self.native.controls.retain(|k, _| !gone(k));
            if lost_editor
                && before.is_some_and(|(blocks, _)| !blocks.is_null())
                && ((self.current_overlay() == Some(Overlay::NativePlugin)
                    && self.native.selected.as_ref() == Some(&pending.key))
                    || (self.current_overlay().is_none()
                        && self.native.pane.as_ref() == Some(&pending.key)))
            {
                self.focus_on_landing = true;
            }
        }
        if saved {
            self.native.saving.remove(&pending.key);
            if self.native.dirty.remove(&pending.key) {
                self.save_native_board(&pending.key, cx);
            }
        }
        if refresh {
            if let Some(p) = self.native.host.plugin(&pending.key.plugin) {
                if let Some(s) = self.native.host.views.get(&pending.key) {
                    if let Ok(rpc) = self.native.host.handle(p.id()) {
                        if let Ok(e) = p.load(&s.view, &rpc) {
                            self.native_background_effects(&pending.key, e, cx);
                        }
                    }
                }
            }
        }
        self.prepare_native_inputs(cx);
    }
    fn prepare_native_inputs(&mut self, cx: &mut Context<Self>) {
        let controls: Vec<_> = self
            .native
            .host
            .views
            .keys()
            .flat_map(|key| {
                self.native
                    .host
                    .render(key)
                    .walk()
                    .filter(|n| n.action.is_some() && number_field(&n.kind).is_none())
                    .map(|n| (key.clone(), n.key.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        for key in controls {
            self.native
                .controls
                .entry(key)
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }

        let inputs: Vec<_> = self
            .native
            .host
            .views
            .keys()
            .flat_map(|key| {
                self.native
                    .host
                    .render(key)
                    .walk()
                    .filter_map(|n| {
                        let (value, multiline) = number_field(&n.kind)?;
                        n.action
                            .as_ref()
                            .map(|a| (key.clone(), n.key.clone(), value, multiline, a.clone()))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        for (key, node, value, multiline, action) in inputs {
            let editor_key = (key.clone(), node);
            let previous = self
                .native
                .editor_models
                .insert(editor_key.clone(), value.clone());
            if let Some(editor) = self.native.editors.get(&editor_key).cloned() {
                let text = editor.read(cx).text.clone();
                if text != value && previous.as_ref() == Some(&text) {
                    self.native
                        .editor_sync
                        .insert(editor_key.clone(), value.clone());
                    editor.update(cx, |e, cx| e.set_text(value, cx));
                }
                continue;
            }
            let editor = cx.new(|cx| {
                let mut e = Editor::new(cx, "", !multiline);
                if multiline && key.plugin == "hermes-genui" && key.surface == "blocks" {
                    e.observation = self.probe.as_ref().map(|probe| {
                        (
                            probe.clone(),
                            format!("board-editor/{}", editor_key.1),
                            "Board input",
                        )
                    });
                }
                e.set_text(value, cx);
                e
            });
            let observed_key = editor_key.clone();
            cx.observe(&editor, move |app, e, cx| {
                let mut action = action.clone();
                let text = e.read(cx).text.clone();
                if app.native.editor_sync.get(&observed_key) == Some(&text) {
                    return;
                }
                app.native.editor_sync.remove(&observed_key);
                if !action.value.is_object() {
                    action.value = json!({});
                }
                action.value["value"] = json!(text);
                match app.native.host.act(&key, &action) {
                    Ok(effects) => app.native_effects(&key, effects, None, cx),
                    Err(e) => {
                        if let Some(s) = app.native.host.views.get_mut(&key) {
                            s.error = Some(e);
                        }
                    }
                }
                cx.notify();
            })
            .detach();
            self.native.editors.insert(editor_key, editor);
        }
    }
    pub(super) fn native_action(
        &mut self,
        key: &ViewKey,
        action: &plugins::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.native.host.act(key, action) {
            Ok(effects) => self.native_effects(key, effects, Some(window), cx),
            Err(e) => {
                if let Some(s) = self.native.host.views.get_mut(key) {
                    s.error = Some(e);
                }
            }
        }
        self.prepare_native_inputs(cx);
        let live: BTreeSet<_> = self
            .native
            .host
            .render(key)
            .walk()
            .map(|n| n.key.clone())
            .collect();
        let removed_focus = self.native.controls.iter().any(|((owner, node), focus)| {
            owner == key && focus.is_focused(window) && !live.contains(node)
        });
        if removed_focus {
            self.overlay_focus.focus(window);
        }
        cx.notify();
    }
    fn native_effects(
        &mut self,
        key: &ViewKey,
        effects: Vec<Effect>,
        mut window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.native.host.plugin(&key.plugin).is_none() {
            return;
        }
        if let Some(surface) = self.native.host.views.get_mut(key) {
            surface.error = None;
        }
        for effect in effects {
            match effect {
                Effect::Request { slot, request } => {
                    // A side effect's own round trip (a tick, an item marked done) is not a reload.
                    let background = slot == "refresh";
                    self.native_request(key, slot, request, background, cx)
                }
                Effect::Local { key: k, value } => self.native.host.local(key, k, value),
                Effect::Save { key: k, value } => {
                    if self
                        .native
                        .host
                        .contributions(Area::Pane)
                        .iter()
                        .any(|(id, c)| {
                            *id == key.plugin && c.dock.is_some_and(|d| d.preference == k)
                        })
                    {
                        self.native.closed_docks.remove(&key.plugin);
                    }
                    self.native.host.saved(key, k, value);
                    if key.plugin == "hermes-genui" {
                        self.save_native_board(key, cx);
                    } else {
                        self.write_native_storage();
                        self.sync_native_docks(cx);
                    }
                }
                Effect::Send { text, force } => {
                    if !self.native_send(key, text, force, window.as_deref_mut(), cx) {
                        return;
                    }
                }
                Effect::Open { surface, resource } => {
                    let next = ViewKey::new(&key.plugin, &surface, &resource, key.session.clone());
                    self.open_native_key(next.clone(), cx);
                    self.native.pane = Some(next);
                }
                Effect::Copy(text) => {
                    if window.is_some() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.native
                            .host
                            .local(key, "delivery".into(), json!("Copied"));
                    }
                }
                Effect::External(url) => {
                    if window.is_some() {
                        cx.open_url(&url);
                    }
                }
            }
        }
    }
    fn native_send(
        &mut self,
        key: &ViewKey,
        text: String,
        force: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let tile_key = key.session.as_ref().and_then(|sid| {
            self.tabs
                .iter()
                .find(|t| t.stored.as_ref() == Some(sid))
                .map(|t| t.key)
        });
        let tile_key = if let Some(k) = tile_key {
            k
        } else if key.session.is_none() {
            self.active
        } else {
            if let Some(s) = self.native.host.views.get_mut(key) {
                s.error = Some("The board's chat is closed. Open it before sending.".into());
            }
            return false;
        };
        let draft = self
            .tabs
            .iter()
            .find(|t| t.key == tile_key)
            .unwrap()
            .draft
            .clone();
        // Same last guard as GenUI composerActions: commands/file expansions are
        // always drafted, long model-authored messages require explicit Send.
        let guarded = text.trim_start().starts_with('/')
            || text.contains("@file:")
            || text.contains("@folder:");
        let can_submit = !guarded
            && (force || text.chars().count() <= 120)
            && self.boot == super::Boot::Ready
            && self
                .tabs
                .iter()
                .find(|t| t.key == tile_key)
                .is_some_and(|t| {
                    !t.running
                        && t.session.is_some()
                        && t.submission.pending().is_none()
                        && t.draft.read(cx).text.is_empty()
                });
        let submitted = can_submit && self.submit_text(tile_key, text.clone(), false, cx);
        if !submitted {
            draft.update(cx, |editor, cx| {
                let next = if editor.text.is_empty() {
                    text
                } else {
                    format!("{}\n\n{text}", editor.text)
                };
                editor.set_text(next, cx);
            });
            if let Some(w) = window {
                draft.read(cx).focus.focus(w);
            }
        }
        if let Some(s) = self.native.host.views.get_mut(key) {
            s.error = None;
            s.view.local.insert(
                "delivery".into(),
                json!(if submitted {
                    "Sent to chat"
                } else {
                    "In the composer: press Send"
                }),
            );
        }
        true
    }
    fn save_native_board(&mut self, key: &ViewKey, cx: &mut Context<Self>) {
        if self.native.saving.contains(key) {
            self.native.dirty.insert(key.clone());
            return;
        }
        let Some(surface) = self.native.host.views.get(key) else {
            return;
        };
        let saved = json!({"state":surface.view.saved});
        let path = if key.surface == "today" {
            "/dashboard/state".into()
        } else {
            format!("/blocks/{}/state", key.resource)
        };
        match self
            .native
            .host
            .handle(&key.plugin)
            .and_then(|rpc| rpc.put::<Value>(&path, saved))
        {
            Ok(r) => {
                self.native.saving.insert(key.clone());
                self.native_request(key, "save".into(), r.erase(), true, cx);
            }
            Err(e) => {
                if let Some(s) = self.native.host.views.get_mut(key) {
                    s.error = Some(format!("Changes could not be saved: {e}"));
                }
            }
        }
    }
    /// Which native plugins are live and whether a `plugins.manage list` is outstanding.
    pub(crate) fn native_inventory_observation(&self) -> Value {
        let enabled: Vec<_> = self
            .native
            .host
            .available()
            .into_iter()
            .map(|p| p.id())
            .filter(|id| self.native.host.plugin(id).is_some())
            .collect();
        json!({
            "loaded": self.native.inventory.loaded(),
            "inFlight": self.native.inventory.in_flight(),
            "enabled": enabled,
        })
    }
    pub(crate) fn native_observation(&self) -> Value {
        json!(self.native.host.views.iter().map(|(k,s)|json!({"plugin":k.plugin,"surface":k.surface,"resource":k.resource,"session":k.session,"loading":s.loading,"error":s.error,"saved":s.view.saved,"local":s.view.local,"nodes":self.native.host.render(k).walk().map(|n|json!({"key":n.key,"text":n.text,"kind":n.kind})).collect::<Vec<_>>()})).collect::<Vec<_>>())
    }
    /// The chat's appearance glyph and its saved color, if the plugin is on.
    fn native_session_glyph(&self, sid: &str) -> Option<(SharedString, Option<Hsla>)> {
        let appearance = self.native.host.plugin("better-session-appearance")?;
        let saved = self.native.host.storage.get("better-session-appearance");
        let color = saved
            .and_then(|s| s.get("colors"))
            .and_then(|m| m[sid].as_str())
            .and_then(|s| s.strip_prefix('#'))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .map(|c| rgb(c).into());
        let row_view = View {
            surface: "session-row".into(),
            session: Some(sid.to_owned()),
            saved: saved.cloned().unwrap_or_default(),
            ..View::default()
        };
        Some((appearance.render(&row_view).icon?.into(), color))
    }

    /// A chat's chosen color tag. Uncolored chats show nothing: a grey glyph
    /// on every row is noise.
    pub(crate) fn native_session_tag(&self, sid: &str) -> Option<AnyElement> {
        let (text, color) = self.native_session_glyph(sid)?;
        Some(
            div()
                .flex_none()
                .text_size(crate::theme::scaled(13.))
                .child(crate::icons::icon(&text, color?, 13.))
                .into_any_element(),
        )
    }

    /// The hover control that opens the chat's appearance settings.
    pub(crate) fn native_session_control(
        &self,
        sid: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (text, color) = self.native_session_glyph(sid)?;
        let sid = sid.to_owned();
        Some(
            button(
                SharedString::from(format!("session-appearance/{sid}")),
                "",
                palette,
            )
            .relative()
            .size(px(24.))
            .flex_none()
            .px(px(0.))
            .rounded(px(6.))
            .justify_center()
            .text_size(crate::theme::scaled(13.))
            .child(crate::icons::icon(
                &text,
                color.unwrap_or(palette.ink.opacity(0.8)),
                13.,
            ))
            .tooltip(crate::shell_widgets::tooltip("Chat appearance", palette))
            .children(probe::region(
                &self.probe,
                format!("session-appearance/{sid}"),
                None,
            ))
            .on_click(cx.listener(move |app, _, w, cx| {
                let key = ViewKey::new(
                    "better-session-appearance",
                    "settings",
                    "",
                    Some(sid.clone()),
                );
                app.open_native_key(key.clone(), cx);
                app.native.selected = Some(key);
                app.show(Overlay::NativePlugin, w, cx);
                cx.stop_propagation();
            }))
            .into_any_element(),
        )
    }
    pub(crate) fn native_nav(
        &self,
        area: Area,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let query = self.palette.input.read(cx).text.to_lowercase();
        self.native
            .host
            .contributions(area)
            .into_iter()
            .filter(|(_, c)| {
                area != Area::Command
                    || query
                        .split_whitespace()
                        .all(|part| c.title.to_lowercase().contains(part))
            })
            .map(|(id, c)| {
                button(
                    SharedString::from(format!("native-nav/{id}/{}", c.id)),
                    c.title,
                    palette,
                )
                .relative()
                .w_full()
                .children(probe::region(
                    &self.probe,
                    format!("native-nav/{id}/{}", c.id),
                    None,
                ))
                .on_click(cx.listener(move |app, _, w, cx| {
                    let target = c.target();
                    app.open_native(
                        id,
                        target.surface,
                        target.pane,
                        target.recent_resource,
                        w,
                        cx,
                    )
                }))
                .into_any_element()
            })
            .collect()
    }
    pub(crate) fn native_page(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(key) = &self.native.selected else {
            return muted("Plugin is disabled or unavailable", palette).into_any_element();
        };
        column()
            .id("native-plugin-page")
            .relative()
            .size_full()
            .bg(palette.panel)
            .children(probe::region(&self.probe, "plugin-page", None))
            .children(probe::region(
                &self.probe,
                format!("native-page/{}/{}", key.plugin, key.surface),
                None,
            ))
            .children(probe::region(&self.probe, "page", None))
            .child(
                row()
                    .justify_between()
                    .p(px(16.))
                    .child(
                        self.native
                            .host
                            .plugin(&key.plugin)
                            .map(|p| p.name())
                            .unwrap_or("Plugin"),
                    )
                    .child(
                        button("native-page-close", "Close", palette)
                            .relative()
                            .track_focus(&self.close_focus)
                            .children(probe::region(
                                &self.probe,
                                "close",
                                Some(probe::Control {
                                    role: "button",
                                    name: "Close".into(),
                                    focus: self.close_focus.clone(),
                                    disabled: false,
                                }),
                            ))
                            .on_click(cx.listener(|app, _, w, cx| app.dismiss(w, cx))),
                    ),
            )
            .child(
                column()
                    .id("native-page-scroll")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .p(px(20.))
                    .relative()
                    .children(probe::region(&self.probe, "pluginContent", None))
                    .child(self.render_native(key, palette, cx))
                    .scrollbar(palette),
            )
            .into_any_element()
    }
    pub(crate) fn advance_native_pane(&mut self, now: std::time::Instant, animate: bool) -> bool {
        let native = &mut self.native;
        let open = native.pane.is_some();
        let can_slide_out = native
            .painted_pane
            .as_ref()
            .is_some_and(|key| native.host.plugin(&key.plugin).is_some());
        let motion = native.pane_motion.get_or_insert_with(|| Motion::new(open));
        if !animate || (!open && !can_slide_out) {
            *motion = Motion::new(open);
        } else if motion.open() != open {
            motion.set(open, now, true);
        }
        native.pane_shown = (NATIVE_PANE_WIDTH * motion.progress(now)).round();
        motion.settle(now);
        if open || !motion.moving(now) {
            native.painted_pane.clone_from(&native.pane);
        }
        motion.moving(now)
    }

    pub(crate) fn native_pane_width(&self) -> f32 {
        self.native.pane_shown
    }
    pub(crate) fn native_pane(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = self.native.painted_pane.as_ref()?;
        let width = self.native_pane_width();
        if width == 0. {
            return None;
        }
        let panel = column()
            .id("native-plugin-pane")
            .absolute()
            .top_0()
            .left_0()
            .w(px(NATIVE_PANE_WIDTH))
            .border_l_1()
            .border_color(palette.line)
            .h_full()
            .bg(palette.panel)
            .children(probe::region(
                &self.probe,
                format!("native-pane/{}/{}", key.plugin, key.surface),
                None,
            ))
            .children(probe::region(&self.probe, "pluginContent", None))
            .child(
                row()
                    .flex_none()
                    .h(px(44.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .justify_between()
                    .border_b_1()
                    .border_color(palette.line.opacity(0.55))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::scaled(13.))
                            .child(
                                self.native
                                    .host
                                    .plugin(&key.plugin)
                                    .map(|p| p.name().to_owned())
                                    .unwrap_or_else(|| "Plugin".to_owned()),
                            ),
                    )
                    .child(
                        button("native-pane-close", "", palette)
                            .size(px(28.))
                            .px_0()
                            .justify_center()
                            .child(crate::icons::icon("close", palette.muted, 14.))
                            .tooltip(crate::shell_widgets::tooltip("Close pane", palette))
                            .relative()
                            .children(probe::region(&self.probe, "native-pane-close", None))
                            .on_click(cx.listener(|app, _, window, cx| {
                                if let Some(key) = app.native.pane.take() {
                                    app.native.closed_docks.insert(key.plugin);
                                }
                                app.tile().draft.read(cx).focus.focus(window);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                column()
                    .id("native-pane-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .child(self.render_native(key, palette, cx))
                    .scrollbar(palette),
            );
        Some(
            div()
                .relative()
                .w(px(width))
                .flex_none()
                .overflow_hidden()
                .children(probe::region(&self.probe, "plugin-workspace", None))
                .child(panel)
                .when(self.native.pane.is_none(), |slot| {
                    slot.child(div().absolute().inset_0().occlude())
                })
                .into_any_element(),
        )
    }
    fn native_directive_key(
        &self,
        name: &str,
        resource: &str,
        session: Option<String>,
    ) -> Option<ViewKey> {
        let (plugin, _) = self
            .native
            .host
            .contributions(Area::Directive)
            .into_iter()
            .find(|(_, contribution)| contribution.id == name)?;
        Some(ViewKey::new(plugin, name, resource, session))
    }

    pub(crate) fn native_directive_replaces_text(&self, name: &str, resource: &str) -> bool {
        self.native_directive_key(name, resource, None).is_some()
            || self.native.host.unavailable_directive(name).is_some()
    }

    pub(crate) fn native_directive(
        &self,
        name: &str,
        resource: &str,
        session: Option<String>,
        palette: Palette,
        probe: Option<&probe::Probe>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let Some(key) = self.native_directive_key(name, resource, session) else {
            return self
                .native
                .host
                .unavailable_directive(name)
                .map(|reason| muted(reason, palette));
        };
        let node = self.native.host.render(&key);
        // A board keeps a reading measure; only a table of many columns takes the whole width.
        let wide = node
            .walk()
            .any(|n| matches!(&n.kind, Kind::Table { widths, .. } if widths.len() > 6));
        Some(
            div()
                .relative()
                .w_full()
                .min_w_0()
                .flex_none()
                // A GenUI board's blocks are cards of their own
                // (`plugins/hermes-genui/DESIGN.md`), so the board adds no sheet around
                // them: only the reply's measure.
                .when(key.plugin == "hermes-genui", |board| board.py(px(4.)))
                .children(probe.map(|p| p.region("plugin-block", None)))
                .when(key.plugin == "parity-block", |node| {
                    node.children(probe.map(|p| p.region("block", None)))
                })
                .child(if key.plugin == "hermes-genui" && !wide {
                    // The cap sits on a row's item: on a plain full-width box the words
                    // inside are measured as if there were no cap.
                    div()
                        .flex()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .max_w(crate::theme::scaled(BOARD_MEASURE))
                                .child(self.native_node(&key, node, palette, cx)),
                        )
                        .into_any_element()
                } else {
                    self.native_node(&key, node, palette, cx)
                }),
        )
    }
    pub(crate) fn render_native(
        &self,
        key: &ViewKey,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.native_node(key, self.native.host.render(key), palette, cx)
    }
    fn load_native_storage(&mut self) {
        let Some(path) = self.native_storage_path() else {
            return;
        };
        let Some(scope) = self.native.host.scope() else {
            return;
        };
        use std::io::Read;
        let mut bytes = Vec::new();
        if std::fs::File::open(path)
            .and_then(|f| f.take(1024 * 1024 + 1).read_to_end(&mut bytes))
            .is_ok()
        {
            if bytes.len() <= 1024 * 1024 {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    if value["profile"] == scope.profile {
                        if let Ok(storage) = serde_json::from_value(value["plugins"].clone()) {
                            self.native.host.storage = storage;
                        }
                    }
                }
            }
        }
    }
    fn native_storage_path(&self) -> Option<std::path::PathBuf> {
        let dir = self.state_dir.as_ref()?;
        let scope = self.native.host.scope()?;
        Some(dir.join(format!("plugins-{}.json", plugins::storage_key(scope))))
    }
    fn write_native_storage(&mut self) {
        let Some(path) = self.native_storage_path() else {
            return;
        };
        let Some(scope) = self.native.host.scope() else {
            return;
        };
        let result = (|| -> std::io::Result<()> {
            use std::io::Write;
            std::fs::create_dir_all(path.parent().unwrap())?;
            let tmp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4()));
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let result = (|| {
                let mut f = opts.open(&tmp)?;
                f.write_all(&serde_json::to_vec(
                    &json!({"profile":scope.profile,"plugins":self.native.host.storage}),
                )?)?;
                f.sync_all()?;
                std::fs::rename(&tmp, path)
            })();
            if result.is_err() {
                let _ = std::fs::remove_file(tmp);
            }
            result
        })();
        if result.is_err() {
            self.banner = Some("Plugin preferences could not be saved".into());
        }
    }
}

/// The widest a board inside a reply grows, in pixels at the usual text size.
const BOARD_MEASURE: f32 = 820.;

/// The text an editor holds for a node that types: a text input, or an `app`
/// block's number field (its bare value; money with its cents: 86.40).
fn number_field(kind: &Kind) -> Option<(String, bool)> {
    match kind {
        Kind::Input { value, multiline } => Some((value.clone(), *multiline)),
        Kind::Control {
            style, value, unit, ..
        } if style == "number" => {
            let money = unit.chars().next().is_some_and(|c| "₹$€£¥".contains(c));
            let text = if money && value.fract() != 0. {
                format!("{value:.2}")
            } else {
                value.to_string()
            };
            Some((text, false))
        }
        _ => None,
    }
}
