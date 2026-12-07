use crate::theme::portal_paint;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::landing;

pub(crate) fn sidebar_surface(width: Pixels, height: Pixels, dark: bool, grain: bool) -> Div {
    let panel = div()
        .relative()
        .overflow_hidden()
        .bg(portal_paint(landing::sidebar_veil(dark)));
    if !grain {
        return panel;
    }

    // portal-artwork.css repeats the same source PNG at half its intrinsic size.
    const TILE: f32 = 128.;
    let columns = (f32::from(width) / TILE).ceil() as usize;
    let rows = (f32::from(height) / TILE).ceil() as usize;
    let asset = if dark {
        "sidebar-noise-dark.png"
    } else {
        "sidebar-noise-light.png"
    };
    panel.children((0..rows).flat_map(|row| {
        (0..columns).map(move |column| {
            img(ImageSource::Resource(Resource::Embedded(asset.into())))
                .absolute()
                .left(px(column as f32 * TILE))
                .top(px(row as f32 * TILE))
                .size(px(TILE))
        })
    }))
}
