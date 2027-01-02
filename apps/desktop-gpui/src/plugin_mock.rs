//! Draws a `mockup` block: a screen or a card sketched from nested boxes that size and
//! wrap themselves. Nothing in it does anything when pressed.
use super::{
    design::{self, INNER, L, M, S, Type, XS},
    scene::{play, pulse, tone},
};
use crate::theme::{Palette, scaled};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Mock, MockStyle};

#[derive(IntoElement)]
pub(super) struct Mockup {
    id: SharedString,
    body: Vec<Mock>,
    palette: Palette,
}
impl Mockup {
    pub fn new(id: SharedString, body: Vec<Mock>, palette: Palette) -> Self {
        Self { id, body, palette }
    }
}
impl RenderOnce for Mockup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let at = moves(&self.body)
            .then(|| play(&self.id, window, cx))
            .flatten();
        let pen = Pen {
            palette: self.palette,
            pulse: pulse(at),
        };
        // A capped width goes on a row's item: on a plain full-width box the words inside are
        // measured as if there were no cap.
        div().flex().w_full().child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .max_w(scaled(560.))
                .min_w_0()
                .gap(px(M))
                .children(self.body.iter().map(|n| pen.draw(n, false))),
        )
    }
}
fn moves(body: &[Mock]) -> bool {
    body.iter().any(|n| match n {
        Mock::Box { r#box, .. } => moves(r#box),
        Mock::Dot { pulse, .. } => *pulse,
        Mock::Ring { style, .. } => style.pulse,
        _ => false,
    })
}

struct Pen {
    palette: Palette,
    pulse: f32,
}
impl Pen {
    fn tone(&self, name: &str) -> Option<Hsla> {
        (!name.is_empty()).then(|| tone(name, self.palette))
    }
    fn draw(&self, node: &Mock, in_row: bool) -> AnyElement {
        let palette = self.palette;
        match node {
            Mock::Box { r#box, style } => self.frame(r#box, style, in_row),
            Mock::Text { text, style } => {
                let (kind, quiet) = match style.size.as_str() {
                    "title" => (Type::Title, false),
                    "small" => (Type::Caption, true),
                    "number" => (Type::Number, false),
                    _ => (Type::Body, false),
                };
                let color = self.tone(&style.tone).unwrap_or(if quiet {
                    palette.muted
                } else {
                    palette.ink
                });
                design::type_(div(), kind)
                    .min_w_0()
                    // A label of a word or two keeps its line.
                    .when(in_row && text.chars().count() <= 18, |t| {
                        t.flex_none().whitespace_nowrap()
                    })
                    .when(in_row && text.chars().count() > 18, |t| {
                        t.flex_1().min_w(px(110.))
                    })
                    .text_color(color)
                    .when(style.bold, |t| t.font_weight(FontWeight::SEMIBOLD))
                    .child(text.clone())
                    .into_any_element()
            }
            Mock::Dot { dot, pulse } => div()
                .flex_none()
                .size(px(9.))
                .rounded_full()
                .bg(tone(dot, palette).opacity(if *pulse { self.pulse } else { 1. }))
                .into_any_element(),
            Mock::Ring { ring, style } => {
                let color = self
                    .tone(&style.tone)
                    .unwrap_or_else(|| design::accent(palette));
                let beat = if style.pulse { self.pulse } else { 1. };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(scaled(112.))
                    .rounded_full()
                    .border_8()
                    .border_color(color.opacity(0.16 * beat))
                    .child(
                        design::type_(div(), Type::Strong)
                            .flex()
                            .items_center()
                            .justify_center()
                            .size_full()
                            .rounded_full()
                            .border_2()
                            .border_color(color)
                            .bg(color.opacity(0.10))
                            .text_color(palette.ink)
                            .child(ring.clone()),
                    )
                    .into_any_element()
            }
            Mock::Icon { icon, style } => {
                crate::icons::icon(icon, self.tone(&style.tone).unwrap_or(palette.muted), 18.)
                    .into_any_element()
            }
            Mock::Button { button, style } => {
                let color = self.tone(&style.tone);
                design::type_(div(), Type::Label)
                    .flex_none()
                    .when(in_row, |b| b.whitespace_nowrap())
                    .when(!in_row, |b| b.max_w_full())
                    .px(px(M + 2.))
                    .py(px(XS + 2.))
                    .rounded(px(INNER))
                    .bg(color.map_or(design::chip_fill(palette), |c| c.opacity(0.16)))
                    .text_color(color.unwrap_or(palette.ink))
                    .child(button.clone())
                    .into_any_element()
            }
            Mock::Bar { bar, style } => div()
                .flex_1()
                .min_w(px(40.))
                .h(px(6.))
                .rounded_full()
                .bg(design::chip_fill(palette))
                .child(
                    div()
                        .h_full()
                        .w(relative(bar.clamp(0., 1.)))
                        .rounded_full()
                        .bg(self
                            .tone(&style.tone)
                            .unwrap_or_else(|| design::accent(palette))),
                )
                // In a column flex_1 would stretch its height, so it sits in its own row.
                .map(|track| div().flex().w_full().items_center().child(track))
                .when(in_row, |row| row.flex_1().min_w(px(40.)))
                .into_any_element(),
            Mock::Line { .. } => div()
                .flex_none()
                .bg(design::hairline(palette))
                .when(in_row, |l| l.w(px(1.)).h(px(20.)))
                .when(!in_row, |l| l.w_full().h(px(1.)))
                .into_any_element(),
            Mock::Space { space } => match space.as_f64() {
                Some(n) => div()
                    .flex_none()
                    .size(px((n as f32).clamp(0., 80.)))
                    .into_any_element(),
                None => div().flex_1().into_any_element(),
            },
        }
    }
    fn frame(&self, children: &[Mock], style: &MockStyle, in_row: bool) -> AnyElement {
        let palette = self.palette;
        let row = style.dir == "row";
        let color = self.tone(&style.tone);
        // A row of boxes or buttons wraps; a row with words in it lets the words wrap instead.
        let wraps = row
            && children
                .iter()
                .all(|n| matches!(n, Mock::Box { .. } | Mock::Button { .. }));
        let (pad_x, pad_y, radius) = match style.look.as_str() {
            "panel" | "outline" => (L, M, 12.),
            "pill" => (L, S, 999.),
            "bubble" | "mine" => (M + 2., S, 16.),
            _ => (0., 0., 0.),
        };
        let (pad_x, pad_y) = style.pad.map_or((pad_x, pad_y), |p| {
            let p = p.clamp(0., 48.);
            (p, p)
        });
        let bubble = matches!(style.look.as_str(), "bubble" | "mine");
        let mut frame = div()
            .flex()
            .min_w_0()
            .when(!in_row, |f| f.max_w_full())
            .gap(px(style.gap.unwrap_or(S).clamp(0., 48.)))
            .px(px(pad_x))
            .py(px(pad_y))
            .rounded(px(radius));
        frame = if row {
            // Cards side by side share one height; anything else sits on one centre line.
            let cards = children
                .iter()
                .any(|n| matches!(n, Mock::Box { style, .. } if style.grow));
            frame
                .flex_row()
                .when(!cards, |f| f.items_center())
                .when(wraps && !cards, |f| f.flex_wrap())
        } else {
            frame.flex_col()
        };
        frame = match (row, style.align.as_str()) {
            (true, "center") => frame.justify_center(),
            (true, "end") => frame.justify_end(),
            (false, "center") => frame.items_center().text_center(),
            (false, "end") => frame.items_end(),
            _ => frame,
        };
        frame = match style.look.as_str() {
            "panel" | "pill" | "bubble" => {
                frame.bg(color.map_or(design::chip_fill(palette), |c| c.opacity(0.14)))
            }
            "mine" => frame.bg(color
                .unwrap_or_else(|| design::accent(palette))
                .opacity(if palette.dark { 0.24 } else { 0.14 })),
            "outline" => frame
                .border_1()
                .border_color(color.map_or(tone("line", palette), |c| c.opacity(0.6))),
            _ => frame,
        };
        if style.grow && in_row {
            frame = frame.flex_1().min_w(px(120.));
        } else if in_row {
            frame = frame.flex_initial();
        } else if !bubble {
            frame = frame.w_full();
        }
        let frame = frame.children(children.iter().map(|n| self.draw(n, row)));
        if bubble && !in_row {
            // A chat bubble hugs a few words, on its own side; a long message fills the line.
            let long = children
                .iter()
                .any(|n| matches!(n, Mock::Text { text, .. } if text.chars().count() > 32));
            return div()
                .flex()
                .w_full()
                .when(style.look == "mine", |r| r.justify_end().pl(px(40.)))
                .when(style.look == "bubble", |r| r.pr(px(40.)))
                .child(frame.when(long, |f| f.flex_1()))
                .into_any_element();
        }
        frame.into_any_element()
    }
}
