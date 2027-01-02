//! The agent's screen and live chat. The gateway owns the control lease and
//! issues a fresh display ticket for every RFB connection.

#[path = "screen_ui/input.rs"]
mod input;

use super::{Boot, Operation, Workspace};
use crate::{
    probe,
    shell_widgets::{segmented, tooltip, tooltip_with},
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    rfb::{self, Input},
    wire::Method,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

const STATUS_EVERY: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Lease {
    holder: String,
    viewer_hash: Option<String>,
    epoch: i64,
    /// The `ScreenInfo` id its holder controls; empty from a gateway with only the desktop.
    screen: String,
}

/// One screen the gateway can show: the agent's own browser, or its desktop.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct ScreenInfo {
    id: String,
    /// A host package this screen needs before it can be shown.
    missing: Option<String>,
    /// False while the browser has no window: its screen is plain black. A gateway that does not say has one.
    open: Option<bool>,
}

const BROWSER: &str = "browser";
const DESKTOP: &str = "desktop";

impl Lease {
    fn belongs_to(&self, id: &str) -> bool {
        self.holder == "human"
            && self.viewer_hash.as_deref()
                == Some(&format!("{:x}", Sha256::digest(id.as_bytes()))[..12])
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Status {
    supported: bool,
    installed: bool,
    missing: Vec<String>,
    running: bool,
    geometry: String,
    install_command: Option<String>,
    blocker: Option<String>,
    profile_key: String,
    screens: Vec<ScreenInfo>,
    lease: Lease,
}

impl Status {
    fn has(&self, id: &str) -> bool {
        self.screens.iter().any(|screen| screen.id == id)
    }
}

#[derive(Deserialize)]
pub(crate) struct Observed {
    viewer_id: String,
    ticket: String,
    path: String,
    #[serde(flatten)]
    status: Status,
}

#[derive(Deserialize)]
pub(crate) struct LeaseEvent {
    profile_key: String,
    lease: Lease,
}

#[derive(Deserialize)]
pub(crate) struct LeaseReply {
    lease: Lease,
}

#[derive(Serialize)]
struct Acquire {
    viewer_id: String,
    reason: &'static str,
}

#[derive(Serialize)]
struct Release {
    viewer_id: String,
    epoch: i64,
    force: bool,
}

macro_rules! params_method {
    ($params:ty, $method:literal, $reply:ty) => {
        impl Method for $params {
            const NAME: &'static str = $method;
            type Reply = $reply;
        }
    };
}

#[derive(Serialize)]
struct ReadStatus {}
params_method!(ReadStatus, "display.status", Status);
#[derive(Serialize)]
struct StartScreen {}
params_method!(StartScreen, "display.start", Status);
#[derive(Serialize)]
struct OpenBrowser {}
params_method!(OpenBrowser, "display.openBrowser", Status);
#[derive(Serialize)]
struct Observe {
    viewer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screen: Option<&'static str>,
    /// Brings the browser tab this chat drives to the front.
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}
params_method!(Observe, "display.observe", Observed);
params_method!(Acquire, "display.lease.acquire", LeaseReply);
params_method!(Release, "display.lease.release", LeaseReply);

#[derive(Clone, Copy, Debug)]
pub(crate) enum ScreenOp {
    Status,
    Observe(u64),
    Start,
    OpenBrowser,
    TakeOver,
    Release,
}

#[derive(Default)]
pub(crate) struct Screen {
    supported: Option<bool>,
    /// The lost connection had a screen: its button stays put until the next one answers.
    held: bool,
    status: Option<Status>,
    pub open: bool,
    frame: Option<Arc<RenderImage>>,
    painted: rfb::Stats,
    // Identity remains useful for an exact-holder release after RPC reattachment.
    viewer_id: Option<String>,
    viewer_reconnected: bool,
    busy: Option<&'static str>,
    error: Option<String>,
    poll: u64,
    view: u64,
    reading_status: bool,
    observing: bool,
    stream: Option<rfb::Stream>,
    closing: bool,
    /// The screen picked in the dock; None follows the agent.
    choice: Option<&'static str>,
    /// This opening has not asked for the chat's tab yet. A reconnect must not switch tabs.
    bring_tab: bool,
    /// This opening already started a stopped screen once.
    started: bool,
    retry_at: Option<Instant>,
    hand_back: Option<Release>,
    focus: Option<FocusHandle>,
    focus_observer: Option<Subscription>,
    keys_interceptor: Option<Subscription>,
    keys: BTreeMap<String, u32>,
    modifiers: Modifiers,
    pointer: (u16, u16),
    buttons: u8,
}

impl Screen {
    pub(crate) fn disconnect(&mut self, cx: &mut App) {
        self.stop_stream(cx);
        self.viewer_reconnected = self.viewer_id.is_some();
        self.held = self.supported.unwrap_or(self.held);
        self.supported = None;
        self.status = None;
        self.busy = None;
        self.error = None;
        self.hand_back = None;
        self.reading_status = false;
        self.retry_at = None;
        self.poll += 1;
    }

    fn stop_stream(&mut self, cx: &mut App) {
        self.stream = None;
        self.closing = false;
        self.observing = false;
        self.view += 1;
        self.clear_input();
        self.clear_frame(cx);
    }

    fn clear_frame(&mut self, cx: &mut App) {
        if let Some(frame) = self.frame.take() {
            cx.drop_image(frame, None);
        }
        self.painted = rfb::Stats::default();
    }

    fn clear_input(&mut self) {
        self.keys.clear();
        self.modifiers = Modifiers::default();
        self.buttons = 0;
    }

    fn releases(&mut self) -> Vec<Input> {
        let mut inputs: Vec<_> = std::mem::take(&mut self.keys)
            .into_values()
            .map(|keysym| Input::Key {
                keysym,
                down: false,
            })
            .collect();
        inputs.extend(self.sync_modifiers(Modifiers::default()));
        if std::mem::take(&mut self.buttons) != 0 {
            inputs.push(self.pointer_event(0));
        }
        inputs
    }

    fn mine(&self) -> bool {
        self.status
            .as_ref()
            .zip(self.viewer_id.as_deref())
            .is_some_and(|(status, id)| status.lease.belongs_to(id))
    }

    fn release_request(&self) -> Option<Release> {
        let (status, id) = self.status.as_ref().zip(self.viewer_id.as_ref())?;
        status.lease.belongs_to(id).then(|| Release {
            viewer_id: id.clone(),
            epoch: status.lease.epoch,
            // RPC reattachment requires the mint-check bypass. The holder and
            // epoch still have to match atomically on the gateway.
            force: self.viewer_reconnected,
        })
    }

    fn human(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.lease.holder == "human")
    }

    /// The screen in view: the picked one while it exists, else the agent's own.
    fn current(&self) -> &'static str {
        let Some(status) = &self.status else {
            return DESKTOP;
        };
        match self.choice.filter(|id| status.has(id)) {
            Some(id) => id,
            None if status.has(BROWSER) => BROWSER,
            None => DESKTOP,
        }
    }

    /// Something is there to stream.
    fn showable(&self) -> bool {
        self.status.as_ref().is_some_and(|status| {
            let current = self.current();
            match status.screens.iter().find(|screen| screen.id == current) {
                Some(screen) => screen.missing.is_none() && screen.open != Some(false),
                None => status.running,
            }
        })
    }

    /// The screen in view is the agent's browser, and it has no window.
    fn browser_closed(&self) -> bool {
        self.status.as_ref().is_some_and(|status| {
            let current = self.current();
            status
                .screens
                .iter()
                .any(|screen| screen.id == current && screen.open == Some(false))
        })
    }

    /// This viewer holds control of the screen in view.
    fn mine_here(&self) -> bool {
        self.mine()
            && self.status.as_ref().is_some_and(|status| {
                status.lease.screen.is_empty() || status.lease.screen == self.current()
            })
    }

    fn can_take(&self) -> bool {
        self.open
            && (!self.human() || (self.mine() && !self.mine_here()))
            && !self.viewer_reconnected
            && self.busy.is_none()
            && !self.closing
            && self.stream.is_some()
            && self.frame.is_some()
    }

    fn can_drive(&self) -> bool {
        self.open
            && self.mine_here()
            && !self.viewer_reconnected
            && self.busy.is_none()
            && !self.closing
            && self.stream.is_some()
            && self.frame.is_some()
    }

    fn can_watch(&self) -> bool {
        self.open && self.showable() && (!self.human() || (self.mine() && !self.viewer_reconnected))
    }

    fn sync_modifiers(&mut self, next: Modifiers) -> Vec<Input> {
        let next = input::remote_modifiers(next);
        let old = std::mem::replace(&mut self.modifiers, next);
        [
            (old.shift, next.shift, rfb::KEYSYM_SHIFT),
            (old.control, next.control, rfb::KEYSYM_CONTROL),
            (old.alt, next.alt, rfb::KEYSYM_ALT),
            (old.platform, next.platform, rfb::KEYSYM_SUPER),
        ]
        .into_iter()
        .filter_map(|(before, down, keysym)| {
            (before != down).then_some(Input::Key { keysym, down })
        })
        .collect()
    }

    fn pointer_event(&self, buttons: u8) -> Input {
        let (x, y) = self.pointer;
        Input::Pointer { x, y, buttons }
    }
}

impl Workspace {
    /// Asked once per connection to expose the existing Screen control.
    pub(crate) fn probe_screen(&mut self, cx: &mut Context<Self>) {
        if self.screen.supported.is_none() && self.boot == Boot::Ready {
            self.read_screen_status(cx);
        }
    }

    fn read_screen_status(&mut self, cx: &mut Context<Self>) {
        if !self.screen.reading_status {
            self.screen.reading_status =
                self.call(Operation::Screen(ScreenOp::Status), ReadStatus {}, cx);
        }
    }

    pub(crate) fn toggle_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen.open {
            self.close_screen(window, cx);
        } else {
            self.open_screen(cx);
            if self.screen.open {
                self.focus_draft(window, cx);
            }
        }
    }

    pub(crate) fn open_screen(&mut self, cx: &mut Context<Self>) {
        if self.screen.open || self.screen.supported != Some(true) || self.boot != Boot::Ready {
            return;
        }
        self.screen.open = true;
        self.screen.bring_tab = true;
        self.screen.started = false;
        self.screen.focus.get_or_insert_with(|| cx.focus_handle());
        self.screen.retry_at = None;
        self.screen.error = None;
        self.read_screen_status(cx);
        self.poll_screen(cx);
        cx.notify();
    }

    /// Closing the pane keeps control. Drain any input releases and drop the
    /// viewer without a normal WebSocket close, which would give control away.
    pub(crate) fn close_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen.open = false;
        self.screen.poll += 1;
        if let Some(frame) = self.screen.frame.take() {
            cx.drop_image(frame, Some(window));
        }
        if self.screen.hand_back.is_none() {
            let inputs = self.screen.releases();
            if self
                .screen
                .stream
                .as_ref()
                .is_some_and(|stream| stream.send(inputs) && stream.finish())
            {
                self.screen.closing = true;
            } else {
                self.screen.stop_stream(cx);
            }
        }
        self.focus_draft(window, cx);
        cx.notify();
    }

    fn poll_screen(&mut self, cx: &mut Context<Self>) {
        self.screen.poll += 1;
        let poll = self.screen.poll;
        cx.spawn(async move |app, cx| {
            loop {
                let alive = app.update(cx, |app, cx| {
                    if !app.screen.open || app.screen.poll != poll {
                        return false;
                    }
                    if app.boot == Boot::Ready {
                        app.read_screen_status(cx);
                        app.ensure_screen_stream(cx);
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(STATUS_EVERY).await;
            }
        })
        .detach();
    }

    /// Opening the view is the request to see a screen: with none up, start the desktop once.
    fn start_screen_if_none(&mut self, cx: &mut Context<Self>) {
        let screen = &self.screen;
        if screen.open
            && !screen.started
            && !screen.showable()
            && screen.status.as_ref().is_some_and(|status| {
                status.installed && status.blocker.is_none() && status.screens.is_empty()
            })
        {
            self.screen.started = true;
            self.screen_act(ScreenOp::Start, cx);
        }
    }

    fn choose_screen(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if self.screen.current() == id || self.screen.busy.is_some() || self.screen.closing {
            return;
        }
        let inputs = self.screen.releases();
        if self.screen.mine() {
            self.send_screen_input(inputs, cx);
        }
        self.screen.stop_stream(cx);
        self.screen.choice = Some(id);
        self.screen.error = None;
        self.screen.retry_at = None;
        self.ensure_screen_stream(cx);
        cx.notify();
    }

    fn ensure_screen_stream(&mut self, cx: &mut Context<Self>) {
        if !self.screen.can_watch()
            || self.screen.observing
            || self.screen.stream.is_some()
            || self.screen.busy.is_some()
            || self.boot != Boot::Ready
            || self.screen.retry_at.is_some_and(|at| at > Instant::now())
        {
            return;
        }
        if self
            .identity
            .as_ref()
            .and_then(|id| id.api_origin.as_ref())
            .is_none()
        {
            self.screen.error = Some("The gateway's display endpoint is unavailable.".into());
            return;
        }
        let listed = self
            .screen
            .status
            .as_ref()
            .is_some_and(|status| !status.screens.is_empty());
        let params = Observe {
            viewer_id: self
                .screen
                .viewer_id
                .clone()
                .filter(|_| !self.screen.viewer_reconnected),
            // A gateway that lists no screens has only the desktop and knows neither field.
            screen: listed.then(|| self.screen.current()),
            session_id: (listed && self.screen.bring_tab)
                .then(|| self.stage_tile().session.as_ref())
                .flatten()
                .map(|session| session.session_id.clone()),
        };
        let op = ScreenOp::Observe(self.screen.view);
        self.screen.observing = self.call(Operation::Screen(op), params, cx);
        self.screen.bring_tab &= !self.screen.observing;
    }

    fn watch_screen(&mut self, observed: Observed, cx: &mut Context<Self>) {
        self.set_screen_status(observed.status, cx);
        if !self.screen.can_watch() {
            return;
        }
        let origin = self
            .identity
            .as_ref()
            .and_then(|id| id.api_origin.as_deref());
        let Some(url) = origin
            .and_then(|origin| rfb::display_url(origin, &observed.path, &observed.ticket))
            .filter(|_| !observed.viewer_id.is_empty())
        else {
            self.screen_retry("The gateway returned an invalid display ticket.");
            return;
        };
        let Ok(stream) = rfb::open(url) else {
            self.screen_retry("Could not start the screen stream.");
            return;
        };
        self.screen.viewer_id = Some(observed.viewer_id);
        self.screen.viewer_reconnected = false;
        let notices = stream.notices.clone();
        self.screen.stream = Some(stream);
        let view = self.screen.view;
        cx.spawn(async move |app, cx| {
            loop {
                match notices.recv().await {
                    Ok(rfb::Notice::Frame) => {
                        if !matches!(
                            app.update(cx, |app, cx| app.paint_screen_frame(view, cx)),
                            Ok(true)
                        ) {
                            break;
                        }
                    }
                    Ok(rfb::Notice::CutText(text)) => {
                        // Only what the person in control copied: watching never touches a clipboard.
                        let _ = app.update(cx, |app, cx| {
                            if app.screen.view == view && app.screen.can_drive() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                        });
                    }
                    Ok(rfb::Notice::Closed { code, reason }) => {
                        let _ = app.update(cx, |app, cx| {
                            app.screen_stream_ended(view, code, &reason, cx)
                        });
                        break;
                    }
                    Err(_) => {
                        let _ = app.update(cx, |app, cx| {
                            app.screen_stream_ended(view, None, "Screen connection lost", cx)
                        });
                        break;
                    }
                }
            }
        })
        .detach();
    }

    fn paint_screen_frame(&mut self, view: u64, cx: &mut Context<Self>) -> bool {
        if self.screen.view != view {
            return false;
        }
        if !self.screen.can_watch() || self.screen.closing || self.screen.hand_back.is_some() {
            return true;
        }
        if let Some((fb, stats)) = self
            .screen
            .stream
            .as_ref()
            .and_then(rfb::Stream::take_frame)
            && let Some(pixels) =
                ::image::RgbaImage::from_raw(fb.width.into(), fb.height.into(), fb.data)
        {
            self.screen.clear_frame(cx);
            self.screen.frame = Some(Arc::new(RenderImage::new([::image::Frame::new(pixels)])));
            self.screen.painted = stats;
            if self.screen.busy.is_none() {
                self.screen.error = None;
            }
            cx.notify();
        }
        true
    }

    fn screen_stream_ended(
        &mut self,
        view: u64,
        code: Option<u16>,
        reason: &str,
        cx: &mut Context<Self>,
    ) {
        if self.screen.view != view {
            return;
        }
        let hand_back = self.screen.hand_back.take();
        let closed = self.screen.closing;
        self.screen.stop_stream(cx);
        if let Some(release) = hand_back {
            self.release_screen(release, cx);
        } else if closed {
            self.ensure_screen_stream(cx);
        } else if self.screen.open {
            self.screen_retry(match code {
                Some(4000) => "Screen control changed.",
                Some(4001) => "The screen stopped.",
                Some(4401) => "The display ticket was refused.",
                _ => reason,
            });
            self.read_screen_status(cx);
        }
        cx.notify();
    }

    fn screen_button_act(&mut self, op: ScreenOp, window: &mut Window, cx: &mut Context<Self>) {
        self.screen_act(op, cx);
        if matches!(op, ScreenOp::TakeOver) {
            self.focus_screen_input(window, cx);
        } else {
            self.focus_draft(window, cx);
        }
    }

    fn screen_act(&mut self, op: ScreenOp, cx: &mut Context<Self>) {
        if self.screen.busy.is_some() || self.boot != Boot::Ready {
            return;
        }
        self.screen.error = None;
        let sent = match op {
            ScreenOp::Start => {
                self.screen.busy = Some("Starting the screen");
                self.call(Operation::Screen(op), StartScreen {}, cx)
            }
            ScreenOp::OpenBrowser => {
                self.screen.busy = Some("Opening the browser");
                self.call(Operation::Screen(op), OpenBrowser {}, cx)
            }
            ScreenOp::TakeOver if self.screen.can_take() => {
                let Some(viewer_id) = self.screen.viewer_id.clone() else {
                    return;
                };
                self.screen.busy = Some("Taking control");
                self.call(
                    Operation::Screen(op),
                    Acquire {
                        viewer_id,
                        reason: "Taken over from Pantheon",
                    },
                    cx,
                )
            }
            ScreenOp::Release => {
                let Some(release) = self.screen.release_request() else {
                    return;
                };
                self.screen.busy = Some("Handing back");
                let inputs = self.screen.releases();
                if self
                    .screen
                    .stream
                    .as_ref()
                    .is_some_and(|stream| stream.send(inputs) && stream.finish())
                {
                    self.screen.hand_back = Some(release);
                } else {
                    self.screen.stop_stream(cx);
                    self.release_screen(release, cx);
                }
                cx.notify();
                return;
            }
            _ => return,
        };
        if !sent {
            self.screen_failed("Reconnect to control the screen.");
        }
        cx.notify();
    }

    fn release_screen(&mut self, release: Release, cx: &mut Context<Self>) {
        if !self.call(Operation::Screen(ScreenOp::Release), release, cx) {
            self.screen_failed("Reconnect to hand back control.");
        }
    }

    fn screen_retry(&mut self, reason: &str) {
        self.screen.retry_at = Some(Instant::now() + STATUS_EVERY);
        self.screen.error = Some(reason.to_owned());
    }

    fn screen_failed(&mut self, reason: &str) {
        self.screen.busy = None;
        self.screen.error = reason.lines().next().map(str::to_owned);
    }

    fn set_screen_status(&mut self, mut status: Status, cx: &mut Context<Self>) {
        let old_control = self.screen.release_request().map(|lease| lease.epoch);
        if let Some(old) = &self.screen.status
            && old.profile_key == status.profile_key
            && status.lease.epoch < old.lease.epoch
        {
            status.lease = old.lease.clone();
        }
        self.screen.supported = Some(status.supported);
        self.screen.open &= status.supported;
        self.screen.status = Some(status);
        self.screen_lease_changed(old_control, cx);
    }

    fn set_screen_lease(&mut self, lease: Lease, cx: &mut Context<Self>) {
        let old_control = self.screen.release_request().map(|lease| lease.epoch);
        if let Some(status) = &mut self.screen.status
            && lease.epoch >= status.lease.epoch
        {
            status.lease = lease;
            self.screen_lease_changed(old_control, cx);
        }
    }

    fn screen_lease_changed(&mut self, old_control: Option<i64>, cx: &mut Context<Self>) {
        // On eviction or any intervening epoch, abort the old input queue.
        if self.screen.hand_back.is_none()
            && (!self.screen.can_watch()
                || (old_control.is_some()
                    && old_control != self.screen.release_request().map(|lease| lease.epoch)))
        {
            self.screen.stop_stream(cx);
        }
    }

    pub(super) fn screen_lease_event(&mut self, event: LeaseEvent, cx: &mut Context<Self>) {
        if self
            .screen
            .status
            .as_ref()
            .is_some_and(|status| status.profile_key == event.profile_key)
        {
            self.set_screen_lease(event.lease, cx);
            self.ensure_screen_stream(cx);
            cx.notify();
        }
    }

    pub(super) fn finish_screen(&mut self, op: ScreenOp, reply: Reply, cx: &mut Context<Self>) {
        match op {
            ScreenOp::Status => {
                self.screen.reading_status = false;
                match reply.decode::<ReadStatus>() {
                    Ok(status) => {
                        let resume =
                            self.screen.status.is_none() && self.screen.open && status.supported;
                        self.set_screen_status(status, cx);
                        if resume {
                            self.poll_screen(cx);
                        }
                        self.ensure_screen_stream(cx);
                        self.start_screen_if_none(cx);
                    }
                    Err(reason) if self.screen.status.is_none() && !self.screen.open => {
                        self.screen.supported = Some(false);
                        self.screen.error = Some(reason);
                    }
                    Err(_) => {}
                }
            }
            ScreenOp::Start | ScreenOp::OpenBrowser => match reply.decode::<StartScreen>() {
                Ok(status) => {
                    self.screen.busy = None;
                    self.set_screen_status(status, cx);
                    self.ensure_screen_stream(cx);
                }
                Err(reason) => self.screen_failed(&reason),
            },
            ScreenOp::Observe(view) if view == self.screen.view => {
                self.screen.observing = false;
                match reply.decode::<Observe>() {
                    Ok(observed) => self.watch_screen(observed, cx),
                    Err(reason) => self.screen_retry(&reason),
                }
            }
            ScreenOp::Observe(_) => return,
            ScreenOp::TakeOver => {
                self.screen.busy = None;
                match reply.decode::<Acquire>() {
                    Ok(answer) => self.set_screen_lease(answer.lease, cx),
                    Err(reason) => {
                        self.screen_failed(&reason);
                        self.read_screen_status(cx);
                    }
                }
            }
            ScreenOp::Release => {
                self.screen.busy = None;
                match reply.decode::<Release>() {
                    Ok(answer) => {
                        if answer.lease.holder == "agent" {
                            // Do not give a previous controller socket a capability for the next lease.
                            self.screen.viewer_id = None;
                            self.screen.viewer_reconnected = false;
                        }
                        self.set_screen_lease(answer.lease, cx);
                    }
                    Err(reason) => {
                        self.screen_failed(&reason);
                        self.read_screen_status(cx);
                    }
                }
                self.ensure_screen_stream(cx);
            }
        }
        cx.notify();
    }
}

impl Workspace {
    /// The header's button: only where the gateway reports a screen.
    pub(crate) fn screen_button(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.screen.supported.unwrap_or(self.screen.held) || self.classic {
            return None;
        }
        let human = self.screen.human();
        Some(
            button("screen-toggle", "", palette)
                .relative()
                .size(px(28.))
                .flex_none()
                .px(px(0.))
                .rounded(px(6.))
                .justify_center()
                .when(self.screen.open, |b| b.bg(palette.selected))
                .child(crate::icons::icon(
                    "monitor",
                    if human {
                        palette.brand_ink
                    } else {
                        palette.ink.opacity(0.6)
                    },
                    16.,
                ))
                .children(probe::region(&self.probe, "screen-toggle", None))
                .tooltip(tooltip_with(
                    if self.screen.mine() {
                        "Agent's screen · you have control"
                    } else {
                        "Agent's screen"
                    },
                    Some(if cfg!(target_os = "macos") {
                        "⌘ Shift S"
                    } else {
                        "Ctrl Shift S"
                    }),
                    palette,
                ))
                .on_click(cx.listener(|app, _, window, cx| app.toggle_screen(window, cx)))
                .into_any_element(),
        )
    }

    /// The view over the sessions area: screen left, live chat right.
    pub(crate) fn screen_layer(
        &self,
        palette: Palette,
        left: f32,
        right: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.screen.open {
            return None;
        }
        let chat_width = 420.;
        let tile = self.stage_tile();
        Some(
            row()
                .id("screen-layer")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(left))
                .right(px(right))
                .occlude()
                // The board's surface: glass where the window is glass, opaque otherwise.
                .bg(if palette.glass {
                    palette.stage
                } else {
                    palette.stage.opacity(1.)
                })
                .items_start()
                .children(probe::region(&self.probe, "screen-layer", None))
                .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        app.close_screen(window, cx);
                    }
                }))
                .child(self.screen_pane(palette, cx))
                .child(
                    column()
                        .flex_none()
                        .w(px(chat_width))
                        .h_full()
                        .border_l_1()
                        .border_color(palette.hairline)
                        .children(probe::region(&self.probe, "screen-chat", None))
                        .child(self.chat_surface(tile, palette, None, false, cx)),
                )
                .into_any_element(),
        )
    }

    /// The screen floats on the stage; everything you can do to it sits in one dock below.
    fn screen_pane(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let body = match self.screen.frame.clone() {
            Some(image) => self.screen_surface(image, palette, cx).into_any_element(),
            None => self.screen_placeholder(palette, cx),
        };
        column()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(24.))
            .pt(px(24.))
            .pb(px(16.))
            .gap(px(16.))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(probe::region(&self.probe, "screen-frame", None))
                    .child(body),
            )
            .child(row().justify_center().child(self.screen_dock(palette, cx)))
    }

    /// What to say while there is no picture, and whether that is only a matter of time.
    fn screen_absence(&self) -> (String, Option<String>, bool) {
        let screen = &self.screen;
        let waiting = |title: &str| (title.to_owned(), None, true);
        let Some(status) = &screen.status else {
            return waiting("Finding the agent's screen");
        };
        let missing = status
            .screens
            .iter()
            .find(|item| item.id == screen.current())
            .and_then(|item| item.missing.clone());
        if let Some(package) = missing {
            let title = format!("Showing the agent's browser needs {package}");
            return (
                title,
                Some("Install it on the agent's machine.".into()),
                false,
            );
        }
        if screen.browser_closed() {
            return if screen.busy.is_some() {
                waiting("Opening the browser")
            } else {
                let detail = "The agent opens one when it needs a page.";
                ("No browser is open".into(), Some(detail.into()), false)
            };
        }
        if screen.showable() {
            return if screen.human() && !screen.mine() {
                let detail = "It comes back here when they hand control back.";
                (
                    "Someone else is in control".into(),
                    Some(detail.into()),
                    false,
                )
            } else if screen.mine() && screen.viewer_reconnected {
                let detail = "Hand back, then take control again.";
                (
                    "The connection was replaced".into(),
                    Some(detail.into()),
                    false,
                )
            } else if screen.current() == BROWSER {
                waiting("Opening the agent's browser")
            } else {
                waiting("Opening the agent's desktop")
            };
        }
        if !status.installed {
            let detail = match (&status.install_command, status.missing.is_empty()) {
                (Some(command), _) => Some(command.clone()),
                (None, false) => Some(format!("Missing {}.", status.missing.join(", "))),
                (None, true) => None,
            };
            return ("No screen on the agent's machine".into(), detail, false);
        }
        if let Some(blocker) = &status.blocker {
            return (
                "The screen can't start".into(),
                Some(blocker.clone()),
                false,
            );
        }
        if screen.busy.is_some() {
            return waiting("Starting the screen");
        }
        ("No screen is running".into(), None, false)
    }

    fn screen_placeholder(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (title, detail, waiting) = self.screen_absence();
        let glyph = crate::icons::icon("monitor", palette.ink.opacity(0.5), 28.);
        let startable = !waiting
            && !self.screen.showable()
            && self.screen.status.as_ref().is_some_and(|status| {
                status.installed && status.blocker.is_none() && status.screens.is_empty()
            });
        let openable = !waiting && self.screen.browser_closed();
        column()
            .relative()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(palette.hairline)
            .bg(palette.ink.opacity(0.03))
            .children(probe::region(&self.probe, "screen-empty", None))
            .child(if waiting && !crate::shell_widgets::reduced_motion() {
                crate::shell_widgets::endless(
                    Duration::from_millis(1400),
                    crate::shell_widgets::BREATH,
                    |t| {
                        div()
                            .child(glyph)
                            .opacity(0.7 + 0.3 * (t * std::f32::consts::TAU).cos())
                            .into_any_element()
                    },
                )
                .into_any_element()
            } else {
                glyph.into_any_element()
            })
            .child(
                div()
                    .text_size(crate::theme::scaled(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .child(title),
            )
            .children(detail.map(|detail| {
                muted(detail, palette)
                    .max_w(px(420.))
                    .text_center()
                    .text_size(crate::theme::scaled(13.))
            }))
            .when(startable, |empty| {
                empty.child(
                    self.dock_button("screen-start", "Start screen", true, palette)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.screen_button_act(ScreenOp::Start, window, cx)
                        })),
                )
            })
            .when(openable, |empty| {
                empty.child(
                    self.dock_button("screen-open-browser", "Open browser", true, palette)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.screen_button_act(ScreenOp::OpenBrowser, window, cx)
                        })),
                )
            })
            .into_any_element()
    }

    fn dock_button(
        &self,
        id: &'static str,
        label: &'static str,
        primary: bool,
        palette: Palette,
    ) -> Stateful<Div> {
        button(id, label, palette)
            .relative()
            .flex_none()
            .h(px(32.))
            .px(px(14.))
            .rounded(px(8.))
            .text_size(crate::theme::scaled(13.))
            .when(primary, |b| {
                b.bg(palette.brand).text_color(palette.on_brand)
            })
            .when(!primary, |b| b.border_color(palette.line))
            .children(probe::region(&self.probe, id, None))
    }

    fn screen_dock(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let screen = &self.screen;
        let ready = screen.busy.is_none() && self.boot == Boot::Ready;
        let (dot, state) = if let Some(error) = &screen.error {
            (palette.error, error.clone())
        } else if let Some(busy) = screen.busy {
            (palette.muted, busy.to_owned())
        } else if screen.mine_here() {
            (palette.brand, "You're in control".to_owned())
        } else if screen.mine() {
            (palette.muted, "You control the other screen".to_owned())
        } else if screen.human() {
            (palette.muted, "Someone else is in control".to_owned())
        } else if screen.frame.is_some() {
            (palette.online, "Live".to_owned())
        } else {
            (palette.muted, "Agent's screen".to_owned())
        };
        let both = screen
            .status
            .as_ref()
            .is_some_and(|status| status.has(BROWSER) && status.has(DESKTOP));
        let this = cx.entity().downgrade();
        row()
            .relative()
            .max_w_full()
            .items_center()
            .gap(px(12.))
            .p(px(6.))
            .pl(px(14.))
            .rounded(px(14.))
            .border_1()
            .border_color(palette.line)
            .bg(palette.elevated)
            .children(probe::region(&self.probe, "screen-dock", None))
            .child(
                row()
                    .relative()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .when(screen.error.is_some(), |state| {
                        state.children(probe::region(&self.probe, "screen-error", None))
                    })
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(palette.ink)
                            .child(state),
                    ),
            )
            .when(both, |dock| {
                dock.child(div().flex_none().child(segmented(
                    "screen-choice",
                    &[(BROWSER, "Browser"), (DESKTOP, "Desktop")],
                    screen.current(),
                    palette,
                    |label| {
                        probe::region(
                            &self.probe,
                            format!("screen-choice-{}", label.to_lowercase()),
                            None,
                        )
                    },
                    move |id, _, cx| {
                        let _ = this.update(cx, |app, cx| app.choose_screen(id, cx));
                    },
                )))
            })
            .when(ready && screen.can_take(), |dock| {
                dock.child(
                    self.dock_button("screen-take-over", "Take control", true, palette)
                        .tooltip(tooltip(
                            "Pause the agent here and use the screen yourself",
                            palette,
                        ))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.screen_button_act(ScreenOp::TakeOver, window, cx)
                        })),
                )
            })
            .when(ready && screen.mine(), |dock| {
                dock.child(
                    self.dock_button("screen-hand-back", "Hand back", false, palette)
                        .tooltip(tooltip("Let the agent carry on", palette))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.screen_button_act(ScreenOp::Release, window, cx)
                        })),
                )
            })
            .child(
                button("screen-close", "", palette)
                    .relative()
                    .flex_none()
                    .size(px(32.))
                    .px(px(0.))
                    .rounded(px(8.))
                    .justify_center()
                    .child(crate::icons::icon("close", palette.muted, 14.))
                    .children(probe::region(&self.probe, "screen-close", None))
                    .tooltip(tooltip_with(
                        if screen.mine() {
                            "Close (you keep control)"
                        } else {
                            "Close"
                        },
                        Some("Esc"),
                        palette,
                    ))
                    .on_click(cx.listener(|app, _, window, cx| app.close_screen(window, cx))),
            )
    }

    pub(crate) fn screen_observation(&self) -> serde_json::Value {
        let status = self.screen.status.as_ref();
        serde_json::json!({
            "supported": self.screen.supported,
            "open": self.screen.open,
            "running": status.map(|s| s.running),
            "holder": status.map(|s| s.lease.holder.clone()),
            "mine": self.screen.mine(),
            "frame": self.screen.frame.is_some(),
            "size": [self.screen.painted.width, self.screen.painted.height],
            "frames": self.screen.painted.frames,
            "view": self.screen.view,
            "driving": self.screen.can_drive(),
            "current": self.screen.current(),
            "busy": self.screen.busy,
            "error": self.screen.error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, Lease, Modifiers, Screen, Status, input::screen_point};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn recovered_release_only_targets_the_matching_holder_and_epoch() {
        let mut status = Status {
            supported: true,
            running: true,
            lease: Lease {
                holder: "human".into(),
                viewer_hash: Some("63a9e8a8c2d8".into()),
                epoch: 7,
                screen: String::new(),
            },
            ..Status::default()
        };
        let mut screen = Screen {
            viewer_id: Some("viewer-1".into()),
            status: Some(status.clone()),
            ..Screen::default()
        };
        assert!(!screen.release_request().unwrap().force);
        screen.viewer_reconnected = true;
        let request = screen.release_request().unwrap();
        assert_eq!(request.viewer_id, "viewer-1");
        assert_eq!(request.epoch, 7);
        assert!(request.force);
        assert!(!screen.can_watch());
        status.lease.viewer_hash = Some("another-viewer".into());
        screen.status = Some(status);
        assert!(screen.release_request().is_none());
    }

    #[test]
    fn opens_on_the_agents_browser_and_control_stays_on_the_screen_it_was_taken_on() {
        let info = |id: &str| super::ScreenInfo {
            id: id.into(),
            missing: None,
            open: None,
        };
        let mut screen = Screen {
            open: true,
            viewer_id: Some("viewer-1".into()),
            status: Some(Status {
                running: true,
                screens: vec![info("browser"), info("desktop")],
                lease: Lease {
                    holder: "human".into(),
                    viewer_hash: Some("63a9e8a8c2d8".into()),
                    epoch: 1,
                    screen: "browser".into(),
                },
                ..Status::default()
            }),
            ..Screen::default()
        };
        assert_eq!(screen.current(), "browser");
        assert!(screen.showable() && screen.mine_here());
        screen.choice = Some("desktop");
        assert!(screen.mine() && !screen.mine_here());
        // The picked screen went away: back to the agent's own.
        screen.status.as_mut().unwrap().screens.pop();
        assert_eq!(screen.current(), "browser");
        // Its last window closed: nothing to stream, and the view offers to open one.
        screen.status.as_mut().unwrap().screens[0].open = Some(false);
        assert!(screen.browser_closed() && !screen.can_watch());
    }

    #[test]
    fn releases_keys_modifiers_and_pointer_buttons_once() {
        let mut screen = Screen {
            keys: [("a".into(), 97)].into(),
            modifiers: Modifiers {
                control: true,
                ..Modifiers::default()
            },
            buttons: 1,
            pointer: (120, 80),
            ..Screen::default()
        };
        // No Debug on Input: what someone types must not be printable.
        assert!(
            screen.releases()
                == [
                    Input::Key {
                        keysym: 97,
                        down: false
                    },
                    Input::Key {
                        keysym: super::rfb::KEYSYM_CONTROL,
                        down: false
                    },
                    Input::Pointer {
                        x: 120,
                        y: 80,
                        buttons: 0
                    },
                ]
        );
        assert!(screen.releases().is_empty());
    }

    #[test]
    fn letterbox_is_excluded_and_remote_edges_are_clamped() {
        let fitted = Bounds::new(point(px(20.), px(100.)), size(px(480.), px(270.)));
        assert_eq!(
            screen_point(fitted, (1920, 1080), point(px(20.), px(90.))),
            None
        );
        assert_eq!(
            screen_point(fitted, (1920, 1080), point(px(260.), px(235.))),
            Some((960, 540))
        );
        assert_eq!(
            screen_point(fitted, (1920, 1080), point(px(499.9), px(369.9))),
            Some((1919, 1079))
        );
    }
}
