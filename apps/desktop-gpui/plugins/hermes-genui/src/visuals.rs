//! The blocks that show rather than list: a drawing, a mockup and a draft to edit.
//! Each keeps a words-only version (`alt`, or the draft itself): a picture this build
//! can't read draws that, never its source.
use super::*;

pub(super) fn drawing(b: &Value, path: &str) -> Node {
    picture(
        path,
        b,
        Scene::deserialize(&b["scene"])
            .ok()
            .filter(|s| s.w > 0. && s.h > 0. && !s.items.is_empty())
            .map(Kind::Scene),
    )
}
pub(super) fn mockup(b: &Value, path: &str) -> Node {
    picture(
        path,
        b,
        Vec::<Mock>::deserialize(&b["body"])
            .ok()
            .filter(|body| !body.is_empty())
            .map(Kind::Mock),
    )
}
/// The title over the picture, or over its words when there is no picture to draw.
fn picture(path: &str, b: &Value, kind: Option<Kind>) -> Node {
    let root = if kind.is_some() {
        Kind::Column
    } else {
        Kind::Card
    };
    let key = format!("{path}/picture");
    Node::new(path, root, "")
        .children([Node::new(
            format!("{path}/title"),
            Kind::Heading,
            title(b),
        )])
        .children([Node::new(
            key,
            kind.unwrap_or(Kind::Text),
            word(b, &["alt"]),
        )])
}

/// The draft's words as they stand: typed since this board opened, saved earlier, or as written.
fn words(b: &Value, path: &str, view: &View) -> String {
    view.local
        .get(&format!("{path}/draft"))
        .or_else(|| view.saved.get(&state_key(view, b, path)))
        .and_then(Value::as_str)
        .map_or_else(|| text(&b["text"]), str::to_string)
}
fn send_label(b: &Value) -> String {
    let label = text(&b["send"]);
    if label.trim().is_empty() {
        "Use this version".into()
    } else {
        label
    }
}
pub(super) fn draft(b: &Value, path: &str, view: &View) -> Node {
    let payload = json!({ "path": path });
    Node::new(path, Kind::Card, "").children([
        Node::new(format!("{path}/title"), Kind::Heading, title(b)),
        Node::new(
            format!("{path}/text"),
            Kind::Input {
                value: words(b, path, view),
                multiline: true,
            },
            "",
        )
        .action("draft-edit", payload.clone()),
        Node::new(format!("{path}/buttons"), Kind::Row, "").children([
            Node::new(format!("{path}/send"), Kind::Primary, send_label(b))
                .action("draft-send", payload.clone()),
            Node::button(format!("{path}/copy"), "Copy", "draft-copy", payload).icon("copy"),
        ]),
    ])
}
pub(super) fn act(view: &View, name: &str, a: &Value) -> Result<Vec<Effect>, String> {
    let path = a["path"].as_str().ok_or("Missing draft")?;
    let b = find_block(&view.data["blocks"], path).ok_or("Draft no longer exists")?;
    if name == "draft-edit" {
        let typed = a["value"].as_str().ok_or("Missing text")?;
        if typed.chars().count() > 8_000 {
            return Err("A draft holds at most 8,000 characters".into());
        }
        return Ok(vec![
            local(&format!("{path}/draft"), typed),
            save(&state_key(view, b, path), typed),
        ]);
    }
    let words = words(b, path, view);
    if words.trim().is_empty() {
        return Err("The draft is empty".into());
    }
    if name == "draft-copy" {
        return Ok(vec![Effect::Copy(words)]);
    }
    let about = title(b);
    let label = send_label(b);
    let intro = if about.is_empty() {
        label
    } else {
        format!("{label}: {about}")
    };
    // The whole text is on screen in the editor, so pressing the button is the send.
    Ok(vec![Effect::Send {
        text: format!("{intro}\n\n{words}"),
        force: true,
    }])
}
