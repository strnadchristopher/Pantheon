//! Oracle's attention panel (`home_attention`), the pure pieces: the wire shapes of
//! `home.attention`, the person's actions on a row as the panel shows them before the gateway
//! answers (optimistic, rolled back with a sentence when refused), the rows in keyboard order,
//! the order held still under the pointer, the live activity line's throttle, and the plain
//! sentences for refusals and elapsed time. State lives in `oracle_attention_state.rs`, drawing
//! in `oracle_attention_ui.rs`.
use crate::approvals::WaitKind;
use crate::delivery::retry_delay;
use crate::live_progress::LiveProgress;
use crate::project_manager::clip;
use crate::wire::Method;
use crate::work::WorkItem;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Announced in `gateway.ready` `features` when the gateway answers `home.attention`.
pub const FEATURE: &str = "home_attention";
/// The push that says the feed may have changed (at most once a second).
pub const CHANGED: &str = "home.attention.changed";
pub const TITLE_MAX: usize = 120;
pub const LINE_MAX: usize = 240;
/// The live activity line is repainted at most this often, however fast sessions stream.
pub const LINE_EVERY: Duration = Duration::from_millis(400);
/// A refusal stays on its row this long before the row reads as the gateway says.
pub const REFUSAL_FOR: Duration = Duration::from_secs(6);

/// After a failed read, no other is sent until the wait is over, however often the gateway
/// announces a change: each failure in a row waits longer (`delivery::retry_delay`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backoff {
    failures: u8,
    until: Option<Instant>,
}

impl Backoff {
    /// When to read again.
    pub fn failed(&mut self, now: Instant) -> Instant {
        let until = now + retry_delay(self.failures, 0);
        self.failures = self.failures.saturating_add(1);
        self.until = Some(until);
        until
    }

    pub fn waiting(&self) -> bool {
        self.until.is_some()
    }

    /// The wait that ends at `until` is over. False: a later failure or a good read replaced it.
    pub fn due(&mut self, until: Instant) -> bool {
        let due = self.until == Some(until);
        if due {
            self.until = None;
        }
        due
    }

    /// The person asked for a read: it goes now, and another failure still waits longer.
    pub fn skip(&mut self) {
        self.until = None;
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

// --- the wire ---------------------------------------------------------------------------------

#[derive(Debug, Default, Serialize)]
pub struct ReadAttention {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
    /// One row per ask (`work::FEATURE`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub work: bool,
}

impl Method for ReadAttention {
    const NAME: &'static str = "home.attention";
    type Reply = Feed;
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DismissRow {
    pub key: String,
    pub since: f64,
}

#[derive(Debug, Serialize)]
pub struct Dismiss {
    pub rows: Vec<DismissRow>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Dismissed {
    #[serde(default)]
    pub dismissed: u32,
}

impl Method for Dismiss {
    const NAME: &'static str = "home.attention.dismiss";
    type Reply = Dismissed;
}

#[derive(Debug, Serialize)]
pub struct Fold {
    pub key: String,
    pub collapsed: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Folded {}

impl Method for Fold {
    const NAME: &'static str = "home.attention.fold";
    type Reply = Folded;
}

/// An approval (`choice`) or a question (`answer`), through the session's own controls.
#[derive(Debug, Serialize, PartialEq)]
pub struct Answer {
    pub session_id: String,
    pub execution_generation: i64,
    pub prompt_id: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Answered {
    #[serde(default)]
    pub status: String,
}

impl Method for Answer {
    const NAME: &'static str = "home.attention.answer";
    type Reply = Answered;
}

/// One malformed entry is left out; it never costs the person the rest of the list.
pub(crate) fn lenient<'de, D, T>(de: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let raw = Option::<Vec<serde_json::Value>>::deserialize(de)?.unwrap_or_default();
    Ok(raw
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

pub(crate) fn text<'de, D: Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(de)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Feed {
    #[serde(default, deserialize_with = "text")]
    pub revision: String,
    #[serde(default, deserialize_with = "lenient")]
    pub groups: Vec<Group>,
    /// What the person asked for, when the gateway says it that way; `asks` is that list as groups.
    #[serde(default, deserialize_with = "lenient")]
    pub work: Vec<WorkItem>,
    #[serde(skip)]
    asks: Option<Vec<Group>>,
    /// The whole list in a sentence; absent from a gateway without `work`.
    #[serde(default)]
    pub headline: Option<String>,
    #[serde(default)]
    pub not_modified: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GroupKey {
    NeedsYou,
    Running,
    /// Finished, and the person has not looked at it yet.
    Review,
    Done,
}

impl GroupKey {
    pub const ALL: [GroupKey; 4] = [
        GroupKey::NeedsYou,
        GroupKey::Running,
        GroupKey::Review,
        GroupKey::Done,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs_you",
            Self::Running => "running",
            Self::Review => "review",
            Self::Done => "done",
        }
    }

    /// The board's own words for these states.
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs You",
            Self::Running => "In Progress",
            Self::Review => "Ready for Review",
            Self::Done => "Done",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| key.id() == id)
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Group {
    pub key: String,
    #[serde(default, deserialize_with = "text")]
    pub label: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default, deserialize_with = "lenient")]
    pub projects: Vec<ProjectGroup>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProjectGroup {
    pub key: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default, deserialize_with = "lenient")]
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Row {
    pub key: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub title: String,
    /// The agent who owns the thread; `title` never contains it.
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub kind: String,
    #[serde(default, deserialize_with = "text")]
    pub state: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    pub line: String,
    #[serde(default, deserialize_with = "text")]
    pub line_kind: String,
    #[serde(default)]
    pub since: f64,
    #[serde(default)]
    pub dismissible: bool,
    #[serde(default)]
    pub ask: Option<Ask>,
    #[serde(default)]
    pub review: Option<Review>,
    #[serde(default)]
    pub card: Option<CardRef>,
    #[serde(default)]
    pub waiting_on: Option<WaitKind>,
    /// The bigger goal its card serves, shared with sibling threads.
    #[serde(default)]
    pub goal: Option<String>,
    /// How far along its work is and whether it is alive.
    #[serde(default)]
    pub progress: Option<LiveProgress>,
    /// The ask this row stands for (`work::groups`).
    #[serde(skip)]
    pub work: Option<Arc<WorkItem>>,
}

impl Row {
    fn clean(&mut self) {
        self.title = clip(&self.title, TITLE_MAX);
        if self.title.is_empty() {
            self.title = "Untitled chat".into();
        }
        self.line = clip(&self.line, LINE_MAX);
        self.session_id = self.session_id.take().filter(|sid| !sid.trim().is_empty());
        if let Some(ask) = self.ask.as_mut() {
            ask.choices.retain(|choice| !choice.id.is_empty());
            for choice in &mut ask.choices {
                choice.label = clip(&choice.label, 60);
                if choice.label.is_empty() {
                    choice.label = clip(&choice.id, 60);
                }
            }
        }
        self.review = self
            .review
            .take()
            .filter(|review| !review.target.trim().is_empty());
    }

    /// What the row says in the sidebar: what matters to the person, never the tool at work.
    pub fn quiet_line(&self) -> &str {
        match self.line_kind.as_str() {
            "action" | "thinking" => "Working",
            _ => &self.line,
        }
    }

    /// An agent's own ask (`ask:<id>`), not a prompt open in a chat: the main agent's chat has a card for it.
    pub fn is_person_ask(&self) -> bool {
        self.state == "needs_you"
            && self
                .ask
                .as_ref()
                .and_then(|ask| ask.prompt_id.as_deref())
                .is_some_and(|id| id.starts_with("ask:"))
    }

    /// The command an approval would run, when the row's line only describes it: it can be
    /// approved from the row, so it is never out of sight there.
    pub fn unseen_command(&self) -> Option<&str> {
        let ask = self
            .ask
            .as_ref()
            .filter(|ask| ask.kind == AskKind::Approval)?;
        let command = ask.command.trim();
        (!command.is_empty() && !command.starts_with('<') && !self.line.contains(command))
            .then_some(command)
    }

    /// An approval that timed out and can be asked for again from here.
    pub fn missed(&self) -> Option<(&str, &str)> {
        let ask = self.ask.as_ref()?;
        (self.waiting_on == Some(WaitKind::ApprovalTimeout)).then_some(())?;
        Some((
            ask.session_id.as_deref().or(self.session_id.as_deref())?,
            ask.prompt_id.as_deref()?,
        ))
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AskKind {
    Approval,
    Clarify,
    Merge,
    Review,
    Answer,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Ask {
    #[serde(default)]
    pub kind: AskKind,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub prompt_id: Option<String>,
    #[serde(default)]
    pub execution_generation: Option<i64>,
    #[serde(default, deserialize_with = "text")]
    pub command: String,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub free_text: bool,
    #[serde(default)]
    pub pr: Option<Pr>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    #[serde(default, deserialize_with = "text")]
    pub label: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Checks {
    Passing,
    Failing,
    Pending,
    None,
    #[default]
    #[serde(other)]
    Unknown,
}

impl Checks {
    /// What the row says beside Merge, so a red pull request is never merged by accident.
    pub fn label(self) -> &'static str {
        match self {
            Self::Passing => "Checks passed",
            Self::Failing => "Checks failing",
            Self::Pending => "Checks running",
            Self::None => "No checks",
            Self::Unknown => "Checks unknown",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Passing => "passing",
            Self::Failing => "failing",
            Self::Pending => "pending",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Pr {
    #[serde(default)]
    pub number: Option<i64>,
    #[serde(default, deserialize_with = "text")]
    pub url: String,
    #[serde(default, deserialize_with = "text")]
    pub base: String,
    #[serde(default, deserialize_with = "text")]
    pub head_sha: String,
    #[serde(default)]
    pub mergeable: bool,
    #[serde(default)]
    pub checks: Checks,
}

impl Pr {
    /// Merge is offered only on what the gateway says is mergeable with checks that are not red.
    pub fn merge_ready(&self) -> bool {
        self.mergeable
            && !matches!(self.checks, Checks::Failing | Checks::Pending)
            && !self.head_sha.is_empty()
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Review {
    #[serde(default, deserialize_with = "text")]
    pub kind: String,
    #[serde(default, deserialize_with = "text")]
    pub target: String,
    #[serde(default, deserialize_with = "text")]
    pub label: String,
}

impl Review {
    pub fn is_pr(&self) -> bool {
        self.kind == "pr"
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct CardRef {
    pub project_id: String,
    pub id: String,
    pub revision: i64,
    #[serde(default, deserialize_with = "text")]
    pub status: String,
}

impl Feed {
    /// The answer as the panel shows it: groups in the panel's order (unknown ones left out),
    /// rows without a key left out, text clipped to one calm line.
    pub fn cleaned(mut self) -> Self {
        self.groups
            .retain(|group| GroupKey::parse(&group.key).is_some());
        self.groups.sort_by_key(|group| GroupKey::parse(&group.key));
        self.groups.dedup_by(|a, b| a.key == b.key);
        let mut seen = BTreeSet::new();
        for group in &mut self.groups {
            let key = GroupKey::parse(&group.key).unwrap_or(GroupKey::Done);
            group.label = key.label().into();
            for project in &mut group.projects {
                project.name = clip(&project.name, TITLE_MAX);
                if project.name.is_empty() {
                    project.name = if project.project_id.is_some() {
                        "Untitled project".into()
                    } else {
                        "No project".into()
                    };
                }
                // A row is listed once, in the first group that has it.
                project
                    .rows
                    .retain(|row| !row.key.trim().is_empty() && seen.insert(row.key.clone()));
                project.rows.iter_mut().for_each(Row::clean);
            }
            group.projects.retain(|project| !project.rows.is_empty());
        }
        for item in &mut self.work {
            item.title = clip(&item.title, TITLE_MAX);
            item.line = clip(&item.line, LINE_MAX);
            item.parts.iter_mut().for_each(|part| part.row.clean());
        }
        self.asks = self
            .headline
            .is_some()
            .then(|| crate::work::groups(&self.work, &self.groups));
        self
    }

    /// The groups the list shows: one row per ask, or one per chat from a gateway without `work`.
    fn listed(&self) -> &[Group] {
        self.asks.as_deref().unwrap_or(&self.groups)
    }

    pub fn group(&self, key: GroupKey) -> Option<&Group> {
        self.listed().iter().find(|group| group.key == key.id())
    }

    /// The row about a session, whatever its key.
    pub fn session(&self, id: &str) -> Option<&Row> {
        self.groups
            .iter()
            .flat_map(|group| &group.projects)
            .flat_map(|project| &project.rows)
            .find(|row| row.session_id.as_deref() == Some(id))
    }

    /// A row by its key, where it is listed, with its project's name.
    pub fn row(&self, key: &str) -> Option<(GroupKey, &str, &Row)> {
        let find = |groups: &'_ [Group]| -> Option<(usize, usize, usize)> {
            groups.iter().enumerate().find_map(|(g, group)| {
                group.projects.iter().enumerate().find_map(|(p, project)| {
                    let r = project.rows.iter().position(|row| row.key == key)?;
                    Some((g, p, r))
                })
            })
        };
        for groups in [self.listed(), &self.groups] {
            if let Some((g, p, r)) = find(groups) {
                let project = &groups[g].projects[p];
                let row = &project.rows[r];
                let name = match &row.work {
                    Some(item) => item.project_name.as_deref().unwrap_or_default(),
                    None => &project.name,
                };
                let state = GroupKey::parse(&groups[g].key).unwrap_or(GroupKey::Done);
                return Some((state, name, row));
            }
        }
        self.work.iter().find_map(|item| {
            let part = item.parts.iter().find(|part| part.row.key == key)?;
            let name = item.project_name.as_deref().unwrap_or_default();
            Some((part.key(), name, &part.row))
        })
    }

    pub fn count(&self, key: GroupKey) -> usize {
        self.group(key).map_or(0, |group| {
            group
                .projects
                .iter()
                .map(|project| project.rows.len())
                .sum()
        })
    }
}

/// Where the sidebar files a chat: the group Oracle's list shows it in. A chat the feed does not
/// carry (an older gateway, or finished before the feed's window) goes by its own state.
pub fn chat_group(shown: Option<GroupKey>, waiting: bool, running: bool) -> GroupKey {
    match shown {
        Some(key @ (GroupKey::NeedsYou | GroupKey::Running)) => key,
        // A turn that just began outruns the feed's next read.
        _ if waiting => GroupKey::NeedsYou,
        _ if running => GroupKey::Running,
        Some(GroupKey::Review) => GroupKey::Review,
        _ => GroupKey::Done,
    }
}

// --- the person's actions --------------------------------------------------------------------

/// What the person did to a row, as it shows before the gateway answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Approve, Deny or a clarify choice: `label` is the button's words.
    Answer {
        label: String,
        deny: bool,
    },
    Merge,
    MarkDone,
    /// Ready for Review, and looked at.
    Reviewed,
    /// An approval that timed out: have the agent request it again, or let it go.
    AskAgain,
    LetGo,
    Dismiss,
}

impl Act {
    /// Where the row goes at once.
    pub fn moves_to(&self) -> Option<GroupKey> {
        match self {
            Self::Answer { .. } | Self::AskAgain => Some(GroupKey::Running),
            Self::Merge | Self::MarkDone | Self::Reviewed => Some(GroupKey::Done),
            Self::LetGo | Self::Dismiss => None,
        }
    }

    /// What the row's line says while the gateway decides.
    pub fn pending_line(&self) -> String {
        match self {
            Self::Answer { label, deny: true } => format!("{label}. Telling the chat"),
            Self::Answer { label, .. } => format!("{label}. Back to work"),
            Self::Merge => "Merging the pull request".into(),
            Self::MarkDone => "Marked done".into(),
            Self::Reviewed => "Looks good".into(),
            Self::AskAgain => "Asking for the approval again".into(),
            Self::LetGo | Self::Dismiss => String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Sent; the row shows where it is going.
    Pending,
    /// The gateway said yes; held until the next feed shows it.
    Applied,
    /// The gateway said no: the row is back where it was, with why.
    Refused(String),
}

#[derive(Clone, Debug)]
pub struct Action {
    pub act: Act,
    pub outcome: Outcome,
    /// The feed revision the row was acted on in: a newer feed supersedes the optimistic view.
    pub revision: String,
    pub at: Instant,
}

/// One read before the answer landed can arrive after it.
pub use crate::approvals::ANSWER_HELD;

/// The answer given to a row's question, kept until the feed lets go of the question.
#[derive(Clone, Debug, PartialEq)]
pub struct Given {
    pub prompt: String,
    pub choice: Choice,
}

impl Given {
    fn still_asked(&self, row: &Row) -> bool {
        row.state == "needs_you"
            && row.ask.as_ref().and_then(|ask| ask.prompt_id.as_ref()) == Some(&self.prompt)
    }
}

/// The overlay of the person's actions and choices on the gateway's feed.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    pub actions: BTreeMap<String, Action>,
    pub given: BTreeMap<String, Given>,
    /// Folds clicked here, until the feed carries them.
    pub folds: BTreeMap<String, bool>,
}

impl Overlay {
    /// One action per row at a time: a second click while one is out does nothing.
    pub fn begin(&mut self, key: &str, act: Act, revision: &str, now: Instant) -> bool {
        if self
            .actions
            .get(key)
            .is_some_and(|action| matches!(action.outcome, Outcome::Pending | Outcome::Applied))
        {
            return false;
        }
        self.actions.insert(
            key.to_owned(),
            Action {
                act,
                outcome: Outcome::Pending,
                revision: revision.to_owned(),
                at: now,
            },
        );
        true
    }

    pub fn applied(&mut self, key: &str, now: Instant) {
        if let Some(action) = self.actions.get_mut(key) {
            action.outcome = Outcome::Applied;
            action.at = now;
        }
    }

    /// An answer that did not arrive, to send again.
    pub fn retry(&self, key: &str) -> Option<&Choice> {
        let out = self
            .actions
            .get(key)
            .is_some_and(|action| !matches!(action.outcome, Outcome::Refused(_)));
        self.given
            .get(key)
            .filter(|_| !out)
            .map(|given| &given.choice)
    }

    pub fn refused(&mut self, key: &str, why: String, now: Instant) {
        if let Some(action) = self.actions.get_mut(key) {
            action.outcome = Outcome::Refused(why);
            action.at = now;
        }
    }

    pub fn in_flight(&self, key: &str) -> bool {
        self.actions
            .get(key)
            .is_some_and(|action| action.outcome == Outcome::Pending)
    }

    /// A fresh feed: an applied action whose row the gateway now shows elsewhere (or no
    /// longer) is done; one still pending holds; refusals fade after a while.
    /// An accepted answer also holds against a late feed that still asks its question.
    pub fn settle(&mut self, feed: &Feed, now: Instant) {
        let given = &self.given;
        self.actions.retain(|key, action| match &action.outcome {
            Outcome::Pending => true,
            Outcome::Applied => feed.row(key).is_some_and(|(_, _, row)| {
                let late = given.get(key).map(|given| {
                    given.still_asked(row) && now.duration_since(action.at) < ANSWER_HELD
                });
                late.unwrap_or(feed.revision == action.revision)
            }),
            Outcome::Refused(_) => now.duration_since(action.at) < REFUSAL_FOR,
        });
        let actions = &self.actions;
        self.given.retain(|key, given| {
            actions
                .get(key)
                .is_some_and(|action| !matches!(action.outcome, Outcome::Refused(_)))
                || feed
                    .row(key)
                    .is_some_and(|(_, _, row)| given.still_asked(row))
        });
        self.folds.retain(|key, collapsed| {
            let held = feed
                .listed()
                .iter()
                .find(|group| group.key == *key)
                .map(|group| group.collapsed)
                .or_else(|| {
                    feed.listed().iter().find_map(|group| {
                        group
                            .projects
                            .iter()
                            .find(|project| project.key == *key)
                            .map(|project| project.collapsed)
                    })
                });
            held != Some(*collapsed)
        });
    }

    pub fn refusal(&self, key: &str) -> Option<&str> {
        match &self.actions.get(key)?.outcome {
            Outcome::Refused(why) => Some(why),
            _ => None,
        }
    }

    /// The row's group as the panel shows it now.
    fn placed(&self, key: &str, from: GroupKey) -> Option<GroupKey> {
        match self.actions.get(key) {
            Some(action)
                if action.outcome != Outcome::Pending && action.outcome != Outcome::Applied =>
            {
                Some(from)
            }
            Some(action) => action.act.moves_to(),
            None => Some(from),
        }
    }

    fn collapsed(&self, key: &str, held: bool) -> bool {
        self.folds.get(key).copied().unwrap_or(held)
    }
}

/// One row as drawn: the gateway's row with the person's action laid over it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub row: Row,
    pub group: GroupKey,
    /// Acted on and waiting on the gateway (buttons quiet, the line says what was done).
    pub pending: bool,
    pub refused: Option<String>,
    /// The person's answer that did not arrive, to send again.
    pub retry: Option<Choice>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShownProject {
    pub key: String,
    pub name: String,
    pub project_id: Option<String>,
    pub collapsed: bool,
    pub rows: Vec<Shown>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShownGroup {
    pub key: GroupKey,
    pub collapsed: bool,
    pub projects: Vec<ShownProject>,
}

impl ShownGroup {
    pub fn count(&self) -> usize {
        self.projects.iter().map(|project| project.rows.len()).sum()
    }
}

/// The panel's groups: the feed with every action laid over it. A row acted on moves to its
/// new group at once (at the end of its project there, so nothing under the pointer jumps);
/// a dismissed row is gone; `order` holds each project's rows still while the pointer is
/// over the panel (rows that arrived meanwhile go last).
pub fn shown(
    feed: &Feed,
    overlay: &Overlay,
    order: Option<&HashMap<String, Vec<String>>>,
) -> Vec<ShownGroup> {
    let mut groups = lay(feed.listed(), overlay, order);
    // A gateway that does not list asks never has one Ready for Review.
    groups.retain(|group| group.key != GroupKey::Review || feed.headline.is_some());
    groups
}

/// Every chat in the feed on its own, whatever ask it serves, with the person's actions laid over it.
pub fn shown_chats(feed: &Feed, overlay: &Overlay) -> Vec<Shown> {
    lay(&feed.groups, overlay, None)
        .into_iter()
        .flat_map(|group| group.projects)
        .flat_map(|project| project.rows)
        .collect()
}

fn lay(
    feed: &[Group],
    overlay: &Overlay,
    order: Option<&HashMap<String, Vec<String>>>,
) -> Vec<ShownGroup> {
    let mut groups: Vec<ShownGroup> = GroupKey::ALL
        .into_iter()
        .map(|key| {
            let group = feed.iter().find(|group| group.key == key.id());
            ShownGroup {
                key,
                collapsed: overlay.collapsed(key.id(), group.is_some_and(|g| g.collapsed)),
                projects: Vec::new(),
            }
        })
        .collect();
    let mut names: HashMap<(GroupKey, Option<String>), (String, String, bool)> = HashMap::new();
    for group in feed {
        let Some(from) = GroupKey::parse(&group.key) else {
            continue;
        };
        for project in &group.projects {
            names.insert(
                (from, project.project_id.clone()),
                (project.key.clone(), project.name.clone(), project.collapsed),
            );
        }
    }
    // Rows where the gateway has them first, then the rows an action moved: a moved row lands
    // after its new group's own rows.
    for moved in [false, true] {
        for group in feed {
            let Some(from) = GroupKey::parse(&group.key) else {
                continue;
            };
            for project in &group.projects {
                for row in &project.rows {
                    let Some(to) = overlay.placed(&row.key, from) else {
                        continue;
                    };
                    if (to != from) != moved {
                        continue;
                    }
                    let action = overlay.actions.get(&row.key);
                    let pending = action.is_some_and(|action| {
                        matches!(action.outcome, Outcome::Pending | Outcome::Applied)
                    });
                    let mut row = row.clone();
                    if pending && let Some(action) = action {
                        row.line = action.act.pending_line();
                        row.line_kind = "result".into();
                    }
                    let target =
                        &mut groups[GroupKey::ALL.iter().position(|key| *key == to).unwrap_or(0)];
                    let slot = match target
                        .projects
                        .iter()
                        .position(|shown| shown.project_id == project.project_id)
                    {
                        Some(slot) => slot,
                        None => {
                            let (key, name, collapsed) = names
                                .get(&(to, project.project_id.clone()))
                                .cloned()
                                .unwrap_or_else(|| {
                                    (
                                        format!(
                                            "{}:{}",
                                            to.id(),
                                            project.project_id.clone().unwrap_or_default()
                                        ),
                                        project.name.clone(),
                                        false,
                                    )
                                });
                            target.projects.push(ShownProject {
                                collapsed: overlay.collapsed(&key, collapsed),
                                key,
                                name,
                                project_id: project.project_id.clone(),
                                rows: Vec::new(),
                            });
                            target.projects.len() - 1
                        }
                    };
                    let refused = overlay.refusal(&row.key).map(str::to_owned);
                    let retry = overlay.retry(&row.key).cloned();
                    target.projects[slot].rows.push(Shown {
                        retry,
                        row,
                        group: to,
                        pending,
                        refused,
                    });
                }
            }
        }
    }
    for group in &mut groups {
        // Projects by name, the rows with no project last (as the gateway orders them).
        group.projects.sort_by(|a, b| {
            (a.project_id.is_none(), a.name.to_lowercase())
                .cmp(&(b.project_id.is_none(), b.name.to_lowercase()))
        });
        for project in &mut group.projects {
            if let Some(held) = order.and_then(|order| order.get(&project.key)) {
                hold_order(&mut project.rows, held);
            }
        }
    }
    groups
}

/// Which of the waiting `asks` (in the feed's order) the card shows, by index. The one on show
/// keeps its place, so a newer ask never slips under a click; an answer that did not go through
/// comes back before it, unless words are being written there.
pub fn open_ask(asks: &[Shown], on_show: Option<&str>, writing: bool) -> Option<usize> {
    let held = asks.iter().position(|shown| {
        let ask = shown.row.ask.as_ref();
        on_show.is_some() && ask.and_then(|ask| ask.prompt_id.as_deref()) == on_show
    });
    held.filter(|_| writing)
        .or_else(|| asks.iter().position(|shown| shown.refused.is_some()))
        .or(held)
        .or((!asks.is_empty()).then_some(0))
}

/// Rows in the order `held` lists them; rows it does not know go last in their own order.
pub fn hold_order(rows: &mut [Shown], held: &[String]) {
    let place: HashMap<&str, usize> = held
        .iter()
        .enumerate()
        .map(|(index, key)| (key.as_str(), index))
        .collect();
    rows.sort_by_key(|shown| {
        place
            .get(shown.row.key.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
}

/// Each project's row order as drawn now, to hold while the pointer is over the panel.
pub fn order_of(groups: &[ShownGroup]) -> HashMap<String, Vec<String>> {
    groups
        .iter()
        .flat_map(|group| group.projects.iter())
        .map(|project| {
            (
                project.key.clone(),
                project
                    .rows
                    .iter()
                    .map(|shown| shown.row.key.clone())
                    .collect(),
            )
        })
        .collect()
}

/// One line of the panel's list, in order: the scroller's children, so the keyboard can bring a
/// row into view by its index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Group(GroupKey),
    /// A project inside a group: indexes into `ShownGroup::projects`.
    Project {
        group: usize,
        project: usize,
    },
    Row {
        group: usize,
        project: usize,
        row: usize,
    },
    /// Needs You has nothing: one quiet line in its place.
    Calm,
}

/// The list's lines. Needs You always shows (calm when empty); In Progress and Done only when
/// they have rows. A folded group or project shows its header alone.
pub fn items(groups: &[ShownGroup]) -> Vec<Item> {
    let mut items = Vec::new();
    for (g, group) in groups.iter().enumerate() {
        let empty = group.count() == 0;
        if empty && group.key != GroupKey::NeedsYou {
            continue;
        }
        items.push(Item::Group(group.key));
        if empty {
            items.push(Item::Calm);
            continue;
        }
        if group.collapsed {
            continue;
        }
        for (p, project) in group.projects.iter().enumerate() {
            // A row that stands for an ask names its project itself.
            if project.rows.iter().all(|shown| shown.row.work.is_none()) {
                items.push(Item::Project {
                    group: g,
                    project: p,
                });
            }
            if !project.collapsed {
                items.extend((0..project.rows.len()).map(|r| Item::Row {
                    group: g,
                    project: p,
                    row: r,
                }));
            }
        }
    }
    items
}

/// Where the row `key` is among `items`.
pub fn item_index(groups: &[ShownGroup], items: &[Item], key: &str) -> Option<usize> {
    items.iter().position(|item| match item {
        Item::Row {
            group,
            project,
            row,
        } => groups[*group].projects[*project].rows[*row].row.key == key,
        _ => false,
    })
}

/// The rows the keyboard moves through: every row whose group and project are open.
pub fn keyboard_rows(groups: &[ShownGroup]) -> Vec<String> {
    groups
        .iter()
        .filter(|group| !group.collapsed)
        .flat_map(|group| group.projects.iter())
        .filter(|project| !project.collapsed)
        .flat_map(|project| project.rows.iter().map(|shown| shown.row.key.clone()))
        .collect()
}

/// Up or down from `current` (none: the first row); stays at the ends.
pub fn step(rows: &[String], current: Option<&str>, down: bool) -> Option<String> {
    let index = current.and_then(|key| rows.iter().position(|row| row == key));
    let next = match (index, down) {
        (None, _) => 0,
        (Some(index), true) => (index + 1).min(rows.len().saturating_sub(1)),
        (Some(index), false) => index.saturating_sub(1),
    };
    rows.get(next).cloned()
}

/// What a row's primary action is (its keyboard shortcut and the filled button).
#[derive(Clone, Debug, PartialEq)]
pub enum Primary {
    Choice(Choice),
    Merge,
    MarkDone,
    Review,
    Answer,
    AskAgain,
    /// Ready for Review: "Looks good".
    Reviewed,
    Dismiss,
    Open,
}

pub fn primary(row: &Row) -> Primary {
    if row.dismissible {
        return Primary::Dismiss;
    }
    let reviewing = (row.work.as_ref()).is_some_and(|item| item.key() == GroupKey::Review);
    let merges = (row.ask.as_ref()).is_some_and(|ask| ask.kind == AskKind::Merge);
    if reviewing && !merges {
        return Primary::Reviewed;
    }
    let Some(ask) = &row.ask else {
        return Primary::Open;
    };
    match ask.kind {
        AskKind::Approval | AskKind::Clarify
            if ask.multi_select || ask.free_text || ask.choices.is_empty() =>
        {
            Primary::Answer
        }
        // Approve leads an approval (never Deny); a question's choices stay equal, so its
        // shortcut opens the chat rather than picking one for the person.
        AskKind::Approval => ask
            .choices
            .iter()
            .find(|choice| !denies(choice))
            .cloned()
            .map_or(Primary::Open, Primary::Choice),
        AskKind::Clarify => Primary::Open,
        AskKind::Merge if ask.pr.as_ref().is_some_and(Pr::merge_ready) && row.card.is_some() => {
            Primary::Merge
        }
        AskKind::Merge if row.review.is_some() => Primary::Review,
        // A turn that stopped is read before it is called done.
        AskKind::Review if row.waiting_on == Some(WaitKind::Stopped) => Primary::Open,
        AskKind::Review if row.card.is_some() => Primary::MarkDone,
        AskKind::Review if row.review.is_some() => Primary::Review,
        AskKind::Answer if row.missed().is_some() => Primary::AskAgain,
        AskKind::Answer => Primary::Answer,
        _ => Primary::Open,
    }
}

/// Whether an approval choice refuses (drawn quietly, never the filled button).
pub fn denies(choice: &Choice) -> bool {
    matches!(choice.id.as_str(), "deny" | "reject" | "no")
}

/// An ask's choices as the row shows them. An approval leads with its two answers, yes then no;
/// the ones that also decide later asks follow. A question keeps the order it was asked in.
pub fn arranged(ask: &Ask) -> Vec<Choice> {
    let mut choices = ask.choices.clone();
    if ask.kind == AskKind::Approval
        && let Some(yes) = choices.iter().position(|choice| !denies(choice))
    {
        let yes = choices.remove(yes);
        choices.sort_by_key(|choice| !denies(choice));
        choices.insert(0, yes);
    }
    choices
}

/// Whether an approval choice reaches past this one ask, so it is drawn quieter than yes and no.
pub fn reaches_further(ask: &Ask, choice: &Choice) -> bool {
    ask.kind == AskKind::Approval && matches!(choice.id.as_str(), "session" | "always")
}

// --- the live line ----------------------------------------------------------------------------

/// `session.latest` lines for running rows, painted at most every `LINE_EVERY`.
#[derive(Clone, Debug, Default)]
pub struct LiveLines {
    shown: HashMap<String, String>,
    incoming: HashMap<String, String>,
    last: Option<Instant>,
}

impl LiveLines {
    /// A new line arrived. True: a repaint should be scheduled (none is due yet).
    pub fn push(&mut self, session: String, line: String) -> bool {
        let line = clip(&line, LINE_MAX);
        if line.is_empty() || self.shown.get(&session) == Some(&line) {
            self.incoming.remove(&session);
            return false;
        }
        let first = self.incoming.is_empty();
        self.incoming.insert(session, line);
        first
    }

    /// How long until the incoming lines may show.
    pub fn wait(&self, now: Instant) -> Duration {
        self.last.map_or(Duration::ZERO, |last| {
            LINE_EVERY.saturating_sub(now.duration_since(last))
        })
    }

    /// Show what arrived. True when anything changed.
    pub fn flush(&mut self, now: Instant) -> bool {
        if self.incoming.is_empty() {
            return false;
        }
        self.last = Some(now);
        self.shown.extend(self.incoming.drain());
        true
    }

    /// A newer feed already reads past these lines.
    pub fn clear(&mut self) {
        self.shown.clear();
        self.incoming.clear();
    }

    pub fn line(&self, session: &str) -> Option<&str> {
        self.shown.get(session).map(String::as_str)
    }
}

// --- words -------------------------------------------------------------------------------------

/// How long a row has been in its state: "now", "4m", "1h 12m", "2d".
pub fn elapsed(since: f64, now: f64) -> String {
    if since <= 0. || !since.is_finite() {
        return String::new();
    }
    let seconds = (now - since).max(0.) as u64;
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 if (seconds % 3600) / 60 == 0 => format!("{}h", seconds / 3600),
        3600..86400 => format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60),
        _ => format!("{}d", seconds / 86400),
    }
}

/// An answer that arrived after the ask was answered somewhere else.
pub const ALREADY_ANSWERED: &str = "Already answered elsewhere. The row shows where it stands now.";

/// Why the first read failed, in words: a reason code becomes a plain sentence.
pub fn read_failure(reason: &str) -> String {
    let reason = reason.to_lowercase();
    if reason.contains("offline") || reason.contains("disconnect") || reason.contains("timed out") {
        "Pantheon lost the connection to the gateway.".into()
    } else if reason.contains("permission") {
        "This window isn't allowed to read them.".into()
    } else {
        "The gateway didn't answer. Try again in a moment.".into()
    }
}

/// A refusal in a sentence the person can act on.
pub fn refusal(act: &Act, reason: &str) -> String {
    let reason = reason.to_lowercase();
    let what = match act {
        Act::Answer { .. } => "That answer didn't go through",
        Act::Merge => "The pull request didn't merge",
        Act::MarkDone | Act::Reviewed => "It couldn't be marked done",
        Act::AskAgain => "The approval wasn't asked for again",
        Act::LetGo | Act::Dismiss => "It couldn't be cleared",
    };
    let why =
        if reason.contains("revision") || reason.contains("conflict") || reason.contains("stale") {
            "it changed since you saw it. The row now shows where it stands."
        } else if reason.contains("offline")
            || reason.contains("disconnect")
            || reason.contains("timed out")
        {
            "Pantheon lost the connection. Try again once it's back."
        } else if reason.contains("permission") {
            "this window isn't allowed to do that."
        } else if reason.contains("not found") {
            "it's no longer there."
        } else if reason.contains("busy") {
            "the list was busy. Try again."
        } else {
            "the gateway said no. Open the chat to see why."
        };
    format!("{what}: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Reads sent in ten minutes of a change announced every second while every read fails.
    fn failing_reads(backs_off: bool) -> usize {
        let start = Instant::now();
        let mut backoff = Backoff::default();
        let (mut reads, mut retry) = (0, None);
        for second in 0..600 {
            let now = start + Duration::from_secs(second);
            if let Some(until) = retry.filter(|until| *until <= now) {
                backoff.due(until);
            }
            if !backoff.waiting() {
                reads += 1;
                if backs_off {
                    retry = Some(backoff.failed(now));
                }
            }
        }
        reads
    }

    #[test]
    fn a_failing_read_backs_off_from_the_change_push() {
        assert_eq!(failing_reads(false), 600);
        assert_eq!(failing_reads(true), 43);
        let now = Instant::now();
        let mut backoff = Backoff::default();
        let first = backoff.failed(now);
        backoff.skip();
        let second = backoff.failed(now);
        assert!(
            second > first,
            "asking by hand does not start the waits over"
        );
        assert!(
            !backoff.due(first) && backoff.waiting(),
            "a replaced wait ends nothing"
        );
        assert!(backoff.due(second) && !backoff.waiting());
        backoff.reset();
        assert_eq!(backoff.failed(now), first);
    }

    fn feed(value: serde_json::Value) -> Feed {
        serde_json::from_value::<Feed>(value).unwrap().cleaned()
    }

    fn row(key: &str, state: &str) -> serde_json::Value {
        json!({"key": key, "session_id": key, "title": format!("Title {key}"), "kind": "chat",
               "state": state, "line": "Line", "line_kind": "status", "since": 100.0,
               "dismissible": state == "done"})
    }

    /// The gateway hides a Done row only if the time sent back is not below the one it gave.
    #[test]
    fn a_dismissed_row_sends_back_the_exact_time_it_showed() {
        let shown = "1798000003.4567897";
        let row = DismissRow {
            key: "a".into(),
            since: serde_json::from_str(shown).unwrap(),
        };
        let sent = serde_json::to_string(&row).unwrap();
        assert!(sent.contains(shown), "{sent}");
    }

    fn sample() -> Feed {
        feed(json!({"revision": "r1", "groups": [
            {"key": "done", "label": "Done", "projects": [
                {"key": "done:", "project_id": null, "name": "No project", "rows": [row("d1", "done")]}]},
            {"key": "needs_you", "label": "Needs You", "collapsed": false, "projects": [
                {"key": "needs_you:p1", "project_id": "p1", "name": "Gimme", "rows": [
                    {"key": "a1", "session_id": "a1", "title": "Ship icons", "state": "needs_you",
                     "line": "Wants to run rm -rf build", "line_kind": "ask", "since": 50.0,
                     "ask": {"kind": "approval", "session_id": "a1", "prompt_id": "p", "execution_generation": 3,
                             "choices": [{"id": "once", "label": "Approve"}, {"id": "deny", "label": "Deny"}]}},
                    {"key": "m1", "session_id": "m1", "title": "Export", "state": "needs_you",
                     "line": "PR #41 is ready to merge", "since": 60.0,
                     "card": {"project_id": "p1", "id": "c1", "revision": 4, "status": "pr_open"},
                     "ask": {"kind": "merge", "choices": [], "pr": {"number": 41, "url": "https://x/41",
                       "base": "main", "head_sha": "abc", "mergeable": true, "checks": "passing"}}},
                ]},
                {"key": "needs_you:", "project_id": null, "name": "", "rows": [
                    {"key": "", "title": "no key"},
                    {"key": "q1", "session_id": "q1", "title": "", "state": "needs_you",
                     "ask": {"kind": "clarify", "choices": [{"id": "Friday", "label": "Friday"}],
                             "prompt_id": "q", "execution_generation": 1}}]}]},
            {"key": "running", "label": "In Progress", "projects": [
                {"key": "running:p1", "project_id": "p1", "name": "Gimme", "rows": [row("r1", "running")]}]},
            {"key": "mystery", "projects": []},
        ]}))
    }

    #[test]
    fn an_approval_never_hides_the_command_it_would_run() {
        let row = |line: &str, command: &str| Row {
            line: line.into(),
            ask: Some(Ask {
                kind: AskKind::Approval,
                command: command.into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            row("Recursive delete", "rm -rf build").unseen_command(),
            Some("rm -rf build")
        );
        assert_eq!(
            row("Wants to run rm -rf build", "rm -rf build").unseen_command(),
            None
        );
        assert_eq!(
            row("Wants to write to AGENTS.md", "<write to AGENTS.md>").unseen_command(),
            None
        );
    }

    #[test]
    fn a_timed_out_approval_leads_with_ask_again() {
        let mut missed: Row = serde_json::from_value(json!({
            "key": "t1", "session_id": "t1", "title": "Update the notes", "state": "needs_you",
            "waiting_on": "approval_timeout",
            "ask": {"kind": "answer", "session_id": "t1", "choices": [], "prompt_id": "p9"}}))
        .unwrap();
        assert_eq!(missed.missed(), Some(("t1", "p9")));
        assert_eq!(primary(&missed), Primary::AskAgain);
        assert_eq!(Act::AskAgain.moves_to(), Some(GroupKey::Running));
        let mut stopped = missed.clone();
        stopped.waiting_on = Some(WaitKind::Stopped);
        stopped.ask.as_mut().unwrap().kind = AskKind::Review;
        assert_eq!(primary(&stopped), Primary::Open);
        // Finished work that only wants a reply still opens the chat.
        missed.waiting_on = None;
        assert_eq!(primary(&missed), Primary::Answer);
    }

    #[test]
    fn the_feed_is_cleaned_into_the_panel_order() {
        let read = sample();
        let keys: Vec<&str> = read.groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, ["needs_you", "running", "done"]);
        assert_eq!(read.groups[0].label, "Needs You");
        assert_eq!(read.groups[1].label, "In Progress");
        assert_eq!(
            read.count(GroupKey::NeedsYou),
            3,
            "the row without a key is left out"
        );
        let (_, project, q1) = read.row("q1").unwrap();
        assert_eq!(project, "No project");
        assert_eq!(q1.title, "Untitled chat");
        assert_eq!(ReadAttention::NAME, "home.attention");
        assert_eq!(
            serde_json::to_value(ReadAttention::default()).unwrap(),
            json!({})
        );
        // A malformed group or row never costs the rest.
        let odd = feed(
            json!({"groups": [{"key": "running", "projects": [{"key": "running:", "rows": [
            {"key": "ok"}, {"key": 7}, "junk"]}]}, "junk"]}),
        );
        assert_eq!(odd.count(GroupKey::Running), 1);
        assert!(feed(json!({})).groups.is_empty());
    }

    #[test]
    fn an_approval_leads_with_yes_and_no_and_a_question_keeps_its_order() {
        let ask = |kind: &str, ids: &[&str]| -> Ask {
            let choices: Vec<_> = ids
                .iter()
                .map(|id| json!({"id": id, "label": id}))
                .collect();
            serde_json::from_value(json!({"kind": kind, "choices": choices})).unwrap()
        };
        let ids = |ask: &Ask| -> Vec<String> { arranged(ask).into_iter().map(|c| c.id).collect() };
        let approval = ask("approval", &["once", "session", "always", "deny"]);
        assert_eq!(ids(&approval), ["once", "deny", "session", "always"]);
        let quiet: Vec<bool> = arranged(&approval)
            .iter()
            .map(|choice| reaches_further(&approval, choice))
            .collect();
        assert_eq!(quiet, [false, false, true, true]);
        assert_eq!(ids(&ask("approval", &["deny", "once"])), ["once", "deny"]);
        assert_eq!(ids(&ask("approval", &["deny"])), ["deny"]);
        let question = ask("clarify", &["no", "always", "yes"]);
        assert_eq!(ids(&question), ["no", "always", "yes"]);
        assert!(!reaches_further(&question, &question.choices[1]));
    }

    #[test]
    fn primary_actions_by_ask() {
        let read = sample();
        let (_, _, approval) = read.row("a1").unwrap();
        assert_eq!(
            primary(approval),
            Primary::Choice(Choice {
                id: "once".into(),
                label: "Approve".into()
            })
        );
        let (_, _, merge) = read.row("m1").unwrap();
        assert_eq!(primary(merge), Primary::Merge);
        let mut red = merge.clone();
        red.ask.as_mut().unwrap().pr.as_mut().unwrap().checks = Checks::Failing;
        assert_eq!(
            primary(&red),
            Primary::Open,
            "a red pull request is never the primary action"
        );
        red.review = Some(Review {
            kind: "pr".into(),
            target: "https://x/41".into(),
            label: "PR #41".into(),
        });
        assert_eq!(primary(&red), Primary::Review);
        let (_, _, done) = read.row("d1").unwrap();
        assert_eq!(primary(done), Primary::Dismiss);
        let (_, _, running) = read.row("r1").unwrap();
        assert_eq!(primary(running), Primary::Open);
        let (_, _, question) = read.row("q1").unwrap();
        assert_eq!(
            primary(question),
            Primary::Open,
            "a question's choices stay equal"
        );
        let mut deny_first = approval.clone();
        deny_first.ask.as_mut().unwrap().choices.reverse();
        assert_eq!(
            primary(&deny_first),
            Primary::Choice(Choice {
                id: "once".into(),
                label: "Approve".into()
            })
        );
        assert_eq!(
            read_failure("request failed"),
            "The gateway didn't answer. Try again in a moment."
        );
        let mut free = read.row("q1").unwrap().2.clone();
        free.ask.as_mut().unwrap().free_text = true;
        assert_eq!(primary(&free), Primary::Answer);
        assert!(denies(&Choice {
            id: "deny".into(),
            label: "Deny".into()
        }));
    }

    #[test]
    fn an_action_moves_the_row_at_once_and_rolls_back_when_refused() {
        let read = sample();
        let now = Instant::now();
        let mut overlay = Overlay::default();
        let act = Act::Answer {
            label: "Approved".into(),
            deny: false,
        };
        assert!(overlay.begin("a1", act.clone(), &read.revision, now));
        assert!(
            !overlay.begin("a1", act, &read.revision, now),
            "a second click while out does nothing"
        );
        let groups = shown(&read, &overlay, None);
        let running: Vec<&str> = groups[1]
            .projects
            .iter()
            .flat_map(|p| p.rows.iter().map(|s| s.row.key.as_str()))
            .collect();
        assert_eq!(
            running,
            ["r1", "a1"],
            "it lands at the end of its project, nothing jumps"
        );
        let moved = &groups[1].projects[0].rows[1];
        assert!(moved.pending);
        assert_eq!(moved.row.line, "Approved. Back to work");
        assert_eq!(groups[0].count(), 2);
        // Refused: back where it was, with why.
        overlay.refused("a1", refusal(&Act::Merge, "revision conflict"), now);
        let groups = shown(&read, &overlay, None);
        let back = &groups[0].projects[0].rows[0];
        assert_eq!(back.row.key, "a1");
        assert!(!back.pending);
        assert!(
            back.refused
                .as_deref()
                .unwrap()
                .starts_with("The pull request didn't merge")
        );
        // It can be tried again.
        assert!(overlay.begin("a1", Act::Merge, &read.revision, now));
        // Dismiss: gone at once.
        overlay.begin("d1", Act::Dismiss, &read.revision, now);
        let done: Vec<String> = shown(&read, &overlay, None)[2]
            .projects
            .iter()
            .flat_map(|project| project.rows.iter().map(|shown| shown.row.key.clone()))
            .collect();
        assert_eq!(done, ["a1"], "d1 is gone; the merge moved a1 to Done");
    }

    #[test]
    fn settling_keeps_applied_actions_until_the_feed_moves_on() {
        let read = sample();
        let now = Instant::now();
        let mut overlay = Overlay::default();
        overlay.begin("m1", Act::Merge, "r1", now);
        overlay.applied("m1", now);
        overlay.settle(&read, now);
        assert!(
            overlay.actions.contains_key("m1"),
            "the same revision still shows it pending"
        );
        let mut next = read.clone();
        next.revision = "r2".into();
        overlay.settle(&next, now);
        assert!(!overlay.actions.contains_key("m1"));
        overlay.begin(
            "q1",
            Act::Answer {
                label: "Friday".into(),
                deny: false,
            },
            "r2",
            now,
        );
        overlay.refused("q1", "x".into(), now);
        overlay.settle(&next, now + Duration::from_secs(1));
        assert!(overlay.refusal("q1").is_some());
        overlay.settle(&next, now + REFUSAL_FOR);
        assert!(overlay.refusal("q1").is_none());
        // A fold clicked here holds until the feed agrees.
        overlay.folds.insert("done".into(), true);
        assert!(shown(&next, &overlay, None)[2].collapsed);
        overlay.settle(&next, now);
        assert!(overlay.folds.contains_key("done"));
        next.groups[2].collapsed = true;
        overlay.settle(&next, now);
        assert!(overlay.folds.is_empty());
    }

    #[test]
    fn an_answer_holds_against_a_late_feed_and_is_kept_when_it_fails() {
        let read = sample();
        let now = Instant::now();
        let act = Act::Answer {
            label: "Friday".into(),
            deny: false,
        };
        let given = Given {
            prompt: read
                .row("q1")
                .unwrap()
                .2
                .ask
                .as_ref()
                .unwrap()
                .prompt_id
                .clone()
                .unwrap(),
            choice: Choice {
                id: "fri".into(),
                label: "Friday".into(),
            },
        };
        let mut overlay = Overlay::default();
        assert!(overlay.begin("q1", act.clone(), &read.revision, now));
        overlay.given.insert("q1".into(), given.clone());
        assert_eq!(
            overlay.retry("q1"),
            None,
            "nothing to retry while it is out"
        );
        overlay.applied("q1", now);
        // Read before the answer landed, delivered after it: a newer revision, the same question.
        let mut late = read.clone();
        late.revision = "late".into();
        overlay.settle(&late, now + Duration::from_secs(1));
        assert!(
            overlay.actions.contains_key("q1"),
            "a late feed brought the answered question back"
        );
        // A gateway that keeps asking wins in the end, with the answer still at hand.
        overlay.settle(&late, now + ANSWER_HELD);
        assert!(!overlay.actions.contains_key("q1"));
        assert_eq!(overlay.retry("q1"), Some(&given.choice));

        // Failed: the answer outlives the sentence that says why, and goes out again once.
        assert!(overlay.begin("q1", act.clone(), "late", now));
        assert!(!overlay.begin("q1", act, "late", now));
        overlay.refused("q1", "x".into(), now);
        overlay.settle(&late, now + REFUSAL_FOR);
        assert_eq!(overlay.retry("q1"), Some(&given.choice));
        // The question left, or another took its place: the answer goes with it.
        for group in &mut late.groups {
            for project in &mut group.projects {
                for row in project.rows.iter_mut().filter(|row| row.key == "q1") {
                    row.ask.as_mut().unwrap().prompt_id = Some("next".into());
                }
            }
        }
        overlay.settle(&late, now + REFUSAL_FOR);
        assert_eq!(overlay.retry("q1"), None);
    }

    #[test]
    fn the_ask_card_follows_the_feed_and_never_swaps_the_ask_on_show() {
        let ask = |prompt: &str, refused: Option<&str>| Shown {
            row: Row {
                ask: Some(Ask {
                    prompt_id: Some(prompt.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            group: GroupKey::NeedsYou,
            pending: false,
            refused: refused.map(str::to_owned),
            retry: None,
        };
        let asks = [ask("new", None), ask("mid", None), ask("old", None)];
        assert_eq!(open_ask(&[], Some("old"), false), None);
        assert_eq!(open_ask(&asks, None, false), Some(0), "the feed's first");
        assert_eq!(open_ask(&asks, Some("old"), false), Some(2), "it stays");
        assert_eq!(open_ask(&asks, Some("gone"), false), Some(0));
        let asks = [
            ask("new", None),
            ask("mid", Some("offline")),
            ask("old", None),
        ];
        assert_eq!(
            open_ask(&asks, Some("old"), false),
            Some(1),
            "it comes back"
        );
        assert_eq!(
            open_ask(&asks, Some("old"), true),
            Some(2),
            "words stay put"
        );
    }

    #[test]
    fn order_holds_under_the_pointer_and_the_keyboard_skips_folds() {
        let read = sample();
        let overlay = Overlay::default();
        let groups = shown(&read, &overlay, None);
        let held = order_of(&groups);
        assert_eq!(held["needs_you:p1"], ["a1", "m1"]);
        let mut swapped = read.clone();
        swapped.groups[0].projects[0].rows.reverse();
        swapped.groups[0].projects[0]
            .rows
            .push(serde_json::from_value(row("n1", "needs_you")).unwrap());
        let free = shown(&swapped, &overlay, None);
        assert_eq!(free[0].projects[0].rows[0].row.key, "m1");
        let still = shown(&swapped, &overlay, Some(&held));
        let keys: Vec<&str> = still[0].projects[0]
            .rows
            .iter()
            .map(|s| s.row.key.as_str())
            .collect();
        assert_eq!(keys, ["a1", "m1", "n1"], "held order, the newcomer last");
        // Projects by name, no project last.
        assert_eq!(groups[0].projects[0].name, "Gimme");
        assert_eq!(groups[0].projects[1].project_id, None);
        let rows = keyboard_rows(&groups);
        assert_eq!(rows, ["a1", "m1", "q1", "r1", "d1"]);
        let mut folded = Overlay::default();
        folded.folds.insert("running".into(), true);
        folded.folds.insert("needs_you:p1".into(), true);
        assert_eq!(keyboard_rows(&shown(&read, &folded, None)), ["q1", "d1"]);
        assert_eq!(step(&rows, None, true).as_deref(), Some("a1"));
        assert_eq!(step(&rows, Some("a1"), false).as_deref(), Some("a1"));
        assert_eq!(step(&rows, Some("r1"), true).as_deref(), Some("d1"));
        assert_eq!(step(&rows, Some("d1"), true).as_deref(), Some("d1"));
        assert_eq!(step(&[], None, true), None);
    }

    #[test]
    fn the_list_lines() {
        let read = sample();
        let mut overlay = Overlay::default();
        let groups = shown(&read, &overlay, None);
        let lines = items(&groups);
        assert_eq!(lines[0], Item::Group(GroupKey::NeedsYou));
        assert_eq!(
            lines[1],
            Item::Project {
                group: 0,
                project: 0
            }
        );
        assert_eq!(item_index(&groups, &lines, "m1"), Some(3));
        assert_eq!(lines.len(), 12);
        overlay.folds.insert("needs_you".into(), true);
        overlay.folds.insert("running:p1".into(), true);
        let groups = shown(&read, &overlay, None);
        let lines = items(&groups);
        assert_eq!(
            &lines[..3],
            &[
                Item::Group(GroupKey::NeedsYou),
                Item::Group(GroupKey::Running),
                Item::Project {
                    group: 1,
                    project: 0
                }
            ]
        );
        assert_eq!(item_index(&groups, &lines, "m1"), None);
        // Nothing waits: Needs You is one calm line; empty groups stay away.
        let quiet = feed(json!({"groups": [{"key": "done", "projects": [
            {"key": "done:", "rows": [row("d1", "done")]}]}]}));
        let groups = shown(&quiet, &Overlay::default(), None);
        assert_eq!(
            items(&groups)[..3],
            [
                Item::Group(GroupKey::NeedsYou),
                Item::Calm,
                Item::Group(GroupKey::Done)
            ]
        );
    }

    #[test]
    fn live_lines_are_throttled() {
        let mut lines = LiveLines::default();
        let now = Instant::now();
        assert!(
            lines.push("s".into(), "Editing workspace.rs".into()),
            "the first schedules a paint"
        );
        assert!(
            !lines.push("s".into(), "Running tests".into()),
            "the rest ride the same paint"
        );
        assert_eq!(lines.wait(now), Duration::ZERO);
        assert!(lines.flush(now));
        assert_eq!(lines.line("s"), Some("Running tests"));
        assert!(lines.push("t".into(), "Thinking".into()));
        assert!(lines.wait(now + Duration::from_millis(100)) > Duration::ZERO);
        assert!(
            !lines.push("s".into(), "Running tests".into()),
            "unchanged lines are no news"
        );
        assert!(lines.flush(now + LINE_EVERY));
        assert!(!lines.flush(now + LINE_EVERY * 2), "nothing new");
        lines.clear();
        assert_eq!(lines.line("s"), None);
    }

    #[test]
    fn words() {
        assert_eq!(elapsed(1000., 1030.), "now");
        assert_eq!(elapsed(1000., 1000. + 4. * 60.), "4m");
        assert_eq!(elapsed(0., 2000.), "");
        assert_eq!(elapsed(0., 3600. * 2. + 0.5), "");
        assert_eq!(elapsed(1., 1. + 3600. * 2.), "2h");
        assert_eq!(elapsed(1., 1. + 3600. + 720.), "1h 12m");
        assert_eq!(elapsed(1., 1. + 86400. * 2.), "2d");
        assert_eq!(
            refusal(
                &Act::Answer {
                    label: "Approve".into(),
                    deny: false
                },
                "Revision conflict"
            ),
            "That answer didn't go through: it changed since you saw it. The row now shows where it stands."
        );
        assert!(refusal(&Act::Dismiss, "offline").contains("lost the connection"));
        assert_eq!(Checks::Failing.label(), "Checks failing");
        let answer = Answer {
            session_id: "s".into(),
            execution_generation: 2,
            prompt_id: "p".into(),
            kind: "approval",
            choice: Some("once".into()),
            answer: None,
        };
        assert_eq!(
            serde_json::to_value(&answer).unwrap(),
            json!({"session_id": "s", "execution_generation": 2, "prompt_id": "p", "kind": "approval", "choice": "once"})
        );
    }

    #[test]
    fn the_sidebar_files_a_chat_where_oracles_list_has_it() {
        use GroupKey::*;
        // The feed knows more than the row: a board card waits with no turn open.
        assert_eq!(chat_group(Some(NeedsYou), false, false), NeedsYou);
        assert_eq!(chat_group(Some(Running), false, false), Running);
        // A finished chat that starts again moves before the feed is read.
        assert_eq!(chat_group(Some(Done), false, true), Running);
        assert_eq!(chat_group(Some(Done), true, true), NeedsYou);
        // Not in the feed: its own state, and everything quiet is done.
        assert_eq!(chat_group(None, true, true), NeedsYou);
        assert_eq!(chat_group(None, false, true), Running);
        assert_eq!(chat_group(None, false, false), Done);
    }
}
