use crate::theme::portal_paint;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{landing, ui_settings::Backdrop};

macro_rules! backdrops {
    ($($name:literal),* $(,)?) => {
        &[$(
            (
                concat!("backdrop-", $name, ".webp"),
                include_bytes!(concat!("../assets/backdrops/", $name, ".webp")) as &[u8],
            ),
            (
                concat!("backdrop-", $name, "-thumb.webp"),
                include_bytes!(concat!("../assets/backdrops/", $name, "-thumb.webp")) as &[u8],
            ),
        )*]
    };
}

/// Pantheon's paintings as window backdrops (softened, 1280px) and their
/// Settings thumbnails, derived by `scripts/pantheon_backdrops.py`.
pub(crate) const BACKDROPS: &[(&str, &[u8])] = backdrops![
    "hero",
    "conclave",
    "liveness",
    "janitor",
    "talk-like-me",
    "measured",
];

pub(crate) fn backdrop_asset(path: &str) -> Option<&'static [u8]> {
    BACKDROPS
        .iter()
        .find(|(name, _)| *name == path)
        .map(|(_, bytes)| *bytes)
}

fn backdrop_image(backdrop: Backdrop, thumb: bool) -> Option<Img> {
    let name = backdrop.artwork()?;
    let path = if thumb {
        format!("backdrop-{name}-thumb.webp")
    } else {
        format!("backdrop-{name}.webp")
    };
    Some(img(ImageSource::Resource(Resource::Embedded(path.into()))).object_fit(ObjectFit::Cover))
}

/// The painting behind the whole window, cover-fitted. The UI's own veil
/// (`Palette::veiled`) dims it; the asset is already softened. One image quad
/// per frame, so scrolling and typing cost the same as over plain glass.
pub(crate) fn artwork(backdrop: Backdrop, palette: crate::theme::Palette) -> Option<Div> {
    let image = backdrop_image(backdrop, false)?;
    Some(
        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            // Under the image while it decodes (and if it can't): the theme's
            // own canvas, so the first frame never flashes the desktop.
            .bg(palette.backdrop.opacity(1.))
            .child(image.size_full()),
    )
}

/// A Settings tile for one Background choice: thumbnail, name below, the
/// chosen one ringed. `preview` paints the non-artwork choices.
pub(crate) fn backdrop_tile(
    id: impl Into<ElementId>,
    label: &'static str,
    preview: AnyElement,
    chosen: bool,
    palette: crate::theme::Palette,
) -> Stateful<Div> {
    let ring = if chosen {
        palette.ink.opacity(0.85)
    } else {
        palette.line
    };
    div()
        .id(id)
        .relative()
        .flex()
        .flex_col()
        .gap(px(6.))
        .w(px(TILE_W + 6.))
        .flex_none()
        .tab_index(0)
        .cursor_pointer()
        .child(
            div()
                .p(px(2.))
                .rounded(px(10.))
                .border_1()
                .border_color(ring)
                .when(!chosen, |frame| {
                    frame.hover(move |frame| frame.border_color(palette.ink.opacity(0.35)))
                })
                .focus(move |frame| frame.border_color(palette.ink.opacity(0.6)))
                .child(
                    div()
                        .w(px(TILE_W))
                        .h(px(TILE_H))
                        .rounded(px(7.))
                        .overflow_hidden()
                        .child(preview),
                ),
        )
        .child(
            div()
                .px(px(3.))
                .text_size(crate::theme::scaled(12.))
                .line_height(crate::theme::scaled(16.))
                .truncate()
                .text_color(if chosen { palette.ink } else { palette.muted })
                .when(chosen, |name| name.font_weight(FontWeight::MEDIUM))
                .child(label),
        )
}

// Four framed previews and three 10px gaps fit the 482px Settings grid.
// Two rows leave the glass controls visible below the thumbnails.
pub(crate) const TILE_W: f32 = 107.;
pub(crate) const TILE_H: f32 = 66.;

/// The thumbnail inside an artwork's tile.
pub(crate) fn backdrop_thumb(backdrop: Backdrop) -> Option<AnyElement> {
    backdrop_image(backdrop, true).map(|image| image.size_full().into_any_element())
}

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
