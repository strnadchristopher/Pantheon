use super::*;
fn fields(b: &Value) -> &[Value] {
    list(b, &["fields"])
}
fn field_id(f: &Value) -> String {
    word(f, &["id", "name", "key"])
}
fn values(b: &Value, path: &str, view: &View) -> Value {
    let key = state_key(view, b, path);
    if let Some(record) = view.saved.get(&key).filter(|r| r["sent"] == true) {
        return record["values"].clone();
    }
    let mut values = serde_json::Map::new();
    for f in fields(b) {
        values.insert(
            field_id(f),
            f.get("value")
                .or_else(|| f.get("default"))
                .cloned()
                .unwrap_or_else(|| {
                    if f["kind"] == "checkbox" {
                        json!([])
                    } else if f["kind"] == "slider" {
                        json!(value(f, &["min"], 0.))
                    } else {
                        json!("")
                    }
                }),
        );
    }
    if let Some(draft) = view
        .saved
        .get(&format!("{}~v", identity::key(view, path)))
        .and_then(Value::as_object)
    {
        values.extend(draft.clone());
    }
    if let Some(draft) = view
        .local
        .get(&format!("{path}/draft"))
        .and_then(Value::as_object)
    {
        values.extend(draft.clone());
    }
    Value::Object(values)
}
fn is_sent(b: &Value, path: &str, view: &View) -> bool {
    view.saved
        .get(&state_key(view, b, path))
        .is_some_and(|r| r["sent"] == true)
}
fn label(f: &Value) -> String {
    let s = word(f, &["label", "title"]);
    if s.is_empty() { field_id(f) } else { s }
}
fn option_value(o: &Value) -> Value {
    if o.is_object() {
        o.get("value")
            .or_else(|| o.get("id"))
            .or_else(|| o.get("label"))
            .cloned()
            .unwrap_or(Value::Null)
    } else {
        o.clone()
    }
}
fn option_label(o: &Value) -> String {
    if o.is_object() { named(o) } else { text(o) }
}
fn normalized(f: &Value, v: Value) -> Result<Value, String> {
    match f["kind"].as_str().or(f["type"].as_str()).unwrap_or("text") {
        "text" | "textarea" | "input" => v
            .as_str()
            .filter(|s| s.chars().count() <= 500)
            .map(|s| json!(s))
            .ok_or_else(|| "Text must be at most 500 characters".into()),
        "slider" | "range" => {
            let min = value(f, &["min"], 0.);
            let max = value(f, &["max"], 100.);
            let step = formula::slider_step(f, min, max);
            if max <= min || step <= 0. {
                return Err("Invalid slider range".into());
            }
            let n = v
                .as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                .ok_or("Enter a number")?;
            Ok(json!(formula::on_step(n, min, max, step)))
        }
        "checkbox" => {
            let given = v.as_array().ok_or("Expected options")?;
            Ok(json!(
                list(f, &["options", "choices"])
                    .iter()
                    .map(option_value)
                    .filter(|o| given.contains(o))
                    .collect::<Vec<_>>()
            ))
        }
        "radio" | "select" | "dropdown" => {
            if list(f, &["options", "choices"])
                .iter()
                .map(option_value)
                .any(|o| o == v)
            {
                Ok(v)
            } else {
                Err("Unknown option".into())
            }
        }
        _ => Err("Unknown form field kind".into()),
    }
}
pub(super) fn draw(b: &Value, path: &str, view: &View) -> Node {
    let values = values(b, path, view);
    let sent = is_sent(b, path, view);
    let mut root = Node::new(path, Kind::Card, "").children([Node::new(
        format!("{path}/title"),
        Kind::Heading,
        title(b),
    )]);
    for (i, f) in fields(b).iter().take(12).enumerate() {
        let id = field_id(f);
        let v = &values[&id];
        let payload = json!({"path":path,"field":id});
        let key = format!("{path}/field/{i}");
        let kind = f["kind"].as_str().or(f["type"].as_str()).unwrap_or("text");
        if sent || matches!(kind, "radio" | "checkbox" | "select" | "dropdown") {
            root.children
                .push(Node::new(format!("{key}/label"), Kind::Muted, label(f)));
        }
        if sent {
            root.children.push(Node::text(key, answer(f, v)));
            continue;
        }
        if matches!(kind, "radio" | "checkbox" | "select" | "dropdown") {
            root.children.push(
                Node::new(key.clone(), Kind::Row, "").children(
                    list(f, &["options", "choices"])
                        .iter()
                        .enumerate()
                        .map(|(oi, o)| {
                            let ov = option_value(o);
                            let selected = if kind == "checkbox" {
                                v.as_array().is_some_and(|a| a.contains(&ov))
                            } else {
                                v == &ov
                            };
                            let next = if kind == "checkbox" {
                                let mut a = v.as_array().cloned().unwrap_or_default();
                                if selected {
                                    a.retain(|x| x != &ov);
                                } else {
                                    a.push(ov.clone());
                                }
                                json!(a)
                            } else {
                                ov
                            };
                            Node::new(
                                format!("{key}/{oi}"),
                                if kind == "checkbox" {
                                    Kind::Check(selected)
                                } else {
                                    Kind::Tab(selected)
                                },
                                option_label(o),
                            )
                            .action("form-field", json!({"path":path,"field":id,"value":next}))
                        }),
                ),
            );
        } else {
            root.children.push(
                Node::new(
                    key,
                    Kind::Input {
                        value: text(v),
                        multiline: kind == "textarea" || f["multiline"] == true,
                    },
                    label(f),
                )
                .action("form-field", payload),
            );
        }
    }
    if sent {
        root.children
            .push(Node::new(format!("{path}/sent"), Kind::Muted, "Sent"));
    } else {
        root.children.push(
            Node::new(
                format!("{path}/submit"),
                Kind::Primary,
                if b["submit"].is_string() {
                    text(&b["submit"])
                } else {
                    "Send".into()
                },
            )
            .action("form-submit", json!({"path":path})),
        );
    }
    root
}
pub(super) fn change(view: &View, a: &Value) -> Result<Vec<Effect>, String> {
    let path = a["path"].as_str().ok_or("Missing form")?;
    let id = a["field"].as_str().ok_or("Missing field")?;
    let b = find_block(&view.data["blocks"], path).ok_or("Form no longer exists")?;
    if is_sent(b, path, view) {
        return Err("Form was already sent".into());
    }
    let field = fields(b)
        .iter()
        .find(|f| field_id(f) == id)
        .ok_or("Field no longer exists")?;
    let mut vals = values(b, path, view);
    vals[id] = normalized(field, a["value"].clone())?;
    Ok(vec![
        local(&format!("{path}/draft"), &vals),
        save(&format!("{}~v", identity::key(view, path)), vals),
    ])
}
fn answer(f: &Value, v: &Value) -> String {
    if v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty) {
        return "(none)".into();
    }
    let label_of = |v: &Value| {
        list(f, &["options", "choices"])
            .iter()
            .find(|o| option_value(o) == *v)
            .map(option_label)
            .unwrap_or_else(|| text(v))
    };
    if let Some(a) = v.as_array() {
        a.iter().map(label_of).collect::<Vec<_>>().join(", ")
    } else if f["kind"] == "slider" {
        format!("{} {}", text(v), text(&f["unit"])).trim().into()
    } else {
        label_of(v).replace('\n', " / ")
    }
}
pub(super) fn submit(view: &View, path: &str) -> Result<Vec<Effect>, String> {
    let b = find_block(&view.data["blocks"], path).ok_or("Form no longer exists")?;
    if is_sent(b, path, view) {
        return Err("Form was already sent".into());
    }
    let vals = values(b, path, view);
    let mut lines = vec![if title(b).is_empty() {
        format!("Form: {}", text(&b["id"]))
    } else {
        format!("Form: {} ({})", title(b), text(&b["id"]))
    }];
    for f in fields(b) {
        let v = &vals[field_id(f)];
        if f["required"] == true
            && (v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty))
        {
            return Err(format!("{} is required", label(f)));
        }
        lines.push(format!("{}: {}", label(f), answer(f, v)));
    }
    // Host applies Save only after composer admission/draft acknowledgement; a refused
    // delivery cannot leave a form falsely marked as sent.
    Ok(vec![
        Effect::Send {
            text: lines.join("\n"),
            force: false,
        },
        save(
            &state_key(view, b, path),
            json!({"sent":true,"values":vals}),
        ),
    ])
}
