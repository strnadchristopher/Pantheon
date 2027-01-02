//! What changed in Pantheon, in the person's words (`changes.list`): this build's whole history and what the
//! next update brings. The gateway writes every word; this groups them by day.
use crate::wire::Method;
use serde::{Deserialize, Serialize};

/// In `gateway.ready`'s features when the gateway answers `changes.list`.
pub const FEATURE: &str = "changes";
/// Days shown before "Show older changes", and how many more each press brings.
pub const DAYS: usize = 4;

#[derive(Debug, Serialize)]
pub struct ReadChanges {}
impl Method for ReadChanges {
    const NAME: &'static str = "changes.list";
    type Reply = WhatsNew;
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Change {
    pub id: String,
    pub day: String,
    pub label: String,
    pub title: String,
    pub kind: String,
    /// Everywhere, Desktop, iPhone.
    #[serde(rename = "where")]
    pub place: String,
    pub what: String,
    pub how: String,
}

impl Change {
    /// The app it is in, when it is only in one.
    pub fn only(&self) -> Option<&str> {
        (self.place != "Everywhere").then_some(self.place.as_str())
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct WhatsNew {
    pub changes: Vec<Change>,
    pub pending: Vec<Change>,
}

/// Newest first, a day at a time.
pub fn days(changes: &[Change]) -> Vec<(&str, &[Change])> {
    changes
        .chunk_by(|a, b| a.day == b.day)
        .map(|day| (day[0].label.as_str(), day))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_holds_its_changes_and_only_one_app_is_named() {
        let change = |id: &str, day: &str, place: &str| {
            serde_json::json!({"id": id, "day": day, "label": day, "title": id, "kind": "new", "where": place,
                "what": "w", "how": ""})
        };
        let read: WhatsNew = serde_json::from_value(serde_json::json!({
            "changes": [change("a", "2", "Everywhere"), change("b", "2", "iPhone"), change("c", "1", "Desktop")],
            "pending": []}))
        .unwrap();
        let grouped: Vec<_> = days(&read.changes)
            .into_iter()
            .map(|(label, day)| (label, day.len()))
            .collect();
        assert_eq!(grouped, [("2", 2), ("1", 1)]);
        assert_eq!(read.changes[0].only(), None);
        assert_eq!(read.changes[1].only(), Some("iPhone"));
    }
}
