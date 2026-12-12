use super::{Boot, Operation, Workspace};
use crate::{editor::Editor, pages::Page};
use gpui::{AppContext, Context, Entity};
use hermes_desktop_gpui::{
    gateway::Reply,
    routines::{Read, Snapshot, Write},
    workflow_reads::{CreateRoutine, Routines},
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    Read,
    Legacy,
    Write,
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
    pub(super) editor: Entity<Editor>,
    pending: Option<Request>,
    next_read: Option<Instant>,
}

impl Hub {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        let editor = cx.new(|cx| Editor::new(cx, "", true));
        cx.observe(&editor, |app, _, cx| {
            if app.routines.input.is_some() {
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
            editor,
            pending: None,
            next_read: None,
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
        self.online
            && !self.busy()
            && !self.unsupported
            && self.error.is_none()
            && self.snapshot.is_some()
    }

    pub(super) fn can_create(&self) -> bool {
        self.online && !self.busy() && self.error.is_none()
    }

    pub(super) fn disconnect(&mut self) {
        self.online = false;
        if matches!(self.pending.take(), Some(Request::Write | Request::Create)) {
            self.error = Some("Connection lost. Refresh to check whether the change was saved.");
        }
        self.next_read = None;
    }

    pub(super) fn select(&mut self, id: Option<String>) {
        if self.selected != id {
            self.selected = id;
            self.controls = false;
            self.input = None;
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
        self.snapshot = Some(snapshot);
        self.unsupported = false;
        self.legacy = None;
        self.next_read = Some(Instant::now() + Duration::from_secs(45));
    }
}

impl Workspace {
    pub(crate) fn routines_loaded(&self) -> bool {
        self.routines.loaded()
    }

    pub(super) fn open_routines(&mut self, cx: &mut Context<Self>) {
        if !self.routines.unsupported && self.routines.error.is_none() {
            self.refresh_routines(true, cx);
        }
    }

    pub(super) fn routine_poll(&mut self, cx: &mut Context<Self>) {
        let visible = self.right_sidebar.prefs.open
            && self.right_sidebar.prefs.tab == super::right_sidebar::RightTab::Routines
            || self.visible_page() == Some(Page::Routines);
        if (self.home.saved.enabled || visible)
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
        if self.call(Operation::Routines(Request::Read), Read {}, cx) {
            self.routines.pending = Some(Request::Read);
        } else {
            self.routines.error = Some("Could not load routines. Retry when connected.");
        }
        cx.notify();
    }

    pub(super) fn reconnect_routines(&mut self, cx: &mut Context<Self>) {
        self.routines.online = true;
        if self.home.saved.enabled
            || self.right_sidebar.prefs.open
                && self.right_sidebar.prefs.tab == super::right_sidebar::RightTab::Routines
            || self.visible_page() == Some(Page::Routines)
        {
            self.refresh_routines(true, cx);
        }
    }

    pub(super) fn write_routine(&mut self, request: Write, cx: &mut Context<Self>) {
        if !self.routines.writable()
            || !self
                .routines
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| request.allowed(snapshot))
        {
            return;
        }
        self.routines.next_read = None;
        if self.call(Operation::Routines(Request::Write), request, cx) {
            self.routines.pending = Some(Request::Write);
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
            Request::Read => match reply.decode::<Read>() {
                Ok(snapshot) => {
                    self.routines.install(snapshot);
                    self.home_mark_seen(cx);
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
                Err(_) => self.routines.error = Some("Could not load routines. Retry to refresh."),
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
            Request::Write => match reply.decode::<Write>() {
                Ok(snapshot) => {
                    self.routines.input = None;
                    self.routines.install(snapshot);
                    self.home_mark_seen(cx);
                }
                Err(reason) => {
                    self.routines.error = Some(if reason == "routine action rejected" {
                        "The gateway rejected the change. Refresh and check your input."
                    } else {
                        "Could not confirm the change. Refresh before retrying."
                    });
                }
            },
            Request::Create => match reply.decode::<CreateRoutine>() {
                Ok(_) => {
                    self.close_routine_form();
                    self.refresh_routines(true, cx);
                }
                Err(reason) => {
                    self.routines.error = Some("Refresh to check whether the routine was created.");
                    self.management.error = Some(
                        if reason.contains("timed out") || reason.contains("did not answer") {
                            "Creation was not confirmed. Refresh the inventory before trying again."
                                .into()
                        } else {
                            "Could not create the routine. Check the schedule and script, then refresh before retrying.".into()
                        },
                    );
                }
            },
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
