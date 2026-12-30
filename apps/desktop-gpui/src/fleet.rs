//! The computers agents work on (`compute.fleet`) and the person's pause on each (`compute.control`).
//!
//! The gateway pushes nothing for these, so the page reads again while it is open. A press shows at
//! once and stays shown over any read until the gateway answers it.
use crate::{clock::came_through, project_board::age, wire::Method};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    Full,
    Held,
    InUse,
    Closed,
    Paused,
    Down,
    /// One this build does not know. Its `why` still says what it is.
    #[serde(other)]
    Unknown,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Full => "Full",
            Self::Held => "Held",
            Self::InUse => "In use",
            Self::Closed => "Closed",
            Self::Paused => "Paused",
            Self::Down => "Down",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Job,
    Agent,
    Tools,
    Lane,
    #[serde(other)]
    Unknown,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Job => "Job",
            Self::Agent => "Agent",
            Self::Tools => "Tools",
            Self::Lane => "Build",
            Self::Unknown => "Work",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Reserved,
    Paused,
    #[serde(other)]
    Running,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Load {
    /// 1.0 is as many busy processes as cores. It can be higher.
    pub cpu: f64,
    pub ram: f64,
    pub disk_free_gb: f64,
    /// None: no GPU is known.
    pub gpu_busy: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Agents {
    pub running: u32,
    pub limit: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Override {
    pub available: bool,
    pub until: Option<f64>,
    pub who: String,
    pub words: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Pause {}

#[derive(Clone, Debug, Deserialize)]
pub struct Hold {
    pub title: String,
    /// None: it waits for the rest to finish there.
    pub start: Option<f64>,
    pub end: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Work {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    /// The session it belongs to.
    pub owner: Option<String>,
    pub state: Progress,
    pub started: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Host {
    pub name: String,
    pub label: String,
    pub state: State,
    pub why: String,
    pub reported_at: Option<f64>,
    /// None: it has never reported, which is not the same as idle.
    pub load: Option<Load>,
    pub agents: Agents,
    pub hours: String,
    pub open_until: Option<f64>,
    pub opens_at: Option<f64>,
    #[serde(rename = "override")]
    pub said: Option<Override>,
    pub paused: Option<Pause>,
    pub hold: Option<Hold>,
    pub work: Vec<Work>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Waiting {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub owner: Option<String>,
    pub why: String,
    pub since: f64,
    /// Each computer's own reason, by its name.
    pub hosts: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Snapshot {
    pub at: f64,
    pub hosts: Vec<Host>,
    pub waiting: Vec<Waiting>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReadFleet {}
impl Method for ReadFleet {
    const NAME: &'static str = "compute.fleet";
    type Reply = Snapshot;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Do {
    Pause,
    Resume,
}

#[derive(Clone, Debug, Serialize)]
pub struct Control {
    pub host: String,
    #[serde(rename = "do")]
    pub what: Do,
}
impl Method for Control {
    const NAME: &'static str = "compute.control";
    type Reply = Snapshot;
}

/// How a host reads right now, with an unanswered press over what the gateway last said.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub label: &'static str,
    /// Whether it takes new work, as far as anyone knows.
    pub takes_work: bool,
    pub down: bool,
    pub why: String,
    /// What the button does.
    pub offers: Do,
    pub busy: bool,
}

#[derive(Debug, Default)]
pub struct Fleet {
    snapshot: Option<Snapshot>,
    supported: bool,
    reading: bool,
    /// The read in flight left before a press was answered, so it may carry the state from before it.
    outrun: bool,
    asked: HashMap<String, Do>,
    refused: HashMap<String, Do>,
    failed: bool,
}

impl Fleet {
    /// The gateway has answered for its computers. Until it has, there is no page to offer.
    pub fn supported(&self) -> bool {
        self.supported
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn loaded(&self) -> bool {
        self.snapshot.is_some() && !self.failed
    }

    /// Claim a read. None while one is in flight, or while a press is: its answer is the newer state.
    pub fn read(&mut self) -> Option<ReadFleet> {
        if self.reading || !self.asked.is_empty() {
            return None;
        }
        self.reading = true;
        self.outrun = false;
        Some(ReadFleet {})
    }

    pub fn finish_read(&mut self, reply: Result<Snapshot, String>) {
        if !std::mem::take(&mut self.reading) {
            return;
        }
        match reply {
            Ok(_) if self.outrun => {}
            Ok(snapshot) => self.take(snapshot),
            Err(reason) if reason.contains("unknown method") => *self = Self::default(),
            Err(_) => {
                // Only an unknown method means there is no such page.
                self.supported = true;
                self.failed = true;
            }
        }
    }

    /// Claim a press. None while this host's last one is unanswered.
    pub fn press(&mut self, host: &str, what: Do) -> Option<Control> {
        if self.asked.contains_key(host) {
            return None;
        }
        self.refused.remove(host);
        self.asked.insert(host.to_owned(), what);
        Some(Control {
            host: host.to_owned(),
            what,
        })
    }

    pub fn finish_press(&mut self, host: &str, reply: Result<Snapshot, String>) {
        let Some(what) = self.asked.remove(host) else {
            return;
        };
        self.outrun = self.reading;
        match reply {
            Ok(snapshot) => self.take(snapshot),
            Err(_) => {
                self.refused.insert(host.to_owned(), what);
            }
        }
    }

    fn take(&mut self, snapshot: Snapshot) {
        self.supported = true;
        self.failed = false;
        // A press that failed here but took effect there has nothing left to say.
        self.refused.retain(|name, what| {
            snapshot
                .hosts
                .iter()
                .any(|host| host.name == *name && host.paused.is_some() != (*what == Do::Pause))
        });
        self.snapshot = Some(snapshot);
    }

    pub fn shown(&self, host: &Host) -> Shown {
        let asked = self.asked.get(&host.name).copied();
        let paused = asked.map_or(host.paused.is_some(), |what| what == Do::Pause);
        let (label, why) = match asked {
            Some(Do::Pause) => ("Paused", "Pausing new work here…".into()),
            Some(Do::Resume) => ("Resuming", "Checking what it can take…".into()),
            None => (host.state.label(), sentence(&host.why)),
        };
        Shown {
            label,
            takes_work: asked.is_none() && host.state == State::Open,
            down: asked.is_none() && host.state == State::Down,
            why,
            offers: if paused { Do::Resume } else { Do::Pause },
            busy: asked.is_some(),
        }
    }

    /// The press this host refused, in words.
    pub fn refusal(&self, host: &Host) -> Option<String> {
        self.refused.get(&host.name).map(|what| {
            let verb = match what {
                Do::Pause => "pause",
                Do::Resume => "resume",
            };
            format!("Could not {verb} {}. Try again.", host.label)
        })
    }

    /// The name a person knows this computer by.
    pub fn label<'a>(&'a self, name: &'a str) -> &'a str {
        self.snapshot
            .iter()
            .flat_map(|snapshot| &snapshot.hosts)
            .find(|host| host.name == name)
            .map_or(name, |host| &host.label)
    }

    /// The connection is gone, and every request with it. A press that took effect anyway stops
    /// reading as refused with the next snapshot.
    pub fn disconnect(&mut self) {
        self.reading = false;
        self.outrun = false;
        self.refused.extend(self.asked.drain());
    }
}

fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

impl Host {
    /// What it last said about itself, in one line.
    pub fn vitals(&self) -> String {
        let agents = format!("{} of {} agents", self.agents.running, self.agents.limit);
        let Some(load) = &self.load else {
            return format!("{agents} · Never reported");
        };
        if self.state == State::Down {
            // Numbers from before it went away would read as now.
            return match self.reported_at.and_then(came_through) {
                Some(at) => format!("{agents} · Last report {at}"),
                None => agents,
            };
        }
        let mut parts = vec![
            agents,
            format!("CPU {:.0}%", load.cpu * 100.),
            format!("Memory {:.0}%", load.ram * 100.),
            format!("{:.0} GB free", load.disk_free_gb),
        ];
        if let Some(busy) = load.gpu_busy {
            parts.push(if busy { "GPU busy" } else { "GPU free" }.into());
        }
        parts.join(" · ")
    }

    /// Its weekly hours and the next time they open or close it.
    pub fn times(&self) -> Option<String> {
        let next = match (self.open_until, self.opens_at) {
            (Some(at), _) => came_through(at).map(|at| format!("Closes {at}")),
            (None, Some(at)) => came_through(at).map(|at| format!("Opens {at}")),
            (None, None) => None,
        };
        let hours = (!self.hours.trim().is_empty()).then(|| format!("Hours {}", self.hours.trim()));
        let parts: Vec<_> = next.into_iter().chain(hours).collect();
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    /// The person's word that outranks the hours, then the work that has it to itself.
    pub fn exceptions(&self) -> Vec<String> {
        let until = |at: Option<f64>| at.and_then(came_through);
        let said = self.said.as_ref().map(|said| {
            let what = if said.available { "Opened" } else { "Closed" };
            let who = if said.who == "the user" {
                "you"
            } else {
                &said.who
            };
            let span =
                until(said.until).map_or("until further notice".into(), |at| format!("until {at}"));
            let words = said.words.trim();
            if words.is_empty() {
                format!("{what} by {who} {span}")
            } else {
                format!("{what} by {who} {span}: “{words}”")
            }
        });
        let hold = self.hold.as_ref().map(|hold| {
            let title = &hold.title;
            match (hold.start, until(hold.end)) {
                (None, _) => format!("Emptying for “{title}”"),
                (Some(_), Some(end)) => format!("Held for “{title}” until {end}"),
                (Some(_), None) => format!("Held for “{title}”"),
            }
        });
        said.into_iter().chain(hold).collect()
    }
}

fn span(since: f64, now: f64) -> String {
    match age((now - since) as i64).as_str() {
        "now" => "just now".into(),
        span => span.to_owned(),
    }
}

impl Work {
    /// Kind, the chat it belongs to when that is known, and how it stands.
    pub fn line(&self, owner: Option<&str>, now: f64) -> String {
        let stands = match (self.state, self.started) {
            (Progress::Reserved, _) => "Starting".into(),
            (Progress::Paused, _) => "Paused".into(),
            (Progress::Running, Some(at)) => format!("Started {}", ago(at, now)),
            (Progress::Running, None) => "Running".into(),
        };
        joined(self.kind, owner, stands)
    }
}

impl Waiting {
    pub fn line(&self, owner: Option<&str>, now: f64) -> String {
        let stands = match span(self.since, now).as_str() {
            "just now" => "Just queued".into(),
            span => format!("Waiting {span}"),
        };
        joined(self.kind, owner, stands)
    }

    /// Its own reason, unless a computer's says the same.
    pub fn reason(&self) -> Option<String> {
        let why = self.why.trim();
        (!why.is_empty() && !self.hosts.values().any(|reason| reason.trim() == why))
            .then(|| sentence(why))
    }
}

fn ago(at: f64, now: f64) -> String {
    match span(at, now).as_str() {
        "just now" => "just now".into(),
        span => format!("{span} ago"),
    }
}

fn joined(kind: Kind, owner: Option<&str>, stands: String) -> String {
    match owner {
        Some(owner) => format!("{} · {owner} · {stands}", kind.label()),
        None => format!("{} · {stands}", kind.label()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn host(name: &str, state: &str, more: Value) -> Value {
        let mut host = json!({
            "name": name, "label": sentence(name), "state": state, "why": "Always open to agents",
            "reported_at": 1000., "load": {"cpu": 0.351, "ram": 0.4, "disk_free_gb": 120.4, "gpu_busy": null},
            "agents": {"running": 1, "limit": 4}, "hours": "", "open_until": null, "opens_at": null,
            "override": null, "paused": null, "hold": null, "work": []
        });
        host.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        host
    }

    fn fleet(hosts: Vec<Value>) -> Snapshot {
        serde_json::from_value(json!({"at": 1000., "hosts": hosts, "waiting": []})).unwrap()
    }

    fn paused(name: &str) -> Value {
        host(
            name,
            "paused",
            json!({"why": "Paused by the user", "paused": {"who": "the user", "at": 900.}}),
        )
    }

    fn open_page(hosts: Vec<Value>) -> Fleet {
        let mut page = Fleet::default();
        page.read().unwrap();
        page.finish_read(Ok(fleet(hosts)));
        page
    }

    fn first(page: &Fleet) -> Shown {
        page.shown(&page.snapshot().unwrap().hosts[0])
    }

    #[test]
    fn every_state_reads_as_itself_and_only_open_takes_work() {
        for (state, label) in [
            ("open", "Open"),
            ("full", "Full"),
            ("held", "Held"),
            ("in_use", "In use"),
            ("closed", "Closed"),
            ("paused", "Paused"),
            ("down", "Down"),
            ("on_holiday", "Unknown"),
        ] {
            let shown = first(&open_page(vec![host("archie", state, json!({}))]));
            assert_eq!(
                (shown.label, shown.takes_work, shown.down),
                (label, state == "open", state == "down")
            );
        }
    }

    #[test]
    fn a_host_that_never_reported_is_not_shown_as_idle() {
        let page = fleet(vec![
            host(
                "haiku",
                "down",
                json!({"load": null, "reported_at": null, "why": "no report from this computer yet"}),
            ),
            host("haiku", "down", json!({})),
            host("sonnet", "open", json!({})),
            host(
                "archie",
                "open",
                json!({"load": {"cpu": 1.3, "ram": 0.5, "disk_free_gb": 9., "gpu_busy": false}}),
            ),
        ]);
        let vitals: Vec<_> = page.hosts.iter().map(Host::vitals).collect();
        assert_eq!(vitals[0], "1 of 4 agents · Never reported");
        assert!(vitals[1].starts_with("1 of 4 agents · Last report "));
        assert!(!vitals[1].contains("CPU"));
        assert_eq!(
            vitals[2],
            "1 of 4 agents · CPU 35% · Memory 40% · 120 GB free"
        );
        assert!(vitals[3].starts_with("1 of 4 agents · CPU 130%"));
        assert!(vitals[3].ends_with("GPU free"));
    }

    #[test]
    fn a_press_shows_at_once_and_an_older_read_does_not_undo_it() {
        let mut page = open_page(vec![host("archie", "open", json!({}))]);
        page.read().unwrap();
        let sent = page.press("archie", Do::Pause).unwrap();
        assert_eq!(
            serde_json::to_value(&sent).unwrap(),
            json!({"host": "archie", "do": "pause"})
        );
        assert!(page.press("archie", Do::Pause).is_none());
        let shown = first(&page);
        assert_eq!(
            (shown.label, shown.offers, shown.busy, shown.takes_work),
            ("Paused", Do::Resume, true, false)
        );
        page.finish_press("archie", Ok(fleet(vec![paused("archie")])));
        // The read that left before the press answers after it.
        page.finish_read(Ok(fleet(vec![host("archie", "open", json!({}))])));
        let shown = first(&page);
        assert_eq!(
            (shown.label, shown.why.as_str(), shown.busy),
            ("Paused", "Paused by the user", false)
        );
        page.read().unwrap();
        page.finish_read(Ok(fleet(vec![host("archie", "open", json!({}))])));
        assert_eq!(first(&page).label, "Open");
    }

    #[test]
    fn resuming_a_down_host_is_offered_by_its_pause_not_its_state() {
        let down = host("haiku", "down", json!({"paused": {"who": "x", "at": 1.}}));
        let mut page = open_page(vec![down]);
        assert_eq!(first(&page).offers, Do::Resume);
        page.press("haiku", Do::Resume).unwrap();
        page.finish_press("haiku", Ok(fleet(vec![host("haiku", "down", json!({}))])));
        assert_eq!(
            (first(&page).label, first(&page).offers),
            ("Down", Do::Pause)
        );
    }

    #[test]
    fn a_refused_press_goes_back_and_says_so_until_it_takes() {
        let mut page = open_page(vec![host("archie", "open", json!({}))]);
        page.press("archie", Do::Pause).unwrap();
        page.finish_press("archie", Err("request failed".into()));
        let refusal = |page: &Fleet| page.refusal(&page.snapshot().unwrap().hosts[0]);
        assert_eq!(first(&page).label, "Open");
        assert_eq!(
            refusal(&page).as_deref(),
            Some("Could not pause Archie. Try again.")
        );
        page.read().unwrap();
        page.finish_read(Ok(fleet(vec![host("archie", "open", json!({}))])));
        assert!(refusal(&page).is_some(), "a read does not hide the failure");
        page.read().unwrap();
        page.finish_read(Ok(fleet(vec![paused("archie")])));
        assert!(refusal(&page).is_none());
    }

    #[test]
    fn only_a_gateway_without_the_method_has_no_page() {
        let mut page = Fleet::default();
        assert!(!page.supported());
        page.read().unwrap();
        page.finish_read(Err("request failed".into()));
        assert!(page.supported() && page.failed());
        page.read().unwrap();
        page.finish_read(Err("unknown method".into()));
        assert!(!page.supported() && page.snapshot().is_none());
    }

    #[test]
    fn a_failed_read_keeps_what_was_there_and_a_lost_connection_frees_the_next() {
        let mut page = open_page(vec![host("archie", "open", json!({}))]);
        page.read().unwrap();
        page.finish_read(Err("offline".into()));
        assert!(page.failed() && page.snapshot().is_some());
        page.read().unwrap();
        page.press("archie", Do::Pause).unwrap();
        page.disconnect();
        assert!(!first(&page).busy);
        let refused = |page: &Fleet| page.refusal(&page.snapshot().unwrap().hosts[0]).is_some();
        assert!(refused(&page), "a press lost with the connection says so");
        assert!(page.read().is_some());
        page.finish_read(Ok(fleet(vec![paused("archie")])));
        assert!(!refused(&page), "it had taken effect after all");
    }

    #[test]
    fn exceptions_and_work_say_who_and_how_they_stand() {
        let page = fleet(vec![host(
            "archie",
            "held",
            json!({
                "override": {"available": false, "until": null, "who": "the user", "words": "leave it alone", "at": 1.},
                "hold": {"id": "p1", "title": "Night benchmark", "owner": null, "start": null, "end": null},
                "work": [{"id": "p2", "kind": "lane", "title": "Check the garden app", "owner": "s1", "state": "running", "started": 400.}]
            }),
        )]);
        let archie = &page.hosts[0];
        assert_eq!(
            archie.exceptions(),
            [
                "Closed by you until further notice: “leave it alone”",
                "Emptying for “Night benchmark”"
            ]
        );
        assert_eq!(
            archie.work[0].line(Some("Garden"), 1000.),
            "Build · Garden · Started 10m ago"
        );
        assert_eq!(archie.work[0].line(None, 410.), "Build · Started just now");
        let mut waiting: Waiting = serde_json::from_value(json!({
            "id": "p3", "kind": "agent", "title": "Sort the photos", "owner": null,
            "why": "every computer is taken", "since": 700., "hosts": {"archie": "4 of 4 agents"}
        }))
        .unwrap();
        assert_eq!(waiting.line(None, 1000.), "Agent · Waiting 5m");
        assert_eq!(waiting.reason().as_deref(), Some("Every computer is taken"));
        waiting.why = "4 of 4 agents".into();
        assert_eq!(waiting.reason(), None);
    }
}
