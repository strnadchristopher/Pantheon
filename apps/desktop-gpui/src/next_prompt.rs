//! The composer's predicted next prompt (`session.suggest_next`): dim placeholder text in an
//! empty draft after a settled reply. Right, End or Tab takes it; typing replaces it.
//!
//! Cost and races: one request per settled reply, per chat, only while the draft is empty.
//! Each request names the reply it follows (`after`); an answer for any other reply, or one
//! that arrives after the person typed, sent or started another turn, is dropped. An owner
//! without the method is asked once per connection.
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Serialize)]
pub struct SuggestNext {
    pub session_id: String,
    pub after: String,
}
impl Method for SuggestNext {
    const NAME: &'static str = "session.suggest_next";
    type Reply = Suggestion;
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Suggestion {
    pub session_id: String,
    pub after: String,
    pub suggestion: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Slot {
    Waiting(String),
    Ready { after: String, text: String },
}

#[derive(Default)]
pub struct NextPrompts {
    by_session: HashMap<String, Slot>,
    /// The owner refused the method as unknown: stop asking until the next connection.
    pub unsupported: bool,
}

impl NextPrompts {
    /// Whether to ask for the reply `after` in `session`. Records the request when it does.
    pub fn begin(&mut self, session: &str, after: &str) -> bool {
        if self.unsupported || after.is_empty() {
            return false;
        }
        let same = match self.by_session.get(session) {
            Some(Slot::Waiting(a)) => a == after,
            Some(Slot::Ready { after: a, .. }) => a == after,
            None => false,
        };
        if same {
            return false;
        }
        self.by_session
            .insert(session.to_owned(), Slot::Waiting(after.to_owned()));
        true
    }

    /// The answer for `after`; kept only while that request is still the latest for the chat.
    pub fn finish(&mut self, reply: &Suggestion) -> Option<&str> {
        let waiting = matches!(
            self.by_session.get(&reply.session_id),
            Some(Slot::Waiting(after)) if *after == reply.after
        );
        if !waiting {
            return None;
        }
        let text = reply
            .suggestion
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty() && !text.contains('\n'));
        match text {
            Some(text) => {
                self.by_session.insert(
                    reply.session_id.clone(),
                    Slot::Ready {
                        after: reply.after.clone(),
                        text: text.to_owned(),
                    },
                );
                self.current(&reply.session_id)
            }
            None => {
                self.by_session.remove(&reply.session_id);
                None
            }
        }
    }

    /// A failed request: forget it, and stop asking an owner that does not know the method.
    pub fn failed(&mut self, session: &str, after: &str, reason: &str) {
        if matches!(self.by_session.get(session), Some(Slot::Waiting(a)) if a == after) {
            self.by_session.remove(session);
        }
        if reason.contains("unknown method") {
            self.unsupported = true;
        }
    }

    pub fn current(&self, session: &str) -> Option<&str> {
        match self.by_session.get(session) {
            Some(Slot::Ready { text, .. }) => Some(text),
            _ => None,
        }
    }

    /// A new turn, a send or a typed draft: whatever was predicted no longer follows.
    pub fn clear(&mut self, session: &str) {
        self.by_session.remove(session);
    }

    pub fn disconnect(&mut self) {
        self.by_session
            .retain(|_, slot| matches!(slot, Slot::Ready { .. }));
        self.unsupported = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(session: &str, after: &str, text: Option<&str>) -> Suggestion {
        Suggestion {
            session_id: session.into(),
            after: after.into(),
            suggestion: text.map(Into::into),
        }
    }

    #[test]
    fn asks_once_per_reply() {
        let mut next = NextPrompts::default();
        assert!(next.begin("s", "r1"));
        assert!(!next.begin("s", "r1"));
        assert_eq!(
            next.finish(&reply("s", "r1", Some("Ship it"))),
            Some("Ship it")
        );
        assert!(
            !next.begin("s", "r1"),
            "an answered reply is not asked again"
        );
        assert!(next.begin("s", "r2"));
        assert_eq!(
            next.current("s"),
            None,
            "a newer request hides the old answer"
        );
    }

    #[test]
    fn a_stale_or_cleared_answer_is_dropped() {
        let mut next = NextPrompts::default();
        assert!(next.begin("s", "r1"));
        assert!(next.begin("s", "r2"));
        assert_eq!(next.finish(&reply("s", "r1", Some("old"))), None);
        assert_eq!(next.current("s"), None);
        next.clear("s");
        assert_eq!(next.finish(&reply("s", "r2", Some("late"))), None);
        assert_eq!(next.current("s"), None);
    }

    #[test]
    fn empty_multiline_and_unknown_method_stay_quiet() {
        let mut next = NextPrompts::default();
        assert!(next.begin("s", "r1"));
        assert_eq!(next.finish(&reply("s", "r1", Some("  "))), None);
        assert!(next.begin("s", "r2"));
        assert_eq!(next.finish(&reply("s", "r2", Some("a\nb"))), None);
        assert!(next.begin("s", "r3"));
        next.failed("s", "r3", "unknown method: session.suggest_next");
        assert!(!next.begin("s", "r4"));
        next.disconnect();
        assert!(next.begin("s", "r4"), "a new connection may serve it");
    }
}
