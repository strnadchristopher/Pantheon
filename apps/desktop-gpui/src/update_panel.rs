//! The Updates popup: one status line and one button each for the backend and this app.
//! Updates download as soon as they are detected; the button only cuts over and restarts.
use super::{Operation, Workspace};
use crate::{
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    native_update::{Channel, UPDATE_BUSY, next_check_delay},
    wire::Method,
};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(2000);
// Allow time to stop, start, verify and, on failure, restore both services.
const GIVE_UP: Duration = Duration::from_secs(15 * 60);

#[derive(serde::Serialize)]
struct ForkRuntimeCheck {
    channel: &'static str,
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
}

impl Method for ForkRuntimeUpdate {
    const NAME: &'static str = "/api/hermes/fork-runtime/update";
    const HTTP_POST: bool = true;
    type Reply = UpdateStarted;
}

#[derive(serde::Deserialize)]
struct UpdateStarted {
    ok: bool,
    #[serde(default)]
    waiting: bool,
    #[serde(default)]
    message: Option<String>,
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
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    log: Vec<String>,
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
    #[serde(default)]
    handoff_required: bool,
    #[serde(default)]
    check_failed: bool,
    #[serde(default)]
    job: Option<Job>,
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
    Downloading(String),
    Ready(String),
    Waiting,
    Updating,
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
            View::Downloading(build) => format!("Downloading {lower} update: {build}"),
            View::Ready(build) => format!("{subject} update ready: {build}"),
            View::Waiting => "Waiting for active work to finish".into(),
            View::Updating => format!("Updating {lower}…"),
            View::Failed { summary, .. } => summary.clone(),
        }
    }

    /// Probe suffix the acceptance journey waits on.
    fn key(&self) -> &'static str {
        match self {
            View::Checking => "checking",
            View::UpToDate(_) => "up-to-date",
            View::Downloading(_) => "downloading",
            View::Ready(_) => "ready",
            View::Waiting => "waiting",
            View::Updating => "updating",
            View::Failed { .. } => "failed",
        }
    }

    fn can_update(&self) -> bool {
        matches!(self, View::Ready(_) | View::Failed { retry: true, .. })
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
    /// Update backend was pressed and waits for active work to finish.
    requested: Option<ForkRuntimeUpdate>,
    waiting_for_idle: bool,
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
        return View::Waiting;
    }
    if state.waiting_for_idle && state.requested.is_some() {
        return View::Waiting;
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
    if status.staging() {
        return View::Downloading(short_build(&job.expect("staging job").build));
    }
    if status.check_failed {
        return View::Failed {
            summary: "Couldn't check for backend updates".into(),
            details: vec![status.message.clone()],
            retry: false,
        };
    }
    match status.target() {
        Some(target) if status.handoff_required => View::Ready(short_build(target)),
        Some(_) => View::Failed {
            summary: "Backend update unavailable".into(),
            details: vec![status.message.clone()],
            retry: false,
        },
        None => View::UpToDate(status.running_commit.as_deref().map(short_build)),
    }
}

/// The app update facts the view needs (the prepared update itself cannot be built in tests).
pub(crate) struct AppFacts<'a> {
    pub build: Option<&'a str>,
    pub ready: bool,
    pub busy: bool,
    pub waiting: bool,
    pub checking: bool,
    pub error: Option<&'a str>,
    pub check_error: Option<&'a str>,
}

pub(crate) fn app_view(app: AppFacts) -> View {
    let build = || app.build.map(short_build).unwrap_or_default();
    if app.waiting {
        return View::Waiting;
    }
    if let Some(error) = app.error {
        let busy = error == UPDATE_BUSY;
        return View::Failed {
            summary: if busy {
                "App update busy"
            } else {
                "App update failed"
            }
            .into(),
            details: vec![error.to_owned()],
            retry: app.ready || (busy && app.build.is_some()),
        };
    }
    if app.ready {
        return View::Ready(build());
    }
    // A detected release downloads at once; until then it reads as downloading too.
    if app.busy || app.build.is_some() {
        return View::Downloading(build());
    }
    match app.check_error {
        Some(error) => View::Failed {
            summary: "Couldn't check for app updates".into(),
            details: vec![error.to_owned()],
            retry: false,
        },
        None if app.checking => View::Checking,
        None => View::UpToDate(None),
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
        };
        self.backend_update.checking = self.call(Operation::BackendCheck, request, cx);
        if !self.backend_update.checking && self.backend_update.updating.is_none() {
            self.backend_update.status =
                Some(Err("Gateway connection cannot accept the check".into()));
        }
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
        // The backend restarts during a cutover; keep its last answer meanwhile.
        if !(state.updating.is_some() && reply.is_err()) {
            state.status = Some(reply);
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
        let Some(Ok(status)) = self.backend_status() else {
            return;
        };
        let Some(build) = status.current.as_ref().filter(|_| status.handoff_required) else {
            return;
        };
        let request = ForkRuntimeUpdate {
            channel: channel_arg(self.backend_update_channel()),
            build: build.clone(),
        };
        let state = &mut self.backend_update;
        if state.starting || state.updating.is_some() || state.requested.is_some() {
            return;
        }
        state.error = None;
        state.details = false;
        state.waiting_for_idle = false;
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
        if self.tabs.iter().any(|tile| tile.prevents_update_restart()) {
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
                state.updating = Some(request.build);
                state.deadline = Some(Instant::now() + GIVE_UP);
                self.check_backend_update(true, cx);
            }
            // The backend has turns in flight: keep waiting.
            Ok(started) if started.waiting => {
                state.waiting_for_idle = true;
                if state
                    .requested
                    .as_ref()
                    .is_some_and(|request| request.channel != channel)
                {
                    state.requested = None;
                }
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
        let staging = matches!(self.backend_status(), Some(Ok(status)) if status.staging());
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
        rows.push(self.update_card(
            "Backend",
            "update-backend",
            &backend,
            "Update backend",
            self.backend_update.details,
            |app, cx| app.apply_backend_update(cx),
            |app| &mut app.backend_update.details,
            palette,
            cx,
        ));

        let app = &self.native_update;
        let view = app_view(AppFacts {
            build: app
                .release
                .as_ref()
                .map(|release| release.identity.build_id.as_str()),
            ready: app.ready.is_some(),
            busy: app.busy,
            waiting: app.waiting,
            checking: app.checking,
            error: app.error.as_deref(),
            check_error: app.check_error.as_deref(),
        });
        rows.push(self.update_card(
            "App",
            "update-app",
            &view,
            "Update app",
            app.details,
            |app, cx| app.install_native_update(cx),
            |app| &mut app.native_update.details,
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
                            .child(muted(format!("{count} new"), palette).text_size(crate::theme::scaled(12.))),
                    )
                    .child(muted(
                        "Changes from Nous Research's Hermes are waiting for review.",
                        palette,
                    ))
                    .child(row().child(
                        button("update-upstream", "Review changes", palette)
                            .children(crate::probe::region(&self.probe, "update-upstream", None))
                            .on_click(
                                cx.listener(|app, _, window, cx| app.open_updates(window, cx)),
                            ),
                    ))
                    .into_any_element(),
            );
        }
        rows
    }

    /// One status line and action, with a disclosure for failure details.
    #[allow(clippy::too_many_arguments)]
    fn update_card(
        &self,
        title: &'static str,
        id: &'static str,
        view: &View,
        label: &'static str,
        details_open: bool,
        update: fn(&mut Self, &mut Context<Self>),
        details: fn(&mut Self) -> &mut bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = view.can_update();
        let failure = match view {
            View::Failed { details, .. } if !details.is_empty() => Some(details.clone()),
            _ => None,
        };
        column()
            .gap(px(6.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(palette.ink.opacity(0.03))
            .child(
                row()
                    .gap(px(12.))
                    .justify_between()
                    .child(
                        column().flex_1().min_w_0().gap(px(2.)).child(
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
                        button(id, label, palette)
                            .flex_none()
                            .relative()
                            .children(crate::probe::region(&self.probe, id, None))
                            .when(!enabled, |b| b.opacity(0.5))
                            .when(enabled, |b| {
                                b.on_click(cx.listener(move |app, _, _, cx| update(app, cx)))
                            }),
                    ),
            )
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
        assert!(!view(&idle, &staging).can_update());

        let ready = status(serde_json::json!({
            "current": COMMIT, "handoff_required": true, "message": "",
            "job": {"action": "stage", "build": COMMIT, "state": "done"},
        }));
        let shown = view(&idle, &ready);
        assert_eq!(shown, View::Ready("0123456".into()));
        assert_eq!(shown.line("Backend"), "Backend update ready: 0123456");
        assert!(shown.can_update());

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
            other => panic!("expected a failure, got {other:?}"),
        }

        let stage_failed = status(serde_json::json!({
            "available": COMMIT,
            "job": {"action": "stage", "build": COMMIT, "state": "failed", "error": "build failed"},
        }));
        assert_eq!(
            view(&idle, &stage_failed).line("Backend"),
            "Backend update download failed"
        );
        assert!(!view(&idle, &stage_failed).can_update());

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
    fn backend_local_progress_wins_over_the_last_check() {
        let ready = status(serde_json::json!({"current": COMMIT, "handoff_required": true}));
        let waiting = State {
            requested: Some(ForkRuntimeUpdate {
                channel: "beta",
                build: COMMIT.into(),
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
    fn app_downloads_then_offers_restart() {
        let facts = |build, ready, busy| AppFacts {
            build,
            ready,
            busy,
            waiting: false,
            checking: false,
            error: None,
            check_error: None,
        };
        assert_eq!(app_view(facts(None, false, false)), View::UpToDate(None));
        let build = Some("20261211.0715-bbbbbbbbbbbb");
        assert_eq!(
            app_view(facts(build, false, true)),
            View::Downloading("20261211.0715".into())
        );
        let ready = app_view(facts(build, true, false));
        assert_eq!(ready.line("App"), "App update ready: 20261211.0715");
        assert!(ready.can_update());
        assert_eq!(
            app_view(AppFacts {
                waiting: true,
                ..facts(build, true, false)
            }),
            View::Waiting
        );
        assert!(matches!(
            app_view(AppFacts {
                error: Some("checksum"),
                ..facts(build, false, false)
            }),
            View::Failed { retry: false, .. }
        ));
        assert!(matches!(
            app_view(AppFacts {
                error: Some("restart failed"),
                ..facts(build, true, false)
            }),
            View::Failed { retry: true, .. }
        ));
        assert!(matches!(
            app_view(AppFacts {
                error: Some(UPDATE_BUSY),
                ..facts(build, false, false)
            }),
            View::Failed { retry: true, .. }
        ));
        assert!(matches!(
            app_view(AppFacts {
                check_error: Some("offline"),
                ..facts(None, false, false)
            }),
            View::Failed { retry: false, .. }
        ));
    }
}
