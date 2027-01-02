//! What the person asked for, one line each (`work` in `gateway.ready` `features`): the wire shapes of
//! `home.attention` with `work: true`, and the attention panel's groups made from them. The gateway decides
//! every state and every word (`gateway/work.py`); this only places them.
use crate::oracle_attention::{Group, GroupKey, ProjectGroup, Row, lenient, text};
use crate::wire::Method;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const FEATURE: &str = "work";
/// The most dots a line draws; the rest are a number.
pub const DOTS: usize = 8;

/// One piece of work: a thread, and how far it is.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Part {
    #[serde(default, deserialize_with = "text")]
    pub state: String,
    pub row: Row,
}

impl Part {
    pub fn key(&self) -> GroupKey {
        GroupKey::parse(&self.state).unwrap_or(GroupKey::Done)
    }
}

/// Something finished work left to open.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Delivered {
    #[serde(default, deserialize_with = "text")]
    pub kind: String,
    pub target: String,
    #[serde(default, deserialize_with = "text")]
    pub label: String,
    #[serde(default)]
    pub session_id: Option<String>,
}

/// One ask.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct WorkItem {
    pub id: String,
    #[serde(default, deserialize_with = "text")]
    pub title: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub state: String,
    #[serde(default, deserialize_with = "text")]
    pub line: String,
    #[serde(default, deserialize_with = "text")]
    pub line_kind: String,
    #[serde(default)]
    pub since: f64,
    #[serde(default)]
    pub lead: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// The person's own words.
    #[serde(default)]
    pub asked: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub parts: Vec<Part>,
    /// New, Better, Fix or Answer, once something came of it.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub how: String,
    #[serde(default, deserialize_with = "lenient")]
    pub delivered: Vec<Delivered>,
}

impl WorkItem {
    pub fn key(&self) -> GroupKey {
        GroupKey::parse(&self.state).unwrap_or(GroupKey::Done)
    }

    /// Several threads, so the line opens to show them.
    pub fn many(&self) -> bool {
        self.parts.len() > 1
    }

    /// The dots in order, and how many more there are.
    pub fn dots(&self) -> (Vec<GroupKey>, usize) {
        if self.parts.is_empty() {
            return (vec![self.key()], 0);
        }
        let dots = self.parts.iter().take(DOTS).map(Part::key).collect();
        (dots, self.parts.len().saturating_sub(DOTS))
    }

    /// The ask as a row of the list: its leading part, in the ask's own words.
    fn row(self: &Arc<Self>) -> Row {
        let lead = self
            .parts
            .iter()
            .find(|part| Some(&part.row.key) == self.lead.as_ref())
            .or(self.parts.first())
            .map(|part| part.row.clone());
        let mut row = lead.unwrap_or_else(|| Row {
            key: self.id.clone(),
            state: self.state.clone(),
            project_id: self.project_id.clone(),
            ..Row::default()
        });
        row.title = self.title.clone();
        row.line = self.line.clone();
        row.line_kind = self.line_kind.clone();
        row.since = self.since;
        row.session_id = self.session_id.clone();
        row.dismissible = self.key() == GroupKey::Done;
        if self.many() {
            row.agent_name = None;
        }
        row.work = Some(self.clone());
        row
    }
}

/// "New", "Better", "Fix" or "Answer".
pub fn kind_label(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "new" => "New",
        "better" => "Better",
        "fix" => "Fix",
        "answer" => "Answer",
        _ => return None,
    })
}

/// The list's groups, one row per ask. `held` are the gateway's own groups, for their folds.
pub fn groups(items: &[WorkItem], held: &[Group]) -> Vec<Group> {
    GroupKey::ALL
        .into_iter()
        .map(|key| {
            let rows: Vec<Row> = items
                .iter()
                .filter(|item| item.key() == key)
                .map(|item| Arc::new(item.clone()).row())
                .collect();
            Group {
                key: key.id().into(),
                label: key.label().into(),
                collapsed: held
                    .iter()
                    .any(|group| group.key == key.id() && group.collapsed),
                projects: if rows.is_empty() {
                    Vec::new()
                } else {
                    vec![ProjectGroup {
                        key: key.id().into(),
                        rows,
                        ..ProjectGroup::default()
                    }]
                },
            }
        })
        .collect()
}

/// The person has seen these results: Ready for Review becomes Done, on every client.
#[derive(Debug, Serialize)]
pub struct Reviewed {
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReviewedCount {}

impl Method for Reviewed {
    const NAME: &'static str = "home.attention.review";
    type Reply = ReviewedCount;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oracle_attention::{Feed, Overlay, items as lines, shown};
    use serde_json::json;

    fn part(key: &str, state: &str) -> serde_json::Value {
        let row = if state == "review" { "done" } else { state };
        json!({"state": state, "row": {"key": key, "session_id": key, "title": key, "state": row, "since": 5.0,
            "agent_name": "Iris"}})
    }

    fn feed() -> Feed {
        serde_json::from_value::<Feed>(json!({"revision": "r", "headline": "1 in progress · 1 ready to review",
            "groups": [{"key": "done", "collapsed": true, "projects": []}],
            "work": [
                {"id": "goal:p:Faster", "title": "Faster sidebar", "state": "running", "line": "Row icons", "lead": "b",
                 "session_id": "b", "project_name": "Pantheon", "parts": [part("a", "review"), part("b", "running")]},
                {"id": "c", "title": "Export", "state": "review", "line": "You can export now.", "lead": "c",
                 "session_id": "c", "parts": [part("c", "review")], "kind": "new"},
                {"id": "ask:1", "title": "Plan", "state": "running", "line": "Iris is working out the plan",
                 "session_id": "pm", "parts": []},
                {"title": "broken"},
            ]}))
        .unwrap()
        .cleaned()
    }

    #[test]
    fn each_ask_is_one_row_in_its_own_state() {
        let feed = feed();
        let groups = shown(&feed, &Overlay::default(), None);
        let rows = |key| {
            let group = groups.iter().find(|group| group.key == key).unwrap();
            group
                .projects
                .iter()
                .flat_map(|project| &project.rows)
                .map(|shown| (shown.row.key.as_str(), shown.row.title.as_str()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(GroupKey::Running),
            [("b", "Faster sidebar"), ("ask:1", "Plan")]
        );
        assert_eq!(rows(GroupKey::Review), [("c", "Export")]);
        // No project headings: a row names its own project.
        assert!(
            !lines(&groups)
                .iter()
                .any(|line| matches!(line, crate::oracle_attention::Item::Project { .. }))
        );
        let many = feed.row("b").unwrap().2;
        assert_eq!(
            (many.agent_name.as_deref(), many.line.as_str()),
            (None, "Row icons")
        );
        assert_eq!(feed.row("c").unwrap().2.agent_name.as_deref(), Some("Iris"));
    }

    #[test]
    fn a_dot_for_each_piece_of_work() {
        let feed = feed();
        let item = |key: &str| feed.row(key).unwrap().2.work.clone().unwrap();
        assert_eq!(
            item("b").dots(),
            (vec![GroupKey::Review, GroupKey::Running], 0)
        );
        assert_eq!(item("ask:1").dots(), (vec![GroupKey::Running], 0));
        let mut crowd = (*item("b")).clone();
        crowd.parts = vec![crowd.parts[0].clone(); 11];
        assert_eq!((crowd.dots().0.len(), crowd.dots().1), (DOTS, 3));
        // A part that does not lead its ask is still found by its own key.
        assert_eq!(feed.row("a").unwrap().2.title, "a");
    }
}
