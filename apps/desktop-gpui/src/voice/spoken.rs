//! What a live voice call says that is not the agent's answer, shown in the chat.
//!
//! The live engine's own words (an acknowledgement, a cancel confirmation, small talk it answers
//! itself) and the user's words that no task took are heard but were never shown. Each becomes a
//! quiet display-only row in the turn it was said in. Lines never reach the gateway, a model or
//! the stored transcript; a line that only repeats the result the voice was handed is left out.
use super::private_text;
use crate::wire::Message;
use serde_json::json;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// A gap this long ends a line.
const LINE_GAP: Duration = Duration::from_millis(1200);
/// The user's words wait this long for a task to claim them.
const USER_HOLD: Duration = Duration::from_millis(2500);
/// A delegation that has not found its words yet holds later lines at most this long.
const PENDING_HOLD: Duration = Duration::from_millis(6500);
/// A result handed to the voice is echo-checked for this long.
const HANDED_FOR: Duration = Duration::from_secs(45);
const MAX_LINE: usize = 600;
pub const MAX_LINES: usize = 200;
pub const ROLE: &str = "voice";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    User,
    Voice,
}

/// Where a filed line sits in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// After the row with this id (the newest visible row when it was filed).
    After(u64),
    /// Under the request row of the task it was said around: the first user row after
    /// `after_row` with exactly `text`. Until that row hydrates the line waits at the end.
    Request { after_row: u64, text: String },
    /// No anchor row existed (an empty chat).
    Start,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpokenLine {
    pub speaker: Speaker,
    pub text: String,
    pub anchor: Anchor,
}

impl SpokenLine {
    pub fn message(&self) -> Message {
        let mut message = Message::plain(ROLE, self.text.clone());
        message.display_metadata = json!({"speaker": match self.speaker {
            Speaker::User => "user",
            Speaker::Voice => "voice",
        }});
        message
    }
}

#[derive(Debug)]
struct Line {
    speaker: Speaker,
    text: String,
    began: Instant,
    last: Instant,
    range: (u64, u64),
    claimed: bool,
}

#[derive(Debug, Default)]
pub struct Captions {
    /// Lines still being said, at most one per speaker, in the order they began.
    open: VecDeque<Line>,
    queue: VecDeque<Line>,
    seen: VecDeque<(bool, u64, u64, String)>,
    /// The result the voice is reading, when it was handed over, and where the microphone
    /// timeline stood then.
    handed: Option<(String, Instant, u64)>,
}

impl Captions {
    /// One transcript delta, in arrival order. A sentence said while the other side also speaks
    /// stays one line; a finished one ends when the other side answers.
    pub fn transcript(&mut self, user: bool, message: &serde_json::Value, now: Instant) {
        let (Some(start), Some(end), Some(delta)) = (
            message["start_ms"].as_u64(),
            message["end_ms"].as_u64(),
            message["delta"].as_str(),
        ) else {
            return;
        };
        if delta.trim().is_empty() || start > end {
            return;
        }
        let key = (user, start, end, delta.to_owned());
        if self.seen.contains(&key) {
            return;
        }
        if self.seen.len() == 64 {
            self.seen.pop_front();
        }
        self.seen.push_back(key);
        let speaker = if user { Speaker::User } else { Speaker::Voice };
        if user && self.handed.as_ref().is_some_and(|(_, _, at)| start >= *at) {
            // A reply after the user speaks answers them; it is not the handed result. A late
            // transcript of words said before the hand-off does not end the reading.
            self.close();
            self.handed = None;
        }
        let answered = self.open.back().is_some_and(|line| line.speaker != speaker);
        let own = self.open.iter().position(|line| line.speaker == speaker);
        let own = match own {
            Some(own)
                if now.duration_since(self.open[own].last) >= LINE_GAP
                    || answered && super::ends_sentence(&self.open[own].text) =>
            {
                self.close();
                None
            }
            own => own,
        };
        let own = own.unwrap_or_else(|| {
            self.open.push_back(Line {
                speaker,
                text: String::new(),
                began: now,
                last: now,
                range: (start, end),
                claimed: false,
            });
            self.open.len() - 1
        });
        let line = &mut self.open[own];
        line.last = now;
        line.range = (line.range.0.min(start), line.range.1.max(end));
        if line.text.len() < MAX_LINE {
            line.text.push_str(delta);
        }
    }

    /// A new stream starts its transcript timeline at zero: end the open line, and keep the
    /// waiting user lines out of claims made on the new timeline.
    pub fn restart(&mut self) {
        self.close();
        self.seen.clear();
        for line in self
            .queue
            .iter_mut()
            .filter(|line| line.speaker == Speaker::User)
        {
            line.range = (u64::MAX, u64::MAX);
        }
    }

    /// The voice is about to read the agent's result: end its current line (an "On it." before
    /// it stays its own) and leave out what only repeats the result.
    /// `input_ms`: the microphone timeline (as transcript deltas are timed) at the hand-off.
    pub fn handed(&mut self, text: &str, now: Instant, input_ms: u64) {
        self.close();
        self.handed = Some((text.to_owned(), now, input_ms));
    }

    /// The user's words over this input range became a task, a correction or an answer: they show
    /// as that row, never as a caption.
    pub fn claim(&mut self, start: u64, end: u64) {
        for line in self.open.iter_mut().chain(self.queue.iter_mut()) {
            if line.speaker == Speaker::User && line.range.1 > start && line.range.0 < end {
                line.claimed = true;
            }
        }
    }

    fn close(&mut self) {
        while !self.open.is_empty() {
            self.close_first();
        }
    }

    fn close_first(&mut self) {
        let Some(mut line) = self.open.pop_front() else {
            return;
        };
        line.text = line.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let echo = line.speaker == Speaker::Voice
            && self.handed.as_ref().is_some_and(|(handed, at, _)| {
                line.last.duration_since(*at) < HANDED_FOR && echoes(&line.text, handed)
            });
        if !echo && !line.text.is_empty() && !private_text(&line.text) {
            self.queue.push_back(line);
        }
    }

    /// Lines ready to show, oldest first. `pending` is how long the oldest delegation has waited
    /// for its words: until it routes, later lines wait so an acknowledgement files under the
    /// request it acknowledges and the user's words are not shown twice.
    #[cfg(test)]
    pub fn take(&mut self, now: Instant, pending: Option<Duration>) -> Vec<(Speaker, String)> {
        self.take_timed(now, pending)
            .into_iter()
            .map(|(speaker, text, _)| (speaker, text))
            .collect()
    }

    /// `take`, with when each line began (filing keeps a line with what was going on then).
    pub fn take_timed(
        &mut self,
        now: Instant,
        pending: Option<Duration>,
    ) -> Vec<(Speaker, String, Instant)> {
        while self
            .open
            .front()
            .is_some_and(|line| now.duration_since(line.last) >= LINE_GAP)
        {
            self.close_first();
        }
        let held = pending.is_some_and(|waited| waited < PENDING_HOLD);
        let mut ready = Vec::new();
        while let Some(line) = self.queue.front() {
            if line.claimed {
                self.queue.pop_front();
                continue;
            }
            if held || line.speaker == Speaker::User && now.duration_since(line.last) < USER_HOLD {
                break;
            }
            let line = self.queue.pop_front().expect("front line");
            ready.push((line.speaker, line.text, line.began));
        }
        ready
    }
}

/// Most of `line`'s words appear in `handed`: the voice is reading the result it was given.
fn echoes(line: &str, handed: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        text.split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let line = words(line);
    if line.is_empty() {
        return true;
    }
    let handed = words(handed);
    let shared = line.iter().filter(|word| handed.contains(word)).count();
    shared * 10 >= line.len() * 6
}

impl SpokenLine {
    /// It belongs above the oldest of `messages`, among rows this client has not read.
    pub fn above(&self, messages: &[Message]) -> bool {
        let Some(oldest) = messages.iter().find_map(|message| message.row_id) else {
            return false;
        };
        match &self.anchor {
            Anchor::Start => true,
            Anchor::After(row) => {
                *row < oldest && !messages.iter().any(|message| message.row_id == Some(*row))
            }
            Anchor::Request { after_row, text } => {
                *after_row < oldest
                    && !messages.iter().any(|message| {
                        message.role == "user" && message.text_str() == text.as_str()
                    })
            }
        }
    }
}

/// Where each line goes among `messages` (which hold no caption rows): `(index, line)` pairs
/// meaning "insert before `messages[index]`", in transcript order, filing order kept per spot.
pub fn placements<'a>(
    messages: &[Message],
    lines: &'a [SpokenLine],
) -> Vec<(usize, &'a SpokenLine)> {
    let mut placed: Vec<_> = lines
        .iter()
        .enumerate()
        .map(|(order, line)| {
            let index = match &line.anchor {
                Anchor::Start => 0,
                Anchor::After(row) => messages
                    .iter()
                    .position(|message| message.row_id == Some(*row))
                    .map_or(messages.len(), |index| index + 1),
                Anchor::Request { after_row, text } => messages
                    .iter()
                    .position(|message| {
                        message.role == "user"
                            && message.row_id.is_some_and(|id| id > *after_row)
                            && message.text_str() == text.as_str()
                    })
                    .map_or(messages.len(), |index| index + 1),
            };
            (index, order, line)
        })
        .collect();
    placed.sort_by_key(|(index, order, _)| (*index, *order));
    placed
        .into_iter()
        .map(|(index, _, line)| (index, line))
        .collect()
}

/// Where a line that `began` then is filed. While a task runs, under its request. A line begun
/// before the last task settled (the voice's "Going with just the top pick." still closing as the
/// answer arrives) stays under that task's request, above its answer, in the order it was said;
/// anything later follows the newest row.
pub fn line_anchor(
    began: Instant,
    running: Option<&Anchor>,
    settled: Option<&(Anchor, Instant)>,
    newest: &Anchor,
) -> Anchor {
    running
        .or(settled
            .filter(|(_, at)| began < *at)
            .map(|(anchor, _)| anchor))
        .unwrap_or(newest)
        .clone()
}

/// The newest stored row a line said now follows.
pub fn newest_anchor(messages: &[Message]) -> Anchor {
    messages
        .iter()
        .rev()
        .filter(|message| message.role != ROLE)
        .find_map(|message| message.row_id)
        .map_or(Anchor::Start, Anchor::After)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(start: u64, end: u64, text: &str) -> serde_json::Value {
        json!({"start_ms": start, "end_ms": end, "delta": text})
    }

    #[test]
    fn lines_follow_who_spoke_and_wait_for_the_users_words_to_be_claimed() {
        let now = Instant::now();
        let mut captions = Captions::default();
        captions.transcript(true, &delta(0, 400, "Book a table"), now);
        captions.transcript(true, &delta(0, 400, "Book a table"), now);
        captions.transcript(
            false,
            &delta(0, 300, "Sure, booking it."),
            now + Duration::from_millis(500),
        );
        captions.transcript(
            true,
            &delta(900, 1300, "What's the weather?"),
            now + Duration::from_secs(2),
        );
        captions.transcript(
            false,
            &delta(400, 700, "Sunny and mild."),
            now + Duration::from_millis(2600),
        );
        captions.claim(0, 400);
        // A pending delegation holds every line; the request's words were claimed by its task.
        assert!(
            captions
                .take(now + Duration::from_secs(3), Some(Duration::from_secs(1)))
                .is_empty()
        );
        let later = now + Duration::from_secs(6);
        assert_eq!(
            captions.take(later, None),
            vec![
                (Speaker::Voice, "Sure, booking it.".into()),
                (Speaker::User, "What's the weather?".into()),
                (Speaker::Voice, "Sunny and mild.".into()),
            ]
        );
    }

    #[test]
    fn talking_over_the_voice_leaves_each_sentence_whole() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let mut captions = Captions::default();
        captions.transcript(
            false,
            &delta(0, 900, "I'll get you the decisions that"),
            now,
        );
        captions.transcript(true, &delta(700, 1000, "Open"), at(300));
        captions.transcript(false, &delta(900, 1200, " need you."), at(500));
        captions.transcript(true, &delta(1000, 1500, " YouTube"), at(700));
        assert_eq!(
            captions.take(at(5000), None),
            vec![
                (
                    Speaker::Voice,
                    "I'll get you the decisions that need you.".into()
                ),
                (Speaker::User, "Open YouTube".into()),
            ]
        );
    }

    #[test]
    fn the_handed_result_is_not_drawn_twice_and_secrets_never_show() {
        let now = Instant::now();
        let mut captions = Captions::default();
        captions.transcript(false, &delta(0, 100, "On it."), now);
        captions.handed("The build passed and the preview is ready.", now, 0);
        captions.transcript(
            false,
            &delta(100, 900, "The build passed, and the preview is ready."),
            now,
        );
        captions.transcript(
            true,
            &delta(0, 100, "My password is hunter2"),
            now + Duration::from_secs(2),
        );
        captions.transcript(
            false,
            &delta(900, 1200, "Anything else?"),
            now + Duration::from_secs(3),
        );
        assert_eq!(
            captions.take(now + Duration::from_secs(10), None),
            vec![
                (Speaker::Voice, "On it.".into()),
                (Speaker::Voice, "Anything else?".into())
            ]
        );
    }

    #[test]
    fn a_late_transcript_of_earlier_words_keeps_the_reading_out_of_the_captions() {
        let now = Instant::now();
        let answer = "Lisbon is warmest this weekend.";
        let mut captions = Captions::default();
        captions.handed(answer, now, 5_000);
        // Words said at 3.2 s, transcribed only now: the voice is still reading Hermes' answer.
        captions.transcript(true, &delta(3_200, 3_900, "Thanks"), now);
        captions.transcript(
            false,
            &delta(5_000, 6_000, "Lisbon is warmest this weekend."),
            now,
        );
        // Words said after the hand-off end the reading: the reply answers them.
        captions.transcript(
            true,
            &delta(7_000, 7_600, "And Madrid?"),
            now + Duration::from_secs(3),
        );
        captions.transcript(
            false,
            &delta(7_700, 8_000, "Lisbon is warmer."),
            now + Duration::from_secs(4),
        );
        assert_eq!(
            captions.take(now + Duration::from_secs(10), None),
            vec![
                (Speaker::User, "Thanks".into()),
                (Speaker::User, "And Madrid?".into()),
                (Speaker::Voice, "Lisbon is warmer.".into()),
            ]
        );
    }

    #[test]
    fn lines_land_under_their_request_or_after_the_newest_row_in_spoken_order() {
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"user","row_id":1,"text":"Earlier"},
            {"role":"assistant","row_id":2,"text":"Earlier answer"},
            {"role":"user","row_id":3,"text":"Book a table"},
            {"role":"tool","row_id":4,"text":"booked"},
            {"role":"assistant","row_id":5,"text":"Booked for eight."}
        ]))
        .unwrap();
        let line = |text: &str, anchor| SpokenLine {
            speaker: Speaker::Voice,
            text: text.into(),
            anchor,
        };
        let request = Anchor::Request {
            after_row: 2,
            text: "Book a table".into(),
        };
        let lines = [
            line("Hi there.", Anchor::After(2)),
            line("Sure, booking it.", request.clone()),
            line("Still on it.", request),
            line("Enjoy dinner.", newest_anchor(&rows)),
        ];
        let placed: Vec<_> = placements(&rows, &lines)
            .into_iter()
            .map(|(index, line)| (index, line.text.as_str()))
            .collect();
        assert_eq!(
            placed,
            [
                (2, "Hi there."),
                (3, "Sure, booking it."),
                (3, "Still on it."),
                (5, "Enjoy dinner.")
            ]
        );
        assert_eq!(newest_anchor(&[]), Anchor::Start);
    }

    #[test]
    fn a_line_begun_before_its_task_settled_stays_above_that_answer() {
        let now = Instant::now();
        let request = Anchor::Request {
            after_row: 2,
            text: "Book a table".into(),
        };
        let newest = Anchor::After(5);
        let settled = (request.clone(), now + Duration::from_secs(4));
        let mut captions = Captions::default();
        captions.transcript(false, &delta(0, 300, "Going with just the top pick."), now);
        captions.transcript(
            false,
            &delta(900, 1200, "Anything else?"),
            now + Duration::from_secs(6),
        );
        let lines = captions.take_timed(now + Duration::from_secs(9), None);
        let anchors: Vec<_> = lines
            .iter()
            .map(|(_, text, began)| {
                (
                    text.as_str(),
                    line_anchor(*began, None, Some(&settled), &newest),
                )
            })
            .collect();
        assert_eq!(
            anchors,
            [
                ("Going with just the top pick.", request.clone()),
                ("Anything else?", newest.clone())
            ]
        );
        // While a task runs, every line files under its request.
        let running = Anchor::Request {
            after_row: 5,
            text: "Next".into(),
        };
        assert_eq!(
            line_anchor(now, Some(&running), Some(&settled), &newest),
            running
        );
    }
}
