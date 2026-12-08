//! Compiled plugin registry and owning-scope lifecycle. The host is the only
//! authority for activation, request admission, response commits and persistence.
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
    plugins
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
}
impl InventoryRow {
    fn enabled(&self) -> bool {
        self.enabled
            .unwrap_or(self.status.as_deref() == Some("enabled"))
    }
    fn id(&self) -> &str {
        if self.key.is_empty() {
            &self.name
        } else {
            self.key.strip_prefix("plugins/").unwrap_or(&self.key)
        }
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
    pub touched: bool,
}
#[derive(Default)]
pub struct Host {
    scope: Option<Scope>,
    enabled: BTreeSet<String>,
    pub views: BTreeMap<ViewKey, Surface>,
    pub storage: BTreeMap<String, BTreeMap<String, Value>>,
}
impl Host {
    pub fn bind(&mut self, scope: Scope) {
        self.scope = Some(scope);
        self.enabled.clear();
        self.views.clear();
        self.storage.clear();
    }
    pub fn disconnect(&mut self) {
        self.scope = None;
        self.enabled.clear();
        self.views.clear();
        self.storage.clear();
    }
    pub fn scope(&self) -> Option<&Scope> {
        self.scope.as_ref()
    }
    pub fn inventory(&mut self, inventory: Inventory) {
        self.enabled = inventory
            .plugins
            .into_iter()
            .filter(InventoryRow::enabled)
            .map(|r| r.id().to_owned())
            .collect();
        self.views.retain(|k, _| self.enabled.contains(&k.plugin));
    }
    pub fn plugin(&self, id: &str) -> Option<&'static dyn Plugin> {
        self.enabled
            .contains(id)
            .then(|| registry().into_iter().find(|p| p.id() == id))
            .flatten()
    }
    pub fn contributions(&self, area: Area) -> Vec<(&'static str, &'static Contribution)> {
        registry()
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
        let view = &self.views.get(key).ok_or("Surface was closed")?.view;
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
        if !s.loading.is_empty() {
            node.children
                .insert(0, Node::new("loading", Kind::Muted, "Loading…"));
        }
        if let Some(e) = &s.error {
            node.children.insert(0, Node::new("error", Kind::Error, e));
        }
        node
    }
    pub fn start(&mut self, key: &ViewKey, slot: &str, request: &Request) -> Option<u64> {
        if !self.admits(request) {
            return None;
        }
        let surface = self.views.get_mut(key)?;
        surface.revision += 1;
        surface.loading.insert(slot.into());
        surface.error = None;
        Some(surface.revision)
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
        let Some(s) = self.views.get_mut(key) else {
            return;
        };
        s.loading.remove(slot);
        match result {
            Err(e) => s.error = Some(e),
            Ok(data) => match slot {
                "data" => s.view.data = data,
                "saved" if !s.touched => {
                    s.view.saved = serde_json::from_value(
                        data.get("state")
                            .cloned()
                            .unwrap_or(Value::Object(Default::default())),
                    )
                    .unwrap_or_default()
                }
                "saved" | "save" => {}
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
        if key.plugin != "hermes-genui" {
            if let Some(s) = self.views.get(key) {
                self.storage
                    .insert(key.plugin.clone(), s.view.saved.clone());
            }
        }
    }
}

/// Directives are found only in prose, never code fences. Unknown/disabled
/// directives remain visible as text. Attribute values are parsed, not executed.
pub fn directive(text: &str) -> Option<(&str, String)> {
    let s = text.trim();
    let s = s.strip_prefix("::")?;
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

#[cfg(test)]
#[path = "native_plugins_tests.rs"]
mod tests;
