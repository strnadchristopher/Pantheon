//! Session layout motion, keyed by the workspace tile ID. Coordinates are
//! fractions of the stage so dock motion and window resizing can update the
//! stage independently of an in-flight pane transition.
use crate::{
    sidebar_motion::{DURATION, ease_out},
    tiling::{Area, Rect},
};
use std::time::Instant;

#[derive(Default)]
pub struct Reflow {
    shown: Vec<(u64, Rect)>,
    travel: Option<Travel>,
}

struct Travel {
    from: Vec<(u64, Rect)>,
    started: Instant,
}

impl Reflow {
    /// Only membership changes start a transition. Current layout targets
    /// still follow the window, layout controls and drags on every frame.
    /// Closed panes leave immediately with their focus and input handlers.
    pub fn update(&mut self, mut target: Vec<(u64, Rect)>, now: Instant, animate: bool) {
        let contains = |key| target.iter().any(|(id, _)| *id == key);
        let same_members =
            self.shown.len() == target.len() && self.shown.iter().all(|(key, _)| contains(*key));
        if !animate || (!same_members && !self.shown.iter().any(|(key, _)| contains(*key))) {
            self.travel = None;
        } else if !same_members {
            self.travel = Some(Travel {
                from: std::mem::take(&mut self.shown),
                started: now,
            });
        }

        if let Some(travel) = &self.travel {
            let elapsed = now.saturating_duration_since(travel.started);
            if elapsed >= DURATION {
                self.travel = None;
            } else {
                let t = ease_out(elapsed.as_secs_f32() / DURATION.as_secs_f32());
                for (key, end) in &mut target {
                    let start = travel
                        .from
                        .iter()
                        .find_map(|(id, rect)| (id == key).then_some(*rect))
                        .unwrap_or_else(|| collapsed(*end));
                    *end = interpolate(start, *end, t);
                }
            }
        }
        self.shown = target;
    }

    pub fn shown(&self) -> &[(u64, Rect)] {
        &self.shown
    }

    pub fn moving(&self) -> bool {
        self.travel.is_some()
    }
}

fn collapsed(rect: Rect) -> Rect {
    let (x, width) = collapsed_axis(rect.x, rect.area.width);
    let (y, height) = collapsed_axis(rect.y, rect.area.height);
    Rect {
        x,
        y,
        area: Area { width, height },
    }
}

// An outer pane grows in from the stage edge. A full-span axis needs
// no reveal (e.g. a column already spans the full height).
fn collapsed_axis(start: f32, span: f32) -> (f32, f32) {
    if span >= 1. {
        (start, span)
    } else if start == 0. {
        (0., 0.)
    } else if start + span >= 1. - f32::EPSILON {
        (1., 0.)
    } else {
        (start + span / 2., 0.)
    }
}

fn interpolate(from: Rect, to: Rect, t: f32) -> Rect {
    let lerp = |a, b| a + (b - a) * t;
    Rect {
        x: lerp(from.x, to.x),
        y: lerp(from.y, to.y),
        area: Area {
            width: lerp(from.area.width, to.area.width),
            height: lerp(from.area.height, to.area.height),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(keys: &[u64]) -> Vec<(u64, Rect)> {
        let width = 1. / keys.len() as f32;
        keys.iter()
            .enumerate()
            .map(|(i, key)| {
                (
                    *key,
                    Rect {
                        x: i as f32 * width,
                        y: 0.,
                        area: Area { width, height: 1. },
                    },
                )
            })
            .collect()
    }

    #[test]
    fn split_and_close_reflow_surviving_panes_by_key() {
        let now = Instant::now();
        let mut motion = Reflow::default();
        motion.update(columns(&[9]), now, true);
        assert!(!motion.moving());
        motion.update(columns(&[4, 9]), now, true);
        assert_eq!(motion.shown()[0].1.area.width, 0.);
        assert_eq!(motion.shown()[1], columns(&[9])[0]);
        let midway = now + DURATION / 4;
        motion.update(columns(&[4, 9]), midway, true);
        let survivor = motion.shown()[1];
        assert_eq!(motion.shown()[0].1.area.width, survivor.1.x);
        assert!(survivor.1.x > 0. && survivor.1.x < 0.5);
        assert!(survivor.1.area.width > 0.5 && survivor.1.area.width < 1.);
        motion.update(columns(&[9]), midway, true);
        assert_eq!(motion.shown(), &[survivor]);
        motion.update(columns(&[9]), midway + DURATION, true);
        assert_eq!(motion.shown(), columns(&[9]));
        assert!(!motion.moving());
    }

    #[test]
    fn direct_layout_updates_and_reduced_motion_land_immediately() {
        let now = Instant::now();
        let mut motion = Reflow::default();
        motion.update(columns(&[1, 2]), now, true);
        motion.update(columns(&[2, 1]), now, true);
        assert_eq!(motion.shown(), columns(&[2, 1]));
        assert!(!motion.moving());
        motion.update(columns(&[2, 1, 3]), now, true);
        assert!(motion.moving());
        motion.update(columns(&[2, 1, 3]), now, false);
        assert_eq!(motion.shown(), columns(&[2, 1, 3]));
        assert!(!motion.moving());
        motion.update(columns(&[4]), now, false);
        assert_eq!(motion.shown(), columns(&[4]));
    }
}
