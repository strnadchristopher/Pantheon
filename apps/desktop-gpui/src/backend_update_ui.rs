//! The backend update bar: a slim strip on the composer's top edge. It floats over the clear space
//! under the last message, so it never moves the transcript. What it says comes from `backend_update`.

use super::Workspace;
use crate::{
    probe,
    theme::Palette,
    ui::{button, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    backend_update::{self, Shown, State, Tracker},
    workspace_lifecycle::Boot,
};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(1);
/// A connected client with no update running asks on every fifth tick.
const IDLE_TICKS: u32 = 5;
const TRACK: f32 = 72.;
const HEIGHT: f32 = 24.;

#[derive(Default)]
pub(crate) struct BackendUpdate {
    tracker: Tracker,
    /// The remote machine this belongs to; `None` is the local backend.
    remote: Option<String>,
    origin: Option<String>,
    /// The connection on which the backend turned out not to know the contract.
    unsupported: Option<u64>,
    shown: Option<Shown>,
    /// Where the progress bar glides from.
    from: f32,
}

impl BackendUpdate {
    fn refresh(&mut self) -> bool {
        let shown = self.tracker.shown();
        if shown == self.shown {
            return false;
        }
        self.from = self.shown.as_ref().map_or(0., |shown| shown.progress);
        self.shown = shown;
        true
    }
}

impl Workspace {
    pub(super) fn watch_backend_update(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            let agent = backend_update::agent();
            let mut ticks = 0;
            loop {
                let Ok(target) = app.update(cx, |app, cx| app.backend_update_target(ticks, cx))
                else {
                    return;
                };
                ticks = ticks.wrapping_add(1);
                if let Some((origin, connection)) = target {
                    let (agent, url) = (agent.clone(), origin.clone());
                    let answer = cx
                        .background_executor()
                        .spawn(async move { backend_update::fetch(&agent, &url) })
                        .await;
                    let _ = app.update(cx, |app, cx| {
                        let update = &mut app.update_status;
                        // The person moved to another machine while this one was being asked.
                        if update.origin.as_ref() != Some(&origin) {
                            return;
                        }
                        if matches!(answer, backend_update::Answer::Unsupported) {
                            update.unsupported = Some(connection);
                        }
                        update.tracker.answer(answer, Instant::now());
                        if update.refresh() {
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(TICK).await;
            }
        })
        .detach();
    }

    /// Whom to ask on this tick, if anyone.
    fn backend_update_target(
        &mut self,
        tick: u32,
        cx: &mut Context<Self>,
    ) -> Option<(String, u64)> {
        let remote = self
            .launch
            .remote
            .as_ref()
            .map(|remote| remote.base.clone());
        let connected = self.boot == Boot::Ready;
        let update = &mut self.update_status;
        if update.remote != remote {
            *update = BackendUpdate {
                remote: remote.clone(),
                ..Default::default()
            };
            cx.notify();
        }
        // A local backend's address is known once it has connected, and kept while it restarts.
        let local = || {
            let identity = self.identity.as_ref().filter(|_| connected)?;
            identity.api_origin.clone()
        };
        if let Some(origin) = remote.or_else(local) {
            update.origin = Some(origin);
        }
        let due = !connected || update.tracker.active() || tick.is_multiple_of(IDLE_TICKS);
        if !due || update.unsupported == Some(self.connection) {
            return None;
        }
        Some((update.origin.clone()?, self.connection))
    }

    /// An update explains the lost connection, so the tracker's "Reconnecting" gives way to it.
    pub(crate) fn update_explains_outage(&self) -> bool {
        self.link_lost() && self.update_status.tracker.active()
    }

    pub(crate) fn backend_update_bar(
        &self,
        active: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.update_status.shown.as_ref()?;
        let failed = shown.state == State::Failed;
        let tone = match shown.state {
            State::Failed | State::Stalled => palette.error,
            _ => palette.brand_ink,
        };
        let probe = self.probe.clone().filter(|_| active);
        let small = crate::theme::scaled(12.);
        let mark = probe.clone().map(|probe| {
            let text = serde_json::json!({"title": shown.title, "text": shown.text,
                "progress": shown.progress, "position": shown.position});
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record("backend-update".into(), bounds, None, Some(text));
                },
            )
            .absolute()
            .inset_0()
        });
        let bar = row()
            .absolute()
            .bottom_full()
            .left_0()
            .right_0()
            .h(px(HEIGHT))
            .px(px(12.))
            .gap(px(8.))
            .bg(palette.elevated)
            .border_t_1()
            .border_color(palette.hairline)
            .children(mark)
            .child(
                div()
                    .flex_none()
                    .text_size(small)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if tone == palette.error {
                        tone
                    } else {
                        palette.ink
                    })
                    .child(shown.title),
            )
            .when(!failed, |bar| {
                bar.child(self.backend_update_progress(shown, tone, palette))
            })
            .child(
                muted(shown.text.clone(), palette)
                    .min_w_0()
                    .truncate()
                    .text_size(small),
            )
            .when_some(shown.position, |bar, (index, total)| {
                bar.child(
                    muted(format!("{index} of {total}"), palette)
                        .flex_none()
                        .text_size(small)
                        .opacity(0.7),
                )
            })
            .when(failed, |bar| {
                bar.child(
                    button("backend-update-dismiss", "", palette)
                        .relative()
                        .flex_none()
                        .size(px(20.))
                        .px_0()
                        .justify_center()
                        .child(crate::icons::icon("close", palette.muted, 12.))
                        .tooltip(crate::shell_widgets::tooltip("Dismiss", palette))
                        .children(probe::region(&probe, "backend-update-dismiss", None))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.update_status.tracker.dismiss();
                            app.update_status.refresh();
                            cx.notify();
                        })),
                )
            });
        Some(if crate::shell_widgets::reduced_motion() {
            bar.into_any_element()
        } else {
            let run = shown.run_id.clone().unwrap_or_default();
            bar.with_animation(
                SharedString::from(format!("backend-update-enter-{run}")),
                Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                |bar, t| bar.opacity(t),
            )
            .into_any_element()
        })
    }

    fn backend_update_progress(&self, shown: &Shown, tone: Hsla, palette: Palette) -> Div {
        let (from, to) = (self.update_status.from, shown.progress);
        let fill = div().h_full().rounded_full().bg(tone);
        let fill = if crate::shell_widgets::reduced_motion() || from == to {
            fill.w(relative(to)).into_any_element()
        } else {
            fill.with_animation(
                SharedString::from(format!("backend-update-progress-{to}")),
                Animation::new(Duration::from_millis(420)).with_easing(ease_out_quint()),
                move |fill, t| fill.w(relative(from + (to - from) * t)),
            )
            .into_any_element()
        };
        div()
            .flex_none()
            .w(px(TRACK))
            .h(px(4.))
            .rounded_full()
            .overflow_hidden()
            .bg(palette.ink.opacity(0.12))
            .child(fill)
    }
}
