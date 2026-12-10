//! Generic Python-backed Plugin. Rendering is pure and uses only the cached tree.
use super::*;
use serde_json::json;
use std::sync::{Mutex, OnceLock};

#[derive(Deserialize)]
struct Descriptor {
    version: u8,
    id: String,
    name: String,
    contributions: Vec<WireContribution>,
    poll_interval: Option<u64>,
    #[serde(default)]
    routes: Vec<AllowedRoute>,
}
#[derive(Deserialize)]
struct WireContribution {
    id: String,
    title: String,
    area: String,
    open: Option<WireOpen>,
    dock: Option<WireDock>,
}
#[derive(Deserialize)]
struct WireOpen {
    surface: String,
    #[serde(default)]
    pane: bool,
    #[serde(default)]
    recent_resource: bool,
}
#[derive(Deserialize)]
struct WireDock {
    preference: String,
    #[serde(default)]
    default: bool,
}
#[derive(Deserialize)]
struct AllowedRoute {
    verb: String,
    path: String,
}
#[derive(Deserialize)]
struct PythonReply {
    version: u8,
    tree: Node,
    #[serde(default)]
    effects: Vec<Value>,
}

pub struct PythonPlugin {
    id: &'static str,
    name: &'static str,
    contributions: &'static [Contribution],
    interval: Option<u64>,
    routes: Vec<AllowedRoute>,
}

/// The compiled ABI exposes static metadata to GPUI callbacks. Intern declarations
/// once, with a hard lifetime budget; no plugin state lives in this cache.
/// Repeated inventories, profile switches and disconnects allocate no new metadata.
pub fn intern(value: &Value) -> Option<&'static PythonPlugin> {
    static CACHE: OnceLock<Mutex<BTreeMap<String, &'static PythonPlugin>>> = OnceLock::new();
    let encoded = value.to_string();
    if encoded.len() > 32 * 1024 {
        return None;
    }
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    if let Some(plugin) = cache.get(&encoded) {
        return Some(*plugin);
    }
    if cache.len() >= 128 {
        return None;
    }
    let spec: Descriptor = serde_json::from_value(value.clone()).ok()?;
    if spec.version != 1
        || !valid_id(&spec.id)
        || spec.name.len() > 120
        || spec.contributions.is_empty()
        || spec.contributions.len() > 32
        || spec.routes.len() > 32
    {
        return None;
    }
    let mut ids = BTreeSet::new();
    for c in &spec.contributions {
        if !valid_id(&c.id)
            || !ids.insert(c.id.clone())
            || c.title.len() > 120
            || area(&c.area).is_none()
            || c.open.as_ref().is_some_and(|o| !valid_id(&o.surface))
            || c.dock.as_ref().is_some_and(|d| d.preference.len() > 128)
        {
            return None;
        }
    }
    if spec.routes.iter().any(|r| {
        validate_path(&r.path).is_err()
            || !matches!(r.verb.as_str(), "GET" | "POST" | "PUT" | "DELETE")
    }) {
        return None;
    }
    fn stable(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }
    let contributions: Vec<_> = spec
        .contributions
        .into_iter()
        .map(|c| {
            let mut item = Contribution::new(
                stable(c.id),
                stable(c.title),
                area(&c.area).expect("validated area"),
            );
            if let Some(o) = c.open {
                item = item.opens(stable(o.surface), o.pane, o.recent_resource);
            }
            if let Some(d) = c.dock {
                item = item.docked(stable(d.preference), d.default);
            }
            item
        })
        .collect();
    let plugin = Box::leak(Box::new(PythonPlugin {
        id: stable(spec.id),
        name: stable(spec.name),
        contributions: Box::leak(contributions.into_boxed_slice()),
        interval: spec.poll_interval,
        routes: spec.routes,
    }));
    cache.insert(encoded, plugin);
    Some(plugin)
}
fn area(value: &str) -> Option<Area> {
    Some(match value {
        "Directive" => Area::Directive,
        "Page" => Area::Page,
        "Pane" => Area::Pane,
        "Command" => Area::Command,
        "Settings" => Area::Settings,
        "Status" => Area::Status,
        "SessionRow" => Area::SessionRow,
        _ => return None,
    })
}
fn checked_reply(value: &Value) -> Result<PythonReply, String> {
    let reply: PythonReply = serde_json::from_value(value.clone())
        .map_err(|_| "The plugin returned an invalid native view")?;
    if reply.version != 1 || reply.effects.len() > 64 {
        return Err("Unsupported native plugin reply".into());
    }
    fn visit(node: &Node, depth: usize, count: &mut usize, keys: &mut BTreeSet<String>) -> bool {
        *count += 1;
        depth <= 32
            && *count <= 512
            && node.key.len() <= 128
            && keys.insert(node.key.clone())
            && node.text.len() <= 64 * 1024
            && node.icon.as_ref().is_none_or(|name| {
                name.len() <= 64
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            && node
                .children
                .iter()
                .all(|n| visit(n, depth + 1, count, keys))
    }
    if !visit(&reply.tree, 0, &mut 0, &mut BTreeSet::new()) {
        return Err("The plugin view is too large".into());
    }
    Ok(reply)
}
impl PythonPlugin {
    fn call(
        &self,
        view: &View,
        operation: &str,
        action: Option<&Action>,
        rpc: &ScopedRpc,
    ) -> Result<Vec<Effect>, String> {
        let mut view = view.clone();
        view.data = view.data.get("data").cloned().unwrap_or(Value::Null);
        view.local.retain(|k, _| !k.starts_with("python."));
        Ok(vec![request(
            "data",
            rpc.python::<Value>(
                json!({"version":1,"operation":operation,"view":view,"action":action}),
            )?,
        )])
    }
    pub fn effects(&self, value: &Value, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        let reply = checked_reply(value)?;
        let mut effects = vec![];
        for effect in reply.effects {
            let string = |key: &str| {
                effect[key]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "Invalid plugin effect".to_owned())
            };
            effects.push(match effect["kind"].as_str() {
                Some("local" | "save") => {
                    let key = string("key")?;
                    if key.starts_with("python.") || key.len() > 128 {
                        return Err("Invalid plugin state key".into());
                    }
                    if effect["kind"] == "local" {
                        Effect::Local {
                            key,
                            value: effect["value"].clone(),
                        }
                    } else {
                        Effect::Save {
                            key,
                            value: effect["value"].clone(),
                        }
                    }
                }
                Some("send") => Effect::Send {
                    text: string("text")?,
                    force: effect["force"] == true,
                },
                Some("open") => {
                    let surface = string("surface")?;
                    if !self.contributions.iter().any(|c| c.id == surface) {
                        return Err("Unknown plugin surface".into());
                    }
                    Effect::Open {
                        surface,
                        resource: effect["resource"].as_str().unwrap_or("").into(),
                    }
                }
                Some("external") => {
                    let url = string("url")?;
                    if !(url.starts_with("https://") || url.starts_with("http://")) {
                        return Err("Invalid plugin URL".into());
                    }
                    Effect::External(url)
                }
                Some("request") => {
                    let path = string("path")?;
                    let verb = string("verb")?;
                    if !self.routes.iter().any(|r| r.path == path && r.verb == verb) {
                        return Err("This plugin did not declare that backend route".into());
                    }
                    let request = rpc
                        .rest::<Value>(&verb, &path, effect["body"].clone())?
                        .erase();
                    Effect::Request {
                        slot: string("slot")?,
                        request,
                    }
                }
                _ => return Err("Unknown native plugin effect".into()),
            });
        }
        Ok(effects)
    }
}
impl Plugin for PythonPlugin {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        self.name
    }
    fn contributions(&self) -> &'static [Contribution] {
        self.contributions
    }
    fn load(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        self.call(view, "load", None, rpc)
    }
    fn poll_interval(&self, _: &View) -> Option<u64> {
        self.interval
    }
    fn poll(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        self.call(view, "poll", None, rpc)
    }
    fn render(&self, view: &View) -> Node {
        let mut tree = checked_reply(&view.data)
            .map(|r| r.tree)
            .unwrap_or_else(|_| Node::new("python-empty", Kind::Column, ""));
        fn patch(node: &mut Node, patches: &Value, view: &View) {
            let too_large = |node: &mut Node| {
                node.kind = Kind::Error;
                node.text = "The plugin's pending text is too large".into();
                node.action = None;
            };
            if let Some(text) = patches[&node.key]["text"].as_str() {
                if text.len() > 64 * 1024 {
                    too_large(node);
                    return;
                }
                node.text = text.into();
            }
            if let Some(template) = patches[&node.key]["text"]["$template"].as_str() {
                let mut text = template.to_owned();
                for (key, value) in view.local.iter().chain(&view.saved) {
                    let marker = format!("{{{key}}}");
                    let value = string(value);
                    let expanded = text
                        .len()
                        .saturating_add(text.matches(&marker).count().saturating_mul(value.len()));
                    if expanded > 64 * 1024 {
                        too_large(node);
                        return;
                    }
                    text = text.replace(&marker, &value);
                }
                node.text = text;
            }
            if let Some(key) = patches[&node.key]["check"].as_str() {
                node.kind = Kind::Check(
                    view.local
                        .get(key)
                        .or_else(|| view.saved.get(key))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                );
            }
            if let Ok(kind) = serde_json::from_value(patches[&node.key]["kind"].clone()) {
                node.kind = kind;
            }
            for child in &mut node.children {
                patch(child, patches, view);
            }
        }
        if let Some(patches) = view.local.get("python.patches") {
            patch(&mut tree, patches, view);
        }
        tree
    }
    fn act(&self, view: &View, action: &Action, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        if action.name == "refresh" {
            return self.load(view, rpc);
        }
        let mut next = view.clone();
        let mut effects = vec![];
        let mut backup = view.local.clone();
        backup.remove("python.rollback");
        let backup = view
            .local
            .get("python.rollback")
            .cloned()
            .unwrap_or_else(|| json!(backup));
        effects.push(local("python.rollback", backup));
        if let Some(values) = action.value["_local"].as_object() {
            for (key, value) in values {
                if key.starts_with("python.") || key.len() > 128 {
                    return Err("Invalid plugin state key".into());
                }
                let current = next.local.get(key).or_else(|| next.saved.get(key));
                let value = if let Some(delta) = value["$add"].as_i64() {
                    json!(
                        current
                            .and_then(Value::as_i64)
                            .unwrap_or(0)
                            .saturating_add(delta)
                    )
                } else if let Some(default) = value["$toggle"].as_bool() {
                    json!(!current.and_then(Value::as_bool).unwrap_or(default))
                } else {
                    value.clone()
                };
                next.local.insert(key.clone(), value.clone());
                effects.push(local(key, value));
            }
        }
        if let Some(patches) = action.value.get("_patches") {
            effects.push(local("python.patches", patches));
        }
        effects.extend(self.call(&next, "act", Some(action), rpc)?);
        Ok(effects)
    }
}
