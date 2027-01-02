//! Settings → Updates: one status line and one button each for the backend and this app.
//! Both buttons check their channel first, then download and install with a three-stage bar
//! (Downloading → Installing → Restart needed), then offer the restart. The backend restart
//! names any work it would interrupt and waits for it instead of cutting over.
use super::{Operation, Workspace};
use crate::{
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    native_update::{Channel, Phase, UPDATE_BUSY, next_check_delay},
    wire::Method,
};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(2000);
// Allow time to stop, start, verify and, on failure, restore both services.
const GIVE_UP: Duration = Duration::from_secs(15 * 60);

#[derive(serde::Serialize)]
struct ForkRuntimeCheck {
    channel: &'static str,
    /// false: only report. The release downloads when Update backend is pressed.
    stage: bool,
}

impl Method for ForkRuntimeCheck {
    const NAME: &'static str = "/api/hermes/fork-runtime/check";
    const HTTP_GET: bool = true;
    type Reply = ForkRuntimeStatus;
}

/// Starts the backend's detached cutover to its staged release.
#[derive(Clone, serde::Serialize)]
struct ForkRuntimeUpdate {
    channel: &'static str,
    build: String,
    /// Force update: stop running threads now; the backend continues them afterwards.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    force: bool,
}

impl Method for ForkRuntimeUpdate {
    const NAME: &'static str = "/api/hermes/fork-runtime/update";
    const HTTP_POST: bool = true;
    type Reply = UpdateStarted;
}

/// Downloads and installs the release the click's check resolved; never restarts.
#[derive(Clone, serde::Serialize)]
struct ForkRuntimeStage {
    channel: &'static str,
    build: String,
}

impl Method for ForkRuntimeStage {
    const NAME: &'static str = "/api/hermes/fork-runtime/stage";
    const HTTP_POST: bool = true;
    type Reply = UpdateStarted;
}

/// Restarts the backend now, on its newest staged build when it has one.
#[derive(serde::Serialize)]
struct BackendRestart {
    latest: bool,
}

impl Method for BackendRestart {
    const NAME: &'static str = "/api/hermes/fork-runtime/restart";
    const HTTP_POST: bool = true;
    type Reply = RestartStarted;
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum RestartAction {
    Restart,
    Switch,
}

#[derive(serde::Deserialize)]
struct RestartStarted {
    ok: bool,
    action: RestartAction,
    #[serde(default)]
    before: Option<String>,
    /// The build it comes back on.
    #[serde(default)]
    build: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(serde::Deserialize)]
struct UpdateStarted {
    ok: bool,
    #[serde(default)]
    waiting: bool,
    /// The work a restart would interrupt, when `waiting`.
    #[serde(default)]
    active: Vec<String>,
    /// The click's check found the backend already current.
    #[serde(default)]
    current: bool,
    #[serde(default)]
    check_failed: bool,
    /// The channel resolved a newer release than the one staged: check again, don't cut over.
    #[serde(default)]
    moved: bool,
    #[serde(default)]
    message: Option<String>,
}

/// A card action that stops running threads, so it asks before it goes ahead.
struct Interrupt {
    id: &'static str,
    label: &'static str,
    question: String,
    consequence: &'static str,
    confirm: &'static str,
    open: fn(&mut State) -> &mut bool,
    go: fn(&mut Workspace, &mut Context<Workspace>),
}

fn channel_arg(channel: Channel) -> &'static str {
    match channel {
        Channel::Stable => "stable",
        Channel::Beta => "beta",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum JobState {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum JobPhase {
    Downloading,
    Installing,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum JobAction {
    Stage,
    Cutover,
}

/// The backend's background stage or one-shot cutover.
#[derive(Debug, serde::Deserialize)]
struct Job {
    action: JobAction,
    build: String,
    state: JobState,
    #[serde(default)]
    waiting: bool,
    /// How far a stage got; older backends report none (shown as Downloading).
    #[serde(default)]
    phase: Option<JobPhase>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    log: Vec<String>,
    /// Force update: the threads inside a step that must finish before anything stops.
    #[serde(default)]
    holding: Vec<String>,
    /// Force update: what became of the threads it stopped.
    #[serde(default)]
    result: Option<ForceResult>,
}

#[derive(Debug, serde::Deserialize)]
struct ForceResult {
    #[serde(default)]
    previous: Option<String>,
    #[serde(default)]
    rolled_back: bool,
    #[serde(default)]
    continued: Vec<String>,
    #[serde(default)]
    not_continued: Vec<String>,
    #[serde(default)]
    routines_stopped: Vec<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct ForkRuntimeStatus {
    /// The selected (staged) build.
    #[serde(default)]
    current: Option<String>,
    #[serde(default)]
    available: Option<String>,
    running_commit: Option<String>,
    selected_commit: Option<String>,
    #[serde(default)]
    message: String,
    /// Set when this backend is a source checkout that only the terminal updater can update.
    #[serde(default)]
    terminal_command: Option<String>,
    #[serde(default)]
    handoff_required: bool,
    #[serde(default)]
    check_failed: bool,
    #[serde(default)]
    job: Option<Job>,
    /// The newest staged build, when it isn't the one running.
    #[serde(default)]
    staged: Option<String>,
    /// The backend has the restart action; older ones don't.
    #[serde(default)]
    can_restart: bool,
}

impl ForkRuntimeStatus {
    /// The build Update backend would switch to.
    fn target(&self) -> Option<&str> {
        if self.handoff_required {
            self.current.as_deref()
        } else {
            self.available.as_deref()
        }
    }

    fn cutover_running(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.action == JobAction::Cutover && job.state == JobState::Running)
    }

    fn staging(&self) -> bool {
        self.job.as_ref().is_some_and(|job| {
            job.action == JobAction::Stage
                && (job.state == JobState::Running
                    || (job.state == JobState::Done
                        && self.available.as_deref() == Some(job.build.as_str())))
        })
    }

    /// Prefer the worker's result, with running identity as a fallback for older releases.
    fn cutover_settled(&self, build: &str) -> bool {
        if let Some(job) = &self.job
            && job.action == JobAction::Cutover
            && job.build == build
        {
            return job.state != JobState::Running;
        }
        self.current.as_deref() == Some(build)
            && self.running_commit.is_some()
            && self.running_commit == self.selected_commit
    }
}

/// What one section of the popup says, and whether its button does anything.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum View {
    Checking,
    UpToDate(Option<String>),
    /// A release the background check found; nothing is downloaded until Update app.
    Available(String),
    /// A backend the app can't switch: the command that updates it.
    Terminal(String),
    Downloading(String),
    Installing(String),
    Ready(String),
    Waiting,
    /// A force update lets a release, migration or install finish before it stops anything.
    Holding,
    Updating,
    /// The click's check found nothing newer.
    Current(Option<String>),
    Failed {
        summary: String,
        details: Vec<String>,
        retry: bool,
    },
}

impl View {
    fn line(&self, subject: &str) -> String {
        let lower = subject.to_lowercase();
        match self {
            View::Checking => format!("Checking for {lower} updates…"),
            View::UpToDate(Some(commit)) => format!("{subject} up to date · {commit}"),
            View::UpToDate(None) => format!("{subject} up to date"),
            View::Current(Some(commit)) => format!("Checked: {lower} is up to date · {commit}"),
            View::Current(None) => format!("Checked: {lower} is up to date"),
            View::Available(build) => format!("{subject} update available: {build}"),
            View::Terminal(command) => {
                format!("{subject} update available. In a terminal, run: {command}")
            }
            View::Downloading(build) => format!("Downloading {lower} update: {build}"),
            View::Installing(build) => format!("Installing {lower} update: {build}"),
            View::Ready(build) => format!("{subject} update ready: {build}"),
            View::Waiting => "Waiting for active work to finish".into(),
            View::Holding => "Waiting for a task to finish first".into(),
            View::Updating => format!("Updating {lower}…"),
            View::Failed { summary, .. } => summary.clone(),
        }
    }

    /// Probe suffix the acceptance journey waits on.
    fn key(&self) -> &'static str {
        match self {
            View::Checking => "checking",
            View::UpToDate(_) | View::Current(_) => "up-to-date",
            View::Available(_) => "available",
            View::Terminal(_) => "terminal",
            View::Downloading(_) => "downloading",
            View::Installing(_) => "installing",
            View::Ready(_) => "ready",
            View::Waiting => "waiting",
            View::Holding => "holding",
            View::Updating => "updating",
            View::Failed { .. } => "failed",
        }
    }
}

/// A commit shows as its short hash, a Stable build as its date stamp.
pub(crate) fn short_build(build: &str) -> String {
    let hex = |text: &str| text.bytes().all(|b| b.is_ascii_hexdigit());
    match build.split_once('-') {
        _ if build.len() == 40 && hex(build) => build[..7].to_owned(),
        Some((stamp, commit)) if commit.len() == 12 && hex(commit) => stamp.to_owned(),
        _ => build.to_owned(),
    }
}

#[derive(Default)]
pub(crate) struct State {
    connection: u64,
    status: Option<Result<ForkRuntimeStatus, String>>,
    checking: bool,
    checked_channel: Option<Channel>,
    next_check: Option<Instant>,
    /// Update backend was pressed: the channel check that precedes the download is running.
    preflight: bool,
    /// The download request is in flight, or accepted and awaiting the check that shows its job.
    staging: bool,
    accepted: bool,
    /// The click's check found the backend already current.
    current: bool,
    /// How many times the feed moved under one click; a click follows it at most twice.
    moved: u8,
    /// Restart backend was pressed and waits for active work to finish.
    requested: Option<ForkRuntimeUpdate>,
    waiting_for_idle: bool,
    /// The work the backend said a restart would interrupt.
    active: Vec<String>,
    /// Force update was pressed once; the card asks before it stops anything.
    confirm_force: bool,
    /// Restart backend… was pressed once; the card asks before it restarts.
    confirm_restart: bool,
    /// The build a plain restart replaced, and the connection it was asked on.
    restarted: Option<(Option<String>, u64)>,
    /// The cutover request is in flight.
    starting: bool,
    /// The cutover runs; checks poll until the backend reports its result.
    updating: Option<String>,
    /// Bumped when a cutover starts, so a check sent before it cannot end it.
    epoch: u64,
    check_epoch: u64,
    error: Option<String>,
    deadline: Option<Instant>,
    ticking: bool,
    details: bool,
}

impl State {
    fn status_for(
        &self,
        connection: u64,
        channel: Channel,
    ) -> Option<&Result<ForkRuntimeStatus, String>> {
        self.status
            .as_ref()
            .filter(|_| self.connection == connection && self.checked_channel == Some(channel))
    }
}

fn backend_view(state: &State, reply: Option<&Result<ForkRuntimeStatus, String>>) -> View {
    let status = reply.and_then(|status| status.as_ref().ok());
    let job = status.and_then(|status| status.job.as_ref());
    if job.is_some_and(|job| {
        job.action == JobAction::Cutover && job.state == JobState::Running && job.waiting
    }) {
        return if job.is_some_and(|job| !job.holding.is_empty()) {
            View::Holding
        } else {
            View::Waiting
        };
    }
    if state.waiting_for_idle && state.requested.is_some() {
        return View::Waiting;
    }
    if state.preflight {
        return View::Checking;
    }
    if state.updating.is_some()
        || state.starting
        || status.is_some_and(ForkRuntimeStatus::cutover_running)
    {
        return View::Updating;
    }
    if let Some(error) = &state.error {
        return View::Failed {
            summary: "Backend update failed".into(),
            details: vec![error.clone()],
            retry: status.is_some_and(|status| status.handoff_required),
        };
    }
    if state.requested.is_some() {
        return View::Waiting;
    }
    let staging_job = |job: &Job| {
        let build = short_build(&job.build);
        match job.phase {
            Some(JobPhase::Installing) => View::Installing(build),
            _ => View::Downloading(build),
        }
    };
    if state.staging {
        return status
            .and_then(|status| status.job.as_ref())
            .filter(|job| job.action == JobAction::Stage && job.state == JobState::Running)
            .map_or_else(
                || {
                    View::Downloading(
                        status
                            .and_then(ForkRuntimeStatus::target)
                            .map(short_build)
                            .unwrap_or_default(),
                    )
                },
                staging_job,
            );
    }
    let Some(status) = status else {
        return match reply {
            Some(Err(error)) => View::Failed {
                summary: "Couldn't check for backend updates".into(),
                details: vec![error.clone()],
                retry: false,
            },
            _ => View::Checking,
        };
    };
    if let Some(job) = job.filter(|job| {
        job.state == JobState::Failed
            && (status.target() == Some(job.build.as_str()) || status.check_failed)
    }) {
        return View::Failed {
            summary: match job.action {
                JobAction::Stage => "Backend update download failed".into(),
                JobAction::Cutover => "Backend update failed".into(),
            },
            details: job.error.iter().chain(&job.log).cloned().collect(),
            retry: status.handoff_required,
        };
    }
    if status.staging() && job.is_some_and(|job| job.state == JobState::Running) {
        return staging_job(job.expect("staging job"));
    }
    if status.check_failed {
        return View::Failed {
            summary: "Couldn't check for backend updates".into(),
            details: vec![status.message.clone()],
            retry: false,
        };
    }
    if let Some(command) = &status.terminal_command {
        return View::Terminal(command.clone());
    }
    let running = status.running_commit.as_deref().map(short_build);
    match status.target() {
        Some(target) if status.handoff_required => View::Ready(short_build(target)),
        // Offered, not downloaded: Update backend checks again and then downloads it.
        Some(target) => View::Available(short_build(target)),
        None if state.current => View::Current(running),
        None => View::UpToDate(running),
    }
}

/// Which stage the backend's failure belongs to.
fn backend_failed_at(status: Option<&Result<ForkRuntimeStatus, String>>) -> Option<u8> {
    let job = status?.as_ref().ok()?.job.as_ref()?;
    (job.state == JobState::Failed).then_some(match (job.action, job.phase) {
        (JobAction::Cutover, _) => 2,
        (JobAction::Stage, Some(JobPhase::Installing)) => 1,
        (JobAction::Stage, _) => 0,
    })
}

/// The backend bar. Restart needed is reached when the release is staged; Waiting and the
/// cutover itself keep it there (the cutover's own failure marks that stage).
pub(crate) fn backend_bar(view: &View, failed_at: Option<u8>) -> Option<Bar> {
    let bar = |done, active, failed| {
        Some(Bar {
            done,
            active,
            failed,
        })
    };
    match view {
        View::Downloading(_) => bar(0, Some(0), None),
        View::Installing(_) => bar(1, Some(1), None),
        View::Ready(_) | View::Waiting | View::Holding | View::Updating => bar(3, None, None),
        View::Failed { .. } => {
            let stage = failed_at?;
            bar(stage, None, Some(stage))
        }
        View::Checking
        | View::UpToDate(_)
        | View::Available(_)
        | View::Terminal(_)
        | View::Current(_) => None,
    }
}

/// The Update backend button. Waiting can be cancelled; nothing restarts without a click.
pub(crate) fn backend_button(view: &View) -> (&'static str, bool) {
    match view {
        View::Checking => ("Checking…", false),
        View::Downloading(_) => ("Downloading…", false),
        View::Installing(_) => ("Installing…", false),
        View::Ready(_) => ("Restart backend", true),
        View::Waiting => ("Cancel restart", true),
        View::Holding => ("Waiting…", false),
        View::Updating => ("Restarting…", false),
        View::Failed { retry: true, .. } => ("Restart backend", true),
        View::Failed { .. } => ("Try again", true),
        View::Available(_) => ("Update backend", true),
        View::UpToDate(_) | View::Current(_) | View::Terminal(_) => ("Check for updates", true),
    }
}

/// Force update is offered beside the button that waits, once there is a release to switch to.
fn force_offered(view: &View) -> bool {
    matches!(
        view,
        View::Ready(_) | View::Waiting | View::Failed { retry: true, .. }
    )
}

/// Restart is offered wherever no staged update already has its own restart button.
fn restart_offered(view: &View, status: &ForkRuntimeStatus) -> bool {
    status.can_restart
        && matches!(
            view,
            View::UpToDate(_)
                | View::Current(_)
                | View::Available(_)
                | View::Failed { retry: false, .. }
        )
}

/// What the restart question promises: which build runs now and which one comes back.
fn restart_question(status: &ForkRuntimeStatus) -> String {
    let running = status
        .running_commit
        .as_deref()
        .map_or_else(|| "the current build".to_owned(), short_build);
    match status.staged.as_deref().map(short_build) {
        Some(staged) => format!("Restart and switch from {running} to {staged}?"),
        None => format!("Restart the backend on {running}?"),
    }
}

/// How a plain restart went: the build before, and the one a new connection reports.
fn restarted_line(before: Option<&str>, now: Option<&str>) -> String {
    let name = |build: Option<&str>| build.map_or_else(|| "unknown".to_owned(), short_build);
    format!(
        "Restarted. Build before: {}. Build now: {}.",
        name(before),
        name(now)
    )
}

/// What a finished force update did, for the card. Empty for every other job.
fn force_result_lines(job: Option<&Job>) -> Vec<String> {
    let Some((job, result)) = job.and_then(|job| Some((job, job.result.as_ref()?))) else {
        return Vec::new();
    };
    if job.state == JobState::Running {
        return Vec::new();
    }
    let threads = |count: usize| match count {
        1 => "1 thread".to_owned(),
        count => format!("{count} threads"),
    };
    let new = short_build(&job.build);
    let old = result.previous.as_deref().map(short_build);
    let mut lines = vec![match (&old, result.rolled_back) {
        (Some(old), true) => format!("{new} didn't start properly, so {old} is back."),
        (None, true) => format!("{new} didn't start properly, so the previous version is back."),
        (Some(old), false) => format!("Updated from {old} to {new}."),
        (None, false) => format!("Updated to {new}."),
    }];
    if result.continued.is_empty() && result.not_continued.is_empty() {
        lines.push("No threads needed continuing.".into());
    }
    if !result.continued.is_empty() {
        lines.push(format!("{} continued:", threads(result.continued.len())));
        lines.extend(result.continued.iter().map(|name| format!("• {name}")));
    }
    if !result.not_continued.is_empty() {
        lines.push(format!(
            "{} did not continue. Send a message there to go on:",
            threads(result.not_continued.len())
        ));
        lines.extend(result.not_continued.iter().map(|name| format!("• {name}")));
    }
    if !result.routines_stopped.is_empty() {
        lines.push(format!(
            "Routines cut off: {}.",
            result.routines_stopped.join(", ")
        ));
    }
    lines
}

/// The app update facts the view needs (the prepared update itself cannot be built in tests).
#[derive(Default)]
pub(crate) struct AppFacts<'a> {
    pub build: Option<&'a str>,
    pub ready: bool,
    pub busy: bool,
    pub phase: Option<Phase>,
    pub percent: Option<u8>,
    pub waiting: bool,
    /// Update app was pressed and the channel is being checked.
    pub preflight: bool,
    /// The background watch is checking.
    pub checking: bool,
    pub error: Option<&'a str>,
    pub check_error: Option<&'a str>,
}

pub(crate) fn app_view(app: AppFacts) -> View {
    let build = || app.build.map(short_build).unwrap_or_default();
    if app.waiting {
        return View::Waiting;
    }
    if app.preflight {
        return View::Checking;
    }
    if app.busy {
        return match app.phase {
            Some(Phase::Installing) => View::Installing(build()),
            _ => View::Downloading(match app.percent {
                Some(percent) => format!("{} · {percent}%", build()),
                None => build(),
            }),
        };
    }
    if let Some(error) = app.error {
        let busy = error == UPDATE_BUSY;
        return View::Failed {
            summary: if busy {
                "App update busy"
            } else if app.ready {
                "Couldn't restart into the update"
            } else {
                "App update failed"
            }
            .into(),
            details: vec![error.to_owned()],
            // Retrying checks the channel again, so every failure can be retried.
            retry: true,
        };
    }
    if app.ready {
        return View::Ready(build());
    }
    if let Some(error) = app.check_error {
        return View::Failed {
            summary: "Couldn't check for app updates".into(),
            details: vec![error.to_owned()],
            retry: true,
        };
    }
    match app.build {
        Some(_) => View::Available(build()),
        None if app.checking => View::Checking,
        None => View::UpToDate(None),
    }
}

/// Which of Downloading → Installing → Restart needed the bar marks. Checking is a preflight
/// and up to date has nothing to show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Bar {
    /// Segments completed (0..=3).
    pub done: u8,
    /// The segment in progress, when one is.
    pub active: Option<u8>,
    /// The segment that failed.
    pub failed: Option<u8>,
}

pub(crate) fn app_bar(view: &View, ready: bool, failed_at: Option<Phase>) -> Option<Bar> {
    let bar = |done, active, failed| {
        Some(Bar {
            done,
            active,
            failed,
        })
    };
    match view {
        View::Downloading(_) => bar(0, Some(0), None),
        View::Installing(_) => bar(1, Some(1), None),
        View::Ready(_) | View::Waiting => bar(3, None, None),
        View::Failed { .. } if ready => bar(2, None, Some(2)),
        View::Failed { .. } => match failed_at? {
            Phase::Downloading => bar(0, None, Some(0)),
            Phase::Installing => bar(1, None, Some(1)),
        },
        View::Checking
        | View::UpToDate(_)
        | View::Available(_)
        | View::Terminal(_)
        | View::Holding
        | View::Updating
        | View::Current(_) => None,
    }
}

/// The Update app button: its label, and whether it does anything now.
pub(crate) fn app_button(view: &View, ready: bool) -> (&'static str, bool) {
    match view {
        View::Checking => ("Checking…", false),
        View::Downloading(_) => ("Downloading…", false),
        View::Installing(_) => ("Installing…", false),
        View::Ready(_) => ("Restart to update", true),
        View::Waiting => ("Waiting for work…", false),
        View::Failed { .. } if ready => ("Restart to update", true),
        View::Failed { .. } => ("Try again", true),
        View::Available(_) => ("Update app", true),
        View::UpToDate(_)
        | View::Current(_)
        | View::Terminal(_)
        | View::Holding
        | View::Updating => ("Check for updates", true),
    }
}

impl Workspace {
    fn backend_status(&self) -> Option<&Result<ForkRuntimeStatus, String>> {
        self.backend_update
            .status_for(self.connection, self.backend_update_channel())
    }

    /// Number shown on the rail badge: app, backend and upstream updates.
    pub(crate) fn update_count(&self) -> usize {
        usize::from(self.release_available.is_some())
            + usize::from(matches!(
                self.backend_status(),
                Some(Ok(status)) if status.target().is_some()
            ))
            + usize::from(self.updates.badge().is_some())
    }

    /// The app's or the backend's channel offers a newer build: new commits on Beta, a new
    /// release on Stable. Upstream review is not an update.
    pub(crate) fn update_offered(&self) -> bool {
        self.release_available.is_some()
            || matches!(self.backend_status(), Some(Ok(status)) if status.target().is_some())
    }

    /// Settings → Updates is the selected page of open Settings.
    pub(crate) fn updates_page_shown(&self) -> bool {
        self.current_overlay() == Some(super::Overlay::Appearance)
            && self.settings_tab == crate::ui::UPDATES_TAB
    }

    /// The sidebar's update key, like each card's button: check the channel again and download
    /// what it offers (never restarting), then show Settings → Updates with the bars.
    pub(crate) fn download_offered_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Open the page without its own refresh: the checks below replace it.
        if self.current_overlay() != Some(super::Overlay::Appearance) {
            self.show(super::Overlay::Appearance, window, cx);
        }
        self.settings_tab = crate::ui::UPDATES_TAB;
        self.settings_focus[crate::ui::UPDATES_TAB].focus(window);

        let app = &self.native_update;
        if app.ready.is_none() && !(app.busy || app.preflight || app.waiting) {
            if self.release_available.is_some() {
                self.update_native_app(cx);
            } else if !app.checking {
                self.restart_release_watch(cx);
            }
        }
        match backend_view(&self.backend_update, self.backend_status()) {
            View::Available(_) => self.check_backend_before_download(cx),
            View::Checking
            | View::Downloading(_)
            | View::Installing(_)
            | View::Updating
            | View::Holding
            | View::Waiting => {}
            // Up to date, staged or failed: report again (a check never downloads).
            View::UpToDate(_)
            | View::Ready(_)
            | View::Current(_)
            | View::Terminal(_)
            | View::Failed { .. } => self.check_backend_update(true, cx),
        }
        self.load_changes(cx);
        cx.notify();
    }

    /// The sidebar key's tooltip follows what a click does now.
    /// None hides the key: nothing is offered, downloading or waiting for a restart.
    /// Upstream review badges never show it.
    pub(crate) fn update_key_hint(&self) -> Option<&'static str> {
        let app = &self.native_update;
        let backend = backend_view(&self.backend_update, self.backend_status());
        if app.preflight
            || app.busy
            || matches!(backend, View::Downloading(_) | View::Installing(_))
        {
            Some("Downloading update…")
        } else if app.ready.is_some() || matches!(backend, View::Ready(_)) {
            Some("Update downloaded · restart in Settings")
        } else if self.update_offered() {
            Some("Download update")
        } else {
            None
        }
    }

    pub(crate) fn check_backend_update(&mut self, force: bool, cx: &mut Context<Self>) {
        // Wait for the connected profile's saved channel before starting an automatic stage.
        if self
            .requests
            .values()
            .any(|operation| matches!(operation, Operation::ReadUiSettings))
        {
            return;
        }
        let channel = self.backend_update_channel();
        let state = &mut self.backend_update;
        if state.connection != self.connection {
            // A new connection forgets the old answer but not an update in progress.
            state.connection = self.connection;
            state.status = None;
            state.checking = false;
            state.checked_channel = None;
            state.next_check = None;
            state.starting = false;
            // A reconnect drops the in-flight download request; the job's own state
            // (polled below) carries on from the backend.
            state.staging = false;
        }
        if state.checking
            || self.gateway.is_none()
            || (!force && state.next_check.is_some_and(|next| Instant::now() < next))
        {
            return;
        }
        if state.checked_channel != Some(channel) {
            state.status = None;
        }
        state.checked_channel = Some(channel);
        state.check_epoch = state.epoch;
        let request = ForkRuntimeCheck {
            channel: channel_arg(channel),
            stage: false,
        };
        self.backend_update.checking = self.call(Operation::BackendCheck, request, cx);
        if !self.backend_update.checking && self.backend_update.updating.is_none() {
            self.backend_update.preflight = false;
            self.backend_update.status =
                Some(Err("Gateway connection cannot accept the check".into()));
        }
    }

    /// The backend button: check then download, restart, or stop waiting to restart.
    fn backend_action(&mut self, cx: &mut Context<Self>) {
        match backend_view(&self.backend_update, self.backend_status()) {
            View::Ready(_) | View::Failed { retry: true, .. } => self.apply_backend_update(cx),
            View::Waiting => {
                let state = &mut self.backend_update;
                if !state.starting {
                    state.requested = None;
                    state.waiting_for_idle = false;
                    state.active.clear();
                }
                cx.notify();
            }
            View::Available(_)
            | View::Failed { .. }
            | View::UpToDate(_)
            | View::Current(_)
            | View::Terminal(_) => self.check_backend_before_download(cx),
            View::Checking
            | View::Downloading(_)
            | View::Installing(_)
            | View::Holding
            | View::Updating => {}
        }
    }

    /// Update backend: never trust the offer on screen. Check the channel again; its answer
    /// decides whether anything downloads (finish_backend_check).
    fn check_backend_before_download(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.backend_update;
        if state.preflight || state.staging {
            return; // a double click
        }
        state.preflight = true;
        state.current = false;
        state.moved = 0;
        state.error = None;
        state.details = false;
        // Discard any check already in flight: it may predate the click.
        state.epoch += 1;
        self.check_backend_update(true, cx);
        cx.notify();
    }

    fn start_backend_stage(&mut self, build: String, cx: &mut Context<Self>) {
        let request = ForkRuntimeStage {
            channel: channel_arg(self.backend_update_channel()),
            build,
        };
        self.backend_update.staging = self.call(Operation::BackendStage, request, cx);
        if !self.backend_update.staging {
            self.backend_update.error = Some("Gateway connection cannot accept the update".into());
        }
    }

    pub(super) fn finish_backend_stage(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let state = &mut self.backend_update;
        let started = reply.decode::<ForkRuntimeStage>();
        match started {
            Ok(started) if started.ok => {
                // The job runs on the backend; checks follow its phases. Keep `staging` until
                // that check lands so the bar never drops back to Update backend meanwhile.
                state.accepted = true;
                state.epoch += 1;
                self.check_backend_update(true, cx);
                self.tick_backend_updates(cx);
            }
            Ok(started) if started.moved && state.moved < 2 => {
                // Published between the check and the download: check again, then take it.
                state.staging = false;
                state.moved += 1;
                state.preflight = true;
                state.epoch += 1;
                self.check_backend_update(true, cx);
            }
            Ok(started) if started.current => {
                state.staging = false;
                state.current = true;
                state.epoch += 1;
                self.check_backend_update(true, cx);
            }
            Ok(started) => {
                state.staging = false;
                state.error = Some(started.message.unwrap_or_else(|| {
                    if started.check_failed {
                        "Couldn't check for backend updates.".into()
                    } else {
                        "The backend refused the download.".into()
                    }
                }));
            }
            Err(error) => {
                state.staging = false;
                state.error = Some(error);
            }
        }
        cx.notify();
    }

    pub(super) fn finish_backend_check(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let channel = self.backend_update_channel();
        self.backend_update.checking = false;
        if self.backend_update.checked_channel != Some(channel) {
            self.check_backend_update(true, cx);
            cx.notify();
            return;
        }
        let reply = reply.decode::<ForkRuntimeCheck>();
        let state = &mut self.backend_update;
        // Ignore a check sent before the last accepted request.
        if state.check_epoch != state.epoch {
            self.check_backend_update(true, cx);
            return;
        }
        let failed = reply.as_ref().map_or(true, |reply| {
            reply.check_failed
                || reply
                    .job
                    .as_ref()
                    .is_some_and(|job| job.state == JobState::Failed)
        });
        state.next_check = Some(Instant::now() + next_check_delay(channel, failed));
        let mut poll = false;
        if let Ok(status) = &reply {
            if let Some(job) = status.job.as_ref().filter(|_| status.cutover_running()) {
                // Started here before a reconnect, or elsewhere: follow it to its result.
                state.updating = Some(job.build.clone());
                state.requested = None;
                state.error = None;
                state
                    .deadline
                    .get_or_insert_with(|| Instant::now() + GIVE_UP);
                poll = true;
            } else if state
                .updating
                .as_deref()
                .is_some_and(|build| status.cutover_settled(build))
            {
                state.updating = None;
                state.deadline = None;
            }
            poll |= status.staging();
        }
        // The accepted download's job is in this answer (the check was sent after it).
        if state.accepted {
            state.accepted = false;
            state.staging = false;
        }
        let download = if state.preflight {
            state.preflight = false;
            match &reply {
                Ok(status) if !status.check_failed && !status.handoff_required => {
                    // Nothing newer: say so instead of offering a download.
                    state.current = status.available.is_none();
                    status.available.clone().filter(|_| {
                        !status
                            .job
                            .as_ref()
                            .is_some_and(|job| job.state == JobState::Running)
                    })
                }
                _ => None,
            }
        } else {
            None
        };
        poll |= download.is_some();
        // The backend restarts during a cutover; keep its last answer meanwhile.
        if !(state.updating.is_some() && reply.is_err()) {
            state.status = Some(reply);
        }
        if let Some(build) = download {
            self.start_backend_stage(build, cx);
        }
        if poll {
            self.tick_backend_updates(cx);
        }
        cx.notify();
    }

    pub(crate) fn backend_update_channel_changed(&mut self, cx: &mut Context<Self>) {
        self.backend_update.status = None;
        self.backend_update.checked_channel = None;
        self.backend_update.error = None;
        if !self.backend_update.starting {
            self.backend_update.requested = None;
        }
        self.check_backend_update(true, cx);
    }

    pub(super) fn apply_backend_update(&mut self, cx: &mut Context<Self>) {
        self.request_backend_update(false, cx);
    }

    /// `force`: the person confirmed that running threads stop now and continue afterwards. It
    /// takes over a restart that is still waiting for them.
    fn request_backend_update(&mut self, force: bool, cx: &mut Context<Self>) {
        self.backend_update.confirm_force = false;
        cx.notify();
        let Some(Ok(status)) = self.backend_status() else {
            return;
        };
        let Some(build) = status.current.as_ref().filter(|_| status.handoff_required) else {
            return;
        };
        let request = ForkRuntimeUpdate {
            channel: channel_arg(self.backend_update_channel()),
            build: build.clone(),
            force,
        };
        let state = &mut self.backend_update;
        if state.updating.is_some() || (!force && (state.starting || state.requested.is_some())) {
            return;
        }
        state.error = None;
        state.details = false;
        state.waiting_for_idle = false;
        state.active.clear();
        state.requested = Some(request);
        self.start_backend_update(cx);
        self.tick_backend_updates(cx);
        cx.notify();
    }

    /// Ask the backend to cut over once no chat here has work in flight.
    fn start_backend_update(&mut self, cx: &mut Context<Self>) {
        if self.backend_update.starting {
            return;
        }
        let Some(request) = self.backend_update.requested.clone() else {
            return;
        };
        if !request.force && self.tabs.iter().any(|tile| tile.prevents_update_restart()) {
            return;
        }
        // Disconnected: stay waiting and try again on the next tick.
        self.backend_update.starting = self.call(Operation::BackendApply, request, cx);
    }

    pub(super) fn finish_backend_apply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let channel = channel_arg(self.backend_update_channel());
        let state = &mut self.backend_update;
        state.starting = false;
        match reply.decode::<ForkRuntimeUpdate>() {
            Ok(started) if started.ok => {
                let Some(request) = state.requested.take() else {
                    return;
                };
                state.epoch += 1;
                state.active.clear();
                state.updating = Some(request.build);
                state.deadline = Some(Instant::now() + GIVE_UP);
                self.check_backend_update(true, cx);
            }
            // The backend has turns in flight: keep waiting.
            Ok(started) if started.waiting => {
                state.waiting_for_idle = true;
                state.active = started.active;
                if state
                    .requested
                    .as_ref()
                    .is_some_and(|request| request.channel != channel)
                {
                    state.requested = None;
                }
            }
            // The click's fresh check found a newer release: refresh so it stages instead.
            Ok(started) if started.moved => {
                state.requested = None;
                state.error = None;
                self.check_backend_update(true, cx);
            }
            Ok(started) => {
                state.requested = None;
                state.error = Some(
                    started
                        .message
                        .unwrap_or_else(|| "The backend refused the update.".into()),
                );
            }
            Err(error) => {
                state.requested = None;
                state.error = Some(error);
            }
        }
        cx.notify();
    }

    fn restart_backend(&mut self, cx: &mut Context<Self>) {
        self.backend_update.confirm_restart = false;
        cx.notify();
        if self.backend_update.starting || self.backend_update.updating.is_some() {
            return;
        }
        self.backend_update.error = None;
        self.backend_update.restarted = None;
        self.backend_update.starting = self.call(
            Operation::BackendRestart,
            BackendRestart { latest: true },
            cx,
        );
        if !self.backend_update.starting {
            self.backend_update.error = Some("Gateway connection cannot accept the restart".into());
        }
    }

    pub(super) fn finish_backend_restart(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let connection = self.connection;
        let state = &mut self.backend_update;
        state.starting = false;
        match reply.decode::<BackendRestart>() {
            Ok(started) if started.ok => match (started.action, started.build) {
                (RestartAction::Switch, Some(build)) => {
                    state.epoch += 1;
                    state.updating = Some(build);
                    state.deadline = Some(Instant::now() + GIVE_UP);
                    self.check_backend_update(true, cx);
                    self.tick_backend_updates(cx);
                }
                (RestartAction::Restart | RestartAction::Switch, _) => {
                    state.restarted = Some((started.before, connection));
                }
            },
            Ok(started) => {
                state.error = Some(
                    started
                        .message
                        .unwrap_or_else(|| "The backend refused the restart.".into()),
                );
            }
            Err(error) => state.error = Some(error),
        }
        cx.notify();
    }

    fn tick_backend_updates(&mut self, cx: &mut Context<Self>) {
        if self.backend_update.ticking {
            return;
        }
        self.backend_update.ticking = true;
        let machine = self.machines.registry.active.clone();
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let more = app.update(cx, |app, cx| {
                    app.machines.registry.active == machine && app.tick_backend_update(cx)
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn tick_backend_update(&mut self, cx: &mut Context<Self>) -> bool {
        let staging = self.backend_update.accepted
            || matches!(self.backend_status(), Some(Ok(status)) if status.staging());
        let state = &mut self.backend_update;
        if state.requested.is_none() && state.updating.is_none() && !staging {
            state.ticking = false;
            return false;
        }
        if state.updating.is_some() || staging {
            if state
                .deadline
                .is_some_and(|deadline| Instant::now() > deadline)
            {
                state.updating = None;
                state.deadline = None;
                state.ticking = false;
                state.error =
                    Some("The backend update is taking too long. Check the backend host.".into());
                cx.notify();
                return false;
            }
            self.check_backend_update(true, cx);
        } else {
            self.start_backend_update(cx);
        }
        cx.notify();
        true
    }

    pub(crate) fn update_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();

        let backend = backend_view(&self.backend_update, self.backend_status());
        let failed_at =
            backend_failed_at(self.backend_status())
                .or(self.backend_update.error.as_ref().map(|_| 2).filter(
                |_| matches!(self.backend_status(), Some(Ok(status)) if status.handoff_required),
            ));
        rows.push(self.update_card(
            "Backend",
            "update-backend",
            &backend,
            backend_button(&backend),
            backend_bar(&backend, failed_at),
            self.backend_waiting_lines(&backend),
            self.backend_update.details,
            |app, cx| app.backend_action(cx),
            |app| &mut app.backend_update.details,
            self.interrupt_controls(&backend, palette, cx),
            palette,
            cx,
        ));

        let app = &self.native_update;
        let ready = app.ready.is_some();
        let view = app_view(AppFacts {
            build: app
                .release
                .as_ref()
                .map(|release| release.identity.build_id.as_str()),
            ready,
            busy: app.busy,
            phase: app.phase,
            percent: app.percent,
            waiting: app.waiting,
            preflight: app.preflight,
            checking: app.checking,
            error: app.error.as_deref(),
            check_error: app.check_error.as_deref(),
        });
        rows.push(self.update_card(
            "App",
            "update-app",
            &view,
            app_button(&view, ready),
            app_bar(&view, ready, app.failed_at),
            Vec::new(),
            app.details,
            |app, cx| app.update_native_app(cx),
            |app| &mut app.native_update.details,
            (None, None),
            palette,
            cx,
        ));

        // Hermes upstream changes (the existing review chat).
        if let Some(count) = self.updates.badge() {
            rows.push(
                column()
                    .gap(px(6.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .bg(palette.ink.opacity(0.03))
                    .child(
                        row()
                            .justify_between()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Upstream"))
                            .child(
                                muted(format!("{count} new"), palette)
                                    .text_size(crate::theme::scaled(12.)),
                            ),
                    )
                    .child(muted(
                        "Changes from Nous Research's Hermes are waiting for review.",
                        palette,
                    ))
                    .child(
                        row().child(
                            button("update-upstream", "Review changes", palette)
                                .children(crate::probe::region(
                                    &self.probe,
                                    "update-upstream",
                                    None,
                                ))
                                .on_click(
                                    cx.listener(|app, _, window, cx| app.open_updates(window, cx)),
                                ),
                        ),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    /// Force update or Restart backend beside the card's button, and below it the question it asks first.
    fn interrupt_controls(
        &self,
        view: &View,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let status = self
            .backend_status()
            .and_then(|status| status.as_ref().ok());
        let ask = if force_offered(view) {
            Interrupt {
                id: "force-update",
                label: "Force update…",
                question: "Stop running threads and update now?".into(),
                consequence: "Every running thread stops, the backend updates and restarts, and those threads \
                              continue on their own afterwards. A release, migration or install that is under \
                              way finishes first.",
                confirm: "Stop threads and update",
                open: |state| &mut state.confirm_force,
                go: |app, cx| app.request_backend_update(true, cx),
            }
        } else if let Some(status) = status.filter(|status| restart_offered(view, status)) {
            Interrupt {
                id: "restart-backend",
                label: "Restart backend…",
                question: restart_question(status),
                consequence: "Every running thread stops now and continues on its own once the backend is back.",
                confirm: "Restart now",
                open: |state| &mut state.confirm_restart,
                go: |app, cx| app.restart_backend(cx),
            }
        } else {
            return (None, None);
        };
        let Interrupt { id, open, go, .. } = ask;
        let region = |part: &str| crate::probe::region(&self.probe, format!("{id}{part}"), None);
        let asking = match id {
            "force-update" => self.backend_update.confirm_force,
            _ => self.backend_update.confirm_restart,
        };
        if !asking {
            let ask = button(id, ask.label, palette)
                .flex_none()
                .relative()
                .children(region(""))
                .on_click(cx.listener(move |app, _, _, cx| {
                    *open(&mut app.backend_update) = true;
                    cx.notify();
                }));
            return (Some(ask.into_any_element()), None);
        }
        let question = column()
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(6.))
            .bg(palette.error.opacity(0.08))
            .relative()
            .children(region("-confirm"))
            .child(
                div()
                    .text_size(crate::theme::scaled(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(ask.question),
            )
            .child(muted(ask.consequence, palette).text_size(crate::theme::scaled(12.)))
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        button(SharedString::from(format!("{id}-go")), ask.confirm, palette)
                            .relative()
                            .bg(palette.error.opacity(0.14))
                            .text_color(palette.error)
                            .children(region("-go"))
                            .on_click(cx.listener(move |app, _, _, cx| go(app, cx))),
                    )
                    .child(
                        button(
                            SharedString::from(format!("{id}-cancel")),
                            "Cancel",
                            palette,
                        )
                        .relative()
                        .children(region("-cancel"))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            *open(&mut app.backend_update) = false;
                            cx.notify();
                        })),
                    ),
            );
        (None, Some(question.into_any_element()))
    }

    /// While Restart backend waits: what is still running, here and on the backend. While a force
    /// update holds, the threads holding it; after one, what became of the threads it stopped.
    fn backend_waiting_lines(&self, view: &View) -> Vec<String> {
        let job = match self.backend_status() {
            Some(Ok(status)) => status.job.as_ref(),
            _ => None,
        };
        if *view == View::Holding {
            let mut lines = vec!["The update starts when this finishes:".to_owned()];
            lines.extend(
                job.iter()
                    .flat_map(|job| &job.holding)
                    .map(|line| format!("• {line}")),
            );
            return lines;
        }
        if let Some((before, asked_on)) = &self.backend_update.restarted
            && !matches!(view, View::Waiting | View::Updating)
        {
            return match self.backend_status() {
                Some(Ok(status)) if self.connection != *asked_on => vec![restarted_line(
                    before.as_deref(),
                    status.running_commit.as_deref(),
                )],
                _ => vec!["Restarting the backend…".into()],
            };
        }
        if *view != View::Waiting {
            return if *view == View::Updating {
                Vec::new()
            } else {
                force_result_lines(job)
            };
        }
        waiting_lines(
            &self.backend_update.active,
            self.tabs
                .iter()
                .filter(|tile| tile.prevents_update_restart())
                .count(),
        )
    }

    /// One status line and action, with a disclosure for failure details.
    #[allow(clippy::too_many_arguments)]
    fn update_card(
        &self,
        title: &'static str,
        id: &'static str,
        view: &View,
        (label, enabled): (&'static str, bool),
        bar: Option<Bar>,
        notes: Vec<String>,
        details_open: bool,
        update: fn(&mut Self, &mut Context<Self>),
        details: fn(&mut Self) -> &mut bool,
        (beside, below): (Option<AnyElement>, Option<AnyElement>),
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let failure = match view {
            View::Failed { details, .. } if !details.is_empty() => Some(details.clone()),
            View::Checking
            | View::UpToDate(_)
            | View::Available(_)
            | View::Terminal(_)
            | View::Downloading(_)
            | View::Installing(_)
            | View::Ready(_)
            | View::Waiting
            | View::Holding
            | View::Updating
            | View::Current(_)
            | View::Failed { .. } => None,
        };
        column()
            .gap(px(6.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(palette.ink.opacity(0.03))
            .child(
                // The line is never broken to make room for the buttons: they go below it.
                row()
                    .flex_wrap()
                    .gap_x(px(12.))
                    .gap_y(px(4.))
                    .child(
                        div().flex_auto().max_w_full().child(
                            muted(view.line(title), palette)
                                .relative()
                                .when(matches!(view, View::Failed { .. }), |line| {
                                    line.text_color(palette.error)
                                })
                                .children(crate::probe::region(
                                    &self.probe,
                                    format!("{id}-state-{}", view.key()),
                                    None,
                                )),
                        ),
                    )
                    .child(
                        row().flex_none().ml_auto().children(beside).child(
                            button(id, label, palette)
                                .flex_none()
                                .relative()
                                .children(crate::probe::region(&self.probe, id, None))
                                .when(!enabled, |b| b.opacity(0.5).cursor_default())
                                .when(enabled, |b| {
                                    b.on_click(cx.listener(move |app, _, _, cx| update(app, cx)))
                                }),
                        ),
                    ),
            )
            .children(below)
            .when_some(bar, |card, bar| {
                card.child(stage_bar(id, bar, palette, &self.probe))
            })
            .when(!notes.is_empty(), |card| {
                card.child(
                    column()
                        .gap(px(2.))
                        .relative()
                        .children(crate::probe::region(
                            &self.probe,
                            format!("{id}-active"),
                            None,
                        ))
                        .children(
                            notes.into_iter().map(|line| {
                                muted(line, palette).text_size(crate::theme::scaled(12.))
                            }),
                        ),
                )
            })
            .when_some(failure, |card, lines| {
                let toggle = format!("{id}-details");
                card.child(
                    row().child(
                        button(
                            SharedString::from(toggle.clone()),
                            if details_open {
                                "Hide details"
                            } else {
                                "Details"
                            },
                            palette,
                        )
                        .h(px(22.))
                        .px(px(6.))
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.muted)
                        .relative()
                        .children(crate::probe::region(&self.probe, toggle, None))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let open = details(app);
                            *open = !*open;
                            cx.notify();
                        })),
                    ),
                )
                .when(details_open, |card| {
                    card.child(
                        column()
                            .gap(px(2.))
                            .p(px(8.))
                            .rounded(px(4.))
                            .bg(palette.ink.opacity(0.04))
                            .children(lines.into_iter().map(|line| {
                                muted(line, palette)
                                    .text_size(crate::theme::scaled(12.))
                                    .font_family("JetBrains Mono")
                            })),
                    )
                })
            })
            .into_any_element()
    }
}

/// Restarting would interrupt work, so the restart waits; say exactly what for.
fn waiting_lines(active: &[String], local: usize) -> Vec<String> {
    let chats = match local {
        0 => None,
        1 => Some("1 chat here is mid-turn".to_owned()),
        n => Some(format!("{n} chats here are mid-turn")),
    };
    if active.is_empty() {
        return vec![match chats {
            Some(chats) => format!("Restarts when it can: {chats}."),
            None => "Restarts when the backend's running work finishes.".into(),
        }];
    }
    let mut lines = vec!["Restarts when this work finishes:".to_owned()];
    lines.extend(active.iter().map(|line| format!("• {line}")));
    lines.extend(chats.map(|chats| format!("• {chats}")));
    lines
}

const STAGES: [&str; 3] = ["Downloading", "Installing", "Restart needed"];

/// Downloading → Installing → Restart needed. A finished segment fills once as its stage
/// ends; the running one carries a soft travelling glint instead of an invented percentage.
fn stage_bar(
    id: &'static str,
    bar: Bar,
    palette: Palette,
    probe: &Option<crate::probe::Probe>,
) -> AnyElement {
    let still = crate::shell_widgets::reduced_motion();
    let ink = palette.brand_ink;
    let segments = (0..3u8).map(|ix| {
        let done = ix < bar.done;
        let active = bar.active == Some(ix);
        let failed = bar.failed == Some(ix);
        let track = div()
            .relative()
            .h(px(4.))
            .w_full()
            .rounded_full()
            .overflow_hidden()
            .bg(palette.ink.opacity(if palette.dark { 0.12 } else { 0.08 }));
        let fill = || div().absolute().top_0().left_0().h_full().rounded_full();
        let track = if done {
            let solid = fill().bg(ink);
            // The stage just finished: grow into place once (keyed by how far the bar got).
            track.child(if still {
                solid.w_full().into_any_element()
            } else {
                solid
                    .with_animation(
                        SharedString::from(format!("{id}-fill-{ix}")),
                        Animation::new(Duration::from_millis(if ix == 2 { 420 } else { 280 }))
                            .with_easing(ease_out_quint()),
                        |el, t| el.w(relative(t)),
                    )
                    .into_any_element()
            })
        } else if failed {
            track.child(fill().w_full().bg(palette.error.opacity(0.75)))
        } else if active && still {
            track.child(fill().w_full().bg(ink.opacity(0.4)))
        } else if active {
            track.bg(ink.opacity(0.16)).child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(relative(0.4))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(ink.opacity(0.), 0.),
                        linear_color_stop(ink.opacity(0.9), 1.),
                    ))
                    .with_animation(
                        SharedString::from(format!("{id}-glint-{ix}")),
                        Animation::new(Duration::from_millis(1300))
                            .repeat()
                            .with_easing(ease_in_out),
                        |el, t| el.left(relative(-0.4 + 1.4 * t)),
                    ),
            )
        } else {
            track
        };
        let current = active || failed || (ix == 2 && bar.done == 3);
        let label = div()
            .text_size(crate::theme::scaled(11.))
            .text_color(if failed {
                palette.error
            } else if current {
                palette.ink
            } else {
                palette.muted
            })
            .when(current, |l| l.font_weight(FontWeight::MEDIUM))
            .child(if done && ix < 2 {
                format!("✓ {}", STAGES[ix as usize])
            } else {
                STAGES[ix as usize].to_owned()
            });
        let state = if failed {
            "failed"
        } else if done {
            "done"
        } else if active {
            "active"
        } else {
            "pending"
        };
        column()
            .flex_1()
            .min_w_0()
            .gap(px(5.))
            .relative()
            .child(track)
            .child(label)
            .children(crate::probe::region(
                probe,
                format!("{id}-stage-{ix}-{state}"),
                None,
            ))
    });
    let row = row()
        .gap(px(6.))
        .pt(px(4.))
        .items_start()
        .children(segments);
    // Arriving at Restart needed lifts the whole bar once: a small, finished-feeling beat.
    if bar.done == 3 && !still {
        row.with_animation(
            SharedString::from(format!("{id}-arrive")),
            Animation::new(Duration::from_millis(520)).with_easing(ease_out_quint()),
            |el, t| el.opacity(0.55 + 0.45 * t),
        )
        .into_any_element()
    } else {
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui::*` also exports gpui's `test` attribute, which expands back into
    // `#[test]` and recurses forever; pin the standard one.
    use std::prelude::v1::test;

    fn status(json: serde_json::Value) -> Option<Result<ForkRuntimeStatus, String>> {
        Some(Ok(serde_json::from_value(json).expect("status")))
    }

    fn view(state: &State, status: &Option<Result<ForkRuntimeStatus, String>>) -> View {
        backend_view(state, status.as_ref())
    }

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn short_builds_name_the_commit_or_the_stable_stamp() {
        assert_eq!(short_build(COMMIT), "0123456");
        assert_eq!(short_build("20261211.0715-bbbbbbbbbbbb"), "20261211.0715");
        assert_eq!(short_build("dev"), "dev");
    }

    #[test]
    fn backend_maps_check_and_job_to_one_line() {
        let idle = State::default();
        assert_eq!(view(&idle, &None), View::Checking);
        let current = status(serde_json::json!({"running_commit": COMMIT, "message": "ok"}));
        assert_eq!(
            view(&idle, &current).line("Backend"),
            "Backend up to date · 0123456"
        );

        let staging = status(serde_json::json!({
            "available": COMMIT, "message": "",
            "job": {"action": "stage", "build": COMMIT, "state": "running"},
        }));
        assert_eq!(view(&idle, &staging), View::Downloading("0123456".into()));
        assert_eq!(
            backend_button(&view(&idle, &staging)),
            ("Downloading…", false)
        );
        let installing = status(serde_json::json!({
            "available": COMMIT, "message": "",
            "job": {"action": "stage", "build": COMMIT, "state": "running", "phase": "installing"},
        }));
        assert_eq!(view(&idle, &installing), View::Installing("0123456".into()));
        // Offered but not downloaded: the click checks first.
        let offered = status(serde_json::json!({"available": COMMIT, "message": ""}));
        assert_eq!(view(&idle, &offered), View::Available("0123456".into()));
        assert_eq!(
            backend_button(&view(&idle, &offered)),
            ("Update backend", true)
        );
        assert_eq!(backend_bar(&view(&idle, &offered), None), None);

        let ready = status(serde_json::json!({
            "current": COMMIT, "handoff_required": true, "message": "",
            "job": {"action": "stage", "build": COMMIT, "state": "done"},
        }));
        let shown = view(&idle, &ready);
        assert_eq!(shown, View::Ready("0123456".into()));
        assert_eq!(shown.line("Backend"), "Backend update ready: 0123456");
        assert_eq!(backend_button(&shown), ("Restart backend", true));

        let failed = status(serde_json::json!({
            "current": COMMIT, "handoff_required": true, "message": "",
            "job": {"action": "cutover", "build": COMMIT, "state": "failed",
                    "error": "did not verify", "log": ["systemctl --user start"]},
        }));
        match view(&idle, &failed) {
            View::Failed {
                summary,
                details,
                retry,
            } => {
                assert_eq!(summary, "Backend update failed");
                assert_eq!(details, ["did not verify", "systemctl --user start"]);
                assert!(retry);
            }
            other @ View::Checking
            | other @ View::UpToDate(_)
            | other @ View::Available(_)
            | other @ View::Terminal(_)
            | other @ View::Downloading(_)
            | other @ View::Installing(_)
            | other @ View::Ready(_)
            | other @ View::Waiting
            | other @ View::Holding
            | other @ View::Updating
            | other @ View::Current(_) => panic!("expected a failure, got {other:?}"),
        }

        let stage_failed = status(serde_json::json!({
            "available": COMMIT,
            "job": {"action": "stage", "build": COMMIT, "state": "failed", "error": "build failed"},
        }));
        assert_eq!(
            view(&idle, &stage_failed).line("Backend"),
            "Backend update download failed"
        );
        assert_eq!(
            backend_button(&view(&idle, &stage_failed)),
            ("Try again", true)
        );
        assert_eq!(
            backend_failed_at(stage_failed.as_ref()),
            Some(0),
            "a stage with no phase failed while downloading"
        );

        // An older failure does not hide a newer staged release.
        let moved = status(serde_json::json!({
            "current": "f".repeat(40), "handoff_required": true,
            "job": {"action": "stage", "build": COMMIT, "state": "failed"},
        }));
        assert_eq!(view(&idle, &moved), View::Ready("fffffff".into()));

        let unchecked = status(serde_json::json!({"check_failed": true, "message": "offline"}));
        assert!(matches!(
            view(&idle, &unchecked),
            View::Failed { retry: false, .. }
        ));
        assert!(matches!(
            view(&idle, &Some(Err("gateway_read_failed".into()))),
            View::Failed { retry: false, .. }
        ));
    }

    #[test]
    fn force_update_is_a_separate_choice_and_reports_its_threads() {
        let request = |force| {
            serde_json::to_value(ForkRuntimeUpdate {
                channel: "beta",
                build: COMMIT.into(),
                force,
            })
            .unwrap()
        };
        assert_eq!(request(true)["force"], true);
        assert_eq!(request(false).get("force"), None);
        for (shown, offered) in [
            (View::Ready("a".into()), true),
            (View::Waiting, true),
            (View::Holding, false),
            (View::Updating, false),
            (View::UpToDate(None), false),
            (View::Available("a".into()), false),
        ] {
            assert_eq!(force_offered(&shown), offered, "{shown:?}");
        }

        let job = |fields: serde_json::Value| {
            let mut job = serde_json::json!({"action": "cutover", "build": COMMIT, "force": true});
            job.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            status(serde_json::json!({"current": COMMIT, "running_commit": COMMIT, "job": job}))
        };
        let idle = State::default();
        let holding = job(serde_json::json!({"state": "running", "waiting": true,
            "holding": ["Erica: Ship it is partway through a release (gh release create v1)"]}));
        assert_eq!(view(&idle, &holding), View::Holding);

        let lines = |status: &Option<Result<ForkRuntimeStatus, String>>| {
            force_result_lines(status.as_ref().unwrap().as_ref().unwrap().job.as_ref())
        };
        let previous = "f".repeat(40);
        let done = job(
            serde_json::json!({"state": "done", "result": {"previous": previous,
            "rolled_back": false, "continued": ["Erica: Ship it", "Paula: Core"],
            "not_continued": ["Old chat"], "routines_stopped": ["Nightly digest"]}}),
        );
        assert_eq!(
            lines(&done),
            [
                "Updated from fffffff to 0123456.",
                "2 threads continued:",
                "• Erica: Ship it",
                "• Paula: Core",
                "1 thread did not continue. Send a message there to go on:",
                "• Old chat",
                "Routines cut off: Nightly digest.",
            ]
        );
        let back = job(serde_json::json!({"state": "failed", "error": "x",
            "result": {"previous": previous, "rolled_back": true, "continued": ["Erica: Ship it"]}}));
        assert_eq!(
            lines(&back)[0],
            "0123456 didn't start properly, so fffffff is back."
        );
        assert!(lines(&job(serde_json::json!({"state": "done"}))).is_empty());
    }

    #[test]
    fn restart_is_one_action_that_names_both_builds() {
        let parse = |json| serde_json::from_value::<ForkRuntimeStatus>(json).unwrap();
        let same = parse(serde_json::json!({"running_commit": COMMIT, "can_restart": true}));
        let newer = parse(serde_json::json!({
            "running_commit": COMMIT, "can_restart": true, "staged": "f".repeat(40)}));
        assert_eq!(restart_question(&same), "Restart the backend on 0123456?");
        assert_eq!(
            restart_question(&newer),
            "Restart and switch from 0123456 to fffffff?"
        );
        assert!(restart_offered(&View::UpToDate(None), &same));
        assert!(restart_offered(&View::Available("f".into()), &newer));
        // A selected update has its own restart, and an older backend has no such action.
        assert!(!restart_offered(&View::Ready("f".into()), &newer));
        assert!(!restart_offered(&View::Updating, &newer));
        let older = parse(serde_json::json!({"running_commit": COMMIT}));
        assert!(!restart_offered(&View::UpToDate(None), &older));
        assert_eq!(
            restarted_line(Some(COMMIT), Some(COMMIT)),
            "Restarted. Build before: 0123456. Build now: 0123456."
        );
        let reply: RestartStarted = serde_json::from_value(serde_json::json!({
            "ok": true, "action": "switch", "before": COMMIT, "build": "f".repeat(40)}))
        .unwrap();
        assert_eq!(reply.action, RestartAction::Switch);
    }

    #[test]
    fn backend_local_progress_wins_over_the_last_check() {
        let ready = status(serde_json::json!({"current": COMMIT, "handoff_required": true}));
        let waiting = State {
            requested: Some(ForkRuntimeUpdate {
                channel: "beta",
                build: COMMIT.into(),
                force: false,
            }),
            ..State::default()
        };
        assert_eq!(view(&waiting, &ready), View::Waiting);
        assert_eq!(
            View::Waiting.line("Backend"),
            "Waiting for active work to finish"
        );
        let updating = State {
            updating: Some(COMMIT.into()),
            ..State::default()
        };
        assert_eq!(view(&updating, &ready), View::Updating);
        // The backend is restarting, so its check fails; the update is still in progress.
        assert_eq!(view(&updating, &Some(Err("gone".into()))), View::Updating);
        let refused = State {
            error: Some("Start hermes-dashboard.service".into()),
            ..State::default()
        };
        assert!(matches!(
            view(&refused, &ready),
            View::Failed { retry: true, .. }
        ));
        // A cutover the backend reports running shows as updating even after a reconnect.
        let running = status(serde_json::json!({
            "current": COMMIT, "handoff_required": true,
            "job": {"action": "cutover", "build": COMMIT, "state": "running"},
        }));
        assert_eq!(view(&refused, &running), View::Updating);
        let busy = status(serde_json::json!({
            "current": COMMIT, "handoff_required": true,
            "job": {"action": "cutover", "build": COMMIT, "state": "running", "waiting": true},
        }));
        assert_eq!(view(&updating, &busy), View::Waiting);
        assert_eq!(backend_button(&View::Waiting), ("Cancel restart", true));
        assert_eq!(backend_button(&View::Updating), ("Restarting…", false));
    }

    #[test]
    fn backend_click_checks_first_and_reports_what_it_found() {
        let offered = status(serde_json::json!({"available": COMMIT}));
        let checking = State {
            preflight: true,
            ..State::default()
        };
        // Checking is a preflight: no bar, button disabled.
        assert_eq!(view(&checking, &offered), View::Checking);
        assert_eq!(backend_bar(&View::Checking, None), None);
        assert_eq!(backend_button(&View::Checking), ("Checking…", false));
        // The download request is in flight before the job shows up: already Downloading.
        let requested = State {
            staging: true,
            ..State::default()
        };
        assert_eq!(
            view(&requested, &offered),
            View::Downloading("0123456".into())
        );
        // The click's check found nothing newer.
        let current = State {
            current: true,
            ..State::default()
        };
        let none = status(serde_json::json!({"running_commit": COMMIT}));
        assert_eq!(
            view(&current, &none).line("Backend"),
            "Checked: backend is up to date · 0123456"
        );
    }

    #[test]
    fn backend_bar_follows_the_job() {
        let at = |done, active, failed| {
            Some(Bar {
                done,
                active,
                failed,
            })
        };
        assert_eq!(
            backend_bar(&View::Downloading("x".into()), None),
            at(0, Some(0), None)
        );
        assert_eq!(
            backend_bar(&View::Installing("x".into()), None),
            at(1, Some(1), None)
        );
        for view in [View::Ready("x".into()), View::Waiting, View::Updating] {
            assert_eq!(backend_bar(&view, None), at(3, None, None));
        }
        let failed = View::Failed {
            summary: String::new(),
            details: vec![],
            retry: false,
        };
        assert_eq!(backend_bar(&failed, Some(1)), at(1, None, Some(1)));
        assert_eq!(backend_bar(&failed, Some(2)), at(2, None, Some(2)));
        assert_eq!(backend_bar(&failed, None), None);
        let parse = |json| {
            Some(Ok(
                serde_json::from_value::<ForkRuntimeStatus>(json).unwrap()
            ))
        };
        let cutover = parse(serde_json::json!({
            "job": {"action": "cutover", "build": COMMIT, "state": "failed"}}));
        assert_eq!(backend_failed_at(cutover.as_ref()), Some(2));
        let install = parse(serde_json::json!({
            "job": {"action": "stage", "build": COMMIT, "state": "failed", "phase": "installing"}}));
        assert_eq!(backend_failed_at(install.as_ref()), Some(1));
    }

    #[test]
    fn waiting_names_the_work_a_restart_would_interrupt() {
        assert_eq!(
            waiting_lines(&["Refactor the sidebar (agent turn)".into()], 2),
            [
                "Restarts when this work finishes:",
                "• Refactor the sidebar (agent turn)",
                "• 2 chats here are mid-turn"
            ]
        );
        assert_eq!(
            waiting_lines(&[], 1),
            ["Restarts when it can: 1 chat here is mid-turn."]
        );
    }

    #[test]
    fn cutover_settles_on_its_job_or_the_matching_running_commit() {
        let parse = |json| serde_json::from_value::<ForkRuntimeStatus>(json).unwrap();
        let running = parse(serde_json::json!({
            "current": COMMIT, "handoff_required": true,
            "job": {"action": "cutover", "build": COMMIT, "state": "running"},
        }));
        assert!(running.cutover_running() && !running.cutover_settled(COMMIT));
        let done = parse(serde_json::json!({
            "job": {"action": "cutover", "build": COMMIT, "state": "done"},
        }));
        assert!(done.cutover_settled(COMMIT));
        assert!(!done.cutover_settled("older"));
        let staging = parse(serde_json::json!({
            "available": COMMIT,
            "job": {"action": "stage", "build": COMMIT, "state": "running"},
        }));
        assert!(!staging.cutover_settled(COMMIT));
        let reconnected = parse(
            serde_json::json!({"current": COMMIT, "running_commit": COMMIT, "selected_commit": COMMIT}),
        );
        assert!(reconnected.cutover_settled(COMMIT));
        assert!(!parse(serde_json::json!({"check_failed": true})).cutover_settled(COMMIT));
    }

    #[test]
    fn a_checkout_backend_names_its_command_instead_of_offering_a_download() {
        let reply = Ok(serde_json::from_value::<ForkRuntimeStatus>(
            serde_json::json!({"running_commit": COMMIT, "terminal_command": "pantheon update"}),
        )
        .unwrap());
        let shown = backend_view(&State::default(), Some(&reply));
        assert_eq!(shown, View::Terminal("pantheon update".into()));
        assert!(shown.line("Backend").ends_with("run: pantheon update"));
        assert_eq!(backend_button(&shown), ("Check for updates", true));
    }

    #[test]
    fn app_button_follows_the_real_state() {
        let build = Some("20261211.0715-bbbbbbbbbbbb");
        let shown = |facts: AppFacts| {
            let ready = facts.ready;
            let view = app_view(facts);
            let (label, enabled) = app_button(&view, ready);
            (view, label, enabled)
        };
        // Nothing found: the button checks; it never claims a download.
        assert_eq!(
            shown(AppFacts::default()),
            (View::UpToDate(None), "Check for updates", true)
        );
        // A background check only offers; nothing downloads until the click.
        assert_eq!(
            shown(AppFacts {
                build,
                ..AppFacts::default()
            }),
            (View::Available("20261211.0715".into()), "Update app", true)
        );
        // The click's preflight wins over a stale offer and blocks a second click.
        assert_eq!(
            shown(AppFacts {
                build,
                preflight: true,
                ..AppFacts::default()
            }),
            (View::Checking, "Checking…", false)
        );
        let busy = |phase| AppFacts {
            build,
            busy: true,
            phase,
            ..AppFacts::default()
        };
        assert_eq!(
            shown(busy(Some(Phase::Downloading))),
            (
                View::Downloading("20261211.0715".into()),
                "Downloading…",
                false
            )
        );
        let moving = app_view(AppFacts {
            percent: Some(34),
            ..busy(Some(Phase::Downloading))
        });
        assert_eq!(
            moving.line("App"),
            "Downloading app update: 20261211.0715 · 34%"
        );
        assert_eq!(
            shown(busy(Some(Phase::Installing))),
            (
                View::Installing("20261211.0715".into()),
                "Installing…",
                false
            )
        );
        let ready = shown(AppFacts {
            build,
            ready: true,
            ..AppFacts::default()
        });
        assert_eq!(
            ready,
            (
                View::Ready("20261211.0715".into()),
                "Restart to update",
                true
            )
        );
        assert_eq!(ready.0.line("App"), "App update ready: 20261211.0715");
        assert_eq!(
            shown(AppFacts {
                build,
                ready: true,
                waiting: true,
                ..AppFacts::default()
            }),
            (View::Waiting, "Waiting for work…", false)
        );
        // Failures are retryable; a ready update retries the restart, others check again.
        let (view, label, enabled) = shown(AppFacts {
            build,
            error: Some("checksum"),
            ..AppFacts::default()
        });
        assert!(matches!(view, View::Failed { retry: true, .. }));
        assert_eq!((label, enabled), ("Try again", true));
        let (view, label, _) = shown(AppFacts {
            build,
            ready: true,
            error: Some("restart failed"),
            ..AppFacts::default()
        });
        assert_eq!(view.line("App"), "Couldn't restart into the update");
        assert_eq!(label, "Restart to update");
        let (view, label, _) = shown(AppFacts {
            build,
            error: Some(UPDATE_BUSY),
            ..AppFacts::default()
        });
        assert_eq!(view.line("App"), "App update busy");
        assert_eq!(label, "Try again");
        let (view, label, _) = shown(AppFacts {
            check_error: Some("offline"),
            ..AppFacts::default()
        });
        assert_eq!(view.line("App"), "Couldn't check for app updates");
        assert_eq!(label, "Try again");
    }

    #[test]
    fn bar_has_three_stages_and_checking_is_not_one() {
        let b = "x".to_owned();
        let bar = |done, active, failed| {
            Some(Bar {
                done,
                active,
                failed,
            })
        };
        assert_eq!(app_bar(&View::Checking, false, None), None);
        assert_eq!(app_bar(&View::UpToDate(None), false, None), None);
        assert_eq!(app_bar(&View::Available(b.clone()), false, None), None);
        assert_eq!(
            app_bar(&View::Downloading(b.clone()), false, None),
            bar(0, Some(0), None)
        );
        assert_eq!(
            app_bar(&View::Installing(b.clone()), false, None),
            bar(1, Some(1), None)
        );
        assert_eq!(
            app_bar(&View::Ready(b.clone()), true, None),
            bar(3, None, None)
        );
        assert_eq!(app_bar(&View::Waiting, true, None), bar(3, None, None));
        let failed = View::Failed {
            summary: String::new(),
            details: vec![],
            retry: true,
        };
        assert_eq!(
            app_bar(&failed, false, Some(Phase::Downloading)),
            bar(0, None, Some(0))
        );
        assert_eq!(
            app_bar(&failed, false, Some(Phase::Installing)),
            bar(1, None, Some(1))
        );
        assert_eq!(app_bar(&failed, true, None), bar(2, None, Some(2)));
        // A failed check never started a stage.
        assert_eq!(app_bar(&failed, false, None), None);
    }
}
