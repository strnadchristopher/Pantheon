//! Draws an agent's creature and its name's colour (`hermes_desktop_gpui::agent_avatar`).
use crate::theme::Palette;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    agent_avatar::{GRID, Look},
    ui_settings::agent_avatars,
};

/// Beside a name in running text and headers: one screen pixel or more to each cell.
pub(crate) const INLINE: f32 = 16.;

/// The agent's creature, `size` points square. It needs no backing: its own colours read on
/// light, dark and glass. `None` when Settings hides avatars.
pub(crate) fn avatar(name: &str, size: f32) -> Option<impl IntoElement + use<>> {
    if !agent_avatars() {
        return None;
    }
    let look = Look::of(name);
    Some(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint(&look, bounds, window),
        )
        .flex_none()
        .size(px(size)),
    )
}

/// The main agent's avatar, or Pantheon's eye in its place when avatars are hidden: these spots
/// always hold an icon.
pub(crate) fn home_mark(name: &str, size: f32, ink: Hsla) -> AnyElement {
    match avatar(name, size) {
        Some(avatar) => avatar.into_any_element(),
        None => crate::brand::eye(ink, size).into_any_element(),
    }
}

/// `text` with its agent's creature before the first line, or alone when nobody is named.
pub(crate) fn beside(agent: Option<&str>, size: f32, text: Div) -> Div {
    let Some(agent) = agent.map(str::trim).filter(|agent| !agent.is_empty()) else {
        return text;
    };
    let Some(avatar) = avatar(agent, size) else {
        return text;
    };
    div()
        .flex()
        .items_start()
        .min_w_0()
        .gap(px(6.))
        .child(div().flex_none().mt(px(1.5)).child(avatar))
        .child(text.flex_1().min_w_0())
}

pub(crate) fn paint(look: &Look, bounds: Bounds<Pixels>, window: &mut Window) {
    // Cell edges land on device pixels, so neighbours meet without seams at any scale.
    let scale = window.scale_factor();
    let edge = |origin: Pixels, length: Pixels, at: usize| {
        let along = f32::from(origin) + f32::from(length) * at as f32 / GRID as f32;
        px((along * scale).round() / scale)
    };
    for (y, cells) in look.pixels().iter().enumerate() {
        let top = edge(bounds.origin.y, bounds.size.height, y);
        let bottom = edge(bounds.origin.y, bounds.size.height, y + 1);
        let mut x = 0;
        for run in cells.chunk_by(|a, b| a == b) {
            let end = x + run.len();
            if let Some(color) = run[0] {
                let left = edge(bounds.origin.x, bounds.size.width, x);
                let right = edge(bounds.origin.x, bounds.size.width, end);
                window.paint_quad(fill(
                    Bounds::from_corners(point(left, top), point(right, bottom)),
                    rgb(color),
                ));
            }
            x = end;
        }
    }
}

/// The colour the agent's name is written in.
pub(crate) fn agent_ink(name: &str, palette: Palette) -> Hsla {
    rgb(Look::of(name).ink(palette.dark)).into()
}
