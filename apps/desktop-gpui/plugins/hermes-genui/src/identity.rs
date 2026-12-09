//! Electron's FNV-1a/UTF-16 living-board slot keys for persisted controls.
//! Containers contribute their own words, while descendant block lists are ◇.
use super::*;
use std::collections::BTreeMap;
fn optional(out: &mut Value, key: &str, value: String) {
    if !value.is_empty() {
        out[key] = json!(value);
    }
}
fn normalized(b: &Value) -> Value {
    match b["type"].as_str().unwrap_or("") {
        "checklist" => {
            let items = checklist_items(b);
            let mut ticked = vec![];
            let items: Vec<_> = items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let mut out = json!({"text":named(item)});
                    for k in ["group", "id", "owner", "note"] {
                        optional(&mut out, k, word(item, &[k]));
                    }
                    let state = word(item, &["state"]).to_lowercase();
                    if item["done"] == true
                        || matches!(state.as_str(), "done" | "complete" | "completed")
                    {
                        ticked.push(i);
                    } else {
                        let state = match state.as_str() {
                            "todo" | "to do" => "pending",
                            "in progress" | "doing" => "active",
                            s => s,
                        };
                        if ["pending", "active", "blocked", "skipped"].contains(&state) {
                            out["state"] = json!(state);
                        }
                    }
                    if item["sourceIds"].is_array() {
                        out["sourceIds"] = item["sourceIds"].clone();
                    }
                    out
                })
                .collect();
            let mut out = json!({"type":"checklist","numbered":b["numbered"]==true||b["ordered"]==true,"items":items,"ticked":ticked});
            optional(&mut out, "title", word(b, &["title", "label"]));
            if b["density"] == "compact" {
                out["density"] = json!("compact");
            }
            out
        }
        "form" => {
            let fields:Vec<_>=list(b,&["fields","inputs","questions"]).iter().take(12).map(|f|{
                let id=word(f,&["id","name","key"]);let label=word(f,&["label","title"]);let named_kind=word(f,&["kind","type"]);
                let kind=match named_kind.as_str(){"dropdown"=>"select","choice"=>"radio","checkboxes"|"multi"|"multiselect"=>"checkbox","input"|"textarea"=>"text","range"=>"slider",s=>s};
                let mut out=json!({"id":id,"label":if label.is_empty(){id.clone()}else{label},"required":f["required"]==true,"kind":kind});optional(&mut out,"group",word(f,&["group","section"]));
                match kind{
                    "text"=>{out["multiline"]=json!(named_kind=="textarea"||f["multiline"]==true);optional(&mut out,"placeholder",word(f,&["placeholder","hint"]));optional(&mut out,"value",word(f,&["value","default"]));},
                    "slider"=>{let min=value(f,&["min"],0.);let max=value(f,&["max"],100.);let step=formula::slider_step(f,min,max);let n=formula::on_step(value(f,&["value","default"],min),min,max.max(min),step);out["min"]=json!(min);out["max"]=json!(max);out["step"]=json!(step);out["value"]=json!(n);optional(&mut out,"unit",word(f,&["unit"]));if f["ends"].is_array(){out["ends"]=f["ends"].clone();}},
                    _=>{out["options"]=json!(list(f,&["options","choices"]).iter().map(|o|{let v=if o.is_object(){word(o,&["value","id","label"])}else{text(o)};let label=word(o,&["label","name"]);let mut out=json!({"value":v,"label":if label.is_empty(){v.clone()}else{label}});optional(&mut out,"note",word(o,&["note","description"]));out}).collect::<Vec<_>>());
                        if kind=="checkbox"{out["value"]=f.get("value").cloned().unwrap_or(json!([]));}else if let Some(v)=f.get("value").or_else(||f.get("default")){out["value"]=v.clone();}
                    }
                }out
            }).collect();
            let title = word(b, &["title", "label"]);
            let id = word(b, &["id", "name"]);
            let id = if id.is_empty() {
                let s = title
                    .to_ascii_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect::<String>();
                let s = s
                    .split('-')
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("-");
                if s.is_empty() { "form-1".into() } else { s }
            } else {
                id
            };
            let mut out = json!({"type":"form","id":id,"submit":if word(b,&["submit","button"]).is_empty(){"Send".into()}else{word(b,&["submit","button"])},"fields":fields});
            optional(&mut out, "title", title);
            out
        }
        "row" | "grid" | "columns" => {
            json!({"type":b["type"],"children":list(b,&["children","items","blocks","content"])})
        }
        "section" => {
            let mut out = json!({"type":"section","children":list(b,&["children","items","blocks","content"]),"collapsed":b["collapsed"]==true});
            optional(&mut out, "title", title(b));
            out
        }
        "tabs" => json!({"type":"tabs","tabs":b["tabs"]}),
        _ => b.clone(),
    }
}
fn holds_blocks(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(holds_blocks),
        Value::Object(m) => {
            m.get("type").is_some_and(Value::is_string) || m.values().any(holds_blocks)
        }
        _ => false,
    }
}
fn canonical(v: &Value, root: bool) -> String {
    if !root && holds_blocks(v) {
        return "◇".into();
    }
    match v {
        Value::Array(a) => format!(
            "[{}]",
            a.iter()
                .map(|v| canonical(v, false))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(m) => {
            let positional = m.get("type").is_some_and(Value::is_string);
            let mut entries: Vec<_> = m
                .iter()
                .filter(|(key, _)| !positional || key.as_str() != "path")
                .collect();
            // GPUI enables serde_json's preserve_order, but Electron sorts by UTF-16.
            entries.sort_unstable_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            format!(
                "{{{}}}",
                entries
                    .into_iter()
                    .map(|(k, v)| format!("{}:{}", json!(k), canonical(v, false)))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Number(n) => n
            .as_f64()
            .map(|v| {
                if v.fract() == 0. {
                    format!("{v:.0}")
                } else {
                    v.to_string()
                }
            })
            .unwrap_or_else(|| n.to_string()),
        _ => v.to_string(),
    }
}
fn hash(b: &Value) -> String {
    let h = canonical(&normalized(b), true)
        .encode_utf16()
        .fold(0x811c9dc5u32, |h, c| {
            (h ^ u32::from(c)).wrapping_mul(0x01000193)
        });
    format!("{h:x}")
}
pub(super) fn key(view: &View, path: &str) -> String {
    fn walk(blocks: &[Value], prefix: &str, chain: &str, want: &str) -> Option<String> {
        let mut seen = BTreeMap::<String, usize>::new();
        for (i, b) in blocks.iter().enumerate() {
            let path = format!("{prefix}{i}");
            let id = hash(b);
            let n = seen.entry(id.clone()).or_default();
            let flat = format!("{id}:{n}");
            *n += 1;
            let full = if chain.is_empty() {
                flat
            } else {
                format!("{chain}/{flat}")
            };
            if path == want {
                return Some(format!("k:{full}"));
            }
            if let Some(found) = walk(
                list(b, &["children", "items", "blocks", "content"]),
                &format!("{path}.children."),
                &full,
                want,
            ) {
                return Some(found);
            }
            for (ti, t) in list(b, &["tabs"]).iter().enumerate() {
                if let Some(found) = walk(
                    list(t, &["children"]),
                    &format!("{path}.tabs.{ti}.children."),
                    &full,
                    want,
                ) {
                    return Some(found);
                }
            }
        }
        None
    }
    walk(list(&view.data, &["blocks"]), "", "", path).unwrap_or_else(|| path.into())
}
