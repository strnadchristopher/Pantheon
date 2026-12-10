//! Port of hermes-genui's catalog and board/state doors. No browser runtime.
mod forms;
mod formula;
mod identity;
pub use formula::evaluate as evaluate_formula;
mod table;
use hermes_native_plugin::*;
use serde::Deserialize;
use serde_json::{Value, json};

pub struct GenUi;
pub const PUBLIC_TYPES: &[&str] = &[
    "chart",
    "kpis",
    "timeline",
    "images",
    "table",
    "callout",
    "source",
    "list",
    "progress",
    "streak",
    "heatmap",
    "flip",
    "actions",
    "tiles",
    "checklist",
    "calendar",
    "upnext",
    "weather",
    "calculator",
    "simulate",
    "form",
    "flow",
    "steps",
    "layers",
    "row",
    "section",
    "grid",
    "columns",
    "tabs",
    "include",
    "heading",
    "text",
    "stat",
    "divider",
    "badge",
    "link",
    "button",
    "image",
    "bar",
];
pub const PAGE_TYPES: &[&str] = &["briefing", "tracker", "prepared"];
const CONTRIBUTIONS: &[Contribution] = &[
    Contribution::new("blocks", "Blocks", Area::Directive),
    Contribution::new("today", "Today", Area::Page),
    Contribution::new("board", "Board", Area::Pane),
    Contribution::new("open", "Open board", Area::Command).opens("board", false, true),
    Contribution::new("open-today", "Open Today", Area::Command).opens("today", false, false),
    Contribution::new("open-pane", "Open board pane", Area::Command).opens("board", true, true),
];
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Board {
    #[serde(default)]
    pub blocks: Vec<Value>,
    pub version: Option<u64>,
}
#[derive(Deserialize)]
pub struct BoardState {
    #[serde(default)]
    pub state: std::collections::BTreeMap<String, Value>,
}
impl Plugin for GenUi {
    fn id(&self) -> &'static str {
        "hermes-genui"
    }
    fn name(&self) -> &'static str {
        "Hermes GenUI"
    }
    fn contributions(&self) -> &'static [Contribution] {
        CONTRIBUTIONS
    }
    fn load(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        if view.surface == "today" {
            return Ok(vec![request("data", rpc.get::<Board>("/dashboard")?)]);
        }
        board_id(&view.resource)?;
        Ok(vec![
            request(
                "data",
                rpc.get::<Board>(&format!("/blocks/{}", view.resource))?,
            ),
            request(
                "saved",
                rpc.get::<BoardState>(&format!("/blocks/{}/state", view.resource))?,
            ),
        ])
    }
    fn poll_interval(&self, _: &View) -> Option<u64> {
        Some(5)
    }
    fn poll(&self, view: &View, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        let path = if view.surface == "today" {
            "/dashboard".into()
        } else {
            board_id(&view.resource)?;
            format!("/blocks/{}", view.resource)
        };
        Ok(vec![request("data", rpc.get::<Board>(&path)?)])
    }
    fn render(&self, view: &View) -> Node {
        let blocks = view
            .data
            .get("blocks")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        Node::new("board", Kind::Column, "")
            .children([Node::button(
                "refresh-board",
                "Refresh board",
                "refresh",
                Value::Null,
            )])
            .children((blocks.is_empty() && !view.data.is_null()).then(|| {
                Node::new("empty-board", Kind::Column, "").children([
                    Node::new("empty-title", Kind::Heading, if view.surface == "today" { "Nothing on Today yet" } else { "This board is empty" }),
                    Node::new("empty-hint", Kind::Muted, if view.surface == "today" { "Ask the agent to prepare your Today page." } else { "Ask the agent to add content to this board." }),
                ])
            }))
            .children(draw_all(blocks, "", view, 0))
    }
    fn act(&self, view: &View, action: &Action, rpc: &ScopedRpc) -> Result<Vec<Effect>, String> {
        let a = &action.value;
        let path = a["path"].as_str().unwrap_or("");
        match action.name.as_str() {
            "send" => Ok(vec![Effect::Send {
                text: a["text"].as_str().ok_or("Missing prompt")?.into(),
                force: a["force"] == true,
            }]),
            "external" => {
                let url = a.as_str().ok_or("Missing URL")?;
                if safe_url(url) {
                    Ok(vec![Effect::External(url.into())])
                } else {
                    Err("Unsafe URL".into())
                }
            }
            "tick" => {
                let block =
                    find_block(&view.data["blocks"], path).ok_or("Checklist no longer exists")?;
                let key = state_key(view, block, path);
                let i = a["index"].as_u64().ok_or("Missing item")?;
                let items = checklist_items(block);
                if i as usize >= items.len() {
                    return Err("Item no longer exists".into());
                }
                let mut ticks = ticked(view, block, path, &items);
                if ticks.contains(&i) {
                    ticks.retain(|n| *n != i);
                } else {
                    ticks.push(i);
                    ticks.sort_unstable();
                }
                let mut effects = vec![save(&key, &ticks)];
                if view.surface == "today" {
                    if let Some(id) = items[i as usize]["id"].as_str() {
                        let mut changed = serde_json::Map::new();
                        changed.insert(id.into(), json!(ticks.contains(&i)));
                        effects.push(request(
                            "refresh",
                            rpc.put::<Value>("/dashboard/state", json!({"ticks":changed}))?,
                        ));
                    }
                }
                Ok(effects)
            }
            "tab" | "select" | "table-tick" | "flip" | "step" => {
                let key = a["key"].as_str().ok_or("Missing control key")?;
                let mut effects = vec![local(key, &a["value"])];
                if let Some(path) = key.strip_suffix("/filter") {
                    effects.push(local(&format!("{path}/page"), json!(1)));
                }
                if action.name == "step" {
                    if let Some(path) = key.strip_suffix("/step") {
                        if let Some(block) = find_block(&view.data["blocks"], path) {
                            if block["type"] == "steps" {
                                let at = a["value"].as_u64().unwrap_or(0) as usize;
                                if let Some(step) = list(block, &["items", "steps"]).get(at) {
                                    let flow = word(block, &["for", "flow"]);
                                    if !flow.is_empty() {
                                        effects.push(local(
                                            &format!("flow:{flow}/active"),
                                            &step["node"],
                                        ));
                                        effects.push(local(
                                            &format!("flow:{flow}/holds"),
                                            &step["holds"],
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(effects)
            }
            "table-send" => table::send(view, path),
            "form-field" => forms::change(view, a),
            "form-submit" => forms::submit(view, path),
            "assistant-item" => {
                let id = a["id"].as_str().ok_or("Missing assistant item")?;
                let status = a["status"].as_str().ok_or("Missing item status")?;
                if !valid_id(id) || !["done", "dismissed", "pending", "suggested"].contains(&status)
                {
                    return Err("Invalid assistant item action".into());
                }
                Ok(vec![request(
                    "refresh",
                    rpc.post::<Value>(&format!("/assistant/items/{id}"), json!({"status":status}))?,
                )])
            }
            "include" => {
                let id = a.as_str().ok_or("Missing board id")?;
                board_id(id)?;
                Ok(vec![Effect::Open {
                    surface: "board".into(),
                    resource: id.into(),
                }])
            }
            "refresh" => self.load(view, rpc),
            _ => Err("Unknown GenUI action".into()),
        }
    }
}
fn board_id(id: &str) -> Result<(), String> {
    if id.len() == 8
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(())
    } else {
        Err("Invalid board id".into())
    }
}
fn safe_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "<>".contains(c))
}
fn text(v: &Value) -> String {
    if v.is_string() || v.is_number() || v.is_boolean() {
        string(v)
    } else {
        String::new()
    }
}
fn title(v: &Value) -> String {
    word(v, &["title", "caption", "label"])
}
fn named(v: &Value) -> String {
    if v.is_string() || v.is_number() {
        text(v)
    } else {
        word(v, &["text", "title", "label", "name", "front"])
    }
}
fn desc(v: &Value) -> String {
    word(
        v,
        &[
            "note",
            "subtitle",
            "description",
            "body",
            "text",
            "help",
            "why",
        ],
    )
}
fn value(v: &Value, keys: &[&str], default: f64) -> f64 {
    keys.iter().find_map(|k| v[*k].as_f64()).unwrap_or(default)
}
fn send_button(key: &str, label: String, prompt: String, force: bool) -> Node {
    Node::button(key, label, "send", json!({"text": prompt, "force": force}))
}
fn external(key: &str, label: String, url: &str) -> Node {
    if safe_url(url) {
        Node::button(key, label, "external", json!(url))
    } else {
        Node::text(key, label)
    }
}
fn draw_all(blocks: &[Value], prefix: &str, view: &View, depth: usize) -> Vec<Node> {
    blocks
        .iter()
        .take(200)
        .enumerate()
        .map(|(i, b)| draw(b, &format!("{prefix}{i}"), view, depth))
        .collect()
}
fn draw(b: &Value, path: &str, view: &View, depth: usize) -> Node {
    if depth > 12 {
        return Node::new(path, Kind::Error, "Block nesting exceeds 12 levels");
    }
    let kind = b["type"].as_str().unwrap_or("");
    let children =
        |values: &[Value]| draw_all(values, &format!("{path}.children."), view, depth + 1);
    let mut root = Node::new(path, Kind::Column, "");
    let t = title(b);
    if !t.is_empty()
        && !matches!(
            kind,
            "heading" | "stat" | "bar" | "progress" | "button" | "text" | "badge" | "link"
        )
    {
        root.children
            .push(Node::new(format!("{path}/title"), Kind::Heading, t));
    }
    match kind {
        "heading" => root.children.push(Node::new(
            format!("{path}/text"),
            Kind::Heading,
            word(b, &["text", "title"]),
        )),
        "text" | "badge" | "callout" => root.children.push(Node::new(
            format!("{path}/text"),
            if kind == "callout" {
                Kind::Callout
            } else {
                Kind::Text
            },
            word(b, &["text", "body", "title"]),
        )),
        "divider" => root
            .children
            .push(Node::new(format!("{path}/divider"), Kind::Divider, "")),
        "row" | "columns" | "grid" | "section" => {
            root.kind = if kind == "section" {
                Kind::Column
            } else {
                Kind::Row
            };
            let collapsed_key = format!("{path}/collapsed");
            if kind == "section" {
                root.children.clear();
                let collapsed = view
                    .local
                    .get(&collapsed_key)
                    .and_then(Value::as_bool)
                    .unwrap_or(b["collapsed"] == true);
                root.children.push(Node::button(
                    format!("{path}/toggle"),
                    format!("{} {}", if collapsed { "▸" } else { "▾" }, title(b)),
                    "select",
                    json!({"key": collapsed_key, "value": !collapsed}),
                ));
                if collapsed {
                    return root;
                }
            }
            root.children
                .extend(children(list(b, &["children", "blocks"])));
        }
        "tabs" => {
            let tabs = list(b, &["tabs"]);
            let key = format!("{path}/tab");
            let at = view.local.get(&key).and_then(Value::as_u64).unwrap_or(0) as usize;
            root.children
                .push(Node::new(format!("{path}/tabs"), Kind::Row, "").children(
                    tabs.iter().enumerate().map(|(i, t)| {
                        Node::new(format!("{path}/tab/{i}"), Kind::Check(at == i), named(t))
                            .action("tab", json!({"key": key, "value": i}))
                    }),
                ));
            if let Some(tab) = tabs.get(at.min(tabs.len().saturating_sub(1))) {
                root.children.extend(draw_all(
                    list(tab, &["children", "blocks"]),
                    &format!("{path}.tabs.{at}.children."),
                    view,
                    depth + 1,
                ));
            }
        }
        "stat" => root.children.push(metric(b, path)),
        "kpis" => {
            root.kind = Kind::Row;
            root.children.extend(
                list(b, &["items", "metrics"])
                    .iter()
                    .enumerate()
                    .map(|(i, k)| metric(k, &format!("{path}/{i}"))),
            );
        }
        "bar" | "progress" => {
            root.children.push(Node::new(
                format!("{path}/progress"),
                Kind::Progress {
                    value: b["value"].as_f64(),
                    max: value(b, &["goal", "max"], 100.),
                },
                format!(
                    "{}: {} / {} {}",
                    title(b),
                    string(&b["value"]),
                    value(b, &["goal", "max"], 100.),
                    text(&b["unit"])
                ),
            ));
            for (i, item) in list(b, &["steps"]).iter().enumerate() {
                root.children.push(Node::new(
                    format!("{path}/step/{i}"),
                    Kind::Muted,
                    format!("{}: {}", named(item), string(&item["at"])),
                ));
            }
            for (i, item) in list(b, &["segments"]).iter().enumerate() {
                root.children.push(Node::new(
                    format!("{path}/seg/{i}"),
                    Kind::Progress {
                        value: item["value"].as_f64(),
                        max: value(b, &["goal", "max"], 100.),
                    },
                    named(item),
                ));
            }
        }
        "button" => root.children.push(send_button(
            &format!("{path}/send"),
            named(b),
            word(b, &["run", "ask", "prompt"]),
            false,
        )),
        "actions" | "tiles" => {
            root.kind = Kind::Row;
            root.children
                .extend(
                    list(b, &["items", "actions"])
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            send_button(
                                &format!("{path}/{i}"),
                                named(a),
                                word(a, &["run", "ask", "prompt"]),
                                false,
                            )
                        }),
                );
        }
        "link" => root.children.push(external(
            &format!("{path}/link"),
            named(b),
            b["url"].as_str().unwrap_or(""),
        )),
        "source" => {
            for (i, s) in list(b, &["items", "sources"]).iter().enumerate() {
                let label = format!(
                    "{} · {} · {} · {}",
                    named(s),
                    text(&s["kind"]),
                    text(&s["accessed"]),
                    desc(s)
                );
                root.children.push(if let Some(url) = s["url"].as_str() {
                    external(&format!("{path}/{i}"), label, url)
                } else {
                    Node::text(format!("{path}/{i}"), label)
                });
            }
        }
        "image" => root.children.push(picture(b, &format!("{path}/image"))),
        "images" => {
            root.kind = Kind::Row;
            root.children.extend(
                list(b, &["images", "photos"])
                    .iter()
                    .take(12)
                    .enumerate()
                    .map(|(i, p)| picture(p, &format!("{path}/{i}"))),
            );
        }
        "table" => return table::draw(b, path, view),
        "checklist" => {
            let items = checklist_items(b);
            let ticks = ticked(view, b, path, &items);
            for (i, item) in items.iter().enumerate() {
                let label = format!(
                    "{}{}{}",
                    if b["numbered"] == true {
                        format!("{}. ", i + 1)
                    } else {
                        String::new()
                    },
                    named(item),
                    match desc(item) {
                        s if s.is_empty() => String::new(),
                        s => format!(" · {s}"),
                    }
                );
                let metadata = ["group", "owner", "state"]
                    .iter()
                    .filter_map(|k| item[*k].as_str())
                    .collect::<Vec<_>>()
                    .join(" · ");
                if !metadata.is_empty() {
                    root.children.push(Node::new(
                        format!("{path}/{i}/meta"),
                        Kind::Muted,
                        metadata,
                    ));
                }
                root.children.push(
                    Node::new(
                        format!("{path}/{i}"),
                        Kind::Check(ticks.contains(&(i as u64))),
                        label,
                    )
                    .action("tick", json!({"path":path,"index":i})),
                );
            }
        }
        "form" => return forms::draw(b, path, view),
        "chart" => root.children.push(chart(b, &format!("{path}/chart"))),
        "flow" => {
            let mut flow = Node::new(
                format!("{path}/nodes"),
                if b["direction"] == "down" {
                    Kind::Column
                } else {
                    Kind::Row
                },
                "",
            );
            let nodes = list(b, &["nodes"]);
            let flow_id = word(b, &["id"]);
            let active = view
                .local
                .get(&format!("flow:{flow_id}/active"))
                .and_then(Value::as_str);
            let holdings = view.local.get(&format!("flow:{flow_id}/holds"));
            for (i, n) in nodes.iter().enumerate() {
                if i > 0 {
                    flow.children.push(Node::text(
                        format!("{path}/arrow/{i}"),
                        if b["direction"] == "down" {
                            "↓"
                        } else {
                            "→"
                        },
                    ));
                }
                flow.children.push(
                    Node::new(
                        format!("{path}/{i}"),
                        Kind::Callout,
                        format!(
                            "{}{}",
                            if active == n["id"].as_str() && active.is_some() {
                                "▶ "
                            } else {
                                ""
                            },
                            named(n)
                        ),
                    )
                    .children([
                        Node::text(format!("{path}/{i}/note"), desc(n)),
                        Node::text(
                            format!("{path}/{i}/holds"),
                            holdings
                                .and_then(|v| n["id"].as_str().and_then(|id| v[id].as_array()))
                                .map(Vec::as_slice)
                                .unwrap_or_else(|| list(n, &["holds"]))
                                .iter()
                                .map(named)
                                .collect::<Vec<_>>()
                                .join(" · "),
                        ),
                    ]),
                );
            }
            root.children.push(flow);
            for (i, g) in list(b, &["groups"]).iter().enumerate() {
                root.children.push(Node::text(
                    format!("{path}/group/{i}"),
                    format!("{} ×{}", named(g), string(&g["count"])),
                ));
            }
        }
        "flip" => {
            for (i, c) in list(b, &["cards"]).iter().enumerate() {
                let key = format!("{path}/flip/{i}");
                let flipped = view.local.get(&key) == Some(&Value::Bool(true));
                root.children.push(Node::button(
                    format!("{path}/{i}"),
                    if flipped {
                        word(c, &["back", "answer"])
                    } else {
                        word(c, &["front", "question"])
                    },
                    "flip",
                    json!({"key":key,"value":!flipped}),
                ));
            }
        }
        "steps" | "layers" => {
            let items = list(
                b,
                if kind == "steps" {
                    &["items", "steps"]
                } else {
                    &["layers", "levels"]
                },
            );
            let key = format!("{path}/step");
            let at = view.local.get(&key).and_then(Value::as_u64).unwrap_or(0) as usize;
            root.children.push(
                Node::new(format!("{path}/choices"), Kind::Row, "").children(
                    items.iter().enumerate().map(|(i, item)| {
                        Node::new(format!("{path}/{i}"), Kind::Check(i == at), named(item))
                            .action("step", json!({"key":key,"value":i}))
                    }),
                ),
            );
            if let Some(item) = items.get(at) {
                root.children
                    .push(Node::text(format!("{path}/detail"), desc(item)));
                if item["image"].is_string() {
                    root.children.push(picture(
                        &json!({"url":item["image"]}),
                        &format!("{path}/image"),
                    ));
                }
            }
        }
        "heatmap" => {
            let cols = list(b, &["cols", "columns"]);
            root.children.push(
                Node::new(format!("{path}/header"), Kind::TableRow, "").children(
                    std::iter::once(Node::text(format!("{path}/blank"), "")).chain(
                        cols.iter()
                            .enumerate()
                            .map(|(i, c)| Node::text(format!("{path}/h{i}"), text(c))),
                    ),
                ),
            );
            for (i, row) in list(b, &["values"]).iter().enumerate() {
                root.children.push(
                    Node::new(format!("{path}/{i}"), Kind::TableRow, "").children(
                        std::iter::once(Node::text(
                            format!("{path}/{i}/label"),
                            list(b, &["rows"]).get(i).map(text).unwrap_or_default(),
                        ))
                        .chain(
                            row.as_array()
                                .into_iter()
                                .flatten()
                                .enumerate()
                                .map(|(j, v)| {
                                    Node::new(format!("{path}/{i}/{j}"), Kind::Metric, string(v))
                                }),
                        ),
                    ),
                );
            }
        }
        "streak" => {
            root.children.push(Node::new(
                format!("{path}/count"),
                Kind::Metric,
                format!("{} {}", string(&b["count"]), word(b, &["unit"])),
            ));
            root.children
                .push(Node::new(format!("{path}/days"), Kind::Row, "").children(
                    list(b, &["days"]).iter().enumerate().map(|(i, d)| {
                        Node::new(
                            format!("{path}/{i}"),
                            Kind::Check(d["done"] == true),
                            format!("{} {}", named(d), text(&d["date"])),
                        )
                    }),
                ));
        }
        "weather" | "briefing" => {
            root.children.push(Node::new(
                format!("{path}/weather"),
                Kind::Metric,
                format!(
                    "{} {} {}°",
                    word(b, &["greeting", "place"]),
                    word(b, &["condition", "date"]),
                    string(&b["temp"])
                ),
            ));
            if kind == "briefing" {
                root.children.push(Node::text(
                    format!("{path}/counts"),
                    format!(
                        "{} need you · {} handled · {} overdue",
                        string(&b["counts"]["need"]),
                        string(&b["counts"]["handled"]),
                        string(&b["counts"]["overdue"])
                    ),
                ));
            } else if b["high"].is_number() || b["low"].is_number() {
                root.children.push(Node::text(
                    format!("{path}/range"),
                    format!("High {}° · Low {}°", string(&b["high"]), string(&b["low"])),
                ));
            }
        }
        "prepared" => {
            for (gi, g) in list(b, &["groups"]).iter().take(2).enumerate() {
                root.children
                    .push(Node::new(format!("{path}/g{gi}"), Kind::Heading, named(g)));
                let ideas = list(g, &["ideas"])
                    .iter()
                    .take(4)
                    .enumerate()
                    .map(|(i, idea)| {
                        let key = format!("{path}/g{gi}/{i}");
                        let mut card = Node::new(&key, Kind::Column, "").children([
                            picture(&json!({"url":idea["photo"]}), &format!("{key}/photo")),
                            send_button(&format!("{key}/ask"), named(idea), named(idea), false),
                            Node::new(format!("{key}/note"), Kind::Muted, desc(idea)),
                        ]);
                        if let Some(url) = idea["link"].as_str() {
                            card.children.push(external(
                                &format!("{key}/link"),
                                "Open source".into(),
                                url,
                            ));
                        }
                        card
                    })
                    .collect::<Vec<_>>();
                root.children
                    .push(Node::new(format!("{path}/g{gi}/ideas"), Kind::Row, "").children(ideas));
                let ask = &g["ask"];
                if ask["text"].is_string() {
                    root.children.push(send_button(
                        &format!("{path}/g{gi}/send"),
                        named(ask),
                        text(&ask["text"]),
                        false,
                    ));
                }
            }
        }
        "timeline" | "calendar" | "upnext" | "list" | "tracker" => {
            if let Some(date) = b["date"].as_str() {
                root.children
                    .push(Node::new(format!("{path}/date"), Kind::Metric, date));
            }
            let groups = list(b, &["groups"]);
            if !groups.is_empty() {
                for (i, g) in groups.iter().enumerate() {
                    root.children
                        .push(Node::new(format!("{path}/g{i}"), Kind::Heading, named(g)));
                    root.children
                        .extend(detail_rows(list(g, &["items"]), &format!("{path}/g{i}")));
                }
            }
            root.children
                .extend(detail_rows(list(b, &["items", "events", "need"]), path));
            root.children.extend(detail_rows(
                list(b, &["handled"]),
                &format!("{path}/handled"),
            ));
            if kind == "tracker" {
                for (group, statuses) in [
                    ("need", &["done", "dismissed"][..]),
                    ("handled", &["suggested"][..]),
                ] {
                    for (i, item) in list(b, &[group]).iter().enumerate() {
                        if let Some(id) = item["id"].as_str() {
                            root.children.push(
                                Node::new(format!("{path}/{group}/{i}/actions"), Kind::Row, "")
                                    .children(statuses.iter().map(|status| {
                                        Node::button(
                                            format!("{path}/{group}/{i}/{status}"),
                                            format!(
                                                "{}: {}",
                                                if *status == "suggested" {
                                                    "Reopen"
                                                } else {
                                                    status
                                                },
                                                named(item)
                                            ),
                                            "assistant-item",
                                            json!({"id":id,"status":status}),
                                        )
                                    })),
                            );
                        }
                    }
                }
            }
            if kind == "calendar" {
                root.children
                    .push(Node::new(format!("{path}/week"), Kind::Row, "").children(
                        list(b, &["week"]).iter().enumerate().map(|(i, day)| {
                            Node::text(
                                format!("{path}/week/{i}"),
                                format!(
                                    "{} · {} events",
                                    text(&day["date"]),
                                    string(&day["count"])
                                ),
                            )
                        }),
                    ));
            }
            let ask = word(b, &["ask", "run"]);
            if !ask.is_empty() {
                root.children
                    .push(send_button(&format!("{path}/ask"), ask.clone(), ask, false));
            }
        }
        "calculator" | "simulate" => return formula::draw(b, path, view),
        // Includes (including market_history boards) are normally expanded by show_blocks
        // before storage. A residual include still opens its address through the same door.
        "include" => root.children.push(Node::button(
            format!("{path}/include"),
            format!("Open board {}", text(&b["id"])),
            "include",
            b["id"].clone(),
        )),
        _ => root.children.push(Node::new(
            format!("{path}/unsupported"),
            Kind::Error,
            format!("Unsupported block: {kind}"),
        )),
    }
    root
}
fn metric(b: &Value, path: &str) -> Node {
    let mut root = Node::new(path, Kind::Column, "").children([
        Node::new(format!("{path}/label"), Kind::Muted, named(b)),
        Node::new(
            format!("{path}/value"),
            Kind::Metric,
            format!("{} {}", string(&b["value"]), text(&b["unit"])),
        ),
    ]);
    let change = b["previous"]
        .as_f64()
        .zip(b["value"].as_f64())
        .and_then(|(p, v)| {
            if b["unit"] == "%" || b["change_unit"] == "pt" {
                Some(v - p)
            } else if p == 0. {
                None
            } else {
                Some((v - p) / p.abs() * 100.)
            }
        })
        .or(b["change"].as_f64());
    if let Some(change) = change {
        root.children.push(Node::new(
            format!("{path}/change"),
            Kind::Muted,
            format!(
                "{change:+.2}{}",
                if b["unit"] == "%" || b["change_unit"] == "pt" {
                    " pt"
                } else {
                    "%"
                }
            ),
        ));
    }
    root
}
fn picture(b: &Value, path: &str) -> Node {
    let url = word(b, &["url", "src"]);
    Node::new(
        path,
        if url.starts_with("https://") && safe_url(&url) {
            Kind::Image { url }
        } else {
            Kind::Error
        },
        word(b, &["caption", "alt", "title", "source"]),
    )
}
fn series_label(series: &Value, chart: &Value) -> String {
    let unit = text(&chart["unit"]);
    if unit.is_empty() {
        named(series)
    } else {
        format!("{} ({unit})", named(series))
    }
}
fn chart(b: &Value, path: &str) -> Node {
    Node::new(
        path,
        Kind::Chart {
            kind: word(b, &["kind"]),
            labels: list(b, &["x"]).iter().map(string).collect(),
            series: list(b, &["series"])
                .iter()
                .map(|s| Series {
                    name: series_label(s, b),
                    values: list(s, &["data"]).iter().map(Value::as_f64).collect(),
                })
                .collect(),
        },
        title(b),
    )
}
fn detail_rows(items: &[Value], path: &str) -> Vec<Node> {
    let max = items
        .iter()
        .filter_map(|v| v["bar"].as_f64())
        .fold(1., f64::max);
    items
        .iter()
        .take(100)
        .enumerate()
        .map(|(i, v)| {
            let key = format!("{path}/{i}");
            let heading = format!(
                "{} {} {}",
                word(v, &["time", "start", "date"]),
                named(v),
                word(v, &["value", "amount"])
            );
            let mut node = Node::new(&key, Kind::Column, "").children([
                Node::text(format!("{key}/title"), heading),
                Node::new(format!("{key}/note"), Kind::Muted, desc(v)),
            ]);
            let metadata = ["end", "place", "location", "stateText", "state", "source"]
                .iter()
                .filter_map(|k| v[*k].as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            if !metadata.is_empty() {
                node.children
                    .push(Node::new(format!("{key}/metadata"), Kind::Muted, metadata));
            }
            if let Some(bar) = v["bar"].as_f64() {
                node.children.push(Node::new(
                    format!("{key}/bar"),
                    Kind::Progress {
                        value: Some(bar),
                        max,
                    },
                    text(&v["value"]),
                ));
            }
            let ask = word(v, &["ask", "run"]);
            if !ask.is_empty() {
                node.children
                    .push(send_button(&format!("{key}/ask"), ask.clone(), ask, false));
            }
            node
        })
        .collect()
}

fn checklist_items(b: &Value) -> Vec<Value> {
    let mut items = list(b, &["items", "tasks", "steps"]).to_vec();
    for group in list(b, &["groups"]) {
        for item in list(group, &["items"]) {
            let mut item = if item.is_string() {
                json!({"text":item})
            } else {
                item.clone()
            };
            item["group"] = json!(named(group));
            items.push(item);
        }
    }
    items.truncate(40);
    items
}
fn ticked(view: &View, b: &Value, path: &str, items: &[Value]) -> Vec<u64> {
    view.saved
        .get(&state_key(view, b, path))
        .and_then(Value::as_array)
        .map(|t| {
            t.iter()
                .filter_map(Value::as_u64)
                .filter(|i| (*i as usize) < items.len())
                .collect()
        })
        .unwrap_or_else(|| {
            items
                .iter()
                .enumerate()
                .filter(|(_, i)| i["done"] == true || i["state"] == "done")
                .map(|(i, _)| i as u64)
                .collect()
        })
}
/// Positional keys retain the original board wire contract. Updated boards use
/// an own-content identity so a new occupant cannot inherit another block's ticks.
fn state_key(view: &View, _b: &Value, path: &str) -> String {
    if view.data["version"].as_u64().unwrap_or(1) < 2 {
        return path.into();
    }
    identity::key(view, path)
}
fn find_block<'a>(blocks: &'a Value, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let first = parts.next()?.parse::<usize>().ok()?;
    let mut block = blocks.get(first)?;
    while let Some(part) = parts.next() {
        block = if let Ok(i) = part.parse::<usize>() {
            block.get(i)?
        } else {
            block.get(part)?
        };
    }
    Some(block)
}
