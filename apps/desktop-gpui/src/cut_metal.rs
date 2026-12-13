//! The composer's primary keys: a chamfered, cut-metal rim around a glass
//! face. The rim catches light along its top bevel, the face carries a soft
//! sheen and depth, and hover or keyboard focus gathers a glow and sends one
//! glint across. Pressing seats the face; disabled keys go matte.
//!
//! Everything is painted from theme tokens, so both themes (and Walglass)
//! keep their validated label/face pairs.
use crate::theme::Palette;
use gpui::*;

/// Which key this is, and its state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tone {
    /// Send or Steer: the brand key.
    Primary,
    /// Stop: a quieter key with a warm rim.
    Stop,
    /// Nothing to send yet.
    Disabled,
}

#[derive(Clone, Copy)]
pub(crate) struct Finish {
    pub tone: Tone,
    pub palette: Palette,
    /// 0 at rest, 1 fully gathered (hover or keyboard focus), tweened.
    pub charged: f32,
    pub pressed: bool,
    /// Keyboard focus: a visible ring, independent of hover.
    pub focused: bool,
    /// Draw the passing glint (off under reduced motion).
    pub motion: bool,
}

/// Corner cut of the rim, in px.
pub(crate) const CHAMFER: f32 = 7.;

fn tone(color: Hsla, l: f32) -> Hsla {
    Hsla {
        l: l.clamp(0., 1.),
        ..color
    }
}

fn octagon(bounds: Bounds<Pixels>, cut: f32) -> PathBuilder {
    let (x0, y0) = (bounds.left(), bounds.top());
    let (x1, y1) = (bounds.right(), bounds.bottom());
    let c = px(cut.min(f32::from(bounds.size.height) / 2.));
    let mut path = PathBuilder::fill();
    path.move_to(point(x0 + c, y0));
    path.line_to(point(x1 - c, y0));
    path.line_to(point(x1, y0 + c));
    path.line_to(point(x1, y1 - c));
    path.line_to(point(x1 - c, y1));
    path.line_to(point(x0 + c, y1));
    path.line_to(point(x0, y1 - c));
    path.line_to(point(x0, y0 + c));
    path.close();
    path
}

fn outline(bounds: Bounds<Pixels>, cut: f32, width: f32) -> PathBuilder {
    let (x0, y0) = (bounds.left(), bounds.top());
    let (x1, y1) = (bounds.right(), bounds.bottom());
    let c = px(cut);
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(point(x0 + c, y0));
    path.line_to(point(x1 - c, y0));
    path.line_to(point(x1, y0 + c));
    path.line_to(point(x1, y1 - c));
    path.line_to(point(x1 - c, y1));
    path.line_to(point(x0 + c, y1));
    path.line_to(point(x0, y1 - c));
    path.line_to(point(x0, y0 + c));
    path.close();
    path
}

/// A chamfer stays parallel to the outer one when inset by `d` (45° cut).
fn inset(bounds: Bounds<Pixels>, d: f32) -> (Bounds<Pixels>, f32) {
    (bounds.inset(px(d)), (CHAMFER - d * 0.414).max(1.))
}

fn fill(window: &mut Window, path: PathBuilder, background: impl Into<Background>) {
    if let Ok(path) = path.build() {
        window.paint_path(path, background);
    }
}

fn down(top: Hsla, bottom: Hsla) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(top, 0.),
        linear_color_stop(bottom, 1.),
    )
}

/// The label color that pairs with this finish's face.
pub(crate) fn ink(finish: &Finish) -> Hsla {
    let p = finish.palette;
    match finish.tone {
        Tone::Primary => p.on_brand,
        Tone::Stop => p.ink.opacity(0.92),
        Tone::Disabled => p.ink.opacity(0.5),
    }
}

/// The soft light the key throws on the composer (behind the rim).
pub(crate) fn glow(finish: &Finish) -> Vec<BoxShadow> {
    let p = finish.palette;
    let (color, strength) = match finish.tone {
        Tone::Primary => (p.brand_ink, 0.10 + 0.32 * finish.charged),
        Tone::Stop => (p.error, 0.06 + 0.18 * finish.charged),
        Tone::Disabled => return Vec::new(),
    };
    let strength = if finish.pressed {
        strength * 0.55
    } else {
        strength
    };
    vec![
        BoxShadow {
            color: color.opacity(strength),
            offset: point(px(0.), px(if finish.pressed { 1. } else { 3. })),
            blur_radius: px(if finish.pressed {
                8.
            } else {
                10. + 8. * finish.charged
            }),
            spread_radius: px(0.),
        },
        // A tight contact shadow gives the key its weight on the surface.
        BoxShadow {
            color: black().opacity(if p.dark { 0.45 } else { 0.18 }),
            offset: point(px(0.), px(if finish.pressed { 0.5 } else { 1.5 })),
            blur_radius: px(if finish.pressed { 1. } else { 3. }),
            spread_radius: px(0.),
        },
    ]
}

/// Paints the rim, face, sheen, glint and focus ring inside `bounds`.
pub(crate) fn paint(bounds: Bounds<Pixels>, finish: &Finish, window: &mut Window) {
    let p = finish.palette;
    let charged = finish.charged.clamp(0., 1.);
    let lift = if finish.pressed { 0.6 } else { 1. };
    // Rim metal: a bright bevel at the top falling to a deep lower edge.
    let (rim_top, rim_bottom, face_top, face_bottom, bevel) = match finish.tone {
        Tone::Primary => {
            let base = p.brand;
            (
                tone(base, 0.90 + 0.06 * charged * lift).opacity(0.95),
                tone(base, if p.dark { 0.20 } else { 0.24 }),
                base,
                base,
                white().opacity((0.38 + 0.30 * charged) * lift),
            )
        }
        Tone::Stop => {
            let warm = p.error;
            let glass = if p.dark { 0.13 } else { 0.97 };
            (
                tone(warm, if p.dark { 0.80 } else { 0.62 }).opacity(0.9),
                tone(warm, if p.dark { 0.30 } else { 0.38 }).opacity(0.9),
                tone(p.elevated, glass + if p.dark { 0.05 } else { 0. }),
                tone(p.elevated, if p.dark { glass - 0.03 } else { glass - 0.06 }),
                white().opacity(if p.dark { 0.16 } else { 0.7 } * lift),
            )
        }
        Tone::Disabled => (
            p.ink.opacity(0.22),
            p.ink.opacity(0.10),
            p.elevated,
            p.elevated,
            white().opacity(if p.dark { 0.04 } else { 0.4 }),
        ),
    };
    fill(window, octagon(bounds, CHAMFER), down(rim_top, rim_bottom));
    // The glass face sits 1.5 px inside the rim.
    let (face, cut) = inset(bounds, 1.5);
    fill(window, octagon(face, cut), down(face_top, face_bottom));
    if finish.tone != Tone::Disabled {
        // Keep the reflection above the label's contrast-checked brand glass.
        let sheen = Bounds::new(face.origin, size(face.size.width, face.size.height * 0.24));
        let mut path = PathBuilder::fill();
        let c = px(cut);
        path.move_to(point(sheen.left() + c, sheen.top()));
        path.line_to(point(sheen.right() - c, sheen.top()));
        path.line_to(point(sheen.right(), sheen.top() + c));
        path.line_to(point(sheen.right(), sheen.bottom()));
        path.line_to(point(sheen.left(), sheen.bottom()));
        path.line_to(point(sheen.left(), sheen.top() + c));
        path.close();
        let sheen_alpha = match finish.tone {
            Tone::Primary => 0.20 + 0.08 * charged,
            _ => {
                if p.dark {
                    0.07
                } else {
                    0.5
                }
            }
        } * lift;
        fill(
            window,
            path,
            down(white().opacity(sheen_alpha), white().opacity(0.)),
        );
        // The cut edge: one hairline of light along the top bevel.
        let mut edge = PathBuilder::stroke(px(1.));
        edge.move_to(point(face.left() + px(cut) + px(1.), face.top() + px(0.5)));
        edge.line_to(point(face.right() - px(cut) - px(1.), face.top() + px(0.5)));
        if let Ok(edge) = edge.build() {
            window.paint_path(edge, bevel);
        }
        // A single glint crosses as the key gathers (never under reduced motion).
        if finish.motion && charged > 0.02 && charged < 0.98 && !finish.pressed {
            let lane = Bounds::new(
                point(face.left() + px(cut), face.top()),
                size(face.size.width - px(2. * cut), face.size.height),
            );
            let travel = f32::from(lane.size.width) + 24.;
            let x = lane.left() + px(-12. + travel * charged);
            let h = lane.size.height;
            let mut band = PathBuilder::fill();
            band.move_to(point(x, lane.top()));
            band.line_to(point(x + px(9.), lane.top()));
            band.line_to(point(x + px(3.), lane.top() + h));
            band.line_to(point(x - px(6.), lane.top() + h));
            band.close();
            let alpha = 0.30 * (1. - (2. * charged - 1.).abs());
            window.with_content_mask(Some(ContentMask { bounds: lane }), |window| {
                fill(window, band, white().opacity(alpha));
            });
        }
    }
    if finish.focused {
        // A visible keyboard ring that follows the cut, outside the rim.
        if let Ok(ring) = outline(bounds.dilate(px(3.)), CHAMFER + 1.2, 1.5).build() {
            window.paint_path(ring, p.brand_ink.opacity(0.95));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CHAMFER, inset};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn insets_keep_the_cut_parallel_and_positive() {
        let b = Bounds::new(point(px(0.), px(0.)), size(px(92.), px(32.)));
        let (face, cut) = inset(b, 1.5);
        assert_eq!(face.size.width, px(89.));
        assert!((cut - (CHAMFER - 0.621)).abs() < 0.01);
        assert!(inset(b, 40.).1 >= 1.);
    }
}
