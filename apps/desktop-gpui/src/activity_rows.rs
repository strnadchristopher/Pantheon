//! Stable transcript hook; the activity lane supplies the richer result body.
use crate::theme::Palette;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::wire::Message;

pub fn render_background_result(msg: &Message, palette: &Palette, _cx: &mut App) -> AnyElement {
    let text = msg.text();
    let title = if msg.display_kind.as_deref() == Some("async_delegation_complete") {
        "Subagent finished"
    } else {
        "Update"
    };
    div()
        .w_full()
        .py(px(4.))
        .truncate()
        .text_size(px(12.))
        .text_color(palette.muted)
        .child(format!(
            "{title} · {}",
            text.lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(160)
                .collect::<String>()
        ))
        .into_any_element()
}
