//! Word-style caret glide. When the insertion point moves, the painted caret
//! slides from where it was to where it now belongs over a short ease-out.
//! Each move retargets from the caret's current painted spot, so fast typing
//! stays continuous: no queue, no overshoot. Text is never delayed; only the
//! caret travels. Pure state with time injected, so it is unit-tested.
//!
//! Spots are in content space (relative to the layout origin), so scrolling
//! and the composer's height tween carry the caret with the text instead of
//! starting a glide.
use super::*;
use std::time::Duration;

/// Travel time for any move, short or long: long jumps simply move faster.
pub(super) const GLIDE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    pub(super) x: Pixels,
    pub(super) y: Pixels,
    pub(super) height: Pixels,
}

#[derive(Clone, Copy, Debug)]
struct Glide {
    from: Spot,
    to: Spot,
    started: Instant,
}

impl Glide {
    fn value(&self, now: Instant) -> Spot {
        let t = now.saturating_duration_since(self.started).as_secs_f32() / GLIDE.as_secs_f32();
        if t >= 1. {
            return self.to;
        }
        let e = crate::shell_widgets::ease_out(t);
        let mix = |a: Pixels, b: Pixels| a + (b - a) * e;
        Spot {
            x: mix(self.from.x, self.to.x),
            y: mix(self.from.y, self.to.y),
            height: mix(self.from.height, self.to.height),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CaretMotion {
    glide: Option<Glide>,
    width: Pixels,
}

impl CaretMotion {
    /// Jump rather than glide: nothing painted yet, the wrap width changed, or
    /// the caret's current spot has left `visible` (content-space top, bottom).
    pub(super) fn must_snap(&self, width: Pixels, now: Instant, visible: (Pixels, Pixels)) -> bool {
        let Some(glide) = self.glide else {
            return true;
        };
        let at = glide.value(now);
        width != self.width || at.y + at.height < visible.0 || at.y > visible.1
    }

    /// The spot to paint at `now`, after moving the destination to `target`.
    pub(super) fn sample(&mut self, target: Spot, width: Pixels, now: Instant, snap: bool) -> Spot {
        self.width = width;
        match &mut self.glide {
            Some(glide) if !snap => {
                if target != glide.to {
                    *glide = Glide {
                        from: glide.value(now),
                        to: target,
                        started: now,
                    };
                }
                glide.value(now)
            }
            _ => {
                self.glide = Some(Glide {
                    from: target,
                    to: target,
                    started: now,
                });
                target
            }
        }
    }

    /// The current glide frozen `elapsed` after it began (acceptance captures).
    pub(super) fn held(&self, elapsed: Duration) -> Option<Spot> {
        self.glide.map(|glide| glide.value(glide.started + elapsed))
    }

    /// Still travelling, so another frame is needed. False once settled.
    pub(super) fn moving(&self, now: Instant) -> bool {
        self.glide
            .is_some_and(|glide| glide.from != glide.to && now < glide.started + GLIDE)
    }
}

/// The probe/fixture may ask for the caret to be painted for capture.
pub(super) fn observed_caret() -> bool {
    std::env::var_os("PARITY_TYPE_FACE").is_some()
        || std::env::var_os("PARITY_SMOOTH_CARET_ONLY").is_some()
}

impl Editor {
    /// Where to paint the caret whose logical rect is `target`, and whether it
    /// still needs frames. `visible` is false when no caret is painted, which
    /// forgets the glide so the next appearance (focus) lands without travel.
    pub(super) fn painted_caret(
        &self,
        target: Bounds<Pixels>,
        layout: &Layout,
        visible: bool,
        scale: f32,
    ) -> (Bounds<Pixels>, bool) {
        if !visible {
            self.caret_motion.set(CaretMotion::default());
            return (target, false);
        }
        let mut motion = self.caret_motion.get();
        let now = Instant::now();
        let spot = Spot {
            x: target.left() - layout.origin.x,
            y: target.top() - layout.origin.y,
            height: target.size.height,
        };
        let width = layout.viewport.size.width;
        let shown = (layout.scroll, layout.scroll + layout.viewport.size.height);
        // A drag-selection caret follows the pointer directly; trailing it feels slow.
        let snap = reduced_motion() || self.dragging || motion.must_snap(width, now, shown);
        let mut current = motion.sample(spot, width, now, snap);
        let hold = self
            .observation
            .as_ref()
            .and_then(|(probe, _, _)| probe.hold_caret_motion());
        if let Some(held) = hold.and_then(|elapsed| motion.held(elapsed)) {
            current = held;
        }
        self.caret_motion.set(motion);
        let gliding = hold.is_none() && motion.moving(now);
        if current == spot {
            return (target, gliding);
        }
        let snap_px = |v: Pixels| px((f32::from(v) * scale).round() / scale);
        let painted = Bounds::new(
            point(
                snap_px(layout.origin.x + current.x),
                layout.origin.y + current.y,
            ),
            size(target.size.width, current.height),
        );
        (painted, gliding)
    }
}

#[cfg(test)]
mod tests {
    use super::{CaretMotion, GLIDE, Spot};
    use gpui::px;
    use std::time::{Duration, Instant};

    fn at(x: f32, y: f32) -> Spot {
        Spot {
            x: px(x),
            y: px(y),
            height: px(22.),
        }
    }
    const SHOWN: (gpui::Pixels, gpui::Pixels) = (px(0.), px(200.));

    #[test]
    fn first_paint_lands_without_travel_and_idles() {
        let mut motion = CaretMotion::default();
        let now = Instant::now();
        assert!(motion.must_snap(px(300.), now, SHOWN));
        assert_eq!(motion.sample(at(40., 0.), px(300.), now, true), at(40., 0.));
        assert!(!motion.moving(now));
        // Same target on later frames: settled, no frames requested.
        let later = now + Duration::from_millis(16);
        assert!(!motion.must_snap(px(300.), later, SHOWN));
        assert_eq!(
            motion.sample(at(40., 0.), px(300.), later, false),
            at(40., 0.)
        );
        assert!(!motion.moving(later));
    }

    #[test]
    fn a_move_eases_out_and_settles_exactly_on_target() {
        let mut motion = CaretMotion::default();
        let start = Instant::now();
        motion.sample(at(0., 0.), px(300.), start, true);
        assert_eq!(
            motion.sample(at(100., 22.), px(300.), start, false),
            at(0., 0.)
        );
        assert!(motion.moving(start));
        let mid = motion.sample(at(100., 22.), px(300.), start + GLIDE / 2, false);
        // Ease-out: past the halfway point at half time, never beyond the target.
        assert!(mid.x > px(50.) && mid.x < px(100.));
        assert!(mid.y > px(11.) && mid.y < px(22.));
        let end = start + GLIDE;
        assert_eq!(
            motion.sample(at(100., 22.), px(300.), end, false),
            at(100., 22.)
        );
        assert!(!motion.moving(end));
    }

    #[test]
    fn retargeting_mid_flight_starts_from_the_painted_spot() {
        let mut motion = CaretMotion::default();
        let start = Instant::now();
        motion.sample(at(0., 0.), px(300.), start, true);
        motion.sample(at(10., 0.), px(300.), start, false);
        let t = start + Duration::from_millis(30);
        let painted = motion.sample(at(10., 0.), px(300.), t, false);
        // A keystroke lands: the caret continues from where it is, no jump back.
        assert_eq!(motion.sample(at(20., 0.), px(300.), t, false), painted);
        let mut previous = painted.x;
        // Retargeted at 30 ms, so it settles at 130 ms.
        for ms in (34..=130).step_by(6) {
            let x = motion
                .sample(
                    at(20., 0.),
                    px(300.),
                    start + Duration::from_millis(ms),
                    false,
                )
                .x;
            assert!(x >= previous && x <= px(20.), "monotone, no overshoot");
            previous = x;
        }
        assert_eq!(previous, px(20.));
    }

    #[test]
    fn width_change_and_off_screen_departure_snap() {
        let mut motion = CaretMotion::default();
        let now = Instant::now();
        motion.sample(at(0., 0.), px(300.), now, true);
        assert!(motion.must_snap(px(280.), now, SHOWN));
        // Scrolled far down: the old spot (y 0..22) is above the viewport.
        assert!(motion.must_snap(px(300.), now, (px(400.), px(550.))));
        assert!(!motion.must_snap(px(300.), now, (px(10.), px(160.))));
    }

    #[test]
    fn a_hold_freezes_the_glide_at_a_fixed_offset() {
        let mut motion = CaretMotion::default();
        let start = Instant::now();
        motion.sample(at(0., 0.), px(300.), start, true);
        motion.sample(at(100., 0.), px(300.), start, false);
        let held = motion.held(Duration::from_millis(30)).unwrap();
        assert!(held.x > px(0.) && held.x < px(100.));
        assert_eq!(motion.held(GLIDE).unwrap(), at(100., 0.));
    }

    #[test]
    fn height_glides_between_heading_and_body_rows() {
        let mut motion = CaretMotion::default();
        let start = Instant::now();
        let heading = Spot {
            height: px(32.),
            ..at(0., 0.)
        };
        motion.sample(heading, px(300.), start, true);
        let mid = motion.sample(at(0., 32.), px(300.), start + GLIDE / 2, false);
        assert_eq!(mid, heading, "retarget frame paints from the old spot");
        let between = motion.sample(at(0., 32.), px(300.), start + GLIDE, false);
        assert!(between.height < px(32.) && between.height > px(22.));
        let later = motion.sample(at(0., 32.), px(300.), start + GLIDE / 2 + GLIDE, false);
        assert_eq!(later, at(0., 32.));
    }
}
