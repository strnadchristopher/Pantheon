//! Computer use: the agent's screen beside its chat.
//!
//! The header's monitor button (shown only when the gateway reports a Bot Screen for this profile)
//! opens a view over the sessions area: the screen on the left, as large as it fits, and the active
//! chat on the right, live (composer, approvals and Stop included), so the person can talk to the
//! agent while they watch or drive.
//!
//! Authority stays with the gateway's existing screen control (`display.*`): the lease says who
//! drives. "Take over" mints this connection's viewer id (`display.observe`) and acquires the lease
//! (`display.lease.acquire`); the agent's screen tools wait while a human holds it. "Hand back"
//! releases with the same id. Nothing here acquires anything on its own, and closing the view keeps
//! a held lease (the person may be mid-login): only Hand back gives control away.
//!
//! While the agent drives, the view polls `display.thumbnail` (read-only) about once a second, and
//! only while open. The gateway suppresses frames while a human holds the lease (they may be typing
//! a password), so the native view then shows the takeover state; interactive input needs the RFB
//! stream on `/api/display/ws` (see PARITY-STATUS.md, "Computer use").
use super::{Boot, Operation, Workspace};
use crate::{
    probe,
    shell_widgets::{tooltip, tooltip_with},
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{gateway::Reply, wire::Method};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};

const FRAME_EVERY: Duration = Duration::from_millis(1000);
const STATUS_EVERY: u32 = 3;

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Lease {
    pub holder: String,
    pub viewer_hash: Option<String>,
    pub epoch: i64,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Status {
    pub supported: bool,
    pub installed: bool,
    pub missing: Vec<String>,
    pub running: bool,
    pub geometry: String,
    pub install_command: Option<String>,
    pub blocker: Option<String>,
    pub lease: Lease,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Thumbnail {
    pub data_url: Option<String>,
    pub suppressed: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Observed {
    pub viewer_id: String,
    pub lease: Lease,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct LeaseReply {
    pub lease: Lease,
}

#[derive(Serialize)]
struct Acquire {
    viewer_id: String,
    reason: String,
}

#[derive(Serialize)]
struct Release {
    viewer_id: String,
    force: bool,
}

// `Method` is implemented on the params types: the call sends exactly what it is given.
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
struct ReadThumbnail {}
params_method!(ReadThumbnail, "display.thumbnail", Thumbnail);
#[derive(Serialize)]
struct StartScreen {}
params_method!(StartScreen, "display.start", Status);
#[derive(Serialize)]
struct Observe {}
params_method!(Observe, "display.observe", Observed);
params_method!(Acquire, "display.lease.acquire", LeaseReply);
params_method!(Release, "display.lease.release", LeaseReply);

#[derive(Clone, Debug)]
pub(crate) enum ScreenOp {
    Status,
    Thumbnail,
    Start,
    /// Observe, then acquire with the minted id.
    TakeOver,
    Acquire,
    Release,
}

#[derive(Default)]
pub(crate) struct Screen {
    /// `display.status` answered: `Some(false)` hides the button (no screen, or an owner
    /// without the methods).
    pub supported: Option<bool>,
    pub status: Option<Status>,
    pub open: bool,
    pub frame: Option<Arc<gpui::Image>>,
    pub suppressed: Option<String>,
    /// The viewer id can still release its own lease on a replacement connection.
    viewer_id: Option<String>,
    viewer_reconnected: bool,
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    /// The poll that is running (a new open or connection replaces it).
    poll: u64,
    reading_frame: bool,
}

impl Screen {
    pub(crate) fn disconnect(&mut self) {
        self.viewer_reconnected = self.viewer_id.is_some();
        self.supported = None;
        self.status = None;
        self.frame = None;
        self.suppressed = None;
        self.busy = None;
        self.error = None;
        self.reading_frame = false;
        self.poll += 1;
    }

    /// The person holds the lease through this window.
    pub(crate) fn mine(&self) -> bool {
        let Some(viewer_id) = &self.viewer_id else {
            return false;
        };
        self.status.as_ref().is_some_and(|status| {
            status.lease.holder == "human"
                && status.lease.viewer_hash.as_deref()
                    == Some(&format!("{:x}", Sha256::digest(viewer_id.as_bytes()))[..12])
        })
    }

    fn release_request(&self) -> Option<Release> {
        self.viewer_id
            .as_ref()
            .filter(|_| self.mine())
            .map(|id| Release {
                viewer_id: id.clone(),
                // Skip the connection's mint check after reconnect. The exact holder id
                // still has to match under the gateway's lease lock.
                force: self.viewer_reconnected,
            })
    }

    pub(crate) fn human(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|status| status.lease.holder == "human")
    }
}

/// The JPEG inside a `data:` URL, if that is what it is.
pub(crate) fn frame_bytes(data_url: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let (head, body) = data_url.split_once(',')?;
    if !head.starts_with("data:image/") || !head.ends_with(";base64") {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .ok()
}

impl Workspace {
    /// Asked once per connection: is there a Bot Screen for this profile?
    pub(crate) fn probe_screen(&mut self, cx: &mut Context<Self>) {
        if self.screen.supported.is_some() || self.boot != Boot::Ready {
            return;
        }
        self.screen.supported = Some(false);
        if !self.call(Operation::Screen(ScreenOp::Status), ReadStatus {}, cx) {
            self.screen.supported = None;
        }
    }

    pub(crate) fn toggle_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screen.open {
            self.close_screen(window, cx);
        } else {
            self.open_screen(cx);
            // The live chat beside the screen takes the keys (Escape closes the view).
            if self.screen.open {
                self.focus_draft(window, cx);
            }
        }
    }

    pub(crate) fn open_screen(&mut self, cx: &mut Context<Self>) {
        if self.screen.supported != Some(true) || self.boot != Boot::Ready {
            return;
        }
        self.screen.open = true;
        self.screen.error = None;
        self.call(Operation::Screen(ScreenOp::Status), ReadStatus {}, cx);
        self.poll_screen(cx);
        cx.notify();
    }

    /// Closing keeps a held lease: only Hand back gives control away.
    pub(crate) fn close_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen.open = false;
        self.screen.poll += 1;
        self.screen.frame = None;
        self.focus_draft(window, cx);
        cx.notify();
    }

    fn poll_screen(&mut self, cx: &mut Context<Self>) {
        self.screen.poll += 1;
        let poll = self.screen.poll;
        let generation = self.connection;
        cx.spawn(async move |app, cx| {
            let mut tick = 0u32;
            loop {
                let alive = app.update(cx, |app, cx| {
                    if !app.screen.open || app.screen.poll != poll || app.connection != generation {
                        return false;
                    }
                    if app.boot == Boot::Ready {
                        if tick % STATUS_EVERY == 0 && tick > 0 {
                            app.call(Operation::Screen(ScreenOp::Status), ReadStatus {}, cx);
                        }
                        let running = app.screen.status.as_ref().is_some_and(|s| s.running);
                        if running && !app.screen.reading_frame {
                            app.screen.reading_frame = app.call(
                                Operation::Screen(ScreenOp::Thumbnail),
                                ReadThumbnail {},
                                cx,
                            );
                        }
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
                tick = tick.wrapping_add(1);
                cx.background_executor().timer(FRAME_EVERY).await;
            }
        })
        .detach();
    }

    /// A click on Start, Take over or Hand back. Each button is replaced by the next state's, so
    /// the keys go back to the live chat's composer (Escape still closes, typing reaches the chat).
    fn screen_button_act(&mut self, op: ScreenOp, window: &mut Window, cx: &mut Context<Self>) {
        self.screen_act(op, cx);
        self.focus_draft(window, cx);
    }

    fn screen_act(&mut self, op: ScreenOp, cx: &mut Context<Self>) {
        if self.screen.busy.is_some() || self.boot != Boot::Ready {
            return;
        }
        self.screen.error = None;
        let sent = match &op {
            ScreenOp::Start => {
                self.screen.busy = Some("Starting the screen…");
                self.call(Operation::Screen(op.clone()), StartScreen {}, cx)
            }
            ScreenOp::TakeOver => {
                self.screen.busy = Some("Taking over…");
                match self
                    .screen
                    .viewer_id
                    .clone()
                    .filter(|_| !self.screen.viewer_reconnected)
                {
                    Some(viewer_id) => self.call(
                        Operation::Screen(ScreenOp::Acquire),
                        Acquire {
                            viewer_id,
                            reason: "Taken over from Pantheon".into(),
                        },
                        cx,
                    ),
                    None => self.call(Operation::Screen(ScreenOp::TakeOver), Observe {}, cx),
                }
            }
            ScreenOp::Release => {
                let Some(release) = self.screen.release_request() else {
                    return;
                };
                self.screen.busy = Some("Handing back…");
                self.call(Operation::Screen(ScreenOp::Release), release, cx)
            }
            _ => return,
        };
        if !sent {
            self.screen.busy = None;
            self.screen.error = Some("Reconnect to control the screen.".into());
        }
        cx.notify();
    }

    pub(super) fn finish_screen(&mut self, op: ScreenOp, reply: Reply, cx: &mut Context<Self>) {
        let fail = |app: &mut Self, reason: String| {
            let line = reason.lines().next().unwrap_or(&reason).to_owned();
            app.screen.busy = None;
            app.screen.error = Some(line);
        };
        match op {
            ScreenOp::Status => match reply.decode::<ReadStatus>() {
                Ok(status) => {
                    let resume_poll =
                        self.screen.status.is_none() && self.screen.open && status.supported;
                    self.screen.supported = Some(status.supported);
                    if !status.supported {
                        self.screen.open = false;
                    }
                    self.screen.status = Some(status);
                    if resume_poll {
                        self.poll_screen(cx);
                    }
                }
                Err(reason) => {
                    if self.screen.status.is_none() {
                        // An owner without the methods, or no screen for this profile.
                        self.screen.supported = Some(false);
                        self.screen.open = false;
                    } else {
                        fail(self, reason);
                    }
                }
            },
            ScreenOp::Thumbnail => {
                self.screen.reading_frame = false;
                if let Ok(thumbnail) = reply.decode::<ReadThumbnail>() {
                    self.screen.suppressed = thumbnail.suppressed.clone();
                    if let Some(bytes) = thumbnail.data_url.as_deref().and_then(frame_bytes) {
                        self.screen.frame = super::PastedImage::preview_of("jpg", &bytes);
                    }
                }
            }
            ScreenOp::Start => match reply.decode::<StartScreen>() {
                Ok(status) => {
                    self.screen.busy = None;
                    self.screen.status = Some(status);
                }
                Err(reason) => fail(self, reason),
            },
            ScreenOp::TakeOver => match reply.decode::<Observe>() {
                Ok(observed) if !observed.viewer_id.is_empty() => {
                    self.screen.viewer_id = Some(observed.viewer_id);
                    self.screen.viewer_reconnected = false;
                    self.screen.busy = None;
                    self.screen_act(ScreenOp::TakeOver, cx);
                    return;
                }
                Ok(_) => fail(self, "The gateway did not name a viewer".into()),
                Err(reason) => fail(self, reason),
            },
            ScreenOp::Acquire | ScreenOp::Release => match reply.decode::<Acquire>() {
                Ok(answer) => {
                    self.screen.busy = None;
                    if let Some(status) = &mut self.screen.status {
                        status.lease = answer.lease;
                    }
                    if !self.screen.human() {
                        // Back with the agent: frames resume on the next tick.
                        self.screen.suppressed = None;
                    }
                }
                Err(reason) => fail(self, reason),
            },
        }
        cx.notify();
    }

    /// The header's button: only where the gateway reports a screen.
    pub(crate) fn screen_button(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.screen.supported != Some(true) || self.classic {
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
                .right_0()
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

    fn screen_pane(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let screen = &self.screen;
        let status = screen.status.as_ref();
        let human = screen.human();
        let mine = screen.mine();
        let running = status.is_some_and(|s| s.running);
        let holder = match (human, mine) {
            (true, true) => "You have control. The agent waits until you hand back.",
            (true, false) => "Someone else has control of this screen.",
            (false, _) => "The agent is driving. Take over to use the screen yourself.",
        };
        let mut pane = column()
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(16.))
            .gap(px(12.))
            .child(
                row()
                    .gap(px(10.))
                    .child(crate::icons::icon(
                        "monitor",
                        palette.ink.opacity(0.75),
                        16.,
                    ))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.ink)
                            .child("Agent's screen"),
                    )
                    .when_some(
                        status.map(|s| s.geometry.clone()).filter(|g| !g.is_empty()),
                        |r, g| r.child(muted(g, palette).text_size(px(12.))),
                    )
                    .child(div().flex_1())
                    .children(
                        screen
                            .busy
                            .map(|busy| muted(busy, palette).text_size(px(12.))),
                    )
                    .when(
                        running && !human && screen.busy.is_none() && self.boot == Boot::Ready,
                        |r| {
                            r.child(
                                button("screen-take-over", "Take over", palette)
                                    .relative()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .text_size(px(12.))
                                    .bg(palette.brand)
                                    .text_color(palette.on_brand)
                                    .children(probe::region(&self.probe, "screen-take-over", None))
                                    .tooltip(tooltip(
                                        "Pause the agent's screen use and take control",
                                        palette,
                                    ))
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.screen_button_act(ScreenOp::TakeOver, window, cx)
                                    })),
                            )
                        },
                    )
                    .when(
                        mine && screen.busy.is_none() && self.boot == Boot::Ready,
                        |r| {
                            r.child(
                                button("screen-hand-back", "Hand back", palette)
                                    .relative()
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .text_size(px(12.))
                                    .border_color(palette.line)
                                    .children(probe::region(&self.probe, "screen-hand-back", None))
                                    .tooltip(tooltip("Give control back to the agent", palette))
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.screen_button_act(ScreenOp::Release, window, cx)
                                    })),
                            )
                        },
                    )
                    .child(
                        button("screen-close", "", palette)
                            .relative()
                            .size(px(28.))
                            .px(px(0.))
                            .rounded(px(6.))
                            .justify_center()
                            .child(crate::icons::icon("close", palette.muted, 14.))
                            .children(probe::region(&self.probe, "screen-close", None))
                            .tooltip(tooltip_with(
                                if mine {
                                    "Close (you keep control)"
                                } else {
                                    "Close"
                                },
                                Some("Esc"),
                                palette,
                            ))
                            .on_click(
                                cx.listener(|app, _, window, cx| app.close_screen(window, cx)),
                            ),
                    ),
            );
        if let Some(error) = &screen.error {
            pane = pane.child(
                div()
                    .relative()
                    .text_size(px(12.))
                    .text_color(palette.error)
                    .children(probe::region(&self.probe, "screen-error", None))
                    .child(error.clone()),
            );
        }
        let body: AnyElement = match status {
            None => muted("Reading the screen…", palette).into_any_element(),
            Some(status) if !status.installed => column()
                .gap(px(8.))
                .child(muted(
                    format!(
                        "The screen isn't installed on this machine{}.",
                        if status.missing.is_empty() {
                            String::new()
                        } else {
                            format!(" (missing {})", status.missing.join(", "))
                        }
                    ),
                    palette,
                ))
                .children(status.install_command.clone().map(|command| {
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(px(12.))
                        .text_color(palette.ink)
                        .child(command)
                }))
                .into_any_element(),
            Some(status) if !status.running => column()
                .gap(px(10.))
                .child(muted(
                    status.blocker.clone().unwrap_or_else(|| {
                        "The screen is stopped. It starts when the agent needs it, or now.".into()
                    }),
                    palette,
                ))
                .when(status.blocker.is_none() && screen.busy.is_none(), |c| {
                    c.child(
                        button("screen-start", "Start screen", palette)
                            .relative()
                            .h(px(30.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .text_size(px(13.))
                            .border_color(palette.line)
                            .children(probe::region(&self.probe, "screen-start", None))
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.screen_button_act(ScreenOp::Start, window, cx)
                            })),
                    )
                })
                .into_any_element(),
            Some(_) => {
                let frame = (!human).then(|| screen.frame.clone()).flatten();
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(gpui::black().opacity(if palette.dark { 0.35 } else { 0.06 }))
                    .children(probe::region(&self.probe, "screen-frame", None))
                    .child(match frame {
                        Some(image) => img(ImageSource::Image(image))
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        None => muted(
                            if human {
                                "Frames pause while a person has control."
                            } else {
                                "Waiting for the first frame…"
                            },
                            palette,
                        )
                        .into_any_element(),
                    })
                    .into_any_element()
            }
        };
        pane.child(body)
            .child(muted(holder, palette).text_size(px(12.)))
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
            "suppressed": self.screen.suppressed,
            "busy": self.screen.busy,
            "error": self.screen.error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Lease, Screen, Status, frame_bytes};

    #[test]
    fn reconnect_can_hand_back_the_same_lease_but_leaves_a_new_holder_alone() {
        // SHA-256 prefix for "viewer-1", as sent by display.status.
        let mut status = Status {
            supported: true,
            running: true,
            lease: Lease {
                holder: "human".into(),
                viewer_hash: Some("63a9e8a8c2d8".into()),
                ..Lease::default()
            },
            ..Status::default()
        };
        let mut screen = Screen {
            viewer_id: Some("viewer-1".into()),
            status: Some(status.clone()),
            ..Screen::default()
        };
        assert!(!screen.release_request().unwrap().force);

        screen.disconnect();
        assert!(screen.release_request().is_none());
        screen.status = Some(status.clone());
        let request = screen.release_request().expect("Hand back after reconnect");
        assert_eq!(request.viewer_id, "viewer-1");
        assert!(request.force);

        status.lease.viewer_hash = Some("another-viewer".into());
        screen.status = Some(status);
        assert!(screen.release_request().is_none());
    }

    #[test]
    fn only_a_base64_image_data_url_is_a_frame() {
        assert_eq!(
            frame_bytes("data:image/jpeg;base64,/9j/"),
            Some(vec![0xff, 0xd8, 0xff])
        );
        assert_eq!(frame_bytes("data:text/html;base64,PGI+"), None);
        assert_eq!(frame_bytes("data:image/jpeg,raw"), None);
        assert_eq!(frame_bytes("not a url"), None);
        assert_eq!(frame_bytes("data:image/jpeg;base64,***"), None);
    }
}
