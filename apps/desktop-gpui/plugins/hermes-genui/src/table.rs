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
fn numeric(col: &Value, rows: &[Value], i: usize) -> bool {
    matches!(
        col["kind"].as_str(),
        Some("currency" | "percent" | "number")
    ) || col["align"] == "right"
        || (col["kind"].is_null()
            && !rows.is_empty()
            && rows.iter().take(30).all(|r| {
                let v = cell(r, col, i);
                v.is_number() || v["value"].is_number()
            }))
}
/// What a cell shows: grouped digits. `words` stays the wire text sent to the agent.
fn display(v: &Value, col: &Value) -> String {
    let raw = if v.is_object() {
        v.get("text")
            .or_else(|| v.get("value"))
            .unwrap_or(&Value::Null)
    } else {
        v
    };
    match raw.as_f64() {
        Some(n) => match col["kind"].as_str() {
            Some("percent") => format!("{}%", pretty(n)),
            Some("currency") => format!("{}{}", text(&col["unit"]), pretty(n)),
            _ => pretty(n),
        },
        None => words(v, col),
    }
}
/// Columns a table shows; a wider table scrolls sideways inside its card.
const COLUMNS: usize = 16;
/// Each column's share of the row: its typical text length, clamped, so a long
/// "What" column gets room and a short "Effort" column does not hog it.
fn widths(cols: &[Value], rows: &[Value]) -> Vec<u16> {
    cols.iter()
        .take(COLUMNS)
        .enumerate()
        .map(|(i, c)| {
            let header = named(c).chars().count();
            let sample: Vec<usize> = rows
                .iter()
                .take(30)
                .map(|r| display(cell(r, c, i), c).chars().count())
                .collect();
            let typical = if sample.is_empty() {
                0
            } else {
                sample.iter().sum::<usize>() / sample.len()
            };
            if c["kind"] == "bar" {
                return 16;
            }
            typical.max(header).clamp(4, 60) as u16
        })
        .collect()
}
/// Each column's longest word (header included), so no word breaks mid-letter.
fn floors(cols: &[Value], rows: &[Value]) -> Vec<u16> {
    cols.iter()
        .take(COLUMNS)
        .enumerate()
        .map(|(i, c)| {
            if c["kind"] == "bar" {
                return 16;
            }
            let texts: Vec<String> = rows
                .iter()
                .take(30)
                .map(|r| display(cell(r, c, i), c))
                .collect();
            let word = std::iter::once(named(c))
                .chain(texts.iter().cloned())
                .flat_map(|t| t.split_whitespace().map(|w| w.chars().count()).max())
                .max()
                .unwrap_or(4);
            // Short cells stay on one line; long ones wrap at a readable width.
            let typical =
                texts.iter().map(|t| t.chars().count()).sum::<usize>() / texts.len().max(1);
            word.max(typical.min(12)).clamp(3, 24) as u16
        })
        .collect()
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
    let mut root = Node::new(path, Kind::Card, "");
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
    let structured = cols.iter().any(Value::is_object)
        || b.get("page").is_some()
        || b["filterable"] == true
        || b["interactive"] == true
        || b["aggregates"].is_array();
    let sort_key = format!("{path}/sort");
    let sort = view.local.get(&sort_key).unwrap_or(&Value::Null);
    let tick_key = format!("{path}/selected");
    let ticks = view
        .local
        .get(&tick_key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut grid = Node::new(
        format!("{path}/grid"),
        Kind::Table {
            widths: widths(cols, rows),
            floors: floors(cols, rows),
        },
        "",
    );
    let mut header = Node::new(format!("{path}/header"), Kind::TableHead, "");
    if b["interactive"] == true {
        header.children.push(Node::new(
            format!("{path}/selection-header"),
            Kind::Muted,
            "",
        ));
    }
    grid.children.push(
        header.children(
            cols.iter()
                .take(COLUMNS)
                .enumerate()
                .map(|(i, c)| {
                    let best=b["highlight"]["column"].as_u64()==Some(i as u64);
                    let label=format!("{}{}",named(c),if best{" · Best"}else{""});
                    if structured {Node::new(format!("{path}/h{i}"),if numeric(c, rows, i) {Kind::Num} else {Kind::Cell},label)}else{
                        let same=sort["column"].as_u64()==Some(i as u64);
                        let direction=sort["descending"]==true;
                        let sorter=Node::button(format!("{path}/h{i}"),label,"select",json!({"key":sort_key,"value":if same&&direction{Value::Null}else{json!({"column":i,"descending":same})}})).icon(if same { if direction {"arrow-down"} else {"arrow-up"} } else {"sort"});
                        // A number column's sort control sits over its right-aligned numbers.
                        if numeric(c, rows, i) {Node::new(format!("{path}/h{i}/end"),Kind::Num,"").children([sorter])} else {sorter}
                    }
                }),
        ),
    );
    let mut shown: Vec<_> = rows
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
    if !structured {
        if let Some(ci) = sort["column"]
            .as_u64()
            .map(|n| n as usize)
            .filter(|n| *n < cols.len())
        {
            shown.sort_by(|(_, a), (_, b)| {
                let a = cell(a, &cols[ci], ci);
                let b = cell(b, &cols[ci], ci);
                let order = match (number(a), number(b)) {
                    (Some(a), Some(b)) => a.total_cmp(&b),
                    _ => string(a).to_lowercase().cmp(&string(b).to_lowercase()),
                };
                if sort["descending"] == true {
                    order.reverse()
                } else {
                    order
                }
            });
        }
    }
    let pages = shown.len().div_ceil(10).max(1);
    let page_key = format!("{path}/page");
    let page = view
        .local
        .get(&page_key)
        .and_then(Value::as_u64)
        .or_else(|| b["page"].as_u64())
        .unwrap_or(1)
        .clamp(1, pages as u64) as usize;
    let visible = if structured {
        &shown[((page - 1) * 10).min(shown.len())..(page * 10).min(shown.len())]
    } else {
        &shown[..]
    };
    for (i, row) in visible {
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
        for (j, c) in cols.iter().take(COLUMNS).enumerate() {
            let v = cell(row, c, j);
            let label = format!(
                "{}{}",
                display(v, c),
                if j == 0 && b["highlight"]["row"].as_u64() == Some(*i as u64) {
                    " · Best"
                } else {
                    ""
                }
            );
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
                Node::new(
                    key,
                    if numeric(c, rows, j) {
                        Kind::Num
                    } else {
                        Kind::Cell
                    },
                    label,
                )
            });
        }
        grid.children.push(line);
        for (si, s) in list(row, &["sources"]).iter().enumerate() {
            let key = format!("{path}/{i}/source{si}");
            grid.children.push(if let Some(url) = s["url"].as_str() {
                link(&key, named(s), url)
            } else {
                Node::text(key, named(s))
            });
        }
    }
    if visible.is_empty() {
        grid.children.push(Node::new(
            format!("{path}/empty"),
            Kind::Muted,
            "No rows match.",
        ));
    }
    root.children.push(grid);
    let mut totals = Node::new(format!("{path}/aggregates"), Kind::Chips, "");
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
            totals.children.push(Node::new(
                format!("{path}/aggregate{i}"),
                Kind::Badge {
                    tone: String::new(),
                },
                format!(
                    "{}: {}",
                    word(a, &["label", "op"]),
                    n.map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "No data".into())
                ),
            ));
        }
    }
    if !totals.children.is_empty() {
        root.children.push(totals);
    }
    if structured && pages > 1 {
        root.children
            .push(page_controls(path, &page_key, page, pages));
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
/// The table's page control: "Previous page", the "Page N of M" label, "Next page".
fn page_controls(path: &str, page_key: &str, page: usize, pages: usize) -> Node {
    let mut navigation = Node::new(format!("{path}/pages"), Kind::Row, "");
    if page > 1 {
        navigation.children.push(Node::button(
            format!("{path}/previous"),
            "Previous page",
            "select",
            json!({"key":page_key,"value":page-1}),
        ));
    }
    navigation.children.push(Node::text(
        format!("{path}/page-label"),
        format!("Page {page} of {pages}"),
    ));
    if page < pages {
        navigation.children.push(Node::button(
            format!("{path}/next"),
            "Next page",
            "select",
            json!({"key":page_key,"value":page+1}),
        ));
    }
    navigation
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
