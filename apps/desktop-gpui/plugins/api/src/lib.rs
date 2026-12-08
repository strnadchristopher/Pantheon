//! Native plugin ABI: data and effects, with no transport, filesystem, or UI singleton.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeMap, marker::PhantomData};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Scope {
    pub connection: String,
    pub profile: String,
    pub epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Directive,
    Page,
    Pane,
    Command,
    Settings,
    SessionRow,
    Status,
}
#[derive(Clone, Debug)]
pub struct Contribution {
    pub id: &'static str,
    pub title: &'static str,
    pub area: Area,
}
impl Contribution {
    pub const fn new(id: &'static str, title: &'static str, area: Area) -> Self {
        Self { id, title, area }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub name: String,
    #[serde(default)]
    pub value: Value,
}
impl Action {
    pub fn new(name: impl Into<String>, value: Value) -> Self {
        Self {
            name: name.into(),
            value,
        }
    }
}

/// A native render tree. The shell maps these nodes to GPUI controls and canvas paths.
/// Never HTML, JavaScript, or executable source from the gateway.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub key: String,
    pub kind: Kind,
    pub text: String,
    pub children: Vec<Node>,
    pub action: Option<Action>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Column,
    Row,
    Heading,
    Text,
    Muted,
    Callout,
    Divider,
    Metric,
    Button,
    Check(bool),
    Input {
        value: String,
        multiline: bool,
    },
    Image {
        url: String,
    },
    Progress {
        value: Option<f64>,
        max: f64,
    },
    Chart {
        kind: String,
        labels: Vec<String>,
        series: Vec<Series>,
    },
    TableRow,
    Cell,
    Error,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
}
impl Node {
    pub fn new(key: impl Into<String>, kind: Kind, text: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            kind,
            text: text.into(),
            children: vec![],
            action: None,
        }
    }
    pub fn children(mut self, children: impl IntoIterator<Item = Node>) -> Self {
        self.children.extend(children);
        self
    }
    pub fn action(mut self, name: impl Into<String>, value: Value) -> Self {
        self.action = Some(Action::new(name, value));
        self
    }
    pub fn text(key: impl Into<String>, text: impl Into<String>) -> Self {
        Self::new(key, Kind::Text, text)
    }
    pub fn button(
        key: impl Into<String>,
        text: impl Into<String>,
        name: impl Into<String>,
        value: Value,
    ) -> Self {
        Self::new(key, Kind::Button, text).action(name, value)
    }
    pub fn walk(&self) -> impl Iterator<Item = &Node> {
        std::iter::once(self).chain(self.children.iter().flat_map(|n| n.walk_boxed()))
    }
    fn walk_boxed(&self) -> Box<dyn Iterator<Item = &Node> + '_> {
        Box::new(self.walk())
    }
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub surface: String,
    pub resource: String,
    pub session: Option<String>,
    pub data: Value,
    pub saved: BTreeMap<String, Value>,
    pub local: BTreeMap<String, Value>,
}

/// Only the host constructs this handle after it has checked the active inventory.
/// Each request carries the connection/profile/epoch that owned the surface.
pub struct ScopedRpc {
    plugin: &'static str,
    scope: Scope,
}
impl ScopedRpc {
    pub fn bind(plugin: &'static str, scope: Scope) -> Result<Self, String> {
        if !valid_id(plugin) || scope.connection.is_empty() || scope.profile.is_empty() {
            return Err("Invalid plugin scope".into());
        }
        Ok(Self { plugin, scope })
    }
    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<TypedRequest<T>, String> {
        self.rest("GET", path, Value::Null)
    }
    pub fn put<T: DeserializeOwned>(
        &self,
        path: &str,
        body: impl Serialize,
    ) -> Result<TypedRequest<T>, String> {
        self.rest(
            "PUT",
            path,
            serde_json::to_value(body).map_err(|e| e.to_string())?,
        )
    }
    pub fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: impl Serialize,
    ) -> Result<TypedRequest<T>, String> {
        self.rest(
            "POST",
            path,
            serde_json::to_value(body).map_err(|e| e.to_string())?,
        )
    }
    fn rest<T: DeserializeOwned>(
        &self,
        verb: &str,
        path: &str,
        body: Value,
    ) -> Result<TypedRequest<T>, String> {
        validate_path(path)?;
        Ok(TypedRequest {
            request: Request {
                plugin: self.plugin.into(),
                scope: self.scope.clone(),
                route: Route::Rest {
                    verb: verb.into(),
                    path: path.into(),
                    body,
                },
            },
            reply: PhantomData,
        })
    }
    /// Quota's existing backend CLI entry point, pinned to the transport's profile.
    /// There is no arbitrary cli.exec or arbitrary JSON-RPC door in this ABI.
    pub fn quota<T: DeserializeOwned>(&self, refresh: bool) -> Result<TypedRequest<T>, String> {
        if self.plugin != "quota" {
            return Err("Capability denied".into());
        }
        Ok(TypedRequest {
            request: Request {
                plugin: self.plugin.into(),
                scope: self.scope.clone(),
                route: Route::Quota { refresh },
            },
            reply: PhantomData,
        })
    }
}
pub struct TypedRequest<T> {
    request: Request,
    reply: PhantomData<T>,
}
impl<T: DeserializeOwned> TypedRequest<T> {
    pub fn erase(self) -> Request {
        self.request
    }
    pub fn decode(value: Value) -> Result<T, String> {
        serde_json::from_value(value).map_err(|e| e.to_string())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Request {
    plugin: String,
    scope: Scope,
    route: Route,
}
impl Request {
    pub fn plugin(&self) -> &str {
        &self.plugin
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn route(&self) -> &Route {
        &self.route
    }
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Route {
    Rest {
        verb: String,
        path: String,
        body: Value,
    },
    Quota {
        refresh: bool,
    },
}

#[derive(Clone, Debug)]
pub enum Effect {
    Request { slot: String, request: Request },
    Send { text: String, force: bool },
    Save { key: String, value: Value },
    Local { key: String, value: Value },
    Open { surface: String, resource: String },
    External(String),
}

pub trait Plugin: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn contributions(&self) -> &'static [Contribution];
    fn load(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String>;
    fn render(&self, view: &View) -> Node;
    fn act(&self, view: &View, action: &Action, rpc: &ScopedRpc) -> Result<Vec<Effect>, String>;
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && !id.contains("..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}
pub fn validate_path(path: &str) -> Result<(), String> {
    // Equivalent to Electron pluginWsPath: decoded separators, traversal and double
    // encoding are refused. Query parameters cannot override transport scope.
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.len() > 2048
        || path.contains(['#', '\\'])
    {
        return Err("Invalid plugin path".into());
    }
    let (pathname, query) = path.split_once('?').unwrap_or((path, ""));
    for segment in pathname.split('/') {
        let decoded = decode_segment(segment)?;
        if matches!(decoded.as_str(), "." | "..") || decoded.contains(['/', '\\', '%']) {
            return Err("Invalid plugin path".into());
        }
    }
    for pair in query.split('&') {
        let key = decode_segment(pair.split('=').next().unwrap_or(""))?;
        if matches!(key.as_str(), "profile" | "connectionId" | "connection_id") {
            return Err("Plugin cannot select another scope".into());
        }
    }
    Ok(())
}
fn decode_segment(s: &str) -> Result<String, String> {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(c) = bytes.next() {
        if c == b'%' {
            let a = bytes.next().and_then(|b| (b as char).to_digit(16));
            let b = bytes.next().and_then(|b| (b as char).to_digit(16));
            out.push(match (a, b) {
                (Some(a), Some(b)) => (a * 16 + b) as u8,
                _ => return Err("Invalid encoding".into()),
            });
        } else {
            out.push(c);
        }
    }
    String::from_utf8(out).map_err(|_| "Invalid encoding".into())
}
pub fn request(slot: &str, request: TypedRequest<impl DeserializeOwned>) -> Effect {
    Effect::Request {
        slot: slot.into(),
        request: request.erase(),
    }
}
pub fn save(key: &str, value: impl Serialize) -> Effect {
    Effect::Save {
        key: key.into(),
        value: json!(value),
    }
}
pub fn local(key: &str, value: impl Serialize) -> Effect {
    Effect::Local {
        key: key.into(),
        value: json!(value),
    }
}
pub fn string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "No data".into(),
        v if v.is_object() || v.is_array() => String::new(),
        v => v.to_string(),
    }
}
pub fn word(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| string(&v[k]))
        .find(|s| !s.is_empty() && s != "No data")
        .unwrap_or_default()
}
pub fn list<'a>(v: &'a Value, keys: &[&str]) -> &'a [Value] {
    keys.iter()
        .find_map(|k| v[*k].as_array().map(Vec::as_slice))
        .unwrap_or(&[])
}
