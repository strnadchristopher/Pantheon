//! Compiled plugin registry and owning-scope lifecycle. The host is the only
//! authority for activation, request admission, response commits and persistence.
#[cfg(any(test, feature = "plugin-parity"))]
#[path = "native_plugins_fixture.rs"]
mod fixture;
#[path = "native_plugins_python.rs"]
mod python;
use crate::wire::Method;
pub use hermes_native_plugin::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn registry() -> Vec<&'static dyn Plugin> {
    #[allow(unused_mut)]
    let mut plugins: Vec<&'static dyn Plugin> = vec![];
    #[cfg(any(test, feature = "plugin-genui"))]
    plugins.push(&hermes_native_genui::GenUi);
    #[cfg(any(test, feature = "plugin-quota"))]
    plugins.push(&hermes_native_quota::Quota);
    #[cfg(any(test, feature = "plugin-memory"))]
    plugins.push(&hermes_native_memory::Memory);
    #[cfg(any(test, feature = "plugin-session-appearance"))]
    plugins.push(&hermes_native_session_appearance::Appearance);
    #[cfg(any(test, feature = "plugin-parity"))]
    {
        plugins.push(&fixture::ParityBlock);
        plugins.push(&fixture::Probe);
    }
    plugins
}
/// Local profile homes are durable; runtime instance nonces change on gateway restart.
pub fn storage_key(scope: &Scope) -> String {
    let owner = serde_json::to_vec(&scope.profile).expect("profile string serializes");
    let hash = owner.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
}

#[derive(Debug, Default, Deserialize)]
pub struct Inventory {
    #[serde(default)]
    pub plugins: Vec<InventoryRow>,
}
#[derive(Debug, Deserialize)]
pub struct InventoryRow {
    pub name: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub install_dir: String,
    #[serde(default)]
    pub native_ui: Option<Value>,
}
impl InventoryRow {
    fn enabled(&self) -> bool {
        self.enabled
            .unwrap_or(self.status.as_deref() == Some("enabled"))
    }
    /// The gateway's toggle key for this row.
    fn backend_key(&self) -> &str {
        if self.key.is_empty() {
            &self.name
        } else {
            &self.key
        }
    }
    /// Electron's join rule (`agentPackageName`): a nested `category/name` key
    /// stays unique; otherwise the package is its install folder, which need not
    /// match the manifest name, with the manifest name and key as fallbacks.
    fn ids(&self) -> Vec<&str> {
        let key = self.key.strip_prefix("plugins/").unwrap_or(&self.key);
        if key.contains('/') {
            return vec![key];
        }
        let folder = self
            .install_dir
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty());
        let mut ids: Vec<&str> = folder
            .into_iter()
            .chain([self.name.as_str(), key])
            .filter(|id| !id.is_empty())
            .collect();
        ids.dedup();
        ids
    }
}
#[derive(Serialize)]
pub struct ReadInventory {
    pub action: &'static str,
}
impl Default for ReadInventory {
    fn default() -> Self {
        Self { action: "list" }
    }
}
impl Method for ReadInventory {
    const NAME: &'static str = "plugins.manage";
    type Reply = Inventory;
}
#[derive(Serialize)]
pub struct SetEnabled {
    pub action: &'static str,
    pub key: String,
    pub enable: bool,
}
impl Method for SetEnabled {
    const NAME: &'static str = "plugins.manage";
    type Reply = Value;
}
#[derive(Serialize)]
pub struct Call(pub Request);
impl Method for Call {
    const NAME: &'static str = "native.plugin";
    const NATIVE_PLUGIN: bool = true;
    type Reply = Value;
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ViewKey {
    pub plugin: String,
    pub surface: String,
    pub resource: String,
    pub session: Option<String>,
}
impl ViewKey {
    pub fn new(plugin: &str, surface: &str, resource: &str, session: Option<String>) -> Self {
        Self {
            plugin: plugin.into(),
            surface: surface.into(),
            resource: resource.into(),
            session,
        }
    }
}
#[derive(Default)]
pub struct Surface {
    pub view: View,
    pub loading: BTreeSet<String>,
    pub error: Option<String>,
    pub revision: u64,
    pub versions: BTreeMap<String, u64>,
    /// Loading slots that are background checks: they never show on screen.
    pub background: BTreeSet<String>,
    pub touched: bool,
    pub effects: Vec<Effect>,
    /// Failed content reads in a row; each one doubles the wait before the next check.
    pub failures: u32,
}
#[derive(Default)]
pub struct Host {
    scope: Option<Scope>,
    /// The machine and profile everything below was read from.
    source: Option<String>,
    python: BTreeMap<String, &'static python::PythonPlugin>,
    enabled: BTreeSet<String>,
    inventory_rows: BTreeSet<String>,
    inventory_ready: bool,
    backend_keys: BTreeMap<String, String>,
    next_revision: u64,
    pub views: BTreeMap<ViewKey, Surface>,
    pub storage: BTreeMap<String, BTreeMap<String, Value>>,
}
impl Host {
    /// A reconnect to the same `source`, the machine and profile, keeps what was loaded, so
    /// boards stay on screen until their next read lands. Any other source starts empty.
    /// `scope.connection` cannot tell: a gateway takes a new instance id every time it starts.
    /// Returns whether it kept anything.
    pub fn bind(&mut self, scope: Scope, source: String) -> bool {
        self.disconnect();
        let same = self.source.as_ref() == Some(&source);
        if !same {
            *self = Self {
                next_revision: self.next_revision,
                source: Some(source),
                ..Self::default()
            };
        }
        self.scope = Some(scope);
        same
    }
    /// Without a scope nothing can be requested or committed; loaded surfaces stay readable.
    pub fn disconnect(&mut self) {
        self.scope = None;
        self.inventory_ready = false;
        for surface in self.views.values_mut() {
            surface.loading.clear();
            surface.background.clear();
            surface.versions.clear();
            surface.failures = 0;
            // A save cut off here may never have landed: the gateway's copy is read again.
            surface.touched = false;
        }
    }
    pub fn scope(&self) -> Option<&Scope> {
        self.scope.as_ref()
    }
    pub fn inventory(&mut self, inventory: Inventory) {
        self.inventory_ready = true;
        let compiled: BTreeSet<&str> = registry().iter().map(|p| p.id()).collect();
        self.inventory_rows.clear();
        self.backend_keys.clear();
        self.enabled.clear();
        self.python.clear();
        for row in &inventory.plugins {
            if let Some(spec) = &row.native_ui {
                if let Some(plugin) = python::intern(spec) {
                    if !compiled.contains(plugin.id()) && !self.python.contains_key(plugin.id()) {
                        self.python.insert(plugin.id().into(), plugin);
                        self.inventory_rows.insert(plugin.id().into());
                        self.backend_keys
                            .insert(plugin.id().into(), row.backend_key().into());
                        if row.enabled() {
                            self.enabled.insert(plugin.id().into());
                        }
                    }
                }
            }
        }
        for row in &inventory.plugins {
            // Only a compiled port's id can be claimed, and the first row to
            // claim it owns it, so a second package cannot shadow its state.
            let Some(id) = row
                .ids()
                .into_iter()
                .find(|id| compiled.contains(id) && !self.inventory_rows.contains(*id))
            else {
                continue;
            };
            self.inventory_rows.insert(id.to_owned());
            self.backend_keys
                .insert(id.to_owned(), row.backend_key().to_owned());
            if row.enabled() {
                self.enabled.insert(id.to_owned());
            }
        }
        for id in ["hermes-memory-ui", "better-session-appearance"] {
            if !self.inventory_rows.contains(id)
                && self
                    .storage
                    .get(id)
                    .and_then(|s| s.get("host.enabled"))
                    .and_then(Value::as_bool)
                    == Some(true)
            {
                self.enabled.insert(id.into());
            }
        }
        self.views.retain(|k, _| self.enabled.contains(&k.plugin));
    }
    pub fn backend_owned(&self, id: &str) -> bool {
        self.inventory_rows.contains(id)
    }
    /// The inventory row key that `plugins.manage toggle` expects for a port.
    pub fn backend_key(&self, id: &str) -> Option<&str> {
        self.backend_keys.get(id).map(String::as_str)
    }
    pub fn is_python(&self, id: &str) -> bool {
        self.python.contains_key(id)
    }
    pub fn available(&self) -> Vec<&'static dyn Plugin> {
        registry()
            .into_iter()
            .chain(self.python.values().map(|p| *p as &'static dyn Plugin))
            .collect()
    }
    pub fn take_effects(&mut self, key: &ViewKey) -> Vec<Effect> {
        self.views
            .get_mut(key)
            .map(|s| std::mem::take(&mut s.effects))
            .unwrap_or_default()
    }
    pub fn plugin(&self, id: &str) -> Option<&'static dyn Plugin> {
        self.enabled
            .contains(id)
            .then(|| self.available().into_iter().find(|p| p.id() == id))
            .flatten()
    }
    pub fn contributions(&self, area: Area) -> Vec<(&'static str, &'static Contribution)> {
        self.available()
            .into_iter()
            .filter(|p| self.enabled.contains(p.id()))
            .flat_map(|p| {
                p.contributions()
                    .iter()
                    .filter(move |c| c.area == area)
                    .map(move |c| (p.id(), c))
            })
            .collect()
    }
    pub fn unavailable_directive(&self, name: &str) -> Option<&'static str> {
        if name != "blocks"
            || self.plugin("hermes-genui").is_some()
            || !registry().iter().any(|p| p.id() == "hermes-genui")
        {
            return None;
        }
        Some(if self.scope.is_none() {
            "Connect to the gateway to load this GenUI board."
        } else if !self.inventory_ready {
            "Loading GenUI from the gateway…"
        } else if self.inventory_rows.contains("hermes-genui") {
            "GenUI is disabled on this gateway. Enable it in Plugins to load this board."
        } else {
            "GenUI is not available on this gateway. Install or enable the plugin to load this board."
        })
    }
    pub fn admits(&self, request: &Request) -> bool {
        self.scope.as_ref() == Some(request.scope()) && self.plugin(request.plugin()).is_some()
    }
    pub fn handle(&self, id: &str) -> Result<ScopedRpc, String> {
        let p = self
            .plugin(id)
            .ok_or("Plugin is disabled or not compiled")?;
        ScopedRpc::bind(p.id(), self.scope.clone().ok_or("Gateway disconnected")?)
    }
    pub fn open(&mut self, key: ViewKey) -> Result<Vec<Effect>, String> {
        let p = self
            .plugin(&key.plugin)
            .ok_or("Plugin is disabled or not compiled")?;
        let rpc = self.handle(p.id())?;
        let mut view = View {
            surface: key.surface.clone(),
            resource: key.resource.clone(),
            session: key.session.clone(),
            ..View::default()
        };
        if key.plugin != "hermes-genui" {
            view.saved = self.storage.get(&key.plugin).cloned().unwrap_or_default();
        }
        let effects = p.load(&view, &rpc)?;
        self.views.insert(
            key,
            Surface {
                view,
                ..Surface::default()
            },
        );
        Ok(effects)
    }
    pub fn act(&self, key: &ViewKey, action: &Action) -> Result<Vec<Effect>, String> {
        let p = self.plugin(&key.plugin).ok_or("Plugin is disabled")?;
        if action.name == "host-open-surface" {
            let surface = action.value.as_str().ok_or("Missing plugin surface")?;
            if !p.contributions().iter().any(|c| c.id == surface) {
                return Err("Unknown plugin surface".into());
            }
            return Ok(vec![Effect::Open {
                surface: surface.into(),
                resource: key.resource.clone(),
            }]);
        }
        let surface = self.views.get(key).ok_or("Surface was closed")?;
        if key.plugin == "hermes-genui"
            && action.name != "refresh"
            && (surface.loading.contains("saved")
                || surface.view.local.get("state-unavailable") == Some(&Value::Bool(true)))
        {
            return Err("Wait for the board's saved state, or retry loading it".into());
        }
        let view = &surface.view;
        p.act(view, action, &self.handle(p.id())?)
    }
    pub fn render(&self, key: &ViewKey) -> Node {
        let Some(p) = self.plugin(&key.plugin) else {
            return Node::new("disabled", Kind::Muted, "Plugin is disabled or unavailable");
        };
        let Some(s) = self.views.get(key) else {
            return Node::new("loading", Kind::Muted, "Loading plugin…");
        };
        let mut node = p.render(&s.view);
        if let Some(message) = s.view.local.get("delivery").and_then(Value::as_str) {
            node.children
                .insert(0, Node::new("delivery", Kind::Muted, message));
        }
        // A background check stays invisible; a first load or an asked-for refresh shows.
        // While a first load's error is up, quiet retries leave it steady.
        if s.view.data.is_null() && !s.loading.is_empty() && s.error.is_none()
            || s.loading.iter().any(|slot| !s.background.contains(slot))
        {
            node.children.insert(
                0,
                Node::new(
                    if s.view.data.is_null() {
                        "loading"
                    } else {
                        "refreshing"
                    },
                    Kind::Muted,
                    if s.view.data.is_null() {
                        "Loading…"
                    } else {
                        "Refreshing…"
                    },
                ),
            );
        }
        if let Some(e) = &s.error {
            node.children.insert(0, Node::new("error", Kind::Error, e));
            if !matches!(
                e.as_str(),
                "This gateway does not have this plugin installed or its native API is unavailable."
                    | "This plugin route is unavailable on this gateway."
                    | "This board is unavailable on the gateway. It may have been removed, or GenUI is not installed there."
                    | "This plugin is disabled on the gateway. Enable it in Plugins to use this surface."
            ) {
                node.children.push(Node::button(
                    "retry-plugin",
                    "Retry loading",
                    "refresh",
                    Value::Null,
                ));
            } else {
                node.children.retain(|n| n.key != "refresh-board");
            }
        }
        node
    }
    /// Whether a background check of `key` is due: not while it loads, never into an error
    /// a retry cannot fix, and at most once per `interval` seconds, backing off to a minute
    /// while reads fail.
    pub fn poll_due(
        &self,
        key: &ViewKey,
        last: Option<std::time::Instant>,
        now: std::time::Instant,
        interval: u64,
    ) -> bool {
        let Some(surface) = self.views.get(key) else {
            return false;
        };
        let permanent = surface.error.as_ref().is_some_and(|e| {
            e.starts_with("This gateway does not have")
                || e.starts_with("This board is unavailable")
                || e.starts_with("This plugin is disabled")
                || e.starts_with("This plugin route is unavailable")
        });
        let interval = interval.clamp(1, 3600);
        let wait = (interval << surface.failures.min(6)).min(interval.max(MAX_POLL_BACKOFF));
        !permanent
            && surface.loading.is_empty()
            && last.is_none_or(|at| now.duration_since(at).as_secs() >= wait)
    }
    /// A poll's request: it loads like any other but is never drawn as "Refreshing…", so an
    /// unchanged board stays exactly as it is on screen.
    pub fn start_background(
        &mut self,
        key: &ViewKey,
        slot: &str,
        request: &Request,
    ) -> Option<u64> {
        let error = self.views.get(key)?.error.clone();
        let revision = self.start(key, slot, request)?;
        let surface = self.views.get_mut(key)?;
        surface.background.insert(slot.into());
        // Only an answer takes an error down; clearing it here made it blink with every check.
        surface.error = error;
        Some(revision)
    }
    pub fn start(&mut self, key: &ViewKey, slot: &str, request: &Request) -> Option<u64> {
        if key.plugin != request.plugin() || !self.admits(request) {
            return None;
        }
        self.next_revision += 1;
        let surface = self.views.get_mut(key)?;
        surface.revision = self.next_revision;
        surface.versions.insert(slot.into(), surface.revision);
        surface.loading.insert(slot.into());
        surface.background.remove(slot);
        surface.error = None;
        Some(surface.revision)
    }
    pub fn finish_revision(
        &mut self,
        key: &ViewKey,
        scope: &Scope,
        slot: &str,
        revision: u64,
        result: Result<Value, String>,
    ) {
        if self
            .views
            .get(key)
            .and_then(|s| s.versions.get(slot))
            .copied()
            != Some(revision)
        {
            return;
        }
        self.finish(key, scope, slot, result);
    }
    pub fn finish(
        &mut self,
        key: &ViewKey,
        scope: &Scope,
        slot: &str,
        result: Result<Value, String>,
    ) {
        if self.scope.as_ref() != Some(scope) || self.plugin(&key.plugin).is_none() {
            return;
        }
        let python = self.python.get(&key.plugin).copied();
        let Some(s) = self.views.get_mut(key) else {
            return;
        };
        s.loading.remove(slot);
        let background = s.background.remove(slot);
        match result {
            Err(e) => {
                // A failed Python action owes the user an answer; a failed read does not.
                let acted = s.view.local.contains_key("python.rollback");
                if slot == "data" {
                    s.failures = s.failures.saturating_add(1);
                }
                if python.is_some() {
                    if let Some(Value::Object(local)) = s.view.local.remove("python.rollback") {
                        s.view.local = local.into_iter().collect();
                    }
                }
                if slot == "saved" {
                    s.view
                        .local
                        .insert("state-unavailable".into(), Value::Bool(true));
                }
                let reason = e.replace(' ', "_");
                // A check nobody asked for stays quiet over a loaded board, and so does its saved
                // state, which the next check asks for again. A refresh someone pressed says so.
                if (background || slot == "saved")
                    && !acted
                    && !s.view.data.is_null()
                    && !retry_cannot_fix(&reason)
                {
                    return;
                }
                s.error = Some(match reason.as_str() {
                    "board_unavailable" => "This board is unavailable on the gateway. It may have been removed, or GenUI is not installed there.".into(),
                    "http_413" => "This plugin's request or response is too large. Reduce its content and try again.".into(),
                    "http_400" => "This plugin sent an invalid request. Update the plugin and retry.".into(),
                    "plugin_unavailable" | "http_404" => "This gateway does not have this plugin installed or its native API is unavailable.".into(),
                    "plugin_route_unavailable" | "http_405" => "This plugin route is unavailable on this gateway.".into(),
                    "plugin_disabled" | "http_403" => "This plugin is disabled on the gateway. Enable it in Plugins to use this surface.".into(),
                    "plugin_request_refused" => "The gateway refused this plugin request. Update the gateway and try again.".into(),
                    "plugin_timeout" | "http_504" => "This plugin took too long to respond. Retry when it is ready.".into(),
                    "plugin_failed" | "http_502" => "This plugin could not complete its request. Retry loading it.".into(),
                    "plugin_load_failed" | "gateway_read_failed" => format!("Could not load {}. Check the gateway connection and retry.", key.surface),
                    _ => e,
                });
            }
            Ok(data) => match slot {
                "data" => {
                    if let Some(plugin) = python {
                        match plugin.effects(
                            &data,
                            &ScopedRpc::bind(plugin.id(), scope.clone()).expect("bound plugin"),
                        ) {
                            Ok(effects) => s.effects = effects,
                            Err(e) => {
                                if let Some(Value::Object(local)) =
                                    s.view.local.remove("python.rollback")
                                {
                                    s.view.local = local.into_iter().collect();
                                }
                                s.error = Some(e);
                                return;
                            }
                        }
                        s.view.local.remove("python.rollback");
                        s.view.local.remove("python.patches");
                    }
                    if key.plugin == "hermes-genui"
                        && !s.view.data["blocks"].is_null()
                        && (s.view.data["blocks"] != data["blocks"]
                            || s.view.data["version"] != data["version"])
                    {
                        // Swapped in place: state of a block still there (an open tab, a
                        // filter, a page) stays; state of a block that changed kind goes.
                        let (old, new) = (&s.view.data["blocks"], &data["blocks"]);
                        s.view
                            .local
                            .retain(|k, _| k == "state-unavailable" || same_block(old, new, k));
                    }
                    if key.plugin == "hermes-genui" && key.surface == "today" && s.view.data != data
                    {
                        s.view.saved.clear();
                    }
                    s.view.data = data;
                    s.error = None;
                    s.failures = 0;
                }
                "saved" => {
                    s.view.local.remove("state-unavailable");
                    if !s.touched {
                        s.view.saved = serde_json::from_value(
                            data.get("state")
                                .cloned()
                                .unwrap_or(Value::Object(Default::default())),
                        )
                        .unwrap_or_default();
                    }
                }
                "save" => {}
                slot => {
                    s.view.local.insert(slot.into(), data);
                }
            },
        }
    }
    pub fn local(&mut self, key: &ViewKey, k: String, value: Value) {
        if let Some(s) = self.views.get_mut(key) {
            s.view.local.insert(k, value);
        }
    }
    pub fn saved(&mut self, key: &ViewKey, k: String, value: Value) {
        if let Some(s) = self.views.get_mut(key) {
            s.touched = true;
            s.view.saved.insert(k, value);
        }
        if key.plugin == "hermes-genui" {
            if let Some(saved) = self.views.get(key).map(|s| s.view.saved.clone()) {
                for (other, surface) in &mut self.views {
                    if other.plugin == key.plugin && other.resource == key.resource {
                        surface.view.saved = saved.clone();
                        surface.touched = true;
                    }
                }
            }
        }
        if key.plugin != "hermes-genui" {
            if let Some(s) = self.views.get(key) {
                let saved = s.view.saved.clone();
                self.storage.insert(key.plugin.clone(), saved.clone());
                for (other, surface) in &mut self.views {
                    if other.plugin == key.plugin {
                        surface.view.saved = saved.clone();
                    }
                }
            }
        }
    }
}

/// Longest wait, in seconds, between quiet checks of a surface whose reads keep failing.
const MAX_POLL_BACKOFF: u64 = 60;

/// The gateway answered, and asking again gets the same answer.
fn retry_cannot_fix(reason: &str) -> bool {
    matches!(
        reason,
        "board_unavailable"
            | "plugin_unavailable"
            | "plugin_route_unavailable"
            | "plugin_disabled"
            | "plugin_request_refused"
            | "http_400"
            | "http_403"
            | "http_404"
            | "http_405"
            | "http_413"
    )
}

/// Directives are found only in prose, never code fences. Unknown/disabled
/// directives remain visible as text. Attribute values are parsed, not executed.
pub fn directive(text: &str) -> Option<(&str, String)> {
    let s = text.trim();
    let s = s.strip_prefix("::")?;
    if valid_id(s) {
        return Some((s, String::new()));
    }
    let (name, attrs) = s.split_once('{')?;
    let attrs = attrs.strip_suffix('}')?;
    if !valid_id(name) {
        return None;
    }
    let attrs = attrs.strip_prefix("id=")?.trim();
    let id = attrs
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| attrs.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(attrs);
    if !valid_id(id) {
        return None;
    }
    Some((name, id.into()))
}

/// Whether the GenUI block a local-state key (`"<path>/<control>"`, path `1` or `1.tabs.0.blocks.2`)
/// belongs to is still the same block (same kind, same id when it has one) in `new`.
fn same_block(old: &Value, new: &Value, key: &str) -> bool {
    let Some((path, _)) = key.split_once('/') else {
        return false;
    };
    let find = |blocks: &Value| {
        let mut parts = path.split('.');
        let mut block = blocks.get(parts.next()?.parse::<usize>().ok()?)?;
        for part in parts {
            block = match part.parse::<usize>() {
                Ok(i) => block.get(i)?,
                Err(_) => block.get(part)?,
            };
        }
        // Its kind and, when it has one, its id: a different form is not the same form.
        Some((block.get("type")?.clone(), block.get("id").cloned()))
    };
    find(old).is_some_and(|kind| find(new) == Some(kind))
}

/// Directive views to open and to refetch after a transcript scan.
///
/// `now` counts each directive key's occurrences across open transcripts;
/// `seen` is the previous scan's count. Tags naming one board address share
/// one live view, so a later reply that pastes an already-open address (an
/// update in place) must refetch it rather than reuse the loaded version.
/// An unchanged count needs nothing: polling keeps a visible board current.
pub fn directive_scan(
    seen: &BTreeMap<ViewKey, usize>,
    now: &BTreeMap<ViewKey, usize>,
    is_open: impl Fn(&ViewKey) -> bool,
) -> (Vec<ViewKey>, Vec<ViewKey>) {
    let (mut open, mut refetch) = (vec![], vec![]);
    for (key, count) in now {
        if !is_open(key) {
            open.push(key.clone());
        } else if *count > seen.get(key).copied().unwrap_or(0) {
            refetch.push(key.clone());
        }
    }
    (open, refetch)
}

#[cfg(test)]
#[path = "native_plugins_tests.rs"]
mod tests;
