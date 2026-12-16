//! Chats closed this run, newest last, for Ctrl+Shift+T (reopen closed chat).

/// A closed chat: a stored session, or an unsent new chat parked as a draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClosedChat {
    Stored { id: String, title: String },
    Draft(u64),
}

const LIMIT: usize = 32;

#[derive(Default)]
pub struct ClosedChats(Vec<ClosedChat>);

impl ClosedChats {
    /// Remembers a close. Closing the same chat again moves it to the top.
    pub fn push(&mut self, closed: ClosedChat) {
        self.0.retain(|other| !same(other, &closed));
        self.0.push(closed);
        if self.0.len() > LIMIT {
            self.0.remove(0);
        }
    }

    /// The most recent close that `available` still accepts. Entries it
    /// rejects (already open again, draft gone) are dropped on the way.
    pub fn pop(&mut self, mut available: impl FnMut(&ClosedChat) -> bool) -> Option<ClosedChat> {
        while let Some(closed) = self.0.pop() {
            if available(&closed) {
                return Some(closed);
            }
        }
        None
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn same(a: &ClosedChat, b: &ClosedChat) -> bool {
    match (a, b) {
        (ClosedChat::Stored { id: a, .. }, ClosedChat::Stored { id: b, .. }) => a == b,
        (ClosedChat::Draft(a), ClosedChat::Draft(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(id: &str) -> ClosedChat {
        ClosedChat::Stored {
            id: id.into(),
            title: format!("title {id}"),
        }
    }

    #[test]
    fn reopens_newest_first() {
        let mut closed = ClosedChats::default();
        closed.push(stored("a"));
        closed.push(ClosedChat::Draft(7));
        closed.push(stored("b"));
        assert_eq!(closed.pop(|_| true), Some(stored("b")));
        assert_eq!(closed.pop(|_| true), Some(ClosedChat::Draft(7)));
        assert_eq!(closed.pop(|_| true), Some(stored("a")));
        assert_eq!(closed.pop(|_| true), None);
    }

    #[test]
    fn closing_again_moves_to_top_without_duplicates() {
        let mut closed = ClosedChats::default();
        closed.push(stored("a"));
        closed.push(stored("b"));
        closed.push(stored("a"));
        assert_eq!(closed.pop(|_| true), Some(stored("a")));
        assert_eq!(closed.pop(|_| true), Some(stored("b")));
        assert!(closed.is_empty());
    }

    #[test]
    fn skips_chats_that_are_no_longer_reopenable() {
        let mut closed = ClosedChats::default();
        closed.push(stored("a"));
        closed.push(stored("open-again"));
        assert_eq!(
            closed.pop(|chat| *chat != stored("open-again")),
            Some(stored("a"))
        );
        assert!(closed.is_empty());
    }

    #[test]
    fn keeps_the_most_recent_closes() {
        let mut closed = ClosedChats::default();
        for key in 0..40 {
            closed.push(ClosedChat::Draft(key));
        }
        let mut count = 0;
        while closed.pop(|_| true).is_some() {
            count += 1;
        }
        assert_eq!(count, LIMIT);
    }
}
