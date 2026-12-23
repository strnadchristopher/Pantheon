use super::{Boot, Operation, Workspace};
use crate::{editor::Editor, pages::Page};
use gpui::{AppContext, Context, Entity, ScrollHandle, Window, WindowHandle};
use hermes_desktop_gpui::{
    gateway::Reply,
    routines::{NeedEvent, Presence, Read, ReadShared, Snapshot, Write, WriteShared},
    wire::Event,
    workflow_reads::{CreateRoutine, Routines},
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    Read,
    ReadShared,
    Legacy,
    Write,
    WriteShared,
    Presence,
    Create,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Input {
    Schedule,
    Budget,
}

pub(crate) struct Hub {
    pub(super) snapshot: Option<Snapshot>,
    pub(super) legacy: Option<Vec<(String, String)>>,
    pub(super) unsupported: bool,
    pub(super) online: bool,
    pub(super) error: Option<&'static str>,
    pub(super) selected: Option<String>,
    pub(super) controls: bool,
    pub(super) input: Option<Input>,
    pub(super) input_error: Option<&'static str>,
    pub(super) editor: Entity<Editor>,
    /// Where the list was scrolled to, kept while one job is open.
    pub(super) scroll: ScrollHandle,
    pending: Option<Request>,
    /// A change asked for while a request was out; it goes when that one is answered.
    queued: Option<Write>,
    next_read: Option<Instant>,
    pub(super) window: Option<WindowHandle<Workspace>>,
    foreground: Option<bool>,
    pub(super) needs_you_count: usize,
    dirty: bool,
}

impl Hub {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        let editor = cx.new(|cx| Editor::new(cx, "", true));
        cx.observe(&editor, |app, _, cx| {
            if app.routines.input.is_some() {
                app.routines.input_error = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            snapshot: None,
            legacy: None,
            unsupported: false,
            online: false,
            error: None,
            selected: None,
            controls: false,
            input: None,
            input_error: None,
            editor,
            scroll: ScrollHandle::new(),
            pending: None,
            queued: None,
            next_read: None,
            window: None,
            foreground: None,
            needs_you_count: 0,
            dirty: false,
        }
    }

    pub(crate) fn loaded(&self) -> bool {
        self.error.is_none() && (self.snapshot.is_some() || self.legacy.is_some())
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn creating(&self) -> bool {
        self.pending == Some(Request::Create)
    }

    pub(super) fn writable(&self) -> bool {
        self.manageable() && !self.busy()
    }

    /// Actions apply here, though a request already out is answered first. Buttons follow this, so
    /// they don't blink on every refresh.
    pub(super) fn manageable(&self) -> bool {
        self.online && !self.unsupported && self.error.is_none() && self.snapshot.is_some()
    }

    /// The new-job form can open: what it offers depends on the inventory.
    pub(super) fn can_start(&self) -> bool {
        self.online && self.loaded()
    }

    pub(super) fn can_create(&self) -> bool {
        self.online && !self.busy() && self.error.is_none()
    }

    pub(super) fn disconnect(&mut self) {
        self.online = false;
        if matches!(
            self.pending.take(),
            Some(Request::Write | Request::WriteShared | Request::Create)
        ) {
            self.error = Some("Connection lost. Refresh to check whether the change was saved.");
        }
        self.queued = None;
        self.next_read = None;
        self.foreground = None;
    }

    pub(super) fn select(&mut self, id: Option<String>) {
        if self.selected != id {
            self.selected = id;
            self.controls = false;
            self.input = None;
            self.input_error = None;
        }
    }

    fn install(&mut self, snapshot: Snapshot) {
        if self
            .selected
            .as_ref()
            .is_some_and(|id| !snapshot.routines.iter().any(|job| &job.id == id))
        {
            self.select(None);
        }
        self.needs_you_count = snapshot.needs_you_count;
        self.snapshot = Some(snapshot);
        self.unsupported = false;
        self.legacy = None;
        self.next_read = Some(Instant::now() + Duration::from_secs(45));
    }
}

impl Workspace {
    pub(crate) fn sync_routine_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.routines.window = window.window_handle().downcast();
        let foreground = window.is_window_active();
        if self.boot == Boot::Ready
            && self.gateway_features.contains("routines_needs_you")
            && self.routines.foreground != Some(foreground)
            && self.call(
                Operation::Routines(Request::Presence),
                Presence { foreground },
                cx,
            )
        {
            self.routines.foreground = Some(foreground);
        }
    }

    pub(super) fn routine_attention(&mut self, event: Event, cx: &mut Context<Self>) {
        let Ok(need) = serde_json::from_value::<NeedEvent>(event.payload) else {
            return;
        };
        self.routines.needs_you_count = need.needs_you_count;
        self.routines.dirty = true;
        self.refresh_routines(true, cx);
        #[cfg(target_os = "linux")]
        if let Some(handle) = self.routines.window {
            use std::process::Command;
            let profile = self
                .identity
                .as_ref()
                .map(|identity| identity.profile_id.clone());
            let (subject, body) = need.notice();
            let title: String = subject.chars().take(160).collect();
            let reason: String = body.chars().take(480).collect();
            let id = need.routine_id;
            let output = cx.background_executor().spawn(async move {
                Command::new("notify-send")
                    .args([
                        "--app-name=Pantheon",
                        "--icon=ai.nous.hermes.gpui",
                        "--expire-time=15000",
                        "--action=default=Open job",
                        "--",
                    ])
                    .arg(title)
                    .arg(reason)
                    .output()
            });
            cx.spawn(async move |_, cx| {
                if output.await.is_ok_and(|result| {
                    result.status.success()
                        && String::from_utf8_lossy(&result.stdout).trim() == "default"
                }) {
                    let _ = handle.update(cx, |app, window, cx| {
                        if app.identity.as_ref().map(|identity| &identity.profile_id)
                            == profile.as_ref()
                        {
                            cx.activate(true);
                            window.activate_window();
                            app.routines.select(Some(id));
                            if app.visible_page() != Some(Page::Routines) {
                                app.show(super::Overlay::Page(Page::Routines), window, cx);
                            }
                            app.refresh_routines(true, cx);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn routines_loaded(&self) -> bool {
        self.routines.loaded()
    }

    pub(super) fn open_routines(&mut self, cx: &mut Context<Self>) {
        if !self.routines.unsupported && self.routines.error.is_none() {
            self.refresh_routines(true, cx);
        }
    }

    pub(super) fn routine_poll(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible_page() == Some(Page::Routines);
        if visible
            && self.boot == Boot::Ready
            && self
                .routines
                .next_read
                .is_some_and(|at| Instant::now() >= at)
        {
            self.refresh_routines(false, cx);
        }
    }

    pub(super) fn refresh_routines(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.routines.busy() || !self.routines.online {
            return;
        }
        if !force
            && (self.routines.unsupported
                || self.routines.error.is_some()
                || self
                    .routines
                    .next_read
                    .is_some_and(|at| at > Instant::now()))
        {
            return;
        }
        self.routines.next_read = None;
        self.routines.error = None;
        let shared = self.gateway_features.contains("routines_needs_you");
        let request = if shared {
            Request::ReadShared
        } else {
            Request::Read
        };
        let sent = if shared {
            self.call(Operation::Routines(request), ReadShared {}, cx)
        } else {
            self.call(Operation::Routines(request), Read {}, cx)
        };
        if sent {
            self.routines.dirty = false;
            self.routines.pending = Some(request);
        } else {
            self.routines.error = Some("Could not load jobs. Retry when connected.");
        }
        cx.notify();
    }

    pub(super) fn reconnect_routines(&mut self, cx: &mut Context<Self>) {
        self.routines.online = true;
        if self.gateway_features.contains("routines_needs_you")
            || self.visible_page() == Some(Page::Routines)
        {
            self.refresh_routines(true, cx);
        }
    }

    pub(super) fn write_routine(&mut self, request: Write, cx: &mut Context<Self>) {
        if self.routines.manageable() && self.routines.busy() {
            self.routines.queued = Some(request);
            return;
        }
        if !self.routines.writable()
            || !self
                .routines
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| request.allowed(snapshot))
        {
            return;
        }
        self.routines.input_error = None;
        self.routines.next_read = None;
        let shared = self.gateway_features.contains("routines_needs_you");
        let kind = if shared {
            Request::WriteShared
        } else {
            Request::Write
        };
        let sent = if shared {
            self.call(Operation::Routines(kind), WriteShared(request), cx)
        } else {
            self.call(Operation::Routines(kind), request, cx)
        };
        if sent {
            self.routines.pending = Some(kind);
        } else {
            self.routines.error = Some("Could not reach the gateway. Refresh before retrying.");
        }
        cx.notify();
    }

    pub(super) fn create_routine(&mut self, request: CreateRoutine, cx: &mut Context<Self>) {
        if !self.routines.can_create() {
            return;
        }
        self.management.error = None;
        self.routines.next_read = None;
        if self.call(Operation::Routines(Request::Create), request, cx) {
            self.routines.pending = Some(Request::Create);
        } else {
            self.routines.error = Some("Could not reach the gateway. Retry when connected.");
        }
        cx.notify();
    }

    pub(super) fn routine_response(
        &mut self,
        request: Request,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        if self.routines.pending.take() != Some(request) {
            return;
        }
        match request {
            Request::Read | Request::ReadShared => match if request == Request::ReadShared {
                reply.decode::<ReadShared>()
            } else {
                reply.decode::<Read>()
            } {
                Ok(snapshot) => {
                    self.routines.install(snapshot);
                }
                Err(reason) if unsupported(&reason) => {
                    self.routines.unsupported = true;
                    if self.call(Operation::Routines(Request::Legacy), Routines {}, cx) {
                        self.routines.pending = Some(Request::Legacy);
                    } else {
                        self.routines.error =
                            Some("Could not load the cron inventory. Retry when connected.");
                    }
                }
                Err(_) => self.routines.error = Some("Could not load jobs. Retry to refresh."),
            },
            Request::Legacy => match reply.decode::<Routines>() {
                Ok(rows) => {
                    self.routines.legacy = Some(rows.into_iter().map(|row| row.row()).collect())
                }
                Err(_) => {
                    self.routines.error =
                        Some("Could not load the cron inventory. Retry to refresh.")
                }
            },
            Request::Write | Request::WriteShared => match if request == Request::WriteShared {
                reply.decode::<WriteShared>()
            } else {
                reply.decode::<Write>()
            } {
                Ok(snapshot) => {
                    self.routines.input = None;
                    self.routines.install(snapshot);
                }
                Err(reason) if reason == "invalid params" && self.routines.input.is_some() => {
                    self.routines.input_error = Some(match self.routines.input {
                        Some(Input::Schedule) => {
                            "Enter a schedule such as every 2h or 0 9 * * 1-5."
                        }
                        _ => "Enter a whole number of tokens.",
                    });
                }
                Err(reason) => {
                    self.routines.error = Some(if reason == "routine action rejected" {
                        "The gateway rejected the change. Refresh and check your input."
                    } else {
                        "Could not confirm the change. Refresh before retrying."
                    });
                }
            },
            Request::Presence => return,
            Request::Create => match reply.decode::<CreateRoutine>() {
                Ok(_) => {
                    self.close_routine_form();
                    self.refresh_routines(true, cx);
                }
                Err(reason) => {
                    self.routines.error = Some("Refresh to check whether the job was created.");
                    self.management.error = Some(
                        if reason.contains("timed out") || reason.contains("did not answer") {
                            "Creation was not confirmed. Refresh the inventory before trying again."
                                .into()
                        } else {
                            "Could not create the job. Check the schedule and script, then refresh before retrying.".into()
                        },
                    );
                }
            },
        }
        // Checked again there, against what the reply just said.
        if let Some(request) = self.routines.queued.take() {
            self.write_routine(request, cx);
        }
        if self.routines.dirty {
            self.refresh_routines(true, cx);
        }
        cx.notify();
    }
}

fn unsupported(reason: &str) -> bool {
    matches!(
        reason,
        "routines unsupported"
            | "unsupported request"
            | "http 404"
            | "http 405"
            | "Not Found"
            | "Method Not Allowed"
            | "Unexpected /api/routines response"
    )
}
