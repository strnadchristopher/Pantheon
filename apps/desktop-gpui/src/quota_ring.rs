//! Waybar's `ring()` in GPUI: a faint full-circle track and a round-capped arc
//! from 12 o'clock, clockwise, as long as the remaining share.
use gpui::{prelude::*, *};
use std::f32::consts::{PI, TAU};

/// The hover card's gauge: radius 23, stroke 4.5 (`usage-view.hpp::gauge`).
pub(super) const RADIUS: f32 = 23.;
pub(super) const STROKE: f32 = 4.5;
pub(super) const SIZE: f32 = 2. * RADIUS + STROKE + 3.;
const SEGMENTS: f32 = 128.;
const CAP_STEPS: usize = 12;

pub(super) fn ring(fill: Option<f32>, color: Hsla, track: Hsla) -> impl IntoElement {
    ring_sized(fill, color, track, RADIUS, STROKE)
}

/// The same gauge at another size (the composer's context meter is radius 6.5, stroke 2).
pub(crate) fn ring_sized(
    fill: Option<f32>,
    color: Hsla,
    track: Hsla,
    radius: f32,
    stroke: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let center = bounds.center();
            let (cx, cy) = (f32::from(center.x), f32::from(center.y));
            paint_circle(window, cx, cy, track, radius, stroke);
            let Some(fraction) = fill.map(|f| f.clamp(0., 1.)).filter(|f| *f > 0.) else {
                return;
            };
            if TAU * fraction * radius >= TAU * radius - stroke {
                // The caps would meet: a closed ring.
                paint_circle(window, cx, cy, color, radius, stroke);
            } else {
                paint_polygon(
                    window,
                    &arc_outline_sized(cx, cy, fraction, radius, stroke),
                    color,
                );
            }
        },
    )
    .absolute()
    .inset_0()
}

fn paint_circle(window: &mut Window, cx: f32, cy: f32, color: Hsla, radius: f32, stroke: f32) {
    let mut path = PathBuilder::stroke(px(stroke));
    let steps = SEGMENTS as usize;
    for i in 0..=steps {
        let (x, y) = on_circle(cx, cy, TAU * i as f32 / SEGMENTS, radius);
        if i == 0 {
            path.move_to(point(px(x), px(y)));
        } else {
            path.line_to(point(px(x), px(y)));
        }
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint_polygon(window: &mut Window, points: &[(f32, f32)], color: Hsla) {
    let mut path = PathBuilder::fill();
    for (i, (x, y)) in points.iter().enumerate() {
        if i == 0 {
            path.move_to(point(px(*x), px(*y)));
        } else {
            path.line_to(point(px(*x), px(*y)));
        }
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Angle 0 is 12 o'clock; angles grow clockwise (screen y points down).
fn on_circle(cx: f32, cy: f32, angle: f32, radius: f32) -> (f32, f32) {
    (cx + radius * angle.sin(), cy - radius * angle.cos())
}

#[cfg(test)]
fn arc_outline(cx: f32, cy: f32, fraction: f32) -> Vec<(f32, f32)> {
    arc_outline_sized(cx, cy, fraction, RADIUS, STROKE)
}

/// One filled outline for the arc and both round caps, so a translucent
/// (stale) fill has no darker overlap where a cap would meet the stroke.
fn arc_outline_sized(cx: f32, cy: f32, fraction: f32, radius: f32, stroke: f32) -> Vec<(f32, f32)> {
    let half = stroke / 2.;
    let sweep = TAU * fraction;
    if sweep * radius < stroke {
        // Shorter than its own caps: a dot at the start of the track.
        let (x, y) = on_circle(cx, cy, sweep / 2., radius);
        return (0..24)
            .map(|i| {
                let a = TAU * i as f32 / 24.;
                (x + half * a.cos(), y + half * a.sin())
            })
            .collect();
    }
    let steps = (fraction * SEGMENTS).ceil().max(2.) as usize;
    let angle = |i: usize| sweep * i as f32 / steps as f32;
    let mut points: Vec<_> = (0..=steps)
        .map(|i| on_circle(cx, cy, angle(i), radius + half))
        .collect();
    // End cap: outward → forward (clockwise tangent) → inward.
    let (ex, ey) = on_circle(cx, cy, sweep, radius);
    let (out_x, out_y, fwd_x, fwd_y) = (sweep.sin(), -sweep.cos(), sweep.cos(), sweep.sin());
    points.extend((1..CAP_STEPS).map(|i| {
        let phi = PI * i as f32 / CAP_STEPS as f32;
        (
            ex + half * (out_x * phi.cos() + fwd_x * phi.sin()),
            ey + half * (out_y * phi.cos() + fwd_y * phi.sin()),
        )
    }));
    points.extend(
        (0..=steps)
            .rev()
            .map(|i| on_circle(cx, cy, angle(i), radius - half)),
    );
    // Start cap at 12 o'clock: inward → backward (left) → outward.
    let (sx, sy) = on_circle(cx, cy, 0., radius);
    points.extend((1..CAP_STEPS).map(|i| {
        let phi = PI * i as f32 / CAP_STEPS as f32;
        (sx - half * phi.sin(), sy + half * phi.cos())
    }));
    points
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` attribute would shadow the std one.
    use super::{RADIUS, SEGMENTS, STROKE, arc_outline, arc_outline_sized};

    #[test]
    fn the_arc_starts_at_twelve_and_runs_clockwise() {
        let quarter = arc_outline(0., 0., 0.25);
        let (x, y) = quarter[0];
        assert!(x.abs() < 1e-4 && (y + RADIUS + STROKE / 2.).abs() < 1e-4);
        // The outer edge reaches 3 o'clock (positive x) for a quarter.
        let steps = (0.25 * SEGMENTS).ceil() as usize;
        let (x, y) = quarter[steps];
        assert!((x - (RADIUS + STROKE / 2.)).abs() < 1e-3 && y.abs() < 1e-3);
        // Every point lies within the stroke band.
        for (x, y) in quarter {
            let r = (x * x + y * y).sqrt();
            assert!(r <= RADIUS + STROKE / 2. + 1e-3 && r >= RADIUS - STROKE / 2. - 1e-3);
        }
    }

    #[test]
    fn a_sliver_is_a_dot_not_a_self_crossing_outline() {
        assert_eq!(arc_outline(0., 0., 0.01).len(), 24);
    }

    #[test]
    fn a_small_ring_stays_inside_its_band() {
        for (x, y) in arc_outline_sized(0., 0., 0.6, 6.5, 2.) {
            let r = (x * x + y * y).sqrt();
            assert!((5.5 - 1e-3..=7.5 + 1e-3).contains(&r));
        }
    }
}
