//! The recovery checkpoint on a chat's status shelf: Resume or Leave, never automatic.
use super::{Tile, Workspace};
use crate::{
    probe,
    shell_widgets::tooltip,
    theme::Palette,
    ui::{button, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    context_usage::Reading,
    recovery::{self, Checkpoint, Kind, Left, Quiet, RESUME_TEXT},
    wire::{ActivityState, Event},
    workspace_lifecycle::Boot,
};
use std::path::PathBuf;

#[derive(Default)]
pub(crate) struct Recovery {
    pub(crate) left: Left,
    path: Option<PathBuf>,
}

impl Workspace {
    pub(super) fn restore_recovery(&mut self, directory: &std::path::Path, scope: &str) {
        let path = Left::path(directory, scope);
        self.recovery.left = Left::load(&path);
        self.recovery.path = Some(path);
    }

    /// A turn starting or ending: the checkpoint it raises or clears, and its context reading.
    pub(super) fn observe_turn_edge(&mut self, key: u64, event: &Event) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(session) = tile.session.as_ref().map(|s| s.session_id.clone()) else {
            return;
        };
        if event.kind == "message.start" {
            // New work supersedes any offer to resume the old.
            tile.checkpoint = None;
            tile.checkpoint_stop = false;
            return;
        }
        let paused = event.payload["paused"].as_bool() == Some(true);
        let asked = tile.checkpoint_stop;
        tile.checkpoint_stop = false;
        let interrupted = event.text("status") == Some("interrupted") && !paused;
        // The person's own Stop is their decision; only a stop they did not make (or one they
        // made from a stalled checkpoint, to recover) raises an offer.
        tile.checkpoint = (interrupted && (!tile.interrupting || asked))
            .then(|| Checkpoint::interrupted(&session, &tile.messages));
        // Their Stop also answers the "no reply" the stopped turn leaves behind, now and after a
        // restart.
        let stopped = (interrupted && tile.interrupting && !asked)
            .then(|| Checkpoint::unanswered(&session, &tile.messages))
            .flatten();
        if let Some(stopped) = stopped {
            self.recovery.left.leave(stopped.marker);
            if let Some(path) = &self.recovery.path {
                let _ = self.recovery.left.save(path);
            }
        }
        if let Some(reading) = Reading::from_usage(&event.payload["usage"]) {
            self.context_turn(&session, reading);
        }
    }

    /// The offer this chat would show, before newer intent and Leave are applied.
    fn raw_checkpoint(&self, tile: &Tile) -> Option<Checkpoint> {
        let session = tile.session.as_ref()?;
        if self.is_home(tile) || tile.refreshing || tile.preview {
            return None;
        }
        if let Some(checkpoint) = &tile.checkpoint {
            return Some(checkpoint.clone());
        }
        if tile.running {
            let (activity, _) = self.activity.get(&session.session_id)?;
            return (activity.summary.state == ActivityState::Stalled).then(|| {
                Checkpoint::stalled(
                    &session.session_id,
                    activity.summary.last_activity_at,
                    activity.seconds_since_activity,
                )
            });
        }
        Checkpoint::unanswered(&session.session_id, &tile.messages)
    }

    /// The checkpoint to show now, if any.
    pub(crate) fn checkpoint(&self, tile: &Tile, cx: &App) -> Option<Checkpoint> {
        let checkpoint = self.raw_checkpoint(tile)?;
        let quiet = Quiet {
            running: tile.running,
            // An acknowledged send stays in `optimistic` after it lands; only one in flight counts.
            sending: tile.submission.pending().is_some()
                || tile
                    .optimistic
                    .as_ref()
                    .is_some_and(|send| send.in_flight() || send.waiting())
                || !tile.pending.is_empty()
                || hermes_desktop_gpui::drafts::sends_by_itself(&tile.outbox),
            recovering: tile.submission.recovery().is_some(),
            draft_empty: tile.draft.read(cx).text.trim().is_empty() && tile.images.is_empty(),
            connected: self.boot == Boot::Ready,
        };
        recovery::visible(&checkpoint, quiet, &self.recovery.left).then_some(checkpoint)
    }

    fn resume_checkpoint(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if self.checkpoint(tile, cx).is_none() {
            return;
        }
        if self.submit_text(key, RESUME_TEXT.to_owned(), false, cx)
            && let Some(tile) = self.tile_mut(key)
        {
            tile.checkpoint = None;
        }
        cx.notify();
    }

    fn leave_checkpoint(&mut self, key: u64, checkpoint: Checkpoint, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        tile.checkpoint = None;
        // Leaving an interrupted turn also leaves the "no reply" it may show after a restart.
        let also = tile.session.as_ref().and_then(|session| {
            Checkpoint::unanswered(&session.session_id, &tile.messages).map(|c| c.marker)
        });
        self.recovery.left.leave(checkpoint.marker);
        if let Some(marker) = also.filter(|_| checkpoint.kind == Kind::Interrupted) {
            self.recovery.left.leave(marker);
        }
        if let Some(path) = &self.recovery.path {
            let _ = self.recovery.left.save(path);
        }
        cx.notify();
    }

    fn stop_stalled(&mut self, key: u64, cx: &mut Context<Self>) {
        self.activate_tile(key, cx);
        if let Some(tile) = self.tile_mut(key) {
            tile.checkpoint_stop = true;
        }
        self.interrupt(cx);
        if let Some(tile) = self.tile_mut(key)
            && !tile.interrupting
        {
            tile.checkpoint_stop = false;
        }
    }

    /// One shelf row: what happened, then Resume (or Stop for a stalled turn) and Leave.
    pub(crate) fn checkpoint_shelf(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let checkpoint = self.checkpoint(tile, cx)?;
        let key = tile.key;
        let observed = key == self.active;
        let stalled = matches!(checkpoint.kind, Kind::Stalled(_));
        let leave = checkpoint.clone();
        let primary = if stalled {
            button(
                ("checkpoint-stop", key),
                if tile.interrupting {
                    "Stopping…"
                } else {
                    "Stop"
                },
                palette,
            )
            .tooltip(tooltip(
                "Stop this turn, then choose whether to resume it",
                palette,
            ))
            .when(!tile.interrupting, |b| {
                b.on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.stop_stalled(key, cx);
                    app.focus_draft(window, cx);
                }))
            })
        } else {
            button(("checkpoint-resume", key), "Resume", palette)
                .tooltip(tooltip(format!("Sends “{RESUME_TEXT}”"), palette))
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.resume_checkpoint(key, cx);
                    app.focus_draft(window, cx);
                }))
        };
        Some(
            row()
                .id(("checkpoint", key))
                .w_full()
                .min_h(px(36.))
                .px(px(6.))
                .gap(px(10.))
                .when(observed, |r| {
                    r.children(probe::region(&self.probe, "checkpoint", None))
                })
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .child(div().size(px(7.)).rounded_full().bg(palette.brand_ink)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .flex_1()
                        .text_size(px(13.))
                        .text_color(palette.ink.opacity(0.85))
                        .child(checkpoint.title()),
                )
                // On a narrow pane the detail gives way first; the choices stay whole.
                .child(
                    muted(checkpoint.detail(), palette)
                        .text_size(px(12.))
                        .min_w_0()
                        .truncate(),
                )
                .child(
                    row()
                        .flex_none()
                        .gap(px(2.))
                        .child(
                            primary
                                .relative()
                                .h(px(26.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .text_size(px(12.))
                                .text_color(palette.ink.opacity(0.9))
                                .when(observed, |b| {
                                    b.children(probe::region(
                                        &self.probe,
                                        if stalled {
                                            "checkpoint-stop"
                                        } else {
                                            "checkpoint-resume"
                                        },
                                        None,
                                    ))
                                }),
                        )
                        .child(
                            button(("checkpoint-leave", key), "Leave", palette)
                                .relative()
                                .h(px(26.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .text_size(px(12.))
                                .text_color(palette.muted)
                                .when(observed, |b| {
                                    b.children(probe::region(&self.probe, "checkpoint-leave", None))
                                })
                                .tooltip(tooltip(
                                    "Keep things as they are and hide this offer",
                                    palette,
                                ))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.leave_checkpoint(key, leave.clone(), cx);
                                    app.focus_draft(window, cx);
                                })),
                        ),
                ),
        )
    }

    pub(crate) fn checkpoint_observation(&self, cx: &App) -> serde_json::Value {
        let tile = self.tile();
        let raw = self.raw_checkpoint(tile);
        let shown = self.checkpoint(tile, cx);
        serde_json::json!({
            "raised": raw.as_ref().map(|c| c.marker.clone()),
            "shown": shown.as_ref().map(|c| c.title()),
            "detail": shown.as_ref().map(|c| c.detail()),
            "left": raw.as_ref().is_some_and(|c| self.recovery.left.contains(&c.marker)),
        })
    }
}
