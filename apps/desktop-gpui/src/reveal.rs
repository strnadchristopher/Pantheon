//! Paces streamed text to the display: a few characters per vsync, faster when
//! the backlog grows, so output never trails the stream by more than ~0.25s.
use std::time::{Duration, Instant};

pub const BASE_CPS: f32 = 220.;
pub const CATCH_UP: Duration = Duration::from_millis(250);
pub const FADE_CHARS: usize = 14;
pub const FADE_IN: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Default)]
pub struct Reveal {
    shown: usize,
    carry: f32,
    last: Option<Instant>,
    /// How many characters each recent tick showed, and when, until they have faded in.
    fresh: Vec<(usize, Instant)>,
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
        self.fresh.clear();
    }

    /// Advance by elapsed time. Returns true if more frames are needed.
    pub fn tick(&mut self, text: &str, now: Instant) -> bool {
        let dt = self
            .last
            .map_or(0., |t| now.saturating_duration_since(t).as_secs_f32())
            .min(0.1);
        self.last = Some(now);
        self.fresh
            .retain(|&(_, at)| now.saturating_duration_since(at) < FADE_IN);
        if self.shown >= text.len() {
            self.shown = text.len();
            return self.fading();
        }
        while self.shown > 0 && !text.is_char_boundary(self.shown) {
            self.shown -= 1;
        }
        let hidden = text[self.shown..].chars().count();
        let backlog = hidden as f32;
        // Scale by 1.5 so exponential backlog decay clears >75% within CATCH_UP (0.25s).
        let cps = BASE_CPS.max(backlog * 1.5 / CATCH_UP.as_secs_f32());
        self.carry += cps * dt;
        let step = self.carry.floor() as usize;
        self.carry -= step as f32;
        if step > 0 {
            self.fresh.push((step.min(hidden), now));
        }
        self.shown = text[self.shown..]
            .char_indices()
            .nth(step)
            .map_or(text.len(), |(i, _)| self.shown + i);
        self.shown < text.len() || self.fading()
    }

    /// Whether the newest characters are still fading in.
    pub fn fading(&self) -> bool {
        !self.fresh.is_empty()
    }

    /// Opacity of the newest characters, newest first. A character brightens as others follow it,
    /// and with time, so the last word settles when the stream pauses.
    pub fn tail_alphas(&self) -> Vec<f32> {
        let Some(now) = self.last else {
            return Vec::new();
        };
        self.fresh
            .iter()
            .rev()
            .flat_map(|&(chars, at)| {
                let age = now.saturating_duration_since(at).as_secs_f32() / FADE_IN.as_secs_f32();
                std::iter::repeat_n(age, chars)
            })
            .take(FADE_CHARS)
            .enumerate()
            .map(|(behind, age)| age.max((behind as f32 + 1.) / FADE_CHARS as f32).min(1.))
            .collect()
    }

    /// `(fade_tail_bytes, per_char_alphas)` in reading order for a rendered block, from
    /// [`Self::tail_alphas`].
    pub fn tail_fade(text: &str, newest_first: &[f32]) -> (usize, Vec<f32>) {
        let mut bytes = 0;
        let mut alphas: Vec<_> = text
            .chars()
            .rev()
            .zip(newest_first)
            .map(|(ch, alpha)| {
                bytes += ch.len_utf8();
                *alpha
            })
            .collect();
        alphas.reverse();
        (bytes, alphas)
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
    fn the_last_word_settles_when_the_stream_pauses() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut r = Reveal::default();
        let s = "the last word";
        r.tick(s, t0);
        let mut ms = 0;
        while !r.done(s) {
            ms += 16;
            assert!(r.tick(s, at(ms)));
        }
        let mut before = r.tail_alphas();
        assert!(before[0] < 0.5);
        while r.tick(s, at(ms + 16)) {
            ms += 16;
            let now = r.tail_alphas();
            assert!(now.iter().zip(&before).all(|(now, before)| now >= before));
            before = now;
        }
        assert!(!r.fading() && r.tail_alphas().is_empty());
        assert_eq!(Reveal::tail_fade(s, &r.tail_alphas()), (0, Vec::new()));
    }

    #[test]
    fn done_stops_frames() {
        let mut r = Reveal::default();
        r.skip_to_end("abc");
        assert!(!r.tick("abc", Instant::now()));
    }
}
