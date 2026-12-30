//! The GenUI block design system: `plugins/hermes-genui/DESIGN.md` in code.
//! One spacing scale, one type scale, a card radius and an inner radius, one card
//! surface, one tile surface, neutral chips, and one accent. Every block paints
//! through these helpers; a size, gap or colour written inline is a bug.
use crate::theme::{Palette, scaled};
use gpui::{prelude::*, *};

/// Spacing: 4 for tight inner gaps, then the 8-point steps.
pub(super) const XS: f32 = 4.;
pub(super) const S: f32 = 8.;
pub(super) const M: f32 = 12.;
pub(super) const L: f32 = 16.;
pub(super) const XL: f32 = 24.;
/// The block card's corner; everything inside it (tiles, controls) uses `INNER`
/// (card radius less its 4 px inset), chips the small `CHIP`.
pub(super) const CARD: f32 = 12.;
pub(super) const INNER: f32 = 8.;
pub(super) const CHIP: f32 = 6.;

/// The type scale: five sizes. Emphasis is weight and colour, never a new size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Type {
    /// A board's own title (20).
    Display,
    /// A block or card title (16).
    Title,
    /// A button, a tab, a field's name (14, medium).
    Label,
    /// An item's name: a tile, a list row (14, semibold). Same size as body,
    /// stronger by weight alone.
    Strong,
    /// Reading text (14, roomy leading).
    Body,
    /// Secondary facts: notes under a label, units, table headers, chips (12).
    Caption,
    /// The one big number of a stat or a meter (28).
    Number,
}

impl Type {
    pub(super) fn metrics(self) -> (f32, f32, FontWeight) {
        match self {
            Type::Display => (20., 28., FontWeight::SEMIBOLD),
            Type::Title => (16., 24., FontWeight::SEMIBOLD),
            Type::Label => (14., 20., FontWeight::MEDIUM),
            Type::Strong => (14., 20., FontWeight::SEMIBOLD),
            Type::Body => (14., 22., FontWeight::NORMAL),
            Type::Caption => (12., 16., FontWeight::NORMAL),
            Type::Number => (28., 34., FontWeight::SEMIBOLD),
        }
    }
}

/// Sets size, leading and weight from the scale.
pub(super) fn type_<T: Styled>(element: T, kind: Type) -> T {
    let (size, leading, weight) = kind.metrics();
    element
        .text_size(scaled(size))
        .line_height(scaled(leading))
        .font_weight(weight)
}

/// Text in one step of the scale, in its usual colour.
pub(super) fn words(text: impl Into<SharedString>, kind: Type, palette: Palette) -> Div {
    type_(div(), kind)
        .text_color(match kind {
            Type::Body => body(palette),
            Type::Caption => palette.muted,
            Type::Display | Type::Title | Type::Label | Type::Strong | Type::Number => palette.ink,
        })
        .child(text.into())
}

/// Reading text: a step quieter than titles so the hierarchy shows.
pub(super) fn body(palette: Palette) -> Hsla {
    palette.ink.opacity(0.84)
}

/// The one accent: a primary action, the active step, a tick, a progress fill.
pub(super) fn accent(palette: Palette) -> Hsla {
    palette.brand_ink
}

/// Data marks: the first chart series, progress and meter fills. Ink, softened, so
/// a board of numbers stays calm; categorical colour starts at the second series.
pub(super) fn data(palette: Palette) -> Hsla {
    palette.ink.opacity(if palette.dark { 0.78 } else { 0.72 })
}

/// Marks drawn on an ink fill (a tick, the primary action's words).
pub(super) fn on_ink(palette: Palette) -> Hsla {
    if palette.dark {
        black().opacity(0.9)
    } else {
        white()
    }
}

/// Hairlines inside a card (table rows); the card edge itself is `edge`.
pub(super) fn hairline(palette: Palette) -> Hsla {
    palette.ink.opacity(if palette.dark { 0.07 } else { 0.08 })
}

/// The card's quiet border.
pub(super) fn edge(palette: Palette) -> Hsla {
    palette.ink.opacity(if palette.glass {
        0.12
    } else if palette.dark {
        0.08
    } else {
        0.09
    })
}

/// The block card's fill. Over a transparent (glass) window it is the raised
/// surface, nearly opaque, so the wallpaper never shows through reading text.
pub(super) fn card_fill(palette: Palette) -> Hsla {
    if palette.glass {
        palette
            .elevated
            .opacity(if palette.dark { 0.86 } else { 0.92 })
    } else if palette.dark {
        palette.ink.opacity(0.04)
    } else {
        palette.elevated
    }
}

/// A tile inside a card: fill only, a step up from the card.
pub(super) fn tile_fill(palette: Palette) -> Hsla {
    palette.ink.opacity(if palette.dark { 0.05 } else { 0.035 })
}

/// A neutral chip's fill.
pub(super) fn chip_fill(palette: Palette) -> Hsla {
    palette.ink.opacity(if palette.dark { 0.08 } else { 0.06 })
}

/// Pointer feedback on anything clickable: colour only, so nothing shifts.
pub(super) fn hover_fill(palette: Palette) -> Hsla {
    palette.ink.opacity(0.06)
}
pub(super) fn press_fill(palette: Palette) -> Hsla {
    palette.ink.opacity(0.11)
}

/// The block card: fill, a quiet border, padding; its title sits inside.
pub(super) fn card(palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(px(M))
        .p(px(L))
        .rounded(px(CARD))
        .border_1()
        .border_color(edge(palette))
        .bg(card_fill(palette))
}

/// An item inside a card: fill only, no border.
pub(super) fn tile(palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(S))
        .p(px(M))
        .rounded(px(INNER))
        .bg(tile_fill(palette))
}

/// A neutral chip: muted fill, normal text. Tones only tint the text.
pub(super) fn chip(text: &str, tone: Option<Hsla>, palette: Palette) -> Div {
    type_(div(), Type::Caption)
        .flex()
        .flex_none()
        .items_center()
        .px(px(S))
        .py(px(3.))
        .max_w_full()
        .rounded(px(CHIP))
        .bg(chip_fill(palette))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tone.unwrap_or(body(palette)))
        .child(text.to_string())
}

/// A step's number in a small circle: neutral, or the accent when it is the active step.
pub(super) fn marker(text: &str, active: bool, palette: Palette) -> Div {
    type_(div(), Type::Caption)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded_full()
        .font_weight(FontWeight::SEMIBOLD)
        .when(active, |m| m.bg(palette.brand).text_color(palette.on_brand))
        .when(!active, |m| {
            m.bg(chip_fill(palette))
                .text_color(palette.ink.opacity(0.7))
        })
        .child(text.to_string())
}

/// A block's reading text with the inline marks agents write: `**bold**` turns
/// semibold in ink, `` `code` `` a step brighter. The markers themselves never show.
pub(super) fn inline(text: &str, palette: Palette) -> StyledText {
    let mut plain = String::with_capacity(text.len());
    let mut marks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (open, close, style) = if rest.starts_with("**") {
            (
                "**",
                "**",
                HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    color: Some(palette.ink),
                    ..Default::default()
                },
            )
        } else if rest.starts_with('`') {
            (
                "`",
                "`",
                HighlightStyle {
                    color: Some(palette.ink),
                    background_color: Some(chip_fill(palette)),
                    ..Default::default()
                },
            )
        } else {
            let ch = rest.chars().next().unwrap();
            plain.push(ch);
            rest = &rest[ch.len_utf8()..];
            continue;
        };
        let inside = &rest[open.len()..];
        match inside.find(close) {
            Some(end) if end > 0 => {
                let start = plain.len();
                plain.push_str(&inside[..end]);
                marks.push((start..plain.len(), style));
                rest = &inside[end + close.len()..];
            }
            _ => {
                plain.push_str(open);
                rest = inside;
            }
        }
    }
    StyledText::new(plain).with_highlights(marks)
}
