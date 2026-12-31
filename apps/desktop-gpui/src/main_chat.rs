//! The main agent's chat holds the person, the agent's replies to them, and what they must answer.
//!
//! Rows are hidden when they are read, never rewritten or deleted. A machine row is known by its
//! `display_kind`. The gateway's own notices about agents' messages also take their turn with them,
//! because the agent answers those to no one here; an owner that tags them sends them to Conclave.
use crate::{
    oracle_overview::{HomeRow, NoteKind, ProjectNote, home_row},
    transcript::{HomeTask, TaskNotice, TaskState, quiet_home},
    wire::{Event, Message},
};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

/// How the gateway opens a notice about held or undelivered agent messages (`gateway/conclave.py`).
/// Rows stored before it tagged them have no other mark.
const AGENT_NOTICE: &str = "[Agent messages. This is from the gateway, not the user.";

/// A report written for the person: a task's or a project's line.
fn is_report(message: &Message) -> bool {
    TaskNotice::from_message(message).is_some() || ProjectNote::from_message(message).is_some()
}

/// A report that something started, moved on or finished: it asks nothing and nothing failed. Read
/// from the fields alone, so an old task row that finished without an `outcome` is not one.
fn is_progress(message: &Message) -> bool {
    if let Some(task) = TaskNotice::from_message(message) {
        let outcome = message.display_metadata["home_task"]["outcome"].as_str();
        return task.question.is_none()
            && (task.state == TaskState::Started || outcome == Some("completed"));
    }
    ProjectNote::from_message(message).is_some_and(|note| note.kind == NoteKind::Finished)
}

/// How a row of the main chat reads. A question or a failure is told by its notice alone, so it
/// shows; what a Project Manager answered, the main agent tells in its own message.
pub fn row(message: &Message) -> HomeRow {
    if is_progress(message) {
        return HomeRow::Quiet;
    }
    if let Some(task) = TaskNotice::from_message(message) {
        let words = match (task.question, task.state) {
            (Some(question), _) => question,
            (None, TaskState::Blocked) => return home_row(message),
            (None, state) => {
                let why = task.recap.or_else(|| state.fallback().map(str::to_owned));
                why.map_or(state.status().to_owned(), |why| {
                    format!("{}: {why}", state.status())
                })
            }
        };
        return HomeRow::Words(format!(
            "{}{}: {words}",
            crate::session_ref::PREFIX,
            task.session
        ));
    }
    let Some(note) = ProjectNote::from_message(message) else {
        return HomeRow::Message;
    };
    if message.display_metadata["home_project"]["kind"] == "reply" {
        return HomeRow::Quiet;
    }
    HomeRow::Words(note.linked())
}

/// A machine row that asks nothing of the person. A failed or declined turn is theirs to see.
pub fn is_notice(message: &Message) -> bool {
    matches!(
        message.display_kind.as_deref(),
        Some(
            "internal_notification"
                | "process_complete"
                | "async_delegation_complete"
                | "model_switch"
                | "personality_switch"
                | "auto_continue"
                | "plugin_card"
        )
    ) && !is_report(message)
}

/// Whether the turn `message` opens answers agent traffic; `None` when it opens no turn.
fn opens(message: &Message) -> Option<bool> {
    if message.role != "user" {
        return None;
    }
    let mark = |key: &str| !message.display_metadata[key].is_null();
    match message.display_kind.as_deref() {
        // Scaffolding inside a turn (a liveness check).
        Some("hidden") if !mark("submission_id") && !mark("home_completion") => None,
        Some("internal_notification") => {
            Some(message.text().trim_start().starts_with(AGENT_NOTICE))
        }
        _ => Some(false),
    }
}

/// Written for the person even inside a turn that answers agent traffic.
fn for_the_person(message: &Message) -> bool {
    message.display_metadata["audience"].as_str() == Some("main") || is_report(message)
}

/// True for a turn the gateway started without saying what for. Every prompt a person sent is echoed
/// in its `message.start`, so this one is a machine's: its stored rows tell whether it shows.
pub fn unannounced(event: &Event) -> bool {
    ["user_message", "submission_id", "display_kind", "audience"]
        .iter()
        .all(|key| event.payload[*key].is_null())
}

/// What one page of stored rows left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Page {
    /// Rows kept before the first one that opens a turn: they continue a turn on an older page.
    lead: usize,
    /// The page has no opening row at all.
    unopened: bool,
    /// The page's last turn answers agent traffic, so the next page's first rows may too.
    ends_hidden: bool,
}

#[derive(Default)]
pub struct MainChat {
    /// Rows of hidden turns. A later page can start inside one, without the row that opened it.
    hidden: HashSet<u64>,
    lead: usize,
    /// Each task's newest notice, shown or not, oldest first: the subagent bar counts from these when
    /// the gateway sends no roster of its own.
    tasks: Vec<Message>,
}

impl MainChat {
    pub fn tasks(&self) -> &[Message] {
        &self.tasks
    }

    /// Pages come in any order, so a notice gives way only to one stored after it.
    fn track(&mut self, row: &Message) {
        let Some(task) = HomeTask::from_notice(row) else {
            return;
        };
        let held = self.tasks.iter().position(|held| {
            HomeTask::from_notice(held).is_some_and(|held| held.session == task.session)
        });
        if let Some(index) = held {
            if row.row_id < self.tasks[index].row_id {
                return;
            }
            self.tasks.remove(index);
        }
        let at = self.tasks.partition_point(|held| held.row_id <= row.row_id);
        self.tasks.insert(at, row.clone());
    }

    /// Takes out of `rows` what the chat does not hold.
    pub fn filter(&mut self, rows: &mut Vec<Message>) -> Page {
        let first = rows.iter().position(|row| opens(row).is_some());
        let mut hiding = false;
        let mut shown = Vec::with_capacity(rows.len());
        let mut lead = 0;
        for (index, row) in std::mem::take(rows).into_iter().enumerate() {
            hiding = opens(&row).unwrap_or(hiding);
            self.track(&row);
            if is_progress(&row) {
                continue;
            }
            let known = row.row_id.is_some_and(|id| self.hidden.contains(&id));
            if (hiding || known) && !for_the_person(&row) {
                self.hidden.extend(row.row_id);
                continue;
            }
            if is_notice(&row) {
                continue;
            }
            let mut kept = vec![row];
            quiet_home(&mut kept);
            if first.is_none_or(|first| index < first) {
                lead += kept.len();
            }
            shown.append(&mut kept);
        }
        *rows = shown;
        Page {
            lead,
            unopened: first.is_none(),
            ends_hidden: hiding,
        }
    }

    /// `page` is now the oldest one held.
    pub fn starts_with(&mut self, page: Page) {
        self.lead = page.lead;
    }

    /// `page` joins above `held`. Returns the held rows that turn out to belong to a hidden turn.
    pub fn joins(&mut self, page: Page, held: &[Message]) -> Vec<usize> {
        let lead = self.lead.min(held.len());
        let gone: Vec<usize> = (0..lead)
            .filter(|&index| page.ends_hidden && !for_the_person(&held[index]))
            .collect();
        self.hidden
            .extend(gone.iter().filter_map(|&index| held[index].row_id));
        self.lead = page.lead + if page.unopened { lead - gone.len() } else { 0 };
        gone
    }
}

/// How long a new message takes to settle, and how far below its place it starts.
pub const ENTER: Duration = Duration::from_millis(240);
pub const ENTER_RISE: f32 = 10.;
/// With less motion asked for, a new message only fades.
pub const ENTER_REDUCED: Duration = Duration::from_millis(150);

/// One frame of a message's entrance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Entrance {
    pub opacity: f32,
    /// How far below its place the message is drawn.
    pub offset: f32,
}

/// `cubic-bezier(0.2, 0, 0, 1)`, the curve the iPhone app uses too.
fn ease(t: f32) -> f32 {
    let (mut low, mut high) = (0., 1.);
    for _ in 0..16 {
        let s: f32 = (low + high) / 2.;
        if 0.6 * (1. - s).powi(2) * s + s.powi(3) < t {
            low = s;
        } else {
            high = s;
        }
    }
    let s = (low + high) / 2.;
    3. * (1. - s) * s.powi(2) + s.powi(3)
}

/// When the newest message of each side arrived. Kept by time and not by row, so a message enters
/// once: its sending row and its confirmed row share one entrance, as a reply's stream and its
/// settled row do. Nothing read from history is ever marked.
#[derive(Default)]
pub struct Arrivals {
    mine: Option<Instant>,
    reply: Option<Instant>,
    /// Words this window is sending, already on screen.
    sending: Option<String>,
}

impl Arrivals {
    pub fn send(&mut self, text: &str, now: Instant) {
        self.mine = Some(now);
        self.sending = Some(text.trim().to_owned());
    }

    pub fn user_row(&mut self, text: &str, now: Instant) {
        if self.sending.take().is_none_or(|sent| sent != text.trim()) {
            self.mine = Some(now);
        }
    }

    pub fn reply(&mut self, now: Instant) {
        self.reply = Some(now);
    }

    /// How the newest message of `role` is drawn while it arrives; `None` once it has settled.
    pub fn entrance(&self, role: &str, now: Instant, reduced: bool) -> Option<Entrance> {
        let at = if role == "user" {
            self.mine
        } else {
            self.reply
        }?;
        let length = if reduced { ENTER_REDUCED } else { ENTER };
        let t = now.saturating_duration_since(at).as_secs_f32() / length.as_secs_f32();
        (t < 1.).then(|| {
            let opacity = ease(t);
            let rise = if reduced { 0. } else { ENTER_RISE };
            Entrance {
                opacity,
                offset: rise * (1. - opacity),
            }
        })
    }
}

/// Whether the newest page brought a reply that was not on screen in any form.
pub fn brings_reply(held: &[Message], page: &[Message]) -> bool {
    let Some(newest) = page.last().filter(|row| row.role == "assistant") else {
        return false;
    };
    let last_id = held.iter().filter_map(|row| row.row_id).max();
    let text = newest.text();
    !held.is_empty()
        && newest.row_id > last_id
        && !held.iter().rev().take(4).any(|row| row.text() == text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn rows(value: Value) -> Vec<Message> {
        serde_json::from_value(value).unwrap()
    }

    fn held_notice(id: u64) -> Value {
        json!({"role": "user", "row_id": id, "display_kind": "internal_notification",
            "text": format!("{AGENT_NOTICE} Messages from Ada to Kim are being held.]")})
    }

    fn words(rows: &[Message]) -> Vec<String> {
        rows.iter().map(Message::text).collect()
    }

    #[test]
    fn notices_and_the_turn_answering_agent_traffic_stay_out() {
        let mut page = rows(json!([
            {"role": "user", "row_id": 1, "text": "Is it ready?"},
            {"role": "assistant", "row_id": 2, "text": "Nearly."},
            held_notice(3),
            {"role": "assistant", "row_id": 4, "text": "Let them wait."},
            {"role": "user", "row_id": 5, "display_kind": "hidden", "text": "Still there?"},
            {"role": "assistant", "row_id": 6, "text": "Done with the agents."},
            {"role": "assistant", "row_id": 7, "text": "Which colour?",
             "display_metadata": {"audience": "main"}},
            {"role": "user", "row_id": 8, "text": "Blue"},
            {"role": "assistant", "row_id": 9, "text": "Blue it is."}
        ]));
        MainChat::default().filter(&mut page);
        assert_eq!(
            words(&page),
            [
                "Is it ready?",
                "Nearly.",
                "Which colour?",
                "Blue",
                "Blue it is."
            ]
        );
    }

    #[test]
    fn a_reply_to_any_other_wake_and_every_failure_still_show() {
        let mut page = rows(json!([
            {"role": "user", "row_id": 1, "display_kind": "process_complete", "text": "exit 0"},
            {"role": "assistant", "row_id": 2, "text": "The build passed."},
            {"role": "user", "row_id": 3, "display_kind": "internal_notification", "text": "Reminder: tea"},
            {"role": "assistant", "row_id": 4, "text": "Time for tea."},
            {"role": "system", "row_id": 5, "display_kind": "model_switch", "text": "Now on B"},
            {"role": "system", "row_id": 6, "display_kind": "personality_switch", "text": "Calm"},
            {"role": "user", "row_id": 7, "display_kind": "async_delegation_complete", "text": "x"},
            {"role": "user", "row_id": 8, "display_kind": "plugin_card", "text": "Card"},
            {"role": "user", "row_id": 9, "text": "Go on"},
            {"role": "assistant", "row_id": 10, "display_kind": "failed_turn", "text": "It failed."},
            {"role": "user", "row_id": 11, "display_kind": "content_refused", "text": "Declined"}
        ]));
        MainChat::default().filter(&mut page);
        assert_eq!(
            words(&page),
            [
                "The build passed.",
                "Time for tea.",
                "Go on",
                "It failed.",
                "Declined"
            ]
        );
    }

    fn report(meta: Value) -> Message {
        serde_json::from_value(
            json!({"role": "assistant", "text": "Pack it — words", "display_kind": "text",
            "display_metadata": meta}),
        )
        .unwrap()
    }

    fn task(meta: Value) -> Message {
        let mut task = json!({"session": "t", "title": "Pack it"});
        task.as_object_mut()
            .unwrap()
            .extend(meta.as_object().unwrap().clone());
        report(json!({ "home_task": task }))
    }

    fn project(kind: &str) -> Message {
        report(
            json!({"home_project": {"project": "p", "name": "Gimme", "manager_session": "pm",
            "kind": kind, "session": "a", "title": "Fix login", "line": "Fix login: which one?"}}),
        )
    }

    fn left(row: Message) -> usize {
        let mut page = vec![row];
        MainChat::default().filter(&mut page);
        page.len()
    }

    #[test]
    fn a_line_that_only_reports_progress_or_a_finish_stays_out() {
        for quiet in [
            task(json!({"phase": "started"})),
            task(json!({"phase": "finished", "outcome": "completed", "recap": "It failed?"})),
            project("finished"),
        ] {
            assert_eq!(row(&quiet), HomeRow::Quiet);
            assert_eq!(left(quiet), 0);
        }
    }

    #[test]
    fn a_hidden_start_still_counts_until_its_finish_whatever_page_came_first() {
        use crate::transcript::active_home_tasks;
        let stored = |id, session: &str, phase: &str| {
            let mut row = task(json!({"session": session, "phase": phase, "outcome":
                (phase == "finished").then_some("completed")}));
            row.row_id = Some(id);
            row
        };
        let active = |chat: &MainChat| -> Vec<String> {
            let tasks = active_home_tasks(chat.tasks());
            tasks.iter().map(|task| task.session.to_owned()).collect()
        };
        let mut chat = MainChat::default();
        let mut newest = vec![stored(8, "b", "started"), stored(9, "a", "finished")];
        chat.filter(&mut newest);
        assert!(newest.is_empty());
        assert_eq!(active(&chat), ["b"]);
        chat.filter(&mut vec![
            stored(2, "a", "started"),
            stored(3, "c", "started"),
        ]);
        assert_eq!(
            active(&chat),
            ["c", "b"],
            "an older start does not undo a finish"
        );
        chat.filter(&mut vec![stored(10, "b", "finished")]);
        assert_eq!(active(&chat), ["c"]);
    }

    #[test]
    fn a_line_that_asks_or_says_something_failed_shows() {
        let says = |message: Message, want: &str| {
            assert_eq!(row(&message), HomeRow::Words(want.into()));
            assert_eq!(left(message), 1);
        };
        says(
            task(json!({"phase": "blocked", "question": "Which box?"})),
            "@session:t: Which box?",
        );
        says(task(json!({"phase": "blocked"})), "@session:t: words");
        says(
            task(json!({"phase": "finished", "outcome": "completed", "question": "Ship it?"})),
            "@session:t: Ship it?",
        );
        says(
            task(json!({"phase": "finished", "outcome": "attention", "recap": "No tape left"})),
            "@session:t: Needs attention: No tape left",
        );
        for (outcome, status) in [
            ("unconfirmed", "Outcome unconfirmed: "),
            ("not_started", "Couldn't start: "),
        ] {
            let message = task(json!({"phase": "finished", "outcome": outcome}));
            assert!(matches!(row(&message), HomeRow::Words(text) if text.contains(status)));
            assert_eq!(left(message), 1);
        }
        // No outcome, so nothing says it went well.
        says(
            task(json!({"phase": "finished"})),
            "@session:t: Task finished",
        );
        says(project("needs_you"), "@session:a: which one?");
        says(
            project("a kind from a newer gateway"),
            "@session:a: which one?",
        );
    }

    #[test]
    fn a_person_quoting_the_notice_is_still_a_person() {
        let mut page = rows(json!([
            {"role": "user", "text": format!("{AGENT_NOTICE} what is this?")},
            {"role": "assistant", "text": "A notice."}
        ]));
        MainChat::default().filter(&mut page);
        assert_eq!(page.len(), 2);
    }

    #[test]
    fn a_hidden_turn_cut_by_a_page_edge_stays_hidden() {
        let mut chat = MainChat::default();
        let mut newest = rows(json!([
            {"role": "assistant", "row_id": 11, "text": "Let them wait."},
            {"role": "user", "row_id": 12, "text": "Hello"}
        ]));
        let page = chat.filter(&mut newest);
        chat.starts_with(page);
        assert_eq!(
            newest.len(),
            2,
            "nothing says yet what the first row answers"
        );
        let mut older = rows(json!([held_notice(10)]));
        let page = chat.filter(&mut older);
        assert!(older.is_empty());
        assert_eq!(chat.joins(page, &newest), [0]);
        // The same page read again, without the row that opened the turn.
        let mut again =
            rows(json!([{"role": "assistant", "row_id": 11, "text": "Let them wait."}]));
        chat.filter(&mut again);
        assert!(again.is_empty());
    }

    #[test]
    fn only_a_turn_with_nothing_said_about_it_is_unannounced() {
        let start = |payload: Value| -> Event {
            serde_json::from_value(json!({"type": "message.start", "payload": payload})).unwrap()
        };
        assert!(unannounced(&start(json!({}))));
        for payload in [
            json!({"user_message": {"text": "hi"}}),
            json!({"submission_id": "a"}),
            json!({"display_kind": "process_complete"}),
            json!({"audience": "conclave"}),
        ] {
            assert!(!unannounced(&start(payload)));
        }
    }

    #[test]
    fn a_message_enters_once() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut arrivals = Arrivals::default();
        assert_eq!(
            arrivals.entrance("user", start, false),
            None,
            "history is still"
        );
        arrivals.send("hi ", start);
        let early = arrivals.entrance("user", at(60), false).unwrap();
        arrivals.user_row("hi", at(100));
        let later = arrivals.entrance("user", at(120), false).unwrap();
        assert!(
            early.opacity < later.opacity && early.offset > later.offset,
            "the confirmed row goes on from the sending one"
        );
        assert_eq!(arrivals.entrance("user", at(240), false), None);
        assert_eq!(arrivals.entrance("assistant", at(120), false), None);
        arrivals.user_row("hi", at(900));
        assert!(
            arrivals.entrance("user", at(901), false).is_some(),
            "said again, from elsewhere"
        );
    }

    #[test]
    fn less_motion_fades_in_place_and_settles_sooner() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut arrivals = Arrivals::default();
        arrivals.reply(start);
        let fade = arrivals.entrance("assistant", at(40), true).unwrap();
        assert!(fade.opacity > 0. && fade.opacity < 1. && fade.offset == 0.);
        assert_eq!(arrivals.entrance("assistant", at(150), true), None);
        assert!(arrivals.entrance("assistant", at(150), false).is_some());
    }

    #[test]
    fn the_curve_is_the_shared_one() {
        // cubic-bezier(0.2, 0, 0, 1) at its ends and at s = 0.5: x = 0.2, y = 0.5.
        for (t, want) in [(0., 0.), (0.2, 0.5), (1., 1.)] {
            assert!((ease(t) - want).abs() < 0.001, "{t}: {}", ease(t));
        }
    }

    #[test]
    fn a_page_brings_a_reply_only_when_it_was_not_on_screen() {
        let held = rows(json!([
            {"role": "user", "row_id": 1, "text": "hi"}, {"role": "assistant", "text": "Hello"}
        ]));
        let page = |text: &str| {
            rows(json!([{"role": "user", "row_id": 1, "text": "hi"},
                {"role": "assistant", "row_id": 2, "text": text}]))
        };
        assert!(!brings_reply(&held, &page("Hello")), "the settled stream");
        assert!(brings_reply(&held, &page("Your reminder")));
        assert!(!brings_reply(&[], &page("Hello")), "opening the chat");
    }
}
