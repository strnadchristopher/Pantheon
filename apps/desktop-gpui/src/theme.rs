use crate::workspace::Theme;
use gpui::{AnyElement, Hsla, WindowAppearance, rgb};
use serde::Deserialize;
use std::{fs, io::Read, path::PathBuf};

// Fork references: themes/portal.ts and app/redesign/tokens/{space,shape,raw,color,sidebar}.css.
pub const RAIL: f32 = hermes_desktop_gpui::landing::RAIL_WIDTH;
pub use hermes_desktop_gpui::window_chrome::{
    RAIL_BUTTON_SIZE as RAIL_BUTTON, RAIL_MARK_SIZE as RAIL_MARK,
};
pub const RAIL_NAV_TOP: f32 = 79.;
pub const ARCHIE_RAIL: f32 = RAIL_BUTTON + 8.;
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
    pub classic: bool,
    /// The window's own fill, under every surface. Translucent in glass mode.
    pub backdrop: Hsla,
    /// The sidebar's tint (glass and Walglass; Portal keeps its painted veil).
    pub sidebar: Hsla,
    /// 1px separators between tiles and between the sidebar and the stage.
    pub hairline: Hsla,
    /// The window is transparent: canvas/stage/landing/panel let the
    /// (blurred) wallpaper through `backdrop`.
    pub glass: bool,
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
        let canvas = discovery_color(surfaces.canvas);
        Self {
            canvas,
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
            classic: false,
            backdrop: canvas,
            sidebar: sidebar_tint(dark),
            hairline: hairline(ink, dark),
            glass: false,
        }
    }

    /// Glass: the window is transparent, so the flat surfaces drop their fill
    /// and one translucent `backdrop` veils the wallpaper. The veil is opaque
    /// enough that body text keeps its contrast over a bright, busy wallpaper;
    /// raised surfaces (menus, dialogs) stay opaque.
    pub fn glass(mut self) -> Self {
        let clear = gpui::transparent_black();
        let base = self.backdrop;
        self.glass = true;
        self.backdrop = base.opacity(if self.dark { GLASS_DARK } else { GLASS_LIGHT });
        self.canvas = clear;
        self.stage = clear;
        self.landing = clear;
        self.panel = clear;
        // The sidebar stacks a deeper veil of the same hue on the backdrop:
        // together they let through under a tenth of the wallpaper, so its
        // rows read over a bright, busy desktop while the stage stays glassy.
        self.sidebar = Hsla {
            l: if self.dark {
                base.l * 0.72
            } else {
                (base.l * 1.04).min(1.)
            },
            a: 0.62,
            ..base
        };
        self
    }

    /// Small status chips: a faint ink wash over glass (an opaque slab reads
    /// as a black block on the wallpaper), the raised surface otherwise.
    pub fn chip(&self) -> Hsla {
        if self.glass {
            self.ink.opacity(0.08)
        } else {
            self.elevated
        }
    }

    pub fn classic(mut self) -> Self {
        let color = |light, dark| rgb(if self.dark { dark } else { light }).into();
        self.classic = true;
        self.canvas = color(0xffffff, 0x05080d);
        self.panel = self.canvas;
        self.stage = color(0xf8f9fc, 0x0d1117);
        self.landing = self.stage;
        self.elevated = color(0xffffff, 0x151b24);
        self.composer = self.stage;
        self.bubble = color(0xe8eef7, 0x111b2a);
        self.brand = color(0x153a74, 0x8ab4fa);
        self.brand_ink = self.brand;
        self.on_brand = color(0xffffff, 0x0d1117);
        self.backdrop = self.canvas;
        self
    }
}

/// Backdrop opacity in glass mode. Measured against a white wallpaper: the
/// dark veil keeps #f2f2f2 body text above 9:1, the light veil keeps #171719
/// above 10:1, and the blur still reads as glass.
pub const GLASS_DARK: f32 = 0.80;
pub const GLASS_LIGHT: f32 = 0.82;

/// The sidebar sits on the window backdrop. A darker (light: whiter) veil
/// separates it from the stage and keeps its rows legible on any wallpaper.
fn sidebar_tint(dark: bool) -> Hsla {
    if dark {
        gpui::black().opacity(0.30)
    } else {
        gpui::white().opacity(0.55)
    }
}

fn hairline(ink: Hsla, dark: bool) -> Hsla {
    ink.opacity(if dark { 0.09 } else { 0.11 })
}

pub const SIDEBAR_MIN: f32 = 280.;
pub const SIDEBAR_MAX: f32 = 380.;

#[derive(Clone, Copy)]
pub struct ArchieColors {
    background: u32,
    surface: u32,
    foreground: u32,
    accent: u32,
    selection: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchieFile {
    background: String,
    surface: String,
    foreground: String,
    accent: String,
    selection_text: String,
    selection_contrast: f32,
    worst_case_body_contrast: f32,
}

impl ArchieColors {
    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share/wal-glass/palette.json"))
    }

    pub fn available() -> bool {
        Self::path().is_some_and(|path| path.is_file())
    }

    pub fn load() -> Option<Self> {
        let path = Self::path()?;
        if !fs::symlink_metadata(&path).ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .ok()?
            .take(8193)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > 8192 {
            return None;
        }
        let raw: ArchieFile = serde_json::from_slice(&bytes).ok()?;
        let color = |text: &str| {
            let hex = text.strip_prefix('#')?;
            (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .then(|| u32::from_str_radix(hex, 16).ok())
                .flatten()
        };
        let colors = Self {
            background: color(&raw.background)?,
            surface: color(&raw.surface)?,
            foreground: color(&raw.foreground)?,
            accent: color(&raw.accent)?,
            selection: color(&raw.selection_text)?,
        };
        ([
            (colors.background, colors.foreground),
            (colors.surface, colors.foreground),
            (colors.accent, colors.selection),
        ]
        .into_iter()
        .all(|(a, b)| contrast(a, b) >= 4.5)
            && [raw.selection_contrast, raw.worst_case_body_contrast]
                .into_iter()
                .all(|value| (4.5..=21.).contains(&value)))
        .then_some(colors)
    }

    /// Walglass colors. Opaque surfaces use the wallpaper's background; glass
    /// mode (`Palette::glass`) then clears them over a translucent backdrop.
    pub fn apply(self, mut palette: Palette) -> Palette {
        palette.dark = luminance(self.background) < luminance(self.foreground);
        palette.canvas = rgb(self.background).into();
        palette.backdrop = palette.canvas;
        palette.stage = palette.canvas;
        palette.landing = palette.canvas;
        palette.panel = palette.canvas;
        palette.elevated = rgb(self.surface).into();
        palette.composer = palette.elevated;
        palette.ink = rgb(self.foreground).into();
        palette.muted = palette.ink.opacity(0.78);
        palette.bubble = palette.ink.opacity(0.13);
        palette.hover = palette.ink.opacity(0.07);
        palette.selected = palette.ink.opacity(0.10);
        palette.line = palette.ink.opacity(0.15);
        palette.hairline = hairline(palette.ink, palette.dark);
        palette.sidebar = sidebar_tint(palette.dark);
        palette.brand = rgb(self.accent).into();
        palette.brand_ink = palette.brand;
        palette.on_brand = rgb(self.selection).into();
        palette
    }
}

fn luminance(color: u32) -> f32 {
    let [red, green, blue] = [16, 8, 0].map(|shift| {
        let channel = ((color >> shift) & 255) as f32 / 255.;
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_clears_flat_surfaces_and_keeps_raised_ones_opaque() {
        for theme in [Theme::Dark, Theme::Light] {
            let opaque = Palette::new(theme, WindowAppearance::Dark);
            let glass = opaque.glass();
            assert!(glass.glass && !opaque.glass);
            for surface in [glass.canvas, glass.stage, glass.landing, glass.panel] {
                assert_eq!(surface.a, 0.);
            }
            assert_eq!(glass.elevated, opaque.elevated);
            assert!(glass.backdrop.a >= 0.8 && glass.backdrop.a < 1.);
            // Wallpaper share left under the sidebar: backdrop veil × sidebar veil.
            let leak = (1. - glass.backdrop.a) * (1. - glass.sidebar.a);
            assert!(leak < 0.1, "{leak}");
        }
    }

    #[test]
    fn walglass_is_opaque_until_glass_is_applied() {
        let colors = ArchieColors {
            background: 0x1b1f2a,
            surface: 0x262b38,
            foreground: 0xe8e6e3,
            accent: 0x7aa2f7,
            selection: 0x10131a,
        };
        let palette = colors.apply(Palette::new(Theme::Dark, WindowAppearance::Dark));
        assert!(palette.dark && palette.canvas.a == 1. && palette.backdrop.a == 1.);
        assert_eq!(palette.glass().canvas.a, 0.);
    }
}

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
