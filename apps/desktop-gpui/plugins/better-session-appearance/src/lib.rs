//! Per-session color and idle glyph. Storage is host-owned and profile scoped.
use hermes_native_plugin::*;
use serde_json::{Value, json};
pub struct Appearance;
pub const GLYPHS: &[&str] = &[
    "circle-filled",
    "star-full",
    "heart",
    "lightbulb",
    "beaker",
    "rocket",
    "zap",
    "flame",
    "book",
    "bookmark",
    "bug",
    "gear",
    "tools",
    "terminal",
    "database",
    "cloud",
    "globe",
    "law",
    "pulse",
    "shield",
    "wand",
    "sparkle",
    "note",
    "piano",
];
pub const COLORS: &[&str] = &[
    "#ef4444", "#f97316", "#eab308", "#22c55e", "#14b8a6", "#3b82f6", "#8b5cf6", "#ec4899",
];
const CONTRIBUTIONS: &[Contribution] = &[
    Contribution::new("glyph", "Session idle glyph", Area::SessionRow),
    Contribution::new("color-dot", "Session color", Area::SessionRow),
    Contribution::new("settings", "Session appearance", Area::Settings),
];
pub fn glyph(name: &str) -> &'static str {
    match name {
        "star-full" => "★",
        "heart" => "♥",
        "lightbulb" => "☼",
        "beaker" => "⚗",
        "rocket" => "↗",
        "zap" => "ϟ",
        "flame" => "♨",
        "book" => "▤",
        "bookmark" => "⚑",
        "bug" => "◇",
        "gear" => "⚙",
        "tools" => "⚒",
        "terminal" => ">_",
        "database" => "▥",
        "cloud" => "☁",
        "globe" => "◎",
        "law" => "⚖",
        "pulse" => "∿",
        "shield" => "⬡",
        "wand" => "⁕",
        "sparkle" => "✧",
        "note" => "♪",
        "piano" => "♬",
        _ => "●",
    }
}
pub fn color_valid(hex: &str) -> bool {
    hex.len() == 7 && hex.starts_with('#') && hex[1..].bytes().all(|b| b.is_ascii_hexdigit())
}
pub fn session_value<'a>(v: &'a View, kind: &str, sid: &str) -> Option<&'a str> {
    v.saved.get(kind)?.get(sid)?.as_str()
}
impl Plugin for Appearance {
    fn id(&self) -> &'static str {
        "better-session-appearance"
    }
    fn name(&self) -> &'static str {
        "Better Session Appearance"
    }
    fn contributions(&self) -> &'static [Contribution] {
        CONTRIBUTIONS
    }
    fn load(&self, _: &View, _: &ScopedRpc) -> Result<Vec<Effect>, String> {
        Ok(vec![])
    }
    fn render(&self, v: &View) -> Node {
        let Some(sid) = v.session.as_deref() else {
            return Node::new(
                "appearance",
                Kind::Muted,
                "Select a session to change its appearance",
            );
        };
        if v.surface == "session-row" {
            return Node::text(
                "glyph",
                glyph(session_value(v, "glyphs", sid).unwrap_or("circle-filled")),
            );
        }
        let mut root = Node::new("appearance", Kind::Column, "").children([Node::new(
            "title",
            Kind::Heading,
            "Session appearance",
        )]);
        root.children
            .push(
                Node::new("colors", Kind::Row, "").children(COLORS.iter().enumerate().map(
                    |(i, c)| {
                        Node::new(
                            format!("color/{i}"),
                            Kind::Swatch {
                                color: u32::from_str_radix(c.trim_start_matches('#'), 16)
                                    .unwrap_or(0),
                                selected: session_value(v, "colors", sid) == Some(c),
                            },
                            *c,
                        )
                        .action("color", json!(c))
                    },
                )),
            );
        root.children.push(
            Node::new(
                "custom",
                Kind::Input {
                    value: session_value(v, "colors", sid).unwrap_or("").into(),
                    multiline: false,
                },
                "Custom color (#RRGGBB)",
            )
            .action("custom-color", Value::Null),
        );
        root.children
            .push(Node::new("glyphs", Kind::Column, "").children(
                GLYPHS.chunks(4).enumerate().map(|(row, choices)| {
                    Node::new(format!("glyph-row/{row}"), Kind::Row, "").children(
                        choices.iter().map(|g| {
                            Node::new(format!("glyph-cell/{g}"), Kind::Column, "").children([
                                Node::new(
                                    *g,
                                    Kind::Check(
                                        session_value(v, "glyphs", sid).unwrap_or("circle-filled")
                                            == *g,
                                    ),
                                    format!("{} {g}", glyph(g)),
                                )
                                .action("glyph", json!(g)),
                            ])
                        }),
                    )
                }),
            ));
        root.children.push(Node::button(
            "default",
            "Use default dot and color",
            "reset",
            Value::Null,
        ));
        root
    }
    fn act(&self, v: &View, a: &Action, _: &ScopedRpc) -> Result<Vec<Effect>, String> {
        let sid = v.session.as_deref().ok_or("Select a session")?;
        let update = |key: &str, value: Option<Value>| {
            let mut map = v
                .saved
                .get(key)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(value) = value {
                map.insert(sid.into(), value);
            } else {
                map.remove(sid);
            }
            save(key, map)
        };
        match a.name.as_str() {
            "color" | "custom-color" => {
                let hex = a
                    .value
                    .as_str()
                    .or_else(|| a.value["value"].as_str())
                    .ok_or("Missing color")?;
                if !color_valid(hex) {
                    return Err("Enter a color as #RRGGBB".into());
                }
                Ok(vec![update("colors", Some(json!(hex)))])
            }
            "glyph" => {
                let g = a.value.as_str().ok_or("Missing glyph")?;
                if !GLYPHS.contains(&g) {
                    return Err("Unknown glyph".into());
                }
                Ok(vec![update("glyphs", Some(json!(g)))])
            }
            "reset" => Ok(vec![update("colors", None), update("glyphs", None)]),
            _ => Err("Unknown appearance action".into()),
        }
    }
}
