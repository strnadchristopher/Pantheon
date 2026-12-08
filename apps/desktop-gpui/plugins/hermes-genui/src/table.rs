use super::*;
fn columns(b: &Value) -> &[Value] {
    list(b, &["columns", "headers", "header"])
}
fn cell<'a>(row: &'a Value, col: &Value, i: usize) -> &'a Value {
    if row.is_array() {
        return &row[i];
    }
    let row = row.get("cells").filter(|c| c.is_object()).unwrap_or(row);
    let id = word(col, &["id", "key", "label", "name"]);
    let label = if col.is_string() {
        text(col)
    } else {
        word(col, &["label", "name", "title"])
    };
    row.get(&id)
        .or_else(|| row.get(&label))
        .or_else(|| {
            row.as_object().and_then(|r| {
                r.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&id) || k.eq_ignore_ascii_case(&label))
                    .map(|(_, v)| v)
            })
        })
        .unwrap_or(&Value::Null)
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v["value"].as_f64())
        .or_else(|| v.as_str().and_then(|s| s.replace(',', "").parse().ok()))
}
fn words(v: &Value, col: &Value) -> String {
    let v = if v.is_object() {
        v.get("text")
            .or_else(|| v.get("value"))
            .unwrap_or(&Value::Null)
    } else {
        v
    };
    let s = string(v);
    let unit = text(&col["unit"]);
    match col["kind"].as_str() {
        Some("percent") => format!("{s}%"),
        Some("currency") => format!("{unit}{s}"),
        _ => s,
    }
}
pub(super) fn draw(b: &Value, path: &str, view: &View) -> Node {
    let cols = columns(b);
    let rows = list(b, &["rows", "data"]);
    let query_key = format!("{path}/filter");
    let query = view
        .local
        .get(&query_key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase();
    let filter = b["filterable"] == true || b["interactive"] == true;
    let mut root = Node::new(path, Kind::Column, "");
    if !title(b).is_empty() {
        root.children
            .push(Node::new(format!("{path}/title"), Kind::Heading, title(b)));
    }
    if filter {
        root.children.push(
            Node::new(
                format!("{path}/filter"),
                Kind::Input {
                    value: query.clone(),
                    multiline: false,
                },
                "Search rows",
            )
            .action("select", json!({"key":query_key})),
        );
    }
    let tick_key = format!("{path}/selected");
    let ticks = view
        .local
        .get(&tick_key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    root.children.push(
        Node::new(format!("{path}/header"), Kind::TableRow, "").children(
            cols.iter()
                .take(8)
                .enumerate()
                .map(|(i, c)| Node::new(format!("{path}/h{i}"), Kind::Cell, named(c))),
        ),
    );
    let shown: Vec<_> = rows
        .iter()
        .take(30)
        .enumerate()
        .filter(|(_, r)| {
            query.is_empty()
                || cols
                    .iter()
                    .enumerate()
                    .any(|(i, c)| words(cell(r, c, i), c).to_lowercase().contains(&query))
        })
        .collect();
    for (i, row) in &shown {
        let mut line = Node::new(format!("{path}/r{i}"), Kind::TableRow, "");
        if b["interactive"] == true {
            let mut next = ticks.clone();
            let index = json!(i);
            let on = next.contains(&index);
            if on {
                next.retain(|v| v != &index);
            } else {
                next.push(index);
            }
            line.children.push(
                Node::new(
                    format!("{path}/tick{i}"),
                    Kind::Check(on),
                    format!("Row {}", i + 1),
                )
                .action("table-tick", json!({"key":tick_key,"value":next})),
            );
        }
        for (j, c) in cols.iter().take(8).enumerate() {
            let v = cell(row, c, j);
            let label = words(v, c);
            let key = format!("{path}/{i}/{j}");
            line.children.push(if c["kind"] == "bar" {
                Node::new(
                    key,
                    Kind::Progress {
                        value: number(v),
                        max: value(c, &["max"], 100.),
                    },
                    label,
                )
            } else if let Some(url) = v["url"].as_str() {
                external(&key, label, url)
            } else {
                Node::new(key, Kind::Cell, label)
            });
        }
        root.children.push(line);
        for (si, s) in list(row, &["sources"]).iter().enumerate() {
            root.children.push(external(
                &format!("{path}/{i}/source{si}"),
                named(s),
                s["url"].as_str().unwrap_or(""),
            ));
        }
    }
    for (i, a) in list(b, &["aggregates"]).iter().take(4).enumerate() {
        if let Some((ci, c)) = cols
            .iter()
            .enumerate()
            .find(|(_, c)| c["id"] == a["column"])
        {
            let nums: Vec<_> = shown
                .iter()
                .filter_map(|(_, r)| number(cell(r, c, ci)))
                .collect();
            let op = a["op"].as_str().unwrap_or("sum");
            let n = match op {
                "count" => Some(shown.len() as f64),
                "avg" if !nums.is_empty() => Some(nums.iter().sum::<f64>() / nums.len() as f64),
                "min" => nums.iter().copied().reduce(f64::min),
                "max" => nums.iter().copied().reduce(f64::max),
                "sum" => Some(nums.iter().sum()),
                _ => None,
            };
            root.children.push(Node::new(
                format!("{path}/aggregate{i}"),
                Kind::Metric,
                format!(
                    "{}: {}",
                    word(a, &["label", "op"]),
                    n.map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "No data".into())
                ),
            ));
        }
    }
    if b["interactive"] == true && !ticks.is_empty() {
        root.children.push(Node::button(
            format!("{path}/send"),
            format!("Send {} selected rows", ticks.len()),
            "table-send",
            json!({"path":path}),
        ));
    }
    root
}
pub(super) fn send(view: &View, path: &str) -> Result<Vec<Effect>, String> {
    let b = find_block(&view.data["blocks"], path).ok_or("Table no longer exists")?;
    if b["interactive"] != true {
        return Err("Table is not interactive".into());
    }
    let rows = list(b, &["rows", "data"]);
    let cols = columns(b);
    let selected = view
        .local
        .get(&format!("{path}/selected"))
        .and_then(Value::as_array)
        .ok_or("Select a row")?;
    let mut lines = vec![format!("Selected rows: {}", title(b))];
    for i in selected.iter().filter_map(Value::as_u64) {
        if let Some(r) = rows.get(i as usize) {
            lines.push(
                cols.iter()
                    .enumerate()
                    .map(|(j, c)| format!("{}: {}", named(c), words(cell(r, c, j), c)))
                    .collect::<Vec<_>>()
                    .join("; "),
            );
        }
    }
    if lines.len() == 1 {
        return Err("Select a row".into());
    }
    Ok(vec![Effect::Send {
        text: lines.join("\n"),
        force: true,
    }])
}
