//! Board cards travel instead of popping. When the board's cards change (a thread moves one,
//! the Project Manager files one, the person drops one), every card whose slot moved glides
//! from where it was last painted to its new slot, new cards rise in and removed ones fade out.
//!
//! Pure state, keyed by card id, in window pixels as plain `f32`s so it is unit-tested without
//! a window. The shell reports each card's laid-out slot as it paints (`place`) and draws the
//! card at the returned point. Scrolling, resizing and sliding panes move slots too; only a
//! change of the cards themselves (`observe`) arms travel, so those still follow at once.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// A slot change: long enough to follow the card across the board, short enough to stay out
/// of the way. Ease-out, never overshooting.
pub const TRAVEL: Duration = Duration::from_millis(340);
/// A new card fading and rising in.
pub const ENTER: Duration = Duration::from_millis(260);
/// A removed card fading out where it was.
pub const LEAVE: Duration = Duration::from_millis(200);
/// How far a new card rises, and a leaving one sinks.
pub const RISE: f32 = 8.;
/// Slots that move within this long of a change travel. Covers the frame that lays the
/// change out plus the next (a lane that unfolds settles a frame later).
const ARMED: Duration = Duration::from_millis(120);
/// Smaller slot changes are layout rounding, not travel.
const NUDGE: f32 = 0.5;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    fn lerp(self, to: Self, t: f32) -> Self {
        Self::new(self.x + (to.x - self.x) * t, self.y + (to.y - self.y) * t)
    }

    fn near(self, other: Self) -> bool {
        (self.x - other.x).abs() <= NUDGE && (self.y - other.y).abs() <= NUDGE
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub origin: Point,
    pub width: f32,
    pub height: f32,
}

pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powi(3)
}

/// Where a card is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Draw at the slot plus this.
    pub offset: Point,
    /// Travelling between lanes: drawn above the lanes so the column it left can't clip it.
    pub lifted: bool,
    pub moving: bool,
}

/// A card that left the board, fading out where it was last drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Leaving {
    pub id: String,
    pub title: String,
    pub rect: Rect,
    started: Instant,
}

impl Leaving {
    /// 1 when it starts to leave, 0 when gone.
    pub fn presence(&self, now: Instant) -> f32 {
        1. - ease_out(elapsed(self.started, now) / LEAVE.as_secs_f32())
    }
}

struct Flight {
    from: Point,
    started: Instant,
    lifted: bool,
}

struct Painted {
    slot: Rect,
    shown: Point,
    frame: u64,
}

#[derive(Default)]
pub struct CardMotion {
    project: Option<String>,
    /// The cards as last observed: id, lane, title.
    cards: Vec<(String, &'static str, String)>,
    armed: Option<Instant>,
    frame: u64,
    painted: BTreeMap<String, Painted>,
    flights: BTreeMap<String, Flight>,
    entering: BTreeMap<String, Instant>,
    leaving: Vec<Leaving>,
    /// Observed a change this frame that its cards have not been placed for yet: until they
    /// are, nobody knows which will travel, so the board is not at rest.
    changed: bool,
    /// Freezes every motion this long after it starts (a test fixture's mid-motion capture).
    hold: Option<Duration>,
}

fn elapsed(started: Instant, now: Instant) -> f32 {
    now.saturating_duration_since(started).as_secs_f32()
}

impl CardMotion {
    pub fn hold(&mut self, hold: Option<Duration>) {
        self.hold = hold;
    }

    /// The moment motion is sampled at: frozen `hold` into each motion when held.
    fn at(&self, started: Instant, now: Instant) -> Instant {
        match self.hold {
            Some(hold) => now.min(started + hold),
            None => now,
        }
    }

    /// Once per frame, before cards are placed. `cards` is the board in its drawn order
    /// (id, lane, title). A different project starts over without motion; `animate` false
    /// (reduced motion) records the change without any.
    pub fn observe(
        &mut self,
        project: Option<&str>,
        cards: Vec<(String, &'static str, String)>,
        animate: bool,
        now: Instant,
    ) {
        self.frame += 1;
        self.changed = false;
        let frame = self.frame;
        // A card not drawn last frame (a folded lane, a covered board) has no place to travel from.
        self.painted.retain(|_, painted| painted.frame + 1 >= frame);
        let painted = &self.painted;
        self.flights.retain(|id, _| painted.contains_key(id));
        let hold = self.hold;
        self.entering
            .retain(|_, started| hold.is_some() || elapsed(*started, now) < ENTER.as_secs_f32());
        self.leaving.retain(|leaving| {
            hold.is_some() || elapsed(leaving.started, now) < LEAVE.as_secs_f32()
        });
        if self.project.as_deref() != project {
            self.project = project.map(str::to_owned);
            self.cards = cards;
            self.painted.clear();
            self.flights.clear();
            self.entering.clear();
            self.leaving.clear();
            self.armed = None;
            return;
        }
        if self.cards == cards {
            return;
        }
        let before = std::mem::replace(&mut self.cards, cards);
        if !animate {
            self.flights.clear();
            return;
        }
        let was: BTreeSet<&str> = before.iter().map(|(id, ..)| id.as_str()).collect();
        let is: BTreeSet<&str> = self.cards.iter().map(|(id, ..)| id.as_str()).collect();
        // Not the board's first read: its cards were there all along.
        if !before.is_empty() {
            for (id, ..) in self
                .cards
                .iter()
                .filter(|(id, ..)| !was.contains(id.as_str()))
            {
                self.entering.insert(id.clone(), now);
            }
        }
        for (id, _, title) in before.iter().filter(|(id, ..)| !is.contains(id.as_str())) {
            if let Some(painted) = self.painted.remove(id) {
                self.flights.remove(id);
                self.leaving.push(Leaving {
                    id: id.clone(),
                    title: title.clone(),
                    rect: Rect {
                        origin: painted.shown,
                        ..painted.slot
                    },
                    started: now,
                });
            }
        }
        self.armed = Some(now);
        self.changed = true;
    }

    /// The person let go of `id` with it drawn at `at`: it travels to wherever it lands
    /// (back home when the drop was refused).
    pub fn land(&mut self, id: &str, at: Point, animate: bool, now: Instant) {
        if !animate {
            return;
        }
        // A slot change this frame (the drop's own) travels from here too.
        if let Some(painted) = self.painted.get_mut(id) {
            painted.shown = at;
        }
        self.flights.insert(
            id.to_owned(),
            Flight {
                from: at,
                started: now,
                lifted: true,
            },
        );
    }

    /// A card laid out at `slot` this frame: where to draw it.
    pub fn place(&mut self, id: &str, slot: Rect, now: Instant) -> Placed {
        let armed = self
            .armed
            .is_some_and(|at| now.saturating_duration_since(at) < ARMED);
        let frame = self.frame;
        if armed
            && let Some(painted) = self.painted.get(id)
            && !painted.slot.origin.near(slot.origin)
        {
            // From where it is drawn now, so a second change mid-flight never jumps.
            let lifted = (painted.slot.origin.x - slot.origin.x).abs() > NUDGE
                || self.flights.get(id).is_some_and(|flight| flight.lifted);
            self.flights.insert(
                id.to_owned(),
                Flight {
                    from: painted.shown,
                    started: now,
                    lifted,
                },
            );
        }
        let mut placed = Placed {
            offset: Point::default(),
            lifted: false,
            moving: false,
        };
        let mut shown = slot.origin;
        if let Some(flight) = self.flights.get(id) {
            let t = elapsed(flight.started, self.at(flight.started, now)) / TRAVEL.as_secs_f32();
            if t >= 1. && self.hold.is_none() {
                self.flights.remove(id);
            } else {
                shown = flight.from.lerp(slot.origin, ease_out(t));
                placed.lifted = flight.lifted;
                placed.moving = true;
            }
        }
        if let Some(rise) = self.rise(id, now) {
            shown.y += rise;
            placed.moving = true;
        }
        placed.offset = Point::new(shown.x - slot.origin.x, shown.y - slot.origin.y);
        self.painted
            .insert(id.to_owned(), Painted { slot, shown, frame });
        placed
    }

    fn rise(&self, id: &str, now: Instant) -> Option<f32> {
        let started = *self.entering.get(id)?;
        let t = elapsed(started, self.at(started, now)) / ENTER.as_secs_f32();
        (t < 1. || self.hold.is_some()).then(|| RISE * (1. - ease_out(t)))
    }

    /// A new card's opacity: rising from 0 to 1. `None` once it has arrived.
    pub fn presence(&self, id: &str, now: Instant) -> Option<f32> {
        let started = *self.entering.get(id)?;
        let t = elapsed(started, self.at(started, now)) / ENTER.as_secs_f32();
        (t < 1. || self.hold.is_some()).then(|| ease_out(t))
    }

    pub fn leaving(&self) -> &[Leaving] {
        &self.leaving
    }

    /// Leaving cards' presence, frozen with the rest when held.
    pub fn leaving_presence(&self, leaving: &Leaving, now: Instant) -> f32 {
        leaving.presence(self.at(leaving.started, now))
    }

    pub fn flying(&self, id: &str) -> bool {
        self.flights.contains_key(id)
    }

    /// Anything in motion: keep frames coming.
    pub fn moving(&self) -> bool {
        self.changed
            || !self.flights.is_empty()
            || !self.entering.is_empty()
            || !self.leaving.is_empty()
    }

    /// Ids travelling now, for the test probe.
    pub fn flights(&self) -> Vec<&str> {
        self.flights.keys().map(String::as_str).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32) -> Rect {
        Rect {
            origin: Point::new(x, y),
            width: 200.,
            height: 60.,
        }
    }

    fn cards(list: &[(&str, &'static str)]) -> Vec<(String, &'static str, String)> {
        list.iter()
            .map(|(id, lane)| ((*id).to_owned(), *lane, format!("title {id}")))
            .collect()
    }

    fn ms(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_status_change_travels_from_the_old_slot_to_the_new_one() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, start);
        assert_eq!(
            motion.place("a", rect(10., 100.), start).offset,
            Point::default()
        );

        motion.observe(Some("p"), cards(&[("a", "running")]), true, ms(start, 16));
        // Not yet placed, but not at rest: a click now would land where the card is leaving.
        assert!(motion.moving());
        let first = motion.place("a", rect(250., 40.), ms(start, 16));
        // The first frame in the new lane is still drawn exactly where it was.
        assert_eq!(first.offset, Point::new(-240., 60.));
        assert!(first.lifted && first.moving);

        motion.observe(Some("p"), cards(&[("a", "running")]), true, ms(start, 186));
        let half = motion.place("a", rect(250., 40.), ms(start, 186));
        assert!(half.offset.x > -240. && half.offset.x < 0.);

        motion.observe(Some("p"), cards(&[("a", "running")]), true, ms(start, 400));
        let done = motion.place("a", rect(250., 40.), ms(start, 400));
        assert_eq!(done.offset, Point::default());
        assert!(!done.moving && !motion.moving());
    }

    #[test]
    fn siblings_reflow_within_their_lane_without_lifting() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.observe(
            Some("p"),
            cards(&[("a", "todo"), ("b", "todo")]),
            true,
            start,
        );
        motion.place("a", rect(10., 0.), start);
        motion.place("b", rect(10., 70.), start);
        motion.observe(
            Some("p"),
            cards(&[("b", "todo"), ("a", "done")]),
            true,
            ms(start, 16),
        );
        let b = motion.place("b", rect(10., 0.), ms(start, 16));
        assert_eq!(b.offset, Point::new(0., 70.));
        assert!(!b.lifted);
    }

    #[test]
    fn scrolling_and_resizing_follow_at_once() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, start);
        motion.place("a", rect(10., 100.), start);
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, ms(start, 500));
        assert_eq!(
            motion.place("a", rect(10., 40.), ms(start, 500)).offset,
            Point::default()
        );
    }

    #[test]
    fn a_change_mid_flight_starts_from_where_the_card_is_drawn() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, start);
        motion.place("a", rect(0., 0.), start);
        motion.observe(Some("p"), cards(&[("a", "running")]), true, ms(start, 10));
        motion.place("a", rect(300., 0.), ms(start, 10));
        motion.observe(Some("p"), cards(&[("a", "running")]), true, ms(start, 180));
        let mid = motion.place("a", rect(300., 0.), ms(start, 180));
        let drawn = 300. + mid.offset.x;
        motion.observe(Some("p"), cards(&[("a", "done")]), true, ms(start, 190));
        let turned = motion.place("a", rect(600., 0.), ms(start, 190));
        assert!((600. + turned.offset.x - drawn).abs() < 0.01);
    }

    #[test]
    fn new_cards_rise_in_and_removed_cards_fade_where_they_were() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, start);
        motion.place("a", rect(0., 0.), start);
        motion.observe(Some("p"), cards(&[("b", "todo")]), true, ms(start, 16));
        assert_eq!(motion.presence("b", ms(start, 16)), Some(0.));
        assert_eq!(
            motion.place("b", rect(0., 0.), ms(start, 16)).offset.y,
            RISE
        );
        assert_eq!(motion.leaving().len(), 1);
        assert_eq!(motion.leaving()[0].title, "title a");
        motion.observe(Some("p"), cards(&[("b", "todo")]), true, ms(start, 400));
        assert_eq!(motion.presence("b", ms(start, 400)), None);
        assert!(motion.leaving().is_empty());
    }

    #[test]
    fn the_first_read_another_project_and_reduced_motion_do_not_move() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.observe(Some("p"), Vec::new(), true, start);
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, ms(start, 5));
        assert_eq!(motion.presence("a", ms(start, 5)), None);
        motion.place("a", rect(0., 0.), ms(start, 5));
        motion.observe(Some("q"), cards(&[("a", "done")]), true, ms(start, 20));
        assert_eq!(
            motion.place("a", rect(300., 0.), ms(start, 20)).offset,
            Point::default()
        );
        motion.observe(Some("q"), cards(&[("a", "todo")]), false, ms(start, 40));
        assert_eq!(
            motion.place("a", rect(0., 0.), ms(start, 40)).offset,
            Point::default()
        );
    }

    #[test]
    fn a_dropped_card_travels_from_the_pointer_and_a_hold_freezes_it() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.hold(Some(Duration::from_millis(100)));
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, start);
        motion.place("a", rect(0., 0.), start);
        motion.land("a", Point::new(500., 300.), true, start);
        let early = motion.place("a", rect(0., 0.), ms(start, 100));
        let late = motion.place("a", rect(0., 0.), ms(start, 2000));
        assert_eq!(early, late);
        assert!(late.lifted && late.offset.x > 0.);
    }

    #[test]
    fn a_card_hidden_last_frame_has_nowhere_to_travel_from() {
        let start = Instant::now();
        let mut motion = CardMotion::default();
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, start);
        motion.place("a", rect(0., 0.), start);
        // A frame without it painted (its lane folded).
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, ms(start, 16));
        motion.observe(Some("p"), cards(&[("a", "todo")]), true, ms(start, 32));
        motion.observe(Some("p"), cards(&[("a", "done")]), true, ms(start, 48));
        assert_eq!(
            motion.place("a", rect(300., 0.), ms(start, 48)).offset,
            Point::default()
        );
    }
}
