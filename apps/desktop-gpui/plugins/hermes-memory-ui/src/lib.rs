//! Read-only native port of Memory UI's snapshot and provider-query API.
use hermes_native_plugin::*;
use serde::Deserialize;
use serde_json::{Value, json};
pub struct Memory;
pub const PROVIDERS: &[&str] = &[
    "holographic",
    "mem0",
    "honcho",
    "mnemosyne",
    "hindsight",
    "byterover",
];
#[derive(Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub builtin: Value,
    #[serde(flatten)]
    pub providers: std::collections::BTreeMap<String, Value>,
}
const CONTRIBUTIONS: &[Contribution] = &[
    Contribution::new("page", "Memory", Area::Page),
    Contribution::new("open", "Open Memory", Area::Command).opens("page", false, false),
];
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
fn field(view: &View, key: &str, default: &str) -> String {
    view.local
        .get(key)
        .map(string)
        .unwrap_or_else(|| default.into())
}
impl Plugin for Memory {
    fn id(&self) -> &'static str {
        "hermes-memory-ui"
    }
    fn name(&self) -> &'static str {
        "Hermes Memory UI"
    }
    fn contributions(&self) -> &'static [Contribution] {
        CONTRIBUTIONS
    }
    fn load(&self, v: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        let limit = field(v, "limit", "500")
            .parse::<u32>()
            .unwrap_or(500)
            .clamp(1, 2000);
        let trust = field(v, "min_trust", "0")
            .parse::<f64>()
            .unwrap_or(0.)
            .clamp(0., 1.);
        let path = format!(
            "/snapshot?limit={limit}&min_trust={trust}&category={}&search={}",
            encode(&field(v, "category", "")),
            encode(&field(v, "search", ""))
        );
        Ok(vec![request(
            "data",
            rpc.get::<Snapshot>(&path)?.timeout(120)?,
        )])
    }
    fn render(&self, v: &View) -> Node {
        let mut root = Node::new("memory", Kind::Column, "").children([
            Node::new("title", Kind::Heading, "Memory"),
            Node::new(
                "readonly",
                Kind::Muted,
                "Read-only provider state and visible memory collections",
            ),
        ]);
        for (key, label, default) in [
            ("search", "Search memory", ""),
            ("limit", "Limit", "500"),
            ("min_trust", "Minimum trust", "0"),
            ("category", "Category", ""),
        ] {
            root.children.push(
                Node::new(
                    key,
                    Kind::Input {
                        value: field(v, key, default),
                        multiline: false,
                    },
                    label,
                )
                .action("field", json!({"key":key})),
            );
        }
        root.children.push(Node::button(
            "refresh",
            "Apply filters / refresh",
            "refresh",
            Value::Null,
        ));
        if !v.data.is_null() {
            root.children
                .push(Node::new("builtin", Kind::Heading, "Built-in memory"));
            root.children
                .extend(collection(&v.data["builtin"], "builtin", 0));
            for provider in PROVIDERS {
                let data = &v.data[*provider];
                if data["provider_configured"] != true {
                    continue;
                }
                root.children.push(Node::new(
                    format!("{provider}/title"),
                    Kind::Heading,
                    *provider,
                ));
                root.children.extend(collection(data, provider, 0));
            }
        }
        root.children
            .push(Node::new("queries", Kind::Heading, "Provider queries"));
        root.children.push(
            Node::new(
                "query",
                Kind::Input {
                    value: field(v, "query", ""),
                    multiline: false,
                },
                "Ask or filter provider memory",
            )
            .action("field", json!({"key":"query"})),
        );
        for (key, label, default) in [
            ("provider_limit", "Provider result limit", "25"),
            ("temporal_weight", "Mnemosyne temporal weight (0–1)", "0.2"),
            ("query_timeout", "ByteRover timeout (seconds)", "60"),
            ("session_source", "Session source (blank for all)", ""),
            ("session_sort", "Session sort (newest / oldest)", "newest"),
        ] {
            root.children.push(
                Node::new(
                    key,
                    Kind::Input {
                        value: field(v, key, default),
                        multiline: false,
                    },
                    label,
                )
                .action("field", json!({"key":key})),
            );
        }
        for (route, label) in [
            ("session-search", "Search sessions"),
            ("byterover/query", "Query ByteRover"),
            ("hindsight/contents", "Hindsight contents"),
            ("hindsight/recall", "Hindsight recall"),
            ("hindsight/reflect", "Hindsight reflect"),
            ("mnemosyne/contents", "Mnemosyne contents"),
            ("mnemosyne/recall", "Mnemosyne recall"),
            ("mnemosyne/prefetch", "Mnemosyne prefetch"),
        ] {
            root.children
                .push(Node::button(route, label, "query", json!(route)));
        }
        if let Some(result) = v.local.get("query-result") {
            root.children.extend(collection(result, "result", 0));
        }
        root
    }
    fn act(&self, v: &View, a: &Action, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        match a.name.as_str() {
            "field" => {
                let key = a.value["key"].as_str().ok_or("Missing field")?;
                if ![
                    "query",
                    "search",
                    "limit",
                    "category",
                    "min_trust",
                    "provider_limit",
                    "temporal_weight",
                    "query_timeout",
                    "session_source",
                    "session_sort",
                ]
                .contains(&key)
                {
                    return Err("Unknown memory filter".into());
                }
                Ok(vec![local(key, &a.value["value"])])
            }
            "refresh" => self.load(v, rpc),
            "query" => {
                let route = a.value.as_str().ok_or("Missing query route")?;
                if ![
                    "session-search",
                    "byterover/query",
                    "hindsight/contents",
                    "hindsight/recall",
                    "hindsight/reflect",
                    "mnemosyne/contents",
                    "mnemosyne/recall",
                    "mnemosyne/prefetch",
                ]
                .contains(&route)
                {
                    return Err("Unknown memory operation".into());
                }
                let key = if route.ends_with("contents") {
                    "search"
                } else {
                    "query"
                };
                let limit = field(v, "provider_limit", "25")
                    .parse::<u32>()
                    .unwrap_or(25)
                    .clamp(1, 100);
                let mut path = format!(
                    "/{route}?{key}={}&limit={}",
                    encode(&field(v, "query", "")),
                    if route == "session-search" { 3 } else { limit }
                );
                if route == "mnemosyne/recall" {
                    path.push_str(&format!(
                        "&temporal_weight={}",
                        field(v, "temporal_weight", "0.2")
                            .parse::<f64>()
                            .unwrap_or(0.2)
                            .clamp(0., 1.)
                    ));
                }
                if route == "byterover/query" {
                    path.push_str(&format!(
                        "&timeout={}",
                        field(v, "query_timeout", "60")
                            .parse::<u32>()
                            .unwrap_or(60)
                            .clamp(1, 120)
                    ));
                }
                if route == "session-search" {
                    let sort = if field(v, "session_sort", "newest") == "oldest" {
                        "oldest"
                    } else {
                        "newest"
                    };
                    path.push_str(&format!(
                        "&source={}&sort={sort}",
                        encode(&field(v, "session_source", ""))
                    ));
                }
                Ok(vec![request(
                    "query-result",
                    rpc.get::<Value>(&path)?
                        .timeout(if route == "hindsight/reflect" {
                            180
                        } else {
                            120
                        })?,
                )])
            }
            _ => Err("Unknown memory action".into()),
        }
    }
}
fn collection(v: &Value, key: &str, depth: usize) -> Vec<Node> {
    if depth > 6 {
        return vec![Node::new(key, Kind::Muted, "Further details omitted")];
    }
    match v {
        Value::Object(map) => map
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "provider_configured" | "raw" | "config"))
            .flat_map(|(k, v)| {
                if v.is_object() || v.is_array() {
                    let mut nodes = vec![Node::new(
                        format!("{key}/{k}/title"),
                        Kind::Muted,
                        k.replace('_', " "),
                    )];
                    nodes.extend(collection(v, &format!("{key}/{k}"), depth + 1));
                    nodes
                } else {
                    vec![Node::text(
                        format!("{key}/{k}"),
                        format!("{}: {}", k.replace('_', " "), string(v)),
                    )]
                }
            })
            .collect(),
        Value::Array(a) => a
            .iter()
            .take(200)
            .enumerate()
            .flat_map(|(i, v)| collection(v, &format!("{key}/{i}"), depth + 1))
            .collect(),
        Value::Null => vec![],
        v => vec![Node::text(key, string(v))],
    }
}
