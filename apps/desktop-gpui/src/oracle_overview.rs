//! Oracle as orchestrator (`home-overview-v1`): the pure pieces of the Oracle overview. The
//! Oracle conversation gets the project view's pane; in it, `home.overview` reads as what needs
//! the person across every project and Oracle's own threads, what is working, and every project
//! with its counts. This module owns the wire shapes, their order, the three sections, the
//! project notes Oracle posts in its conversation, and the Oracle label on a message it sent a
//! Project Manager. Drawing lives in `oracle_overview_ui.rs`, state in `oracle_overview_state.rs`.
use crate::approvals::WaitKind;
use crate::oracle_attention::lenient;
use crate::project_manager::{ACTIVITY_MAX, DETAIL_MAX, clip};
use crate::transcript::{TaskNotice, TaskState};
use crate::wire::{Message, Method};
use serde::{Deserialize, Serialize};

/// The gateway advertises this when Oracle can answer `home.overview`.
pub const CAPABILITY: &str = "home-overview-v1";

/// Wire caps (contract item 2): at most 50 projects, three needs each.
pub const PROJECTS_MAX: usize = 50;
pub const NEEDS_MAX: usize = 3;
/// A card title in the pane: two lines at most, as on the board.
pub const TITLE_MAX: usize = 120;
/// A project note's line (contract item 4).
pub const NOTE_MAX: usize = 280;

/// `home.overview`: no parameters.
#[derive(Debug, Serialize)]
pub struct ReadOverview {}

impl Method for ReadOverview {
    const NAME: &'static str = "home.overview";
    type Reply = Overview;
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Overview {
    #[serde(default, deserialize_with = "lenient")]
    pub projects: Vec<Project>,
    /// Oracle's own active assignments outside projects.
    #[serde(default, deserialize_with = "lenient")]
    pub threads: Vec<Thread>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub manager_session: Option<String>,
    #[serde(default)]
    pub counts: Counts,
    #[serde(default, deserialize_with = "lenient")]
    pub needs: Vec<Need>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Counts {
    #[serde(default)]
    pub needs_you: u32,
    #[serde(default)]
    pub running: u32,
    #[serde(default)]
    pub pr_open: u32,
    #[serde(default)]
    pub todo: u32,
}

/// A thread on a project's board that waits on the person.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Need {
    #[serde(default)]
    pub card: String,
    #[serde(default)]
    pub session: Option<String>,
    pub title: String,
    /// The agent who owns the thread; `title` never contains it.
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub waiting_on: Option<WaitKind>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Started,
    /// It asked the person something.
    Blocked,
    /// It stopped making progress.
    Stalled,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Thread {
    pub session: String,
    pub title: String,
    #[serde(default)]
    pub phase: Phase,
    #[serde(default)]
    pub activity: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub waiting_on: Option<WaitKind>,
}

impl Thread {
    pub fn needs_you(&self) -> bool {
        matches!(self.phase, Phase::Blocked | Phase::Stalled)
    }
}

fn clean_opt(text: Option<String>, max: usize) -> Option<String> {
    text.map(|text| clip(&text, max))
        .filter(|text| !text.is_empty())
}

impl Overview {
    /// The answer as the pane shows it: within the wire caps, strings clipped as on board
    /// cards, entries without an identity left out, and projects in the pane's order.
    pub fn cleaned(mut self) -> Self {
        self.projects
            .retain(|project| !project.id.trim().is_empty());
        self.projects.truncate(PROJECTS_MAX);
        for project in &mut self.projects {
            project.name = clip(&project.name, TITLE_MAX);
            if project.name.is_empty() {
                project.name = "Untitled project".into();
            }
            project.manager_session = project
                .manager_session
                .take()
                .filter(|sid| !sid.trim().is_empty());
            project.needs.retain(|need| !need.title.trim().is_empty());
            project.needs.truncate(NEEDS_MAX);
            for need in &mut project.needs {
                need.title = clip(&need.title, TITLE_MAX);
                need.detail = clip(&need.detail, DETAIL_MAX);
                need.session = need.session.take().filter(|sid| !sid.trim().is_empty());
            }
            // A count never says less than the needs it lists.
            project.counts.needs_you = project.counts.needs_you.max(project.needs.len() as u32);
        }
        order_projects(&mut self.projects);
        self.threads
            .retain(|thread| !thread.session.trim().is_empty() && !thread.title.trim().is_empty());
        for thread in &mut self.threads {
            thread.title = clip(&thread.title, TITLE_MAX);
            thread.activity = clean_opt(thread.activity.take(), ACTIVITY_MAX);
            thread.detail = clean_opt(thread.detail.take(), DETAIL_MAX);
        }
        self
    }

    /// Everything waiting on the person: each project's needs and Oracle's own threads that
    /// asked something or stopped. The hidden pane's toggle carries a dot while this is not zero.
    pub fn attention(&self) -> usize {
        self.projects
            .iter()
            .map(|project| project.counts.needs_you as usize)
            .sum::<usize>()
            + self
                .threads
                .iter()
                .filter(|thread| thread.needs_you())
                .count()
    }

    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }
}

/// What needs the person first, then what is running, then the gateway's order (most recent
/// activity). Stable, so the gateway's order holds within each group.
pub fn order_projects(projects: &mut [Project]) {
    projects.sort_by_key(|project| {
        if project.counts.needs_you > 0 {
            0
        } else if project.counts.running > 0 {
            1
        } else {
            2
        }
    });
}

// --- the sections ---------------------------------------------------------------------------

/// Where a card in Needs You comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Project {
        id: String,
        name: String,
    },
    /// One of Oracle's own threads, outside any project.
    Oracle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedCard {
    /// Stable for the probe and for keyed elements: `project/card` or `oracle/session`.
    pub key: String,
    pub origin: Origin,
    pub session: Option<String>,
    pub card: Option<String>,
    pub title: String,
    pub agent: Option<String>,
    /// What is needed, in one or two lines.
    pub detail: String,
    /// It stopped rather than asked.
    pub stalled: bool,
    pub waiting_on: Option<WaitKind>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeedItem {
    Card(NeedCard),
    /// A project with more waiting than the overview lists: opens the project.
    More {
        project: String,
        name: String,
        count: u32,
    },
}

/// Needs You: each project's needs in the pane's project order (a project waiting on more than
/// it lists ends with a "more" row), then Oracle's own threads that asked, then those that
/// stopped.
pub fn needs_you(overview: &Overview) -> Vec<NeedItem> {
    let mut items = Vec::new();
    for project in &overview.projects {
        for need in &project.needs {
            items.push(NeedItem::Card(NeedCard {
                key: format!("{}/{}", project.id, need.card),
                origin: Origin::Project {
                    id: project.id.clone(),
                    name: project.name.clone(),
                },
                session: need.session.clone(),
                card: Some(need.card.clone()).filter(|card| !card.is_empty()),
                title: need.title.clone(),
                agent: need.agent_name.clone(),
                detail: if need.detail.is_empty() {
                    "Waiting for you".into()
                } else {
                    need.detail.clone()
                },
                stalled: false,
                waiting_on: need.waiting_on,
            }));
        }
        let more = project
            .counts
            .needs_you
            .saturating_sub(project.needs.len() as u32);
        if more > 0 {
            items.push(NeedItem::More {
                project: project.id.clone(),
                name: project.name.clone(),
                count: more,
            });
        }
    }
    for phase in [Phase::Blocked, Phase::Stalled] {
        for thread in overview
            .threads
            .iter()
            .filter(|thread| thread.phase == phase)
        {
            let stalled = phase == Phase::Stalled;
            items.push(NeedItem::Card(NeedCard {
                key: format!("oracle/{}", thread.session),
                origin: Origin::Oracle,
                session: Some(thread.session.clone()),
                card: None,
                title: thread.title.clone(),
                agent: None,
                detail: thread.detail.clone().unwrap_or_else(|| {
                    if stalled {
                        "Stopped making progress".into()
                    } else {
                        "Waiting for your answer".into()
                    }
                }),
                stalled,
                waiting_on: thread.waiting_on,
            }));
        }
    }
    items
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkItem {
    /// One of Oracle's own threads at work, with its latest step.
    Thread {
        session: String,
        title: String,
        step: String,
    },
    /// A project with threads running: one compact row.
    Project {
        id: String,
        name: String,
        counts: Counts,
    },
}

/// Working: Oracle's own threads in progress (what Oracle itself is driving), then every
/// project with threads running, in the pane's project order.
pub fn working(overview: &Overview) -> Vec<WorkItem> {
    overview
        .threads
        .iter()
        .filter(|thread| thread.phase == Phase::Started)
        .map(|thread| WorkItem::Thread {
            session: thread.session.clone(),
            title: thread.title.clone(),
            step: thread
                .activity
                .clone()
                .unwrap_or_else(|| "Getting started".into()),
        })
        .chain(
            overview
                .projects
                .iter()
                .filter(|project| project.counts.running > 0)
                .map(|project| WorkItem::Project {
                    id: project.id.clone(),
                    name: project.name.clone(),
                    counts: project.counts,
                }),
        )
        .collect()
}

/// A count chip on a project row, in the board's lane order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    NeedsYou,
    Running,
    PrOpen,
    Todo,
}

impl Chip {
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs you",
            Self::Running => "running",
            Self::PrOpen => "PR open",
            Self::Todo => "to do",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs_you",
            Self::Running => "running",
            Self::PrOpen => "pr_open",
            Self::Todo => "todo",
        }
    }
}

impl Counts {
    /// The chips a row shows: only the counts that are not zero, what needs the person first.
    pub fn chips(&self) -> Vec<(Chip, u32)> {
        [
            (Chip::NeedsYou, self.needs_you),
            (Chip::Running, self.running),
            (Chip::PrOpen, self.pr_open),
            (Chip::Todo, self.todo),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .collect()
    }
}

/// A labelled chip's frame around its text: its side padding and the gap to the next chip. A
/// labelled chip has no dot; its words and tone say what it counts.
const CHIP_FRAME: f32 = 14. + 8.;

/// Whether every chip on a row fits with its label ("2 running") in `room` pixels, text
/// `char_width` wide per character. A row that cannot fit them all shows the counts alone, so
/// the chips never push the project's name out.
pub fn chips_labelled(chips: &[(Chip, u32)], room: f32, char_width: f32) -> bool {
    let needed: f32 = chips
        .iter()
        .map(|(chip, count)| {
            let chars = count.to_string().len() + 1 + chip.label().len();
            CHIP_FRAME + chars as f32 * char_width
        })
        .sum();
    needed <= room
}

// --- the conversations ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    /// The Project Manager answered something Oracle asked.
    Reply,
    NeedsYou,
    Finished,
}

/// A note in Oracle's conversation about a project (contract item 4): an assistant row with
/// `display_metadata.home_project`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectNote {
    pub project: String,
    pub name: String,
    pub manager_session: Option<String>,
    pub kind: NoteKind,
    pub line: String,
    /// The thread the note is about; none when it is about the project itself.
    pub session: Option<String>,
    pub title: Option<String>,
}

impl ProjectNote {
    /// The note's line without the thread's name, which its link already shows.
    pub fn detail(&self) -> &str {
        self.title
            .as_deref()
            .and_then(|title| {
                // The gateway leads with at most 80 characters of the name.
                let end = title
                    .char_indices()
                    .nth(80)
                    .map_or(title.len(), |(at, _)| at);
                self.line.strip_prefix(&title[..end])?.strip_prefix(": ")
            })
            .unwrap_or(&self.line)
    }

    /// What the note says in Oracle's chat. Oracle writes its own message about replies and
    /// questions; finished work has only this one.
    pub fn words(&self) -> Option<String> {
        (self.kind == NoteKind::Finished).then(|| self.linked())
    }

    /// The note's line, led by a link to its thread or by its project's name.
    pub fn linked(&self) -> String {
        match &self.session {
            Some(session) => format!("{}{session}: {}", crate::session_ref::PREFIX, self.detail()),
            None => format!("{}: {}", self.name, self.line),
        }
    }

    pub fn from_message(message: &Message) -> Option<Self> {
        if message.role != "assistant" {
            return None;
        }
        let meta = &message.display_metadata["home_project"];
        let project = meta["project"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())?
            .to_owned();
        let kind = match meta["kind"].as_str() {
            Some("needs_you") => NoteKind::NeedsYou,
            Some("finished") => NoteKind::Finished,
            _ => NoteKind::Reply,
        };
        let line = meta["line"]
            .as_str()
            .map(|line| clip(line, NOTE_MAX))
            .filter(|line| !line.is_empty())
            .or_else(|| {
                // A note without its line still says something: the row's own words.
                let text = message.text();
                Some(clip(&text, NOTE_MAX)).filter(|line| !line.is_empty())
            })?;
        let name = meta["name"]
            .as_str()
            .map(|name| clip(name, TITLE_MAX))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Project".into());
        let text = |key: &str| {
            meta[key]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            project,
            name,
            manager_session: text("manager_session"),
            kind,
            line,
            session: text("session"),
            title: text("title"),
        })
    }
}

/// How a row reads in Oracle's chat, which holds only the person's messages and Oracle's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeRow {
    /// A message, as it is.
    Message,
    /// A notice nobody else words: one plain line with its session link.
    Words(String),
    /// Said elsewhere: Oracle's own message, or its attention list.
    Quiet,
}

pub fn home_row(message: &Message) -> HomeRow {
    let words = if let Some(task) = TaskNotice::from_message(message) {
        // Oracle writes about finished work itself; a question has only its notice.
        (task.state == TaskState::Blocked).then(|| {
            let text = message.text();
            let body = text.split_once(" — ").map_or(&*text, |(_, body)| body);
            format!("{}{}: {body}", crate::session_ref::PREFIX, task.session)
        })
    } else if let Some(note) = ProjectNote::from_message(message) {
        note.words()
    } else {
        return HomeRow::Message;
    };
    words.map_or(HomeRow::Quiet, HomeRow::Words)
}

/// How the gateway records a message Oracle sent a Project Manager on the person's behalf.
pub const HANDOFF_KIND: &str = "oracle_handoff";
/// The words the gateway puts before it (what the Project Manager reads) are
/// `From <main agent>, on the user's behalf:`.
const HANDOFF_PREFACE_END: &str = ", on the user's behalf:";
/// Who the preface named before it carried the main agent's own name.
const HANDOFF_FORMER_NAME: &str = "Oracle";

/// The name in a handoff's preface and the words after it.
fn handoff_preface(text: &str) -> Option<(&str, &str)> {
    text.strip_prefix("From ")?
        .split_once(HANDOFF_PREFACE_END)
        .filter(|(name, _)| !name.is_empty() && !name.contains('\n'))
}

/// A message Oracle sent a Project Manager: what the bubble shows (its words without the
/// gateway's preface), or `None` for anything else.
pub fn oracle_handoff(message: &Message) -> Option<String> {
    if message.role != "user" {
        return None;
    }
    let text = message.text();
    let trimmed = text.trim_start();
    let preface = handoff_preface(trimmed);
    // Unmarked, only the former name's preface counts: a person can type the rest.
    if message.display_kind.as_deref() != Some(HANDOFF_KIND)
        && preface.is_none_or(|(name, _)| name != HANDOFF_FORMER_NAME)
    {
        return None;
    }
    Some(
        preface
            .map_or(trimmed, |(_, words)| words)
            .trim()
            .to_owned(),
    )
}

// --- reading it -----------------------------------------------------------------------------

/// One read at a time: a change announced while a read is out is read again when it lands,
/// never twice in parallel (the gateway already coalesces its announcements to one a second).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refresh {
    in_flight: bool,
    again: bool,
}

impl Refresh {
    /// True: send the read now.
    pub fn request(&mut self) -> bool {
        if self.in_flight {
            self.again = true;
            return false;
        }
        self.in_flight = true;
        true
    }

    /// The read answered. True: something changed meanwhile, so read again.
    pub fn finished(&mut self) -> bool {
        self.in_flight = false;
        std::mem::take(&mut self.again)
    }

    pub fn in_flight(&self) -> bool {
        self.in_flight
    }

    /// The connection dropped: nothing out will answer.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn overview(value: serde_json::Value) -> Overview {
        serde_json::from_value::<Overview>(value).unwrap().cleaned()
    }

    fn message(value: serde_json::Value) -> Message {
        serde_json::from_value(value).unwrap()
    }

    fn sample() -> Overview {
        overview(json!({
            "projects": [
                {"id": "p_quiet", "name": "Quiet", "manager_session": null, "counts": {}, "needs": []},
                {"id": "p_busy", "name": "Busy", "manager_session": "pm-busy",
                 "counts": {"needs_you": 0, "running": 2, "pr_open": 1, "todo": 3}, "needs": []},
                {"id": "p_gimme", "name": "Gimme", "manager_session": "pm-gimme",
                 "counts": {"needs_you": 4, "running": 1, "pr_open": 0, "todo": 0},
                 "needs": [
                    {"card": "c1", "session": "s1", "title": "Choose the icon set",
                     "detail": "Outline or Filled?"},
                    {"card": "c2", "session": null, "title": "Review the copy", "detail": ""},
                 ]},
            ],
            "threads": [
                {"session": "t-run", "title": "Draft the newsletter", "phase": "started",
                 "activity": "web search · release notes"},
                {"session": "t-stall", "title": "Sync the calendar", "phase": "stalled"},
                {"session": "t-ask", "title": "Book the venue", "phase": "blocked",
                 "detail": "Friday or Saturday?"},
                {"session": "t-new", "title": "Tidy the inbox", "phase": "started"},
            ],
        }))
    }

    #[test]
    fn projects_that_need_the_person_come_first() {
        let sample = sample();
        let order: Vec<&str> = sample.projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(order, ["p_gimme", "p_busy", "p_quiet"]);
        // Stable: the gateway's order (recent activity) holds within a group.
        let mut projects: Vec<Project> = ["a", "b", "c"]
            .iter()
            .map(|id| Project {
                id: (*id).into(),
                counts: Counts {
                    running: 1,
                    ..Counts::default()
                },
                ..Project::default()
            })
            .collect();
        order_projects(&mut projects);
        assert_eq!(
            projects.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn counts_and_attention() {
        let read = sample();
        // Four waiting in Gimme (two listed) plus Oracle's thread that asked and the one that stopped.
        assert_eq!(read.attention(), 6);
        let busy = read.project("p_busy").unwrap();
        assert_eq!(
            busy.counts.chips(),
            vec![(Chip::Running, 2), (Chip::PrOpen, 1), (Chip::Todo, 3)]
        );
        assert!(read.project("p_quiet").unwrap().counts.chips().is_empty());
        // A count never says less than the needs it lists.
        let short = overview(
            json!({"projects": [{"id": "p", "name": "P", "counts": {"needs_you": 0},
            "needs": [{"card": "c", "title": "Answer me"}]}]}),
        );
        assert_eq!(short.projects[0].counts.needs_you, 1);
        assert_eq!(Chip::PrOpen.label(), "PR open");
    }

    #[test]
    fn chips_carry_their_labels_only_when_all_fit() {
        let busy = sample().project("p_busy").unwrap().counts.chips();
        // "2 running", "1 PR open", "3 to do" at 7px a character: 9 + 9 + 7 characters.
        let needed = 3. * CHIP_FRAME + 25. * 7.;
        assert!(chips_labelled(&busy, needed, 7.));
        assert!(!chips_labelled(&busy, needed - 1., 7.));
        assert!(
            chips_labelled(&[], 0., 7.),
            "a quiet row has nothing to label"
        );
        // "120 to do": a wider count needs more room.
        let many = [(Chip::Todo, 120)];
        assert!(chips_labelled(&many, CHIP_FRAME + 9. * 7., 7.));
        assert!(!chips_labelled(&many, CHIP_FRAME + 9. * 7. - 1., 7.));
    }

    #[test]
    fn needs_you_lists_every_wait() {
        let items = needs_you(&sample());
        let keys: Vec<String> = items
            .iter()
            .map(|item| match item {
                NeedItem::Card(card) => card.key.clone(),
                NeedItem::More { project, count, .. } => format!("more:{project}:{count}"),
            })
            .collect();
        assert_eq!(
            keys,
            [
                "p_gimme/c1",
                "p_gimme/c2",
                "more:p_gimme:2",
                "oracle/t-ask",
                "oracle/t-stall"
            ]
        );
        let NeedItem::Card(icons) = &items[0] else {
            panic!("a card")
        };
        assert_eq!(
            icons.origin,
            Origin::Project {
                id: "p_gimme".into(),
                name: "Gimme".into()
            }
        );
        assert_eq!(icons.detail, "Outline or Filled?");
        let NeedItem::Card(copy) = &items[1] else {
            panic!("a card")
        };
        assert_eq!(copy.detail, "Waiting for you");
        assert_eq!(copy.session, None);
        let NeedItem::Card(stall) = &items[4] else {
            panic!("a card")
        };
        assert!(stall.stalled);
        assert_eq!(stall.detail, "Stopped making progress");
        assert_eq!(stall.origin, Origin::Oracle);
    }

    #[test]
    fn working_shows_oracles_threads_then_running_projects() {
        let items = working(&sample());
        assert_eq!(
            items,
            vec![
                WorkItem::Thread {
                    session: "t-run".into(),
                    title: "Draft the newsletter".into(),
                    step: "web search · release notes".into()
                },
                WorkItem::Thread {
                    session: "t-new".into(),
                    title: "Tidy the inbox".into(),
                    step: "Getting started".into()
                },
                WorkItem::Project {
                    id: "p_gimme".into(),
                    name: "Gimme".into(),
                    counts: Counts {
                        needs_you: 4,
                        running: 1,
                        pr_open: 0,
                        todo: 0
                    }
                },
                WorkItem::Project {
                    id: "p_busy".into(),
                    name: "Busy".into(),
                    counts: Counts {
                        needs_you: 0,
                        running: 2,
                        pr_open: 1,
                        todo: 3
                    }
                },
            ]
        );
    }

    #[test]
    fn the_answer_is_cleaned_to_the_caps() {
        let long = "x".repeat(400);
        let many: Vec<serde_json::Value> = (0..60)
            .map(|i| json!({"id": format!("p{i}"), "name": format!("P{i}")}))
            .collect();
        let cleaned = overview(json!({
            "projects": many,
            "threads": [
                {"session": "t", "title": long, "phase": "started", "activity": long, "detail": "  "},
                {"session": "", "title": "no session"},
                {"title": "malformed: no session at all"},
                {"session": "u", "title": "Unknown phase", "phase": "paused"},
            ],
        }));
        assert_eq!(cleaned.projects.len(), PROJECTS_MAX);
        assert_eq!(cleaned.threads.len(), 2, "malformed threads are left out");
        assert_eq!(cleaned.threads[0].title.chars().count(), TITLE_MAX);
        assert_eq!(
            cleaned.threads[0]
                .activity
                .as_ref()
                .unwrap()
                .chars()
                .count(),
            ACTIVITY_MAX
        );
        assert_eq!(cleaned.threads[0].detail, None);
        assert_eq!(cleaned.threads[1].phase, Phase::Unknown);
        let needs = overview(json!({"projects": [{"id": "p", "name": "", "needs": [
            {"card": "a", "title": "1"}, {"card": "b", "title": "2"},
            {"card": "c", "title": "3"}, {"card": "d", "title": "4"}]}]}));
        assert_eq!(needs.projects[0].needs.len(), NEEDS_MAX);
        assert_eq!(needs.projects[0].name, "Untitled project");
        let empty = overview(json!({}));
        assert!(empty.projects.is_empty() && empty.threads.is_empty());
        assert_eq!(ReadOverview::NAME, "home.overview");
        assert_eq!(serde_json::to_value(ReadOverview {}).unwrap(), json!({}));
    }

    #[test]
    fn oracles_chat_holds_messages_not_cards() {
        let note = |kind: &str, session: Option<&str>| {
            home_row(&message(
                json!({"role": "assistant", "text": "x", "display_metadata": {"home_project": {
                "project": "p", "name": "Gimme", "manager_session": "pm", "kind": kind,
                "session": session, "title": "Fix login", "line": "Fix login: PR opened."}}}),
            ))
        };
        // Oracle's own message covers a reply and a question.
        assert_eq!(note("reply", Some("a")), HomeRow::Quiet);
        assert_eq!(note("needs_you", Some("a")), HomeRow::Quiet);
        assert_eq!(
            note("finished", Some("a")),
            HomeRow::Words("@session:a: PR opened.".into())
        );
        assert_eq!(
            note("finished", None),
            HomeRow::Words("Gimme: Fix login: PR opened.".into())
        );
        let task = |phase: &str, body: &str| {
            home_row(&message(
                json!({"role": "assistant", "text": format!("Pack it — {body}"),
                "display_metadata": {"home_task": {"session": "t", "title": "Pack it", "phase": phase}}}),
            ))
        };
        assert_eq!(task("finished", "Task completed. Done."), HomeRow::Quiet);
        assert_eq!(
            task("blocked", "The task needs your input."),
            HomeRow::Words("@session:t: The task needs your input.".into())
        );
        let said = message(json!({"role": "assistant", "text": "Gotcha, sent this to Gimme."}));
        assert_eq!(home_row(&said), HomeRow::Message);
    }

    #[test]
    fn project_notes_parse_from_their_row() {
        let note = ProjectNote::from_message(&message(json!({
            "role": "assistant", "text": "Gimme: the icon set needs your choice.",
            "display_metadata": {"home_project": {"project": "p_gimme", "name": "Gimme",
                "manager_session": "pm-gimme", "kind": "needs_you",
                "line": "The icon set needs your choice: Outline or Filled."}}})))
        .unwrap();
        assert_eq!(
            note,
            ProjectNote {
                project: "p_gimme".into(),
                name: "Gimme".into(),
                manager_session: Some("pm-gimme".into()),
                kind: NoteKind::NeedsYou,
                line: "The icon set needs your choice: Outline or Filled.".into(),
                session: None,
                title: None,
            }
        );
        let finished = ProjectNote::from_message(&message(json!({
            "role": "assistant", "text": "Release notes are done.",
            "display_metadata": {"home_project": {"project": "p", "kind": "finished",
                "line": "y".repeat(400)}}})))
        .unwrap();
        assert_eq!(finished.kind, NoteKind::Finished);
        assert_eq!(finished.name, "Project");
        assert_eq!(finished.line.chars().count(), NOTE_MAX);
        // Without its line, the row's own words; an unknown kind reads as a reply.
        let reply = ProjectNote::from_message(&message(json!({
            "role": "assistant", "text": "The PM says the cache work lands today.",
            "display_metadata": {"home_project": {"project": "p", "kind": "mystery"}}})))
        .unwrap();
        assert_eq!(reply.kind, NoteKind::Reply);
        assert_eq!(reply.line, "The PM says the cache work lands today.");
        // Not a note: no project, or not the assistant's.
        for value in [
            json!({"role": "assistant", "text": "Hello"}),
            json!({"role": "assistant", "text": "x", "display_metadata": {"home_project": {"name": "P"}}}),
            json!({"role": "user", "text": "x", "display_metadata": {"home_project": {"project": "p"}}}),
        ] {
            assert_eq!(ProjectNote::from_message(&message(value)), None);
        }
    }

    #[test]
    fn oracle_handoffs_lose_their_preface() {
        let marked = message(json!({"role": "user", "display_kind": "oracle_handoff",
            "text": "From Oracle, on the user's behalf:\n\nShip the icon set as Outline."}));
        assert_eq!(
            oracle_handoff(&marked).as_deref(),
            Some("Ship the icon set as Outline.")
        );
        let named = message(json!({"role": "user", "display_kind": "oracle_handoff",
            "text": "From Juniper, on the user's behalf:\n\nShip the icon set as Outline."}));
        assert_eq!(
            oracle_handoff(&named).as_deref(),
            Some("Ship the icon set as Outline.")
        );
        // An older gateway: the preface alone marks it.
        let prefixed = message(json!({"role": "user",
            "text": "From Oracle, on the user's behalf:\n\nPrioritise the login fix."}));
        assert_eq!(
            oracle_handoff(&prefixed).as_deref(),
            Some("Prioritise the login fix.")
        );
        let marked_only = message(json!({"role": "user", "display_kind": "oracle_handoff",
            "text": "Prioritise the login fix."}));
        assert_eq!(
            oracle_handoff(&marked_only).as_deref(),
            Some("Prioritise the login fix.")
        );
        for value in [
            json!({"role": "user", "text": "Ship it."}),
            json!({"role": "user", "text": "From Sam, on the user's behalf: hello"}),
            json!({"role": "assistant", "text": "From Oracle, on the user's behalf: no"}),
        ] {
            assert_eq!(oracle_handoff(&message(value)), None);
        }
    }

    #[test]
    fn reads_are_coalesced() {
        let mut refresh = Refresh::default();
        assert!(refresh.request(), "the first read goes out");
        assert!(!refresh.request(), "a change while it is out waits");
        assert!(!refresh.request());
        assert!(refresh.in_flight());
        assert!(refresh.finished(), "it lands: read once more");
        assert!(refresh.request());
        assert!(!refresh.finished(), "nothing changed meanwhile");
        assert!(refresh.request());
        refresh.reset();
        assert!(!refresh.in_flight());
        assert!(
            refresh.request(),
            "after a reconnect the next read goes out"
        );
    }
}
