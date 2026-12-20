//! The `app` block: a small tool the model writes as data. Named numbers (state),
//! controls bound to them, results worked out from formulas, buttons that set
//! state with formulas, and notes shown while a formula holds. Every formula goes
//! through the bounded grammar in `formula.rs`; nothing here runs code.
//!
//! The reader's numbers are saved with the board under the block's own-content
//! identity (`<slot>~app`), so they survive a reload, and a model update that
//! rewrites the block starts it fresh.
use super::*;
use std::collections::BTreeMap;

const MAX_NAMES: usize = 8;
const MAX_CONTROLS: usize = 6;
const STYLES: [&str; 5] = ["number", "stepper", "slider", "choice", "toggle"];

fn controls(b: &Value) -> &[Value] {
    let all = list(b, &["controls"]);
    &all[..all.len().min(MAX_CONTROLS)]
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_bool().map(|on| f64::from(u8::from(on))))
        .filter(|n| n.is_finite())
}
fn option_value(o: &Value) -> Option<f64> {
    if o.is_object() {
        number(&o["value"])
    } else {
        number(o)
    }
}
fn unit_of(c: &Value) -> String {
    word(c, &["unit", "suffix"])
}
fn start(c: &Value) -> f64 {
    match c["kind"].as_str() {
        Some("choice") => list(c, &["options"])
            .first()
            .and_then(option_value)
            .unwrap_or(0.),
        Some("toggle") => 0.,
        _ => c["min"].as_f64().unwrap_or(0.),
    }
}
fn saved_key(view: &View, path: &str) -> String {
    format!("{}~app", identity::key(view, path))
}

/// The app's numbers now: its state, a start for each control's bind it lacks,
/// then what the reader saved (only for names the block still has).
pub(super) fn state(b: &Value, path: &str, view: &View) -> BTreeMap<String, f64> {
    let mut vars: BTreeMap<String, f64> = b["state"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), number(v)?)))
        .take(MAX_NAMES)
        .collect();
    for c in controls(b) {
        let bind = word(c, &["bind"]);
        if !bind.is_empty() && !vars.contains_key(&bind) && vars.len() < MAX_NAMES {
            vars.insert(bind, start(c));
        }
    }
    if let Some(saved) = view
        .saved
        .get(&saved_key(view, path))
        .and_then(Value::as_object)
    {
        for (k, v) in saved {
            if let (Some(slot), Some(n)) = (vars.get_mut(k), number(v)) {
                *slot = n;
            }
        }
    }
    vars
}

fn currency(unit: &str) -> bool {
    unit.chars().next().is_some_and(|c| "₹$€£¥".contains(c))
}
/// Fixed places for a value, so a number ticking towards it never changes width:
/// money keeps two, a whole number none, anything else up to two.
fn places(o: &Value, unit: &str, n: Option<f64>) -> u8 {
    if let Some(d) = o["decimals"].as_u64() {
        return d.min(4) as u8;
    }
    let n = n.unwrap_or(0.);
    if currency(unit) {
        2
    } else if (n - n.round()).abs() < 1e-9 {
        0
    } else if (n * 10. - (n * 10.).round()).abs() < 1e-9 {
        1
    } else {
        2
    }
}
/// A value with its unit at fixed places: ("$", 2) 33.984 → "$33.98"; ("%", 0) 18 → "18%".
pub(crate) fn amount_at(n: f64, unit: &str, decimals: u8) -> String {
    let (prefix, suffix) = split_unit(unit);
    let gap = if suffix.is_empty() || suffix == "%" {
        ""
    } else {
        " "
    };
    format!("{prefix}{}{gap}{suffix}", fixed(n, decimals))
}
/// A text with each `{formula}` hole worked out; "–" where one can't be.
pub(super) fn fill(text: &str, vars: &BTreeMap<String, f64>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after
            .find('}')
            .filter(|close| !after[..*close].contains('{'))
        else {
            out.push_str(&rest[open..]);
            return out;
        };
        out.push_str(
            &formula::evaluate(&after[..close], vars)
                .map(|n| pretty((n * 100.).round() / 100.))
                .unwrap_or_else(|| "–".into()),
        );
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

pub(super) fn draw(b: &Value, path: &str, view: &View) -> Node {
    let vars = state(b, path, view);
    let mut root = Node::new(path, Kind::Column, "");
    let heading = title(b);
    if !heading.is_empty() {
        root.children
            .push(Node::new(format!("{path}/title"), Kind::Heading, heading));
    }
    let results: Vec<Node> = list(b, &["show"])
        .iter()
        .take(6)
        .enumerate()
        .map(|(i, o)| readout(o, &format!("{path}/show/{i}"), &vars))
        .collect();
    let rows: Vec<Node> = controls(b)
        .iter()
        .enumerate()
        .filter_map(|(i, c)| control(c, path, i, &vars))
        .collect();
    let mut panel = Node::new(format!("{path}/panel"), Kind::Card, "");
    let shows_results = !results.is_empty();
    if shows_results {
        panel
            .children
            .push(Node::new(format!("{path}/results"), Kind::Row, "").children(results));
    }
    if !rows.is_empty() {
        if shows_results {
            panel
                .children
                .push(Node::new(format!("{path}/rule"), Kind::Divider, ""));
        }
        panel
            .children
            .push(Node::new(format!("{path}/controls"), Kind::Group, "").children(rows));
    }
    root.children.push(panel);
    for (i, note) in list(b, &["when"]).iter().take(4).enumerate() {
        let holds = formula::evaluate(&word(note, &["if", "when"]), &vars).is_some_and(|n| n != 0.);
        if holds {
            root.children.push(Node::new(
                format!("{path}/when/{i}"),
                Kind::Note {
                    tone: word(note, &["tone"]),
                },
                fill(&word(note, &["text"]), &vars),
            ));
        }
    }
    let line = word(b, &["text"]);
    if !line.is_empty() {
        root.children.push(Node::new(
            format!("{path}/text"),
            Kind::Text,
            fill(&line, &vars),
        ));
    }
    let buttons: Vec<Node> = list(b, &["actions"])
        .iter()
        .take(4)
        .enumerate()
        .map(|(i, a)| {
            Node::button(
                format!("{path}/action/{i}"),
                named(a),
                "app-press",
                json!({"path": path, "index": i}),
            )
        })
        .collect();
    if !buttons.is_empty() {
        root.children
            .push(Node::new(format!("{path}/actions"), Kind::Row, "").children(buttons));
    }
    root
}

fn readout(o: &Value, key: &str, vars: &BTreeMap<String, f64>) -> Node {
    let label = named(o);
    let unit = text(&o["unit"]);
    let value = formula::evaluate(&word(o, &["formula", "expr", "value"]), vars);
    let decimals = places(o, &unit, value);
    let (prefix, suffix) = split_unit(&unit);
    let shown = value
        .map(|n| amount_at(n, &unit, decimals))
        .unwrap_or_else(|| "–".into());
    Node::new(
        key,
        Kind::Readout {
            label: label.clone(),
            value,
            prefix,
            unit: suffix,
            decimals,
            big: o["big"] == true,
        },
        format!("{label}: {shown}"),
    )
}

fn control(c: &Value, path: &str, i: usize, vars: &BTreeMap<String, f64>) -> Option<Node> {
    let style = word(c, &["kind"]);
    if !STYLES.contains(&style.as_str()) {
        return None;
    }
    let bind = word(c, &["bind"]);
    let value = *vars.get(&bind)?;
    let unit = unit_of(c);
    let label = match word(c, &["label"]) {
        l if l.is_empty() => bind.clone(),
        l => l,
    };
    let (min, max) = (c["min"].as_f64(), c["max"].as_f64());
    let step = c["step"]
        .as_f64()
        .filter(|s| *s > 0. && s.is_finite())
        .unwrap_or_else(|| {
            if style == "slider" {
                formula::slider_step(c, min.unwrap_or(0.), max.unwrap_or(100.))
            } else {
                1.
            }
        });
    let options = list(c, &["options"])
        .iter()
        .take(6)
        .filter_map(|o| {
            let v = option_value(o)?;
            let own = if o.is_object() {
                word(o, &["label"])
            } else {
                String::new()
            };
            Some(Choice {
                label: if own.is_empty() {
                    amount(v, &unit)
                } else {
                    own
                },
                value: v,
            })
        })
        .collect();
    let shown = match style.as_str() {
        "toggle" => (if value != 0. { "On" } else { "Off" }).to_string(),
        _ => amount(value, &unit),
    };
    Some(
        Node::new(
            format!("{path}/control/{i}"),
            Kind::Control {
                style,
                value,
                min,
                max,
                step,
                shown,
                unit,
                options,
            },
            label,
        )
        .action("app-set", json!({"path": path, "key": bind})),
    )
}

/// A value the control `c` may hold: a toggle is 0 or 1, a choice one of its
/// options, a range clamped to its ends (a slider also onto its step).
fn admit(c: &Value, n: f64) -> Result<f64, String> {
    let (min, max) = (c["min"].as_f64(), c["max"].as_f64());
    let clamped = n
        .max(min.unwrap_or(f64::NEG_INFINITY))
        .min(max.unwrap_or(f64::INFINITY));
    match c["kind"].as_str().unwrap_or("") {
        "toggle" => Ok(if n != 0. { 1. } else { 0. }),
        "choice" => list(c, &["options"])
            .iter()
            .filter_map(option_value)
            .find(|o| (*o - n).abs() < 1e-9)
            .ok_or_else(|| "Unknown option".to_string()),
        "slider" => {
            let (low, high) = (min.unwrap_or(0.), max.unwrap_or(100.));
            Ok(formula::on_step(
                clamped,
                low,
                high.max(low),
                formula::slider_step(c, low, high),
            ))
        }
        _ => Ok(clamped),
    }
}
fn bound(b: &Value, key: &str, n: f64) -> f64 {
    controls(b)
        .iter()
        .find(|c| word(c, &["bind"]) == key)
        .and_then(|c| admit(c, n).ok())
        .unwrap_or(n)
}

/// The reader changed a control: `{path, key, value}`. A half-typed number
/// ("86.", "") changes nothing until it reads as one.
pub(super) fn set(view: &View, a: &Value) -> Result<Vec<Effect>, String> {
    let path = a["path"].as_str().ok_or("Missing app")?;
    let key = a["key"].as_str().ok_or("Missing control")?;
    let b = find_block(&view.data["blocks"], path).ok_or("App no longer exists")?;
    let c = controls(b)
        .iter()
        .find(|c| word(c, &["bind"]) == key)
        .ok_or("Control no longer exists")?;
    let given = number(&a["value"]).or_else(|| {
        a["value"]
            .as_str()
            .and_then(|s| s.trim().replace(',', "").parse::<f64>().ok())
            .filter(|n| n.is_finite())
    });
    let Some(n) = given else {
        return Ok(vec![]);
    };
    let mut vars = state(b, path, view);
    let next = admit(c, n)?;
    if vars.get(key) == Some(&next) {
        return Ok(vec![]);
    }
    vars.insert(key.into(), next);
    Ok(vec![save(&saved_key(view, path), &vars)])
}

/// A button: every `set` formula is worked out on the state before the press
/// (so `{"a": "b", "b": "a"}` swaps), then `send` posts its filled message.
pub(super) fn press(view: &View, a: &Value) -> Result<Vec<Effect>, String> {
    let path = a["path"].as_str().ok_or("Missing app")?;
    let b = find_block(&view.data["blocks"], path).ok_or("App no longer exists")?;
    let i = a["index"].as_u64().ok_or("Missing button")? as usize;
    let action = list(b, &["actions"])
        .get(i)
        .filter(|_| i < 4)
        .ok_or("Button no longer exists")?;
    let before = state(b, path, view);
    let mut vars = before.clone();
    for (k, v) in action["set"].as_object().into_iter().flatten() {
        if !before.contains_key(k) {
            continue;
        }
        let worked = number(v).or_else(|| v.as_str().and_then(|f| formula::evaluate(f, &before)));
        if let Some(n) = worked {
            vars.insert(k.clone(), bound(b, k, n));
        }
    }
    let mut effects = vec![];
    if vars != before {
        effects.push(save(&saved_key(view, path), &vars));
    }
    if let Some(send) = action["send"].as_str().filter(|s| !s.trim().is_empty()) {
        effects.push(Effect::Send {
            text: fill(send, &vars),
            force: false,
        });
    }
    Ok(effects)
}
