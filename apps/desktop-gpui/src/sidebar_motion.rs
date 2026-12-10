//! The left sidebar's place in the window: how wide it is, whether it pushes
//! the sessions aside or (in a very narrow window) slides over them, and the
//! 180 ms ease-out that carries it between open and closed.
//!
//! Pure state so it is unit-tested without a window. The shell reads
//! `Motion::progress` every frame and lays the sidebar out at
//! `Placement::width * progress`; the session area takes the rest.
use std::time::{Duration, Instant};

/// Open/close travel time. Ease-out, never overshooting.
pub const DURATION: Duration = Duration::from_millis(180);
/// The session area never gets narrower than this to make room for the
/// sidebar. Below it the sidebar narrows (to `min`), then overlays.
pub const MIN_SESSIONS: f32 = 400.;

/// Where the open sidebar goes in a window of a given width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// Beside the sessions, which shrink by `width`.
    Push { width: f32 },
    /// Over the sessions (the window can't spare `MIN_SESSIONS` beside a
    /// minimum-width sidebar). No dimming: the sidebar has its own backing.
    Over { width: f32 },
}

impl Placement {
    pub fn width(self) -> f32 {
        match self {
            Self::Push { width } | Self::Over { width } => width,
        }
    }

    pub fn pushes(self) -> bool {
        matches!(self, Self::Push { .. })
    }
}

/// `available` is the window width minus fixed chrome (the rail), `wanted`
/// the person's chosen sidebar width, `min` the narrowest usable sidebar.
pub fn placement(available: f32, wanted: f32, min: f32) -> Placement {
    let room = available - MIN_SESSIONS;
    if room >= min {
        Placement::Push {
            width: wanted.min(room).max(min),
        }
    } else {
        // Leave a strip of the sessions visible to click back into.
        Placement::Over {
            width: wanted
                .min((available - 56.).max(0.))
                .max(min.min(available)),
        }
    }
}

/// The smallest window (excluding the rail) in which the sidebar still
/// pushes rather than overlays.
pub fn push_threshold(min: f32) -> f32 {
    min + MIN_SESSIONS
}

pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powi(3)
}

/// Open/closed plus the animation between them. Toggling mid-flight starts
/// from where the sidebar is, so a quick double toggle never jumps.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    open: bool,
    /// Progress (0 closed, 1 open) when the current travel began.
    from: f32,
    started: Option<Instant>,
}

impl Default for Motion {
    fn default() -> Self {
        Self::new(true)
    }
}

impl Motion {
    pub fn new(open: bool) -> Self {
        Self {
            open,
            from: if open { 1. } else { 0. },
            started: None,
        }
    }

    pub fn open(&self) -> bool {
        self.open
    }

    /// Flip to `open`. `animate` false (reduced motion) lands immediately.
    pub fn set(&mut self, open: bool, now: Instant, animate: bool) {
        if open == self.open && self.started.is_none() {
            return;
        }
        self.from = self.progress(now);
        self.open = open;
        self.started = animate.then_some(now);
    }

    fn linear(&self, now: Instant) -> f32 {
        self.started.map_or(1., |at| {
            now.saturating_duration_since(at).as_secs_f32() / DURATION.as_secs_f32()
        })
    }

    /// 0 = closed, 1 = open, eased in between.
    pub fn progress(&self, now: Instant) -> f32 {
        let target = if self.open { 1. } else { 0. };
        let t = ease_out(self.linear(now));
        self.from + (target - self.from) * t
    }

    /// Still travelling: the caller keeps requesting frames.
    pub fn moving(&self, now: Instant) -> bool {
        self.started.is_some() && self.linear(now) < 1.
    }

    /// Forget a finished travel (keeps `moving` cheap afterwards).
    pub fn settle(&mut self, now: Instant) {
        if self.started.is_some() && !self.moving(now) {
            self.from = if self.open { 1. } else { 0. };
            self.started = None;
        }
    }

    /// The instant halfway through the current travel. Fixtures freeze the
    /// motion there to photograph it.
    pub fn midpoint(&self) -> Option<Instant> {
        self.started.map(|at| at + DURATION / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_windows_push_at_the_chosen_width() {
        assert_eq!(
            placement(1600., 340., 280.),
            Placement::Push { width: 340. }
        );
        // The sessions keep their minimum: the sidebar narrows first.
        assert_eq!(placement(720., 340., 280.), Placement::Push { width: 320. });
        assert_eq!(placement(680., 340., 280.), Placement::Push { width: 280. });
        assert!(placement(680., 340., 280.).pushes());
        assert_eq!(push_threshold(280.), 680.);
    }

    #[test]
    fn very_narrow_windows_slide_over_without_covering_everything() {
        let over = placement(600., 340., 280.);
        assert_eq!(over, Placement::Over { width: 340. });
        assert!(!over.pushes());
        assert_eq!(placement(360., 340., 280.), Placement::Over { width: 304. });
        // Never wider than the window itself.
        assert!(placement(200., 340., 280.).width() <= 200.);
    }

    #[test]
    fn motion_eases_out_over_180ms_and_lands() {
        let start = Instant::now();
        let mut motion = Motion::new(false);
        assert_eq!(motion.progress(start), 0.);
        motion.set(true, start, true);
        assert!(motion.open());
        assert_eq!(motion.progress(start), 0.);
        let quarter = motion.progress(start + DURATION / 4);
        let half = motion.progress(start + DURATION / 2);
        assert!(
            quarter > 0.25 && half > 0.5 && half < 1.,
            "ease-out: {quarter} {half}"
        );
        assert!(motion.moving(start + DURATION / 2));
        assert_eq!(motion.progress(start + DURATION), 1.);
        assert!(!motion.moving(start + DURATION));
        motion.settle(start + DURATION);
        assert_eq!(motion.midpoint(), None);
        // Monotonic, never overshooting.
        let mut motion = Motion::new(false);
        motion.set(true, start, true);
        let samples: Vec<f32> = (0..=36)
            .map(|i| motion.progress(start + DURATION * i / 36))
            .collect();
        assert!(samples.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(samples.iter().all(|value| (0. ..=1.).contains(value)));
    }

    #[test]
    fn reversing_mid_flight_starts_from_the_current_position() {
        let start = Instant::now();
        let mut motion = Motion::new(true);
        motion.set(false, start, true);
        let mid = start + DURATION / 2;
        let at = motion.progress(mid);
        assert!(at > 0. && at < 1.);
        motion.set(true, mid, true);
        assert!(
            (motion.progress(mid) - at).abs() < 1e-6,
            "no jump on reversal"
        );
        assert_eq!(motion.progress(mid + DURATION), 1.);
    }

    #[test]
    fn reduced_motion_lands_immediately() {
        let now = Instant::now();
        let mut motion = Motion::new(true);
        motion.set(false, now, false);
        assert_eq!(motion.progress(now), 0.);
        assert!(!motion.moving(now));
        motion.set(true, now, false);
        assert_eq!(motion.progress(now), 1.);
    }
}
