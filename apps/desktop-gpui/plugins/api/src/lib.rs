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
    pub open: Option<OpenTarget>,
    pub dock: Option<Dock>,
}
#[derive(Clone, Copy, Debug)]
pub struct Dock {
    pub preference: &'static str,
    pub default: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct OpenTarget {
    pub surface: &'static str,
    pub pane: bool,
    pub recent_resource: bool,
}
impl Contribution {
    pub const fn docked(mut self, preference: &'static str, default: bool) -> Self {
        self.dock = Some(Dock {
            preference,
            default,
        });
        self
    }
    pub const fn opens(mut self, surface: &'static str, pane: bool, recent_resource: bool) -> Self {
        self.open = Some(OpenTarget {
            surface,
            pane,
            recent_resource,
        });
        self
    }
    pub fn target(&self) -> OpenTarget {
        self.open.unwrap_or(OpenTarget {
            surface: self.id,
            pane: self.area == Area::Pane,
            recent_resource: false,
        })
    }

    pub const fn new(id: &'static str, title: &'static str, area: Area) -> Self {
        Self {
            id,
            title,
            area,
            open: None,
            dock: None,
        }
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
    /// Optional Pantheon icon name, resolved by the host without external assets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Optional plain-text hint the host shows on hover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    pub children: Vec<Node>,
    pub action: Option<Action>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Column,
    Row,
    Heading,
    Text,
    /// Structured JSON in `Node.text`, inspected with the transcript's bounded viewer.
    Json,
    Muted,
    Callout,
    Divider,
    Metric,
    Button,
    Check(bool),
    Swatch {
        color: u32,
        selected: bool,
    },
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
        /// Shown beside the chart title; `Node.text` is the title.
        #[serde(default)]
        unit: String,
    },
    TableRow,
    Cell,
    Error,
    /// A board's own title: larger than a block `Heading`.
    Title,
    /// A small uppercase eyebrow over a group of rows.
    Label,
    /// A column whose rows sit flush (lists, timelines, checklists).
    Group,
    /// An inset tile: a column on a faint raised surface.
    Card,
    /// A table's header row (children are `Cell`/`Num`).
    TableHead,
    /// A right-aligned, tabular numeric table cell.
    Num,
    /// A quiet text button (links, refresh). Needs an action like `Button`.
    Ghost,
    /// A small status pill. `tone`: good, warn, bad, accent or empty.
    Badge {
        tone: String,
    },
    /// A tinted note with an icon. `tone`: tip, info, warn, bad, good.
    Note {
        tone: String,
    },
    /// A KPI tile. `Node.text` keeps the plain reading ("72275 ₹Cr").
    Stat {
        label: String,
        value: String,
        /// Unit drawn before the value (a currency sign).
        prefix: String,
        unit: String,
        delta: Option<String>,
        /// 1 the change is good, -1 bad, 0 neutral.
        tone: i8,
        /// 1 the value rose, -1 fell.
        direction: i8,
        spark: Vec<f64>,
    },
    /// One row of a list. `style`: rank, time, event or plain.
    Item {
        style: String,
        /// Rank number, clock time, or day of month.
        lead: String,
        /// Month over an event's day.
        sub: String,
        title: String,
        note: String,
        meta: String,
        value: String,
        /// 0..1 of the list's largest bar.
        share: Option<f64>,
        badge: String,
        first: bool,
        last: bool,
    },
    /// Progress toward a goal with optional stacked segments and step marks.
    Meter {
        label: String,
        value: Option<f64>,
        max: f64,
        shown: String,
        goal: String,
        marks: Vec<Mark>,
        segments: Vec<Segment>,
    },
    Streak {
        count: String,
        unit: String,
        days: Vec<Day>,
    },
    /// A strip of days with event counts.
    Week {
        days: Vec<Day>,
    },
    Heat {
        rows: Vec<String>,
        cols: Vec<String>,
        values: Vec<Vec<Option<f64>>>,
        unit: String,
    },
    Weather {
        place: String,
        condition: String,
        temp: String,
        high: Option<f64>,
        low: Option<f64>,
        now: Option<f64>,
    },
    /// An item inside a block card: a quiet filled tile, no border. `Node.text` is its
    /// title; `marker` (a step number) draws in a small circle before it, in the accent
    /// when `active`. Children (a note, chips) follow under the title.
    Tile {
        marker: String,
        active: bool,
    },
    /// A tight, wrapping run of neutral chips; children are `Badge` nodes. `Node.text`
    /// keeps the plain reading ("names · commands").
    Chips,
    /// A table's body: a `TableHead` and `TableRow`s. Each column starts at its
    /// `floors` (its longest word, in characters) and shares the rest by `widths`
    /// (its typical text length). Wider than its card, the table scrolls sideways.
    Table {
        widths: Vec<u16>,
        floors: Vec<u16>,
    },
    /// One choice of a segmented control (tabs, steps); `true` is the selected one.
    /// Needs an action. A `Row` of tabs draws as one segmented bar.
    Tab(bool),
    /// The board's main action: filled in the accent. Needs an action like `Button`.
    Primary,
    /// One live result of a model-authored tool. `Node.text` keeps the plain
    /// reading ("Each pays: $33.98"); the host ticks the number to each new value.
    Readout {
        label: String,
        /// None when the formula can't be worked out: drawn as "–".
        value: Option<f64>,
        /// Unit drawn before the value (a currency sign).
        prefix: String,
        unit: String,
        /// Fractional digits, fixed so a ticking number never jitters.
        decimals: u8,
        /// The tool's main result.
        big: bool,
    },
    /// A tactile control of a model-authored tool. `Node.text` is its label. The
    /// host merges `{"value": <number>}` into `Node.action` when the reader
    /// changes it. `style`: number, stepper, slider, choice or toggle.
    Control {
        style: String,
        value: f64,
        min: Option<f64>,
        max: Option<f64>,
        step: f64,
        /// The value as read, with its unit ("18%", "$86.40").
        shown: String,
        unit: String,
        options: Vec<Choice>,
    },
    /// A model-drawn picture the gateway has already read into plain shapes. `Node.text`
    /// says in words what it shows.
    Scene(Scene),
    /// A screen or layout sketched from nested boxes that size themselves. `Node.text`
    /// says in words what it shows.
    Mock(Vec<Mock>),
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub w: f32,
    pub h: f32,
    pub items: Vec<Shape>,
}
/// One shape of a `Scene`. `k` is rect, path or text; colours are tone names the host maps
/// to the reader's theme. Anything a shape doesn't use stays at its default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shape {
    pub k: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    pub d: Vec<Step>,
    /// A text's words; `y` is its baseline.
    pub t: String,
    pub size: f32,
    pub bold: bool,
    pub anchor: String,
    pub fill: Option<String>,
    /// The fill's strength, 0 to 1.
    pub fa: Option<f32>,
    pub stroke: Option<String>,
    pub sw: Option<f32>,
    pub dash: Vec<f32>,
    /// The whole shape's strength, 0 to 1.
    pub o: Option<f32>,
    /// pulse or flow.
    pub anim: String,
}
/// One step of a path: ["C", x1, y1, x2, y2, x, y], ["M" or "L", x, y] or ["Z"].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Step {
    Curve(String, f32, f32, f32, f32, f32, f32),
    Point(String, f32, f32),
    Close((String,)),
}
/// One piece of a mockup: {"text": "Hello"}, {"box": [...], "look": "panel"}, ...
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Mock {
    Box {
        r#box: Vec<Mock>,
        #[serde(flatten)]
        style: MockStyle,
    },
    Text {
        text: String,
        #[serde(flatten)]
        style: MockStyle,
    },
    Dot {
        dot: String,
        #[serde(default)]
        pulse: bool,
    },
    Ring {
        ring: String,
        #[serde(flatten)]
        style: MockStyle,
    },
    Icon {
        icon: String,
        #[serde(flatten)]
        style: MockStyle,
    },
    Button {
        button: String,
        #[serde(flatten)]
        style: MockStyle,
    },
    Bar {
        bar: f32,
        #[serde(flatten)]
        style: MockStyle,
    },
    Line {
        line: Value,
    },
    Space {
        space: Value,
    },
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MockStyle {
    pub dir: String,
    pub look: String,
    pub tone: String,
    pub align: String,
    pub size: String,
    pub bold: bool,
    pub pulse: bool,
    pub grow: bool,
    pub gap: Option<f32>,
    pub pad: Option<f32>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub value: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub label: String,
    pub at: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub label: String,
    pub value: f64,
    pub shown: String,
    pub tone: String,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Day {
    pub label: String,
    pub sub: String,
    pub done: bool,
    pub today: bool,
    pub count: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
    /// A scatter's numeric x for each value; empty when x is the chart's labels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub x: Vec<f64>,
}
impl Node {
    pub fn new(key: impl Into<String>, kind: Kind, text: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            kind,
            text: text.into(),
            icon: None,
            tooltip: None,
            children: vec![],
            action: None,
        }
    }
    pub fn children(mut self, children: impl IntoIterator<Item = Node>) -> Self {
        self.children.extend(children);
        self
    }
    pub fn icon(mut self, name: impl Into<String>) -> Self {
        self.icon = Some(name.into());
        self
    }
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
    pub fn rest<T: DeserializeOwned>(
        &self,
        verb: &str,
        path: &str,
        body: Value,
    ) -> Result<TypedRequest<T>, String> {
        validate_path(path)?;
        if !matches!(verb, "GET" | "PUT" | "POST" | "DELETE") {
            return Err("Invalid plugin verb".into());
        }
        Ok(TypedRequest {
            request: Request {
                plugin: self.plugin.into(),
                scope: self.scope.clone(),
                timeout_secs: 30,
                validate: validate_reply::<T>,
                route: Route::Rest {
                    verb: verb.into(),
                    path: path.into(),
                    body,
                },
            },
            reply: PhantomData,
        })
    }
    /// Generic Python lifecycle; the gateway resolves the declared entry and consent.
    pub fn python<T: DeserializeOwned>(&self, body: Value) -> Result<TypedRequest<T>, String> {
        Ok(TypedRequest {
            request: Request {
                plugin: self.plugin.into(),
                scope: self.scope.clone(),
                timeout_secs: 8,
                validate: validate_reply::<T>,
                route: Route::Python { body },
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
                timeout_secs: 30,
                validate: validate_reply::<T>,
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
    pub fn timeout(mut self, seconds: u16) -> Result<Self, String> {
        if !(1..=180).contains(&seconds) {
            return Err("Plugin timeout must be 1–180 seconds".into());
        }
        self.request.timeout_secs = seconds;
        Ok(self)
    }
    pub fn erase(self) -> Request {
        self.request
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Request {
    #[serde(skip)]
    validate: fn(Value) -> Result<Value, String>,
    timeout_secs: u16,
    plugin: String,
    scope: Scope,
    route: Route,
}
fn validate_reply<T: DeserializeOwned>(value: Value) -> Result<Value, String> {
    serde_json::from_value::<T>(value.clone()).map_err(|e| format!("Invalid plugin reply: {e}"))?;
    Ok(value)
}
impl Request {
    pub fn timeout_secs(&self) -> u16 {
        self.timeout_secs
    }
    pub fn decode(&self, value: Value) -> Result<Value, String> {
        (self.validate)(value)
    }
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
    Python {
        body: Value,
    },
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
    /// Put these words on the clipboard.
    Copy(String),
}

pub trait Plugin: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn contributions(&self) -> &'static [Contribution];
    fn load(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String>;
    /// Optional visible-surface refresh. The host accepts request effects only.
    fn poll_interval(&self, _view: &View) -> Option<u64> {
        None
    }
    fn poll(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        self.load(view, rpc)
    }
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
