//! Draws an agent's creature and its name's colour (`hermes_desktop_gpui::agent_avatar`).
use crate::theme::Palette;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::agent_avatar::{GRID, Look};

/// Beside a name in running text and headers: one screen pixel or more to each cell.
pub(crate) const INLINE: f32 = 16.;

/// The agent's creature, `size` points square. It needs no backing: its own colours read on
/// light, dark and glass.
pub(crate) fn avatar(name: &str, size: f32) -> impl IntoElement + use<> {
    let pixels = Look::of(name).pixels();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Cell edges land on device pixels, so neighbours meet without seams at any scale.
            let scale = window.scale_factor();
            let edge = |origin: Pixels, length: Pixels, at: usize| {
                let along = f32::from(origin) + f32::from(length) * at as f32 / GRID as f32;
                px((along * scale).round() / scale)
            };
            for (y, cells) in pixels.iter().enumerate() {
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
        },
    )
    .flex_none()
    .size(px(size))
}

/// The colour the agent's name is written in.
pub(crate) fn agent_ink(name: &str, palette: Palette) -> Hsla {
    rgb(Look::of(name).ink(palette.dark)).into()
}
