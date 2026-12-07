use crate::workspace::Theme;
use gpui::{AnyElement, Hsla, WindowAppearance, rgb};

// Fork references: themes/portal.ts and app/redesign/tokens/{space,shape,raw,color,sidebar}.css.
pub const RAIL: f32 = hermes_desktop_gpui::landing::RAIL_WIDTH;
pub const RAIL_BUTTON: f32 = 40.;
pub const SIDEBAR: f32 = 340.;
pub const FRAME_RADIUS: f32 = 15.;
pub const CHAT_WIDTH: f32 = hermes_desktop_gpui::landing::CONVERSATION_WIDTH;
pub const LANDING_WIDTH: f32 = 640.;
pub const CONTENT_PAD: f32 = hermes_desktop_gpui::landing::COMPOSER_INSET;
pub const COMPOSER_FLOOR: f32 = hermes_desktop_gpui::landing::COMPOSER_FLOOR;
pub const WIDE: f32 = 1024.;
pub const COMPACT: f32 = hermes_desktop_gpui::landing::COMPACT_WIDTH;

#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: Hsla,
    pub panel: Hsla,
    pub stage: Hsla,
    pub landing: Hsla,
    pub elevated: Hsla,
    pub composer: Hsla,
    pub bubble: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub line: Hsla,
    pub brand: Hsla,
    pub on_brand: Hsla,
    pub brand_ink: Hsla,
    pub online: Hsla,
    pub error: Hsla,
    pub dark: bool,
}

impl Palette {
    pub fn new(theme: Theme, appearance: WindowAppearance) -> Self {
        let dark = match theme {
            Theme::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            Theme::Light => false,
            Theme::Dark => true,
        };
        let color =
            |light, dark_color| -> Hsla { rgb(if dark { dark_color } else { light }).into() };
        let ink = color(0x171719, 0xf2f2f2);
        let surfaces = hermes_desktop_gpui::landing::surfaces(dark);
        Self {
            canvas: discovery_color(surfaces.canvas),
            panel: color(0xfcfcfc, 0x0d0d24),
            stage: discovery_color(surfaces.conversation),
            landing: discovery_color(surfaces.landing),
            elevated: color(0xffffff, 0x0d0d1e),
            composer: discovery_color(surfaces.composer),
            bubble: ink.opacity(if dark { 0.05 } else { 0.02 }),
            ink,
            muted: color(0x62626b, 0xa1a1ab),
            hover: ink.opacity(0.07),
            selected: ink.opacity(0.10),
            line: ink.opacity(0.10),
            brand: rgb(0x0000f2).into(),
            on_brand: rgb(0xf2f2f2).into(),
            brand_ink: color(0x0000f2, 0x8585ff),
            online: color(0x0f6d4a, 0x00f279),
            error: color(0xb3293d, 0xf0949e),
            dark,
        }
    }
}
pub const SIDEBAR_MIN: f32 = 280.;
pub const SIDEBAR_MAX: f32 = 380.;

pub fn discovery_color(color: [f32; 3]) -> Hsla {
    gpui::Rgba {
        r: color[0],
        g: color[1],
        b: color[2],
        a: 1.,
    }
    .into()
}

pub fn portal_paint(paint: hermes_desktop_gpui::landing::Paint) -> Hsla {
    let [r, g, b, a] = paint.rgba();
    gpui::Rgba { r, g, b, a }.into()
}

pub fn icon(
    name: &str,
    fallback: &'static str,
    color: Hsla,
    size: f32,
    has_icons: bool,
) -> AnyElement {
    use gpui::prelude::*;
    if has_icons || name == "rail-robot" {
        gpui::svg()
            .path(format!("{name}.svg"))
            .size(gpui::px(size))
            .text_color(color)
            .into_any_element()
    } else {
        gpui::div()
            .size(gpui::px(size))
            .flex()
            .items_center()
            .justify_center()
            .text_size(gpui::px(size * 0.8))
            .text_color(color)
            .child(fallback)
            .into_any_element()
    }
}
