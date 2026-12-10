//! Paces streamed text to the display: a few characters per vsync, faster when
//! the backlog grows, so output never trails the stream by more than ~0.25s.
use std::time::{Duration, Instant};

pub const BASE_CPS: f32 = 220.;
pub const CATCH_UP: Duration = Duration::from_millis(250);
pub const FADE_CHARS: usize = 14;

#[derive(Debug, Clone)]
pub struct Reveal {
    shown: usize,
    carry: f32,
    last: Option<Instant>,
}

impl Default for Reveal {
    fn default() -> Self {
        Self {
            shown: 0,
            carry: 0.,
            last: None,
        }
    }
}

impl Reveal {
    /// Byte index (on a char boundary) of the visible prefix of `text`.
    pub fn shown(&self) -> usize {
        self.shown
    }

    pub fn done(&self, text: &str) -> bool {
        self.shown >= text.len()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn skip_to_end(&mut self, text: &str) {
        self.shown = text.len();
        self.carry = 0.;
        self.last = None;
    }

    /// Advance by elapsed time. Returns true if more frames are needed.
    pub fn tick(&mut self, text: &str, now: Instant) -> bool {
        let dt = self
            .last
            .map_or(0., |t| now.saturating_duration_since(t).as_secs_f32())
            .min(0.1);
        self.last = Some(now);
        if self.shown >= text.len() {
            self.shown = text.len();
            return false;
        }
        while self.shown > 0 && !text.is_char_boundary(self.shown) {
            self.shown -= 1;
        }
        let backlog = text[self.shown..].chars().count() as f32;
        // Scale by 1.5 so exponential backlog decay clears >75% within CATCH_UP (0.25s).
        let cps = BASE_CPS.max(backlog * 1.5 / CATCH_UP.as_secs_f32());
        self.carry += cps * dt;
        let step = self.carry.floor() as usize;
        self.carry -= step as f32;
        self.shown = text[self.shown..]
            .char_indices()
            .nth(step)
            .map_or(text.len(), |(i, _)| self.shown + i);
        self.shown < text.len()
    }

    /// Opacity (0..1) for the char starting at byte `at`, fading the newest FADE_CHARS.
    pub fn alpha(&self, text: &str, at: usize) -> f32 {
        let mut end = self.shown.min(text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        let mut start = at.min(end);
        while start > 0 && !text.is_char_boundary(start) {
            start -= 1;
        }
        let behind = text[start..end].chars().count();
        ((behind as f32 + 1.) / FADE_CHARS as f32).min(1.)
    }

    /// Precompute `(fade_tail_bytes, per_char_alphas)` for the newest `FADE_CHARS` chars
    /// of a rendered block slice.
    pub fn tail_fade(text: &str) -> (usize, Vec<f32>) {
        if text.is_empty() {
            return (0, Vec::new());
        }
        let tail_start = text
            .char_indices()
            .rev()
            .nth(FADE_CHARS.saturating_sub(1))
            .map_or(0, |(i, _)| i);
        let tail = &text[tail_start..];
        let mut r = Self::default();
        r.skip_to_end(tail);
        let alphas = tail
            .char_indices()
            .map(|(i, _)| r.alpha(tail, i))
            .collect();
        (tail.len(), alphas)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_tick_shows_nothing_then_paces() {
        let t0 = Instant::now();
        let mut r = Reveal::default();
        let s = "a".repeat(1000);
        assert!(r.tick(&s, t0));
        assert_eq!(r.shown(), 0);
        r.tick(&s, t0 + Duration::from_millis(16));
        assert!(r.shown() > 0 && r.shown() < 1000);
    }

    #[test]
    fn catches_up_within_quarter_second_of_backlog() {
        let t0 = Instant::now();
        let mut r = Reveal::default();
        let s = "x".repeat(4000);
        r.tick(&s, t0);
        for i in 1..=20 {
            r.tick(&s, t0 + Duration::from_millis(16 * i));
        }
        assert!(r.shown() >= 3000, "shown={}", r.shown());
    }

    #[test]
    fn respects_char_boundaries() {
        let t0 = Instant::now();
        let mut r = Reveal::default();
        let s = "héllo🎉wörld".repeat(20);
        r.tick(&s, t0);
        for i in 1..50 {
            r.tick(&s, t0 + Duration::from_millis(7 * i));
            assert!(s.is_char_boundary(r.shown()));
        }
    }

    #[test]
    fn done_stops_frames() {
        let mut r = Reveal::default();
        r.skip_to_end("abc");
        assert!(!r.tick("abc", Instant::now()));
    }
}
