//! Port of hermes-genui's catalog and board/state doors. No browser runtime.
mod app;
mod forms;
mod formula;
mod identity;
pub use formula::evaluate as evaluate_formula;
mod table;
mod visuals;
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
    "app",
    "drawing",
    "mockup",
    "draft",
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
    #[serde(default)]
    pub follow_ups: Value,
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
        let mut effects = vec![request("data", rpc.get::<Board>(&path)?)];
        // The saved ticks and answers did not load with the board: ask for them again too.
        if view.surface != "today" && view.local.get("state-unavailable") == Some(&json!(true)) {
            effects.push(request(
                "saved",
                rpc.get::<BoardState>(&format!("{path}/state"))?,
            ));
        }
        Ok(effects)
    }
    fn render(&self, view: &View) -> Node {
        let blocks = view
            .data
            .get("blocks")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        Node::new("board", Kind::Column, "")
            .children((blocks.is_empty() && !view.data.is_null()).then(|| {
                Node::new("empty-board", Kind::Column, "").children([
                    Node::new(
                        "empty-title",
                        Kind::Heading,
                        if view.surface == "today" {
                            "Nothing on Today yet"
                        } else {
                            "This board is empty"
                        },
                    ),
                    Node::new(
                        "empty-hint",
                        Kind::Muted,
                        if view.surface == "today" {
                            "Ask the agent to prepare your Today page."
                        } else {
                            "Ask the agent to add content to this board."
                        },
                    ),
                ])
            }))
            .children(draw_all(blocks, "", view, 0))
            .children(follow_ups(&view.data["follow_ups"]))
            // Boards refresh themselves every few seconds; a board opened on its own keeps
            // the manual door, quietly, last. Inside a reply it is only noise.
            .children((view.surface != "blocks").then(|| {
                Node::new("refresh-board", Kind::Ghost, "Refresh board")
                    .icon("retry")
                    .tooltip("Refresh board")
                    .action("refresh", Value::Null)
            }))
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
            "draft-edit" | "draft-send" | "draft-copy" => visuals::act(view, &action.name, a),
            "app-set" => app::set(view, a),
            "app-press" => app::press(view, a),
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
/// What the board suggests asking next, as a row of buttons under it.
fn follow_ups(ups: &Value) -> Option<Node> {
    let buttons: Vec<_> = ups
        .as_array()?
        .iter()
        .take(4)
        .enumerate()
        .filter_map(|(i, up)| {
            let prompt = word(up, &["run", "ask", "prompt"]);
            (!prompt.is_empty())
                .then(|| send_button(&format!("follow-up/{i}"), named(up), prompt, false))
        })
        .collect();
    (!buttons.is_empty()).then(|| Node::new("follow-ups", Kind::Row, "").children(buttons))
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
    let mut root = Node::new(
        path,
        if CARDED.contains(&kind) {
            Kind::Card
        } else {
            Kind::Column
        },
        "",
    );
    let t = title(b);
    if !t.is_empty()
        && !matches!(
            kind,
            "heading"
                | "stat"
                | "bar"
                | "progress"
                | "button"
                | "text"
                | "badge"
                | "link"
                | "chart"
                | "callout"
        )
    {
        root.children
            .push(Node::new(format!("{path}/title"), Kind::Heading, t.clone()));
    }
    match kind {
        "heading" => root.children.push(Node::new(
            format!("{path}/text"),
            if depth == 0 {
                Kind::Title
            } else {
                Kind::Heading
            },
            word(b, &["text", "title"]),
        )),
        "callout" => root.children.push(
            Node::new(
                format!("{path}/text"),
                Kind::Note {
                    tone: word(b, &["tone", "kind"]),
                },
                word(b, &["text", "body"]),
            )
            .children(
                (!t.is_empty())
                    .then(|| Node::new(format!("{path}/title"), Kind::Heading, t.clone())),
            ),
        ),
        "text" | "badge" => root.children.push(Node::new(
            format!("{path}/text"),
            match kind {
                "badge" => Kind::Badge {
                    tone: word(b, &["tone"]),
                },
                _ => Kind::Text,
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
                root.children.push(
                    Node::new(format!("{path}/toggle"), Kind::Heading, title(b))
                        .action("select", json!({"key": collapsed_key, "value": !collapsed}))
                        .icon(if collapsed {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        }),
                );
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
                        Node::new(format!("{path}/tab/{i}"), Kind::Tab(at == i), named(t))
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
            let max = value(b, &["goal", "max"], 100.);
            let unit = text(&b["unit"]);
            root.children.push(Node::new(
                format!("{path}/progress"),
                Kind::Meter {
                    label: title(b),
                    value: b["value"].as_f64(),
                    max,
                    shown: b["value"]
                        .as_f64()
                        .map(|v| amount(v, &unit))
                        .unwrap_or_default(),
                    goal: amount(max, &unit),
                    marks: list(b, &["steps"])
                        .iter()
                        .filter_map(|m| {
                            Some(Mark {
                                label: named(m),
                                at: m["at"].as_f64()?,
                            })
                        })
                        .collect(),
                    segments: list(b, &["segments"])
                        .iter()
                        .filter_map(|m| {
                            let v = m["value"].as_f64()?;
                            Some(Segment {
                                label: named(m),
                                value: v,
                                shown: amount(v, &unit),
                                tone: text(&m["tone"]),
                            })
                        })
                        .collect(),
                },
                format!("{}: {} / {} {}", title(b), string(&b["value"]), max, unit),
            ));
        }
        "button" => root.children.push(send_button(
            &format!("{path}/send"),
            named(b),
            word(b, &["run", "ask", "prompt"]),
            false,
        )),
        "actions" => {
            root.kind = Kind::Row;
            root.children
                .extend(
                    list(b, &["items", "actions"])
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let mut button = send_button(
                                &format!("{path}/{i}"),
                                named(a),
                                word(a, &["run", "ask", "prompt"]),
                                false,
                            );
                            // The first is the recommended one: the board's single filled action.
                            if i == 0 {
                                button.kind = Kind::Primary;
                            }
                            button
                        }),
                );
        }
        "tiles" => {
            root.kind = Kind::Row;
            root.children
                .extend(
                    list(b, &["items", "actions"])
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let prompt = word(a, &["run", "ask", "prompt"]);
                            let mut tile = Node::new(
                                format!("{path}/{i}"),
                                Kind::Tile {
                                    marker: String::new(),
                                    active: false,
                                },
                                named(a),
                            )
                            .children(subtitle(a, &format!("{path}/{i}")));
                            if let Some(icon) = a["icon"].as_str() {
                                tile.icon = Some(icon.into());
                            }
                            if !prompt.is_empty() {
                                tile = tile.action("send", json!({"text": prompt, "force": false}));
                            }
                            tile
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
                let key = format!("{path}/{i}");
                let meta = [text(&s["kind"]), text(&s["accessed"]), desc(s)]
                    .into_iter()
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                root.children
                    .push(Node::new(&key, Kind::Group, label).children([
                        if let Some(url) = s["url"].as_str() {
                            link(&format!("{key}/link"), named(s), url)
                        } else {
                            Node::new(format!("{key}/name"), Kind::Text, named(s))
                        },
                        Node::new(format!("{key}/meta"), Kind::Muted, meta),
                    ]));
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
            let mut rows = Node::new(format!("{path}/items"), Kind::Group, "");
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
                        s if s.is_empty() || s == named(item) => String::new(),
                        s => format!(" · {s}"),
                    }
                );
                rows.children.push(
                    Node::new(
                        format!("{path}/{i}"),
                        Kind::Check(ticks.contains(&(i as u64))),
                        label,
                    )
                    .action("tick", json!({"path":path,"index":i}))
                    .children(["group", "owner", "state"].iter().filter_map(|k| {
                        let label = item[*k].as_str()?;
                        Some(Node::new(
                            format!("{path}/{i}/{k}"),
                            Kind::Badge {
                                tone: match label {
                                    "active" => "accent",
                                    "blocked" | "late" => "bad",
                                    _ => "",
                                }
                                .into(),
                            },
                            label,
                        ))
                    })),
                );
            }
            if items.is_empty() {
                rows.children.push(nothing(path));
            }
            root.children.push(rows);
        }
        "form" => return forms::draw(b, path, view),
        "app" => return app::draw(b, path, view),
        "chart" => root.children.push(chart(b, &format!("{path}/chart"))),
        "flow" => {
            let mut flow = Node::new(
                format!("{path}/nodes"),
                if b["direction"] == "down" {
                    Kind::Group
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
            // One quiet marker per step: its number. A label that already starts with
            // one ("1. Atlas") gives it up to the marker instead of showing it twice.
            for (i, n) in nodes.iter().enumerate() {
                let (number, label) = numbered(&named(n), i + 1);
                let on = active.is_some() && active == n["id"].as_str();
                let holds = holdings
                    .and_then(|v| n["id"].as_str().and_then(|id| v[id].as_array()))
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| list(n, &["holds"]));
                let note = desc(n);
                flow.children.push(
                    Node::new(
                        format!("{path}/{i}"),
                        Kind::Tile {
                            marker: number,
                            active: on,
                        },
                        label,
                    )
                    .children(
                        (!note.is_empty()).then(|| Node::text(format!("{path}/{i}/note"), note)),
                    )
                    .children([chips(holds, &format!("{path}/{i}/holds"))]),
                );
            }
            root.children.push(flow);
            for (i, g) in list(b, &["groups"]).iter().enumerate() {
                let members: Vec<String> = list(g, &["nodes"])
                    .iter()
                    .filter_map(|id| {
                        nodes
                            .iter()
                            .find(|n| n["id"] == *id)
                            .map(|n| numbered(&named(n), 0).1)
                    })
                    .collect();
                root.children.push(Node::new(
                    format!("{path}/group/{i}"),
                    Kind::Muted,
                    match (members.is_empty(), g["count"].as_u64()) {
                        (false, Some(n)) => {
                            format!("{}: {} runs {n} times", named(g), members.join(", "))
                        }
                        (false, None) => format!("{}: {}", named(g), members.join(", ")),
                        (true, Some(n)) => format!("{} ×{n}", named(g)),
                        (true, None) => named(g),
                    },
                ));
            }
        }
        "flip" => {
            let mut cards = Node::new(format!("{path}/cards"), Kind::Row, "");
            for (i, c) in list(b, &["cards"]).iter().enumerate() {
                let key = format!("{path}/flip/{i}");
                let flipped = view.local.get(&key) == Some(&Value::Bool(true));
                cards.children.push(
                    Node::new(
                        format!("{path}/{i}"),
                        Kind::Tile {
                            marker: String::new(),
                            active: flipped,
                        },
                        if flipped {
                            word(c, &["back", "answer"])
                        } else {
                            word(c, &["front", "question"])
                        },
                    )
                    .tooltip(if flipped {
                        "Show the question"
                    } else {
                        "Show the answer"
                    })
                    .action("flip", json!({"key":key,"value":!flipped})),
                );
            }
            root.children.push(cards);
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
                        Node::new(
                            format!("{path}/{i}"),
                            Kind::Tab(i == at),
                            word(item, &["title", "label", "name", "text"]),
                        )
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
            let rows: Vec<String> = list(b, &["rows"]).iter().map(text).collect();
            let cols: Vec<String> = list(b, &["cols", "columns"]).iter().map(text).collect();
            root.children.push(Node::new(
                format!("{path}/grid"),
                Kind::Heat {
                    values: list(b, &["values"])
                        .iter()
                        .map(|r| {
                            r.as_array()
                                .into_iter()
                                .flatten()
                                .map(Value::as_f64)
                                .collect()
                        })
                        .collect(),
                    unit: text(&b["unit"]),
                    cols: cols.clone(),
                    rows: rows.clone(),
                },
                format!("{} × {}", rows.join(" "), cols.join(" ")),
            ));
        }
        "streak" => {
            let days: Vec<Day> = list(b, &["days"])
                .iter()
                .map(|d| Day {
                    label: named(d),
                    sub: text(&d["date"]),
                    done: d["done"] == true,
                    today: d["today"] == true,
                    count: 0,
                })
                .collect();
            let unit = match word(b, &["unit"]) {
                u if u.is_empty() => "day streak".into(),
                u => u,
            };
            root.children.push(Node::new(
                format!("{path}/count"),
                Kind::Streak {
                    count: string(&b["count"]),
                    unit: unit.clone(),
                    days: days.clone(),
                },
                format!(
                    "{} {unit} · {}",
                    string(&b["count"]),
                    days.iter()
                        .map(|d| d.label.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
            ));
        }
        "weather" | "briefing" => {
            root.children.push(Node::new(
                format!("{path}/weather"),
                if kind == "weather" {
                    Kind::Weather {
                        place: word(b, &["place"]),
                        condition: word(b, &["condition"]),
                        temp: string(&b["temp"]),
                        high: b["high"].as_f64(),
                        low: b["low"].as_f64(),
                        now: b["temp"].as_f64(),
                    }
                } else {
                    Kind::Metric
                },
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
            let style = match kind {
                "timeline" | "calendar" => "time",
                "upnext" => "event",
                "list" if b["ranked"] == true => "rank",
                _ => "plain",
            };
            if let Some(date) = b["date"].as_str() {
                root.children.push(Node::new(
                    format!("{path}/date"),
                    Kind::Heading,
                    long_date(date).unwrap_or_else(|| date.into()),
                ));
            }
            if kind == "calendar" && !list(b, &["week"]).is_empty() {
                let today = b["date"].as_str();
                let days: Vec<Day> = list(b, &["week"])
                    .iter()
                    .map(|day| {
                        let date = text(&day["date"]);
                        let parts = ymd(&date);
                        Day {
                            label: parts
                                .map(|(y, m, d)| WEEKDAYS[weekday(y, m, d)][..3].to_string())
                                .unwrap_or_default(),
                            sub: parts.map(|p| p.2.to_string()).unwrap_or(date.clone()),
                            done: false,
                            today: today == Some(date.as_str()),
                            count: day["count"].as_u64().unwrap_or(0) as u32,
                        }
                    })
                    .collect();
                root.children.push(Node::new(
                    format!("{path}/week"),
                    Kind::Week { days },
                    list(b, &["week"])
                        .iter()
                        .map(|day| {
                            format!("{} · {} events", text(&day["date"]), string(&day["count"]))
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
            }
            let groups = list(b, &["groups"]);
            if !groups.is_empty() {
                for (i, g) in groups.iter().enumerate() {
                    root.children
                        .push(Node::new(format!("{path}/g{i}"), Kind::Label, named(g)));
                    root.children.push(detail_rows(
                        list(g, &["items"]),
                        &format!("{path}/g{i}"),
                        style,
                    ));
                }
            }
            for (items, path) in [
                (list(b, &["items", "events", "need"]), path.to_string()),
                (list(b, &["handled"]), format!("{path}/handled")),
            ] {
                if !items.is_empty() {
                    root.children.push(detail_rows(items, &path, style));
                }
            }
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
            if root.children.iter().all(|n| n.kind == Kind::Heading) {
                root.children.push(nothing(path));
            }
            let ask = word(b, &["ask", "run"]);
            if !ask.is_empty() {
                root.children
                    .push(send_button(&format!("{path}/ask"), ask.clone(), ask, false));
            }
        }
        "drawing" => return visuals::drawing(b, path),
        "mockup" => return visuals::mockup(b, path),
        "draft" => return visuals::draft(b, path, view),
        "calculator" | "simulate" => return formula::draw(b, path, view),
        // Includes (including market_history boards) are normally expanded by show_blocks
        // before storage. A residual include still opens its address through the same door.
        "include" => root.children.push(Node::button(
            format!("{path}/include"),
            format!("Open board {}", text(&b["id"])),
            "include",
            b["id"].clone(),
        )),
        // A newer kind of picture still says in words what it shows.
        _ if !text(&b["alt"]).is_empty() => root
            .children
            .push(Node::text(format!("{path}/alt"), text(&b["alt"]))),
        _ => root.children.push(Node::new(
            format!("{path}/unsupported"),
            Kind::Error,
            format!("Unsupported block: {kind}"),
        )),
    }
    root
}
/// Blocks that sit on their own card, title inside. The rest are loose text,
/// layout, or widgets that draw their own card (stat, meter, streak, heatmap, weather).
const CARDED: &[&str] = &[
    "flow",
    "steps",
    "layers",
    "source",
    "checklist",
    "timeline",
    "calendar",
    "upnext",
    "list",
    "tracker",
    "flip",
    "prepared",
    "briefing",
    "heatmap",
];
/// "1. Atlas" → ("1", "Atlas"); "Tokens" at step 2 → ("2", "Tokens").
fn numbered(label: &str, step: usize) -> (String, String) {
    let digits: String = label.chars().take_while(char::is_ascii_digit).collect();
    let rest = &label[digits.len()..];
    match rest.strip_prefix(['.', ')']) {
        Some(tail) if !digits.is_empty() && tail.starts_with(' ') && !tail.trim().is_empty() => {
            (digits, tail.trim().to_string())
        }
        _ => (step.to_string(), label.to_string()),
    }
}
/// Neutral chips; the plain reading ("names · commands") stays on the node. A chip the
/// author marked `"tone": "accent"` keeps that one emphasis.
fn chips(items: &[Value], key: &str) -> Node {
    let items: Vec<(String, bool)> = items
        .iter()
        .take(40)
        .map(|c| (named(c), c["tone"] == "accent"))
        .filter(|(w, _)| !w.is_empty())
        .collect();
    let reading = items
        .iter()
        .map(|(w, _)| w.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    Node::new(key, Kind::Chips, reading).children(items.into_iter().enumerate().map(
        |(i, (w, accent))| {
            Node::new(
                format!("{key}/{i}"),
                Kind::Badge {
                    tone: if accent {
                        "accent".into()
                    } else {
                        String::new()
                    },
                },
                w,
            )
        },
    ))
}
/// An empty list or checklist says so in one line instead of showing a bare title.
fn nothing(path: &str) -> Node {
    Node::new(format!("{path}/empty"), Kind::Muted, "Nothing here yet.")
}
/// A tile's second line, when the block gives one.
fn subtitle(v: &Value, key: &str) -> Option<Node> {
    let note = word(v, &["subtitle", "note", "description"]);
    (!note.is_empty()).then(|| Node::new(format!("{key}/note"), Kind::Muted, note))
}
fn metric(b: &Value, path: &str) -> Node {
    let points = b["unit"] == "%" || b["change_unit"] == "pt";
    let change = b["previous"]
        .as_f64()
        .zip(b["value"].as_f64())
        .and_then(|(p, v)| {
            if points {
                Some(v - p)
            } else if p == 0. {
                None
            } else {
                Some((v - p) / p.abs() * 100.)
            }
        })
        .or(b["change"].as_f64());
    let direction = change.map_or(0, |c| {
        if c > 0. {
            1
        } else if c < 0. {
            -1
        } else {
            0
        }
    });
    let unit = text(&b["unit"]);
    let (prefix, suffix) = split_unit(&unit);
    Node::new(
        path,
        Kind::Stat {
            label: named(b),
            value: b["value"]
                .as_f64()
                .map(pretty)
                .unwrap_or_else(|| string(&b["value"])),
            prefix,
            unit: suffix,
            delta: change.map(|c| format!("{c:+.2}{}", if points { " pt" } else { "%" })),
            tone: if b["invert_tone"] == true || b["invert"] == true {
                -direction
            } else {
                direction
            },
            direction,
            spark: list(b, &["spark", "history", "trend", "sparkline"])
                .iter()
                .filter_map(Value::as_f64)
                .collect(),
        },
        format!("{} {}", string(&b["value"]), unit),
    )
}
/// "72275" reads as "72,275"; fractions keep at most two places.
pub(crate) fn pretty(n: f64) -> String {
    let plain = if n.fract().abs() < 1e-9 {
        format!("{n:.0}")
    } else {
        let s = format!("{n:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    grouped(&plain)
}
/// At exactly `decimals` places, grouped: (1234.5, 2) → "1,234.50".
pub(crate) fn fixed(n: f64, decimals: u8) -> String {
    let plain = format!("{n:.*}", usize::from(decimals.min(6)));
    // "-0.00" reads as a loss of nothing.
    let plain = if plain
        .trim_start_matches('-')
        .chars()
        .all(|c| c == '0' || c == '.')
    {
        plain.trim_start_matches('-').to_string()
    } else {
        plain
    };
    grouped(&plain)
}
fn grouped(fixed: &str) -> String {
    let (whole, fraction) = fixed.split_once('.').unwrap_or((fixed, ""));
    let (sign, digits) = whole
        .strip_prefix('-')
        .map_or(("", whole), |digits| ("-", digits));
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    if fraction.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{fraction}")
    }
}
/// A leading currency sign goes before the number; the rest trails it.
fn split_unit(unit: &str) -> (String, String) {
    match unit.chars().next() {
        Some(c) if "₹$€£¥".contains(c) => {
            (c.to_string(), unit[c.len_utf8()..].trim().to_string())
        }
        _ => (String::new(), unit.to_string()),
    }
}
pub(crate) fn amount(n: f64, unit: &str) -> String {
    with_unit(&pretty(n), unit)
}
/// A printed number with its unit around it.
fn with_unit(number: &str, unit: &str) -> String {
    let (prefix, suffix) = split_unit(unit);
    let gap = if suffix.is_empty() || suffix == "%" {
        ""
    } else {
        " "
    };
    format!("{prefix}{number}{gap}{suffix}")
}
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
fn ymd(date: &str) -> Option<(i32, u32, u32)> {
    let mut parts = date.get(..10)?.split('-');
    let y = parts.next()?.parse().ok()?;
    let m = parts.next()?.parse().ok()?;
    let d = parts.next()?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}
/// Sakamoto: 0 is Sunday.
fn weekday(y: i32, m: u32, d: u32) -> usize {
    let y = if m < 3 { y - 1 } else { y };
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][m as usize - 1];
    (y + y / 4 - y / 100 + y / 400 + t + d as i32).rem_euclid(7) as usize
}
fn long_date(date: &str) -> Option<String> {
    let (y, m, d) = ymd(date)?;
    Some(format!(
        "{}, {d} {}",
        WEEKDAYS[weekday(y, m, d)],
        MONTHS[m as usize - 1]
    ))
}
fn link(key: &str, label: String, url: &str) -> Node {
    let mut node = external(key, label, url);
    if node.action.is_some() {
        node.kind = Kind::Ghost;
        node.icon = Some("globe".into());
    }
    node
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
const CHART_KINDS: [&str; 12] = [
    "line",
    "bar",
    "area",
    "stacked",
    "hbar",
    "combo",
    "pie",
    "donut",
    "scatter",
    "waterfall",
    "histogram",
    "range",
];
/// The kind the reference reader draws for the name written (blocks/chart.py chart_kind):
/// "Donut" → donut, "stacked_bar" → stacked, "hist" → histogram, anything unknown → line.
fn chart_kind(name: &str) -> String {
    let plain: String = name
        .to_lowercase()
        .chars()
        .filter(|c| !" _-".contains(*c))
        .collect();
    if CHART_KINDS.contains(&plain.as_str()) {
        return plain;
    }
    match plain.as_str() {
        "doughnut" => "donut",
        "stackedbar" => "stacked",
        "horizontalbar" | "barh" => "hbar",
        "hist" => "histogram",
        "rangebar" | "floatingbar" => "range",
        _ => "line",
    }
    .into()
}
/// A scatter's series: each point's y, with its numeric x beside it, and the
/// first series' point names (for a selected point's readout). Points may sit on
/// the series or, for one series, on the block.
fn scatter_series(b: &Value) -> (Vec<String>, Vec<Series>) {
    let mut series: Vec<Value> = list(b, &["series"]).iter().take(2).cloned().collect();
    if series.is_empty() {
        series.push(json!({}));
    }
    if series[0]["points"].is_null() && b["points"].is_array() {
        series[0]["points"] = b["points"].clone();
    }
    let points = |s: &Value| -> Vec<Value> {
        list(s, &["points"])
            .iter()
            .filter(|p| p["x"].as_f64().is_some())
            .take(200)
            .cloned()
            .collect()
    };
    let labels = points(&series[0])
        .iter()
        .map(|p| text(&p["label"]))
        .collect();
    let series = series
        .iter()
        .map(|s| {
            let points = points(s);
            Series {
                name: series_label(s, b),
                values: points.iter().map(|p| p["y"].as_f64()).collect(),
                x: points.iter().filter_map(|p| p["x"].as_f64()).collect(),
            }
        })
        .collect();
    (labels, series)
}
fn chart(b: &Value, path: &str) -> Node {
    let kind = chart_kind(&word(b, &["kind"]));
    let (labels, series) = if kind == "scatter" {
        scatter_series(b)
    } else {
        (
            list(b, &["x"]).iter().map(string).collect(),
            list(b, &["series"])
                .iter()
                .map(|s| Series {
                    name: series_label(s, b),
                    values: list(s, &["data"]).iter().map(Value::as_f64).collect(),
                    x: vec![],
                })
                .collect(),
        )
    };
    Node::new(
        path,
        Kind::Chart {
            kind,
            labels,
            series,
            unit: text(&b["unit"]),
        },
        title(b),
    )
}
fn detail_rows(items: &[Value], path: &str, style: &str) -> Node {
    let max = items
        .iter()
        .filter_map(|v| v["bar"].as_f64())
        .fold(0., f64::max);
    let count = items.len().min(100);
    let rows = items.iter().take(100).enumerate().map(|(i, v)| {
        let key = format!("{path}/{i}");
        let time = word(v, &["time", "start"]);
        let date = word(v, &["date"]);
        let heading = format!(
            "{} {} {}",
            word(v, &["time", "start", "date"]),
            named(v),
            word(v, &["value", "amount"])
        );
        let mut metadata: Vec<String> =
            ["end", "place", "location", "stateText", "state", "source"]
                .iter()
                .filter_map(|k| v[*k].as_str().map(str::to_string))
                .collect();
        let (lead, sub) = match style {
            "rank" => ((i + 1).to_string(), String::new()),
            "event" => match ymd(&date) {
                Some((_, m, d)) => {
                    if !time.is_empty() {
                        metadata.insert(0, time.clone());
                    }
                    (d.to_string(), MONTHS[m as usize - 1][..3].to_uppercase())
                }
                None => (word(v, &["time", "start", "date"]), String::new()),
            },
            "time" => (word(v, &["time", "start", "date"]), String::new()),
            _ => {
                let when = word(v, &["time", "start", "date"]);
                if !when.is_empty() {
                    metadata.insert(0, when);
                }
                (String::new(), String::new())
            }
        };
        let mut node = Node::new(
            &key,
            Kind::Item {
                style: style.into(),
                lead,
                sub,
                title: named(v),
                note: desc(v),
                meta: metadata.join(" · "),
                value: word(v, &["value", "amount"]),
                share: v["bar"]
                    .as_f64()
                    .filter(|_| max > 0.)
                    .map(|bar| (bar / max).clamp(0., 1.)),
                badge: word(v, &["kind", "tag"]),
                first: i == 0,
                last: i + 1 == count,
            },
            heading,
        );
        if let Some(icon) = v["icon"].as_str() {
            node.icon = Some(icon.into());
        }
        let ask = word(v, &["ask", "run"]);
        if !ask.is_empty() {
            node.children
                .push(send_button(&format!("{key}/ask"), ask.clone(), ask, false));
        }
        node
    });
    Node::new(format!("{path}/rows"), Kind::Group, "").children(rows)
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
