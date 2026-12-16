use super::{Boot, Operation, Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    model_catalog::ModelChoice,
    wire::{
        CompressPayload, CompressSession, CompressionReceipt, CompressionReply, Method, Resume,
    },
};

/// A guarded mid-chat pick. The draft stays in the editor until the model is applied.
pub(super) struct ModelConfirm {
    pub session: String,
    pub choice: Option<ModelChoice>,
    pub token: String,
    pub pinned: bool,
    pub message: String,
    pub can_compact: bool,
    pub phase: ModelConfirmPhase,
}

pub(super) enum ModelConfirmPhase {
    Ready,
    Compacting(ModelDraft),
    Switching(ModelDraft),
}

#[derive(PartialEq, Eq)]
pub(super) struct ModelDraft {
    text: String,
    attachments: Vec<u64>,
}

impl ModelDraft {
    fn read(tile: &Tile, cx: &App) -> Self {
        Self {
            text: tile.draft.read(cx).text.clone(),
            attachments: tile.images.iter().map(|image| image.id).collect(),
        }
    }

    fn has_message(&self) -> bool {
        !self.text.trim().is_empty() || !self.attachments.is_empty()
    }
}

impl Workspace {
    pub(crate) fn model_confirmation(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let ask = tile.model_confirm.as_ref()?;
        let snapshot = tile.session.as_ref()?;
        if snapshot.session_id != ask.session {
            return None;
        }
        let key = tile.key;
        let observed = self.probe.clone().filter(|_| key == self.active);
        let has_message = tile.draft.read(cx).has_content || !tile.images.is_empty();
        let ready = matches!(ask.phase, ModelConfirmPhase::Ready);
        let enabled = ready && !tile.running && !tile.refreshing;
        let action = |id: &'static str, label, primary| {
            button((id, key), label, palette)
                .relative()
                .flex_none()
                .tab_stop(enabled)
                .when(primary, |b| {
                    b.bg(palette.selected).border_color(palette.hairline)
                })
                .when(!enabled, |b| b.opacity(0.45))
                .children(probe::region(&observed, id, None))
        };
        let status = match ask.phase {
            ModelConfirmPhase::Ready => None,
            ModelConfirmPhase::Compacting(_) => {
                Some(("model-compacting", "Compacting conversation…"))
            }
            ModelConfirmPhase::Switching(_) => Some(("model-switching", "Switching model…")),
        };
        Some(
            column()
                .relative()
                .w_full()
                .gap(px(8.))
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(palette.hairline)
                .bg(palette.elevated)
                .children(probe::region(&observed, "model-confirmation", None))
                .child(muted(ask.message.clone(), palette))
                .when_some(status, |card, (id, label)| {
                    card.child(
                        div()
                            .relative()
                            .children(probe::region(&observed, id, None))
                            .child(muted(label, palette)),
                    )
                })
                .child(
                    row()
                        .justify_end()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            action("model-confirm-cancel", "Cancel", false).when(enabled, |b| {
                                b.on_click(cx.listener(move |app, _, window, cx| {
                                    if let Some(tile) = app.tile_mut(key)
                                        && tile.model_confirm.as_ref().is_some_and(|ask| {
                                            matches!(ask.phase, ModelConfirmPhase::Ready)
                                        })
                                    {
                                        tile.model_confirm = None;
                                        tile.draft.read(cx).focus.focus(window);
                                    }
                                    cx.notify();
                                }))
                            }),
                        )
                        .child(
                            action(
                                "model-confirm-send",
                                if has_message {
                                    "Send anyway"
                                } else {
                                    "Switch anyway"
                                },
                                false,
                            )
                            .when(enabled, |b| {
                                b.on_click(cx.listener(move |app, _, _, cx| {
                                    app.accept_model_warning(key, false, cx);
                                }))
                            }),
                        )
                        .when(ask.can_compact, |r| {
                            r.child(
                                action(
                                    "model-confirm-compact",
                                    if has_message {
                                        "Compact and send"
                                    } else {
                                        "Compact and switch"
                                    },
                                    true,
                                )
                                .when(enabled, |b| {
                                    b.on_click(cx.listener(move |app, _, _, cx| {
                                        app.accept_model_warning(key, true, cx);
                                    }))
                                }),
                            )
                        }),
                ),
        )
    }

    fn accept_model_warning(&mut self, key: u64, compact: bool, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let (Some(ask), Some(snapshot)) = (&tile.model_confirm, &tile.session) else {
            return;
        };
        if self.boot != Boot::Ready
            || tile.running
            || tile.refreshing
            || tile.editing_effort
            || snapshot.session_id != ask.session
            || !matches!(ask.phase, ModelConfirmPhase::Ready)
        {
            return;
        }
        let Some(revision) = snapshot.revision else {
            return;
        };
        let draft = ModelDraft::read(tile, cx);
        if !compact {
            self.switch_confirmed_model(key, draft, true, cx);
        } else if ask.can_compact
            && self.call(
                Operation::CompressForModel(key),
                CompressSession {
                    session_id: snapshot.session_id.clone(),
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: "compress",
                    expected_revision: revision,
                    expected_generation: tile.generation,
                    payload: CompressPayload {},
                },
                cx,
            )
        {
            let tile = self.tile_mut(key).unwrap();
            tile.model_confirm.as_mut().unwrap().phase = ModelConfirmPhase::Compacting(draft);
            tile.notice = None;
        } else {
            self.model_compaction_failed(key, "Could not start compression", cx);
        }
        cx.notify();
    }

    fn switch_confirmed_model(
        &mut self,
        key: u64,
        draft: ModelDraft,
        use_token: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .and_then(|tile| tile.model_confirm.as_ref())
        else {
            return;
        };
        let pinned = ask.pinned;
        // Compression changed the transcript revision. The owner must recheck the target
        // against the new context and issue a fresh warning if it still needs confirmation.
        if self.send_model_for(
            key,
            ask.choice.clone(),
            use_token.then(|| ask.token.clone()),
            cx,
        ) {
            let tile = self.tile_mut(key).unwrap();
            tile.subscription_pinned = pinned;
            tile.model_confirm.as_mut().unwrap().phase = ModelConfirmPhase::Switching(draft);
            tile.notice = None;
        } else {
            self.model_compaction_failed(key, "Could not switch models", cx);
        }
    }

    pub(super) fn model_compressed(&mut self, key: u64, reply: Reply, cx: &mut Context<Self>) {
        let receipt = match reply.decode::<CompressSession>() {
            Ok(CompressionReply::Applied(receipt)) => receipt,
            Ok(CompressionReply::Unchanged(report)) => {
                let summary = report.summary;
                let reason = summary.note.map_or(summary.headline.clone(), |note| {
                    format!("{} · {note}", summary.headline)
                });
                self.model_compaction_failed(key, reason, cx);
                return;
            }
            Err(reason) => {
                self.model_compaction_failed(key, format!("Compression failed · {reason}"), cx);
                return;
            }
        };
        if !self.tabs.iter().any(|tile| {
            tile.key == key
                && tile.model_confirm.as_ref().is_some_and(|ask| {
                    ask.session == receipt.session_id
                        && matches!(ask.phase, ModelConfirmPhase::Compacting(_))
                })
        }) {
            return;
        }
        let compact_wire = self.compact_wire_supported();
        let session_id = receipt.session_id.clone();
        if !self.call_hydrated(
            Operation::ResumeAfterModelCompaction(key, receipt),
            Resume {
                session_id,
                display_projection: true,
                omit_messages: false,
                display_only: compact_wire,
                include_inventory: compact_wire.then_some(false),
                if_none_match: None,
                after_message_count: None,
                after_display_count: None,
                prefix_etag: None,
                compact_artifacts: false,
            },
            cx,
        ) {
            self.model_compaction_failed(key, "Could not reload the compacted conversation", cx);
        } else if let Some(tile) = self.tile_mut(key) {
            tile.refreshing = true;
        }
    }

    pub(super) fn model_compaction_resumed(
        &mut self,
        key: u64,
        receipt: CompressionReceipt,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let hydrated = match reply.into_hydrated_snapshot(Resume::NAME) {
            Ok(view) if receipt.matches_snapshot(&view.snapshot) => view,
            Ok(_) => {
                self.model_compaction_failed(
                    key,
                    "Conversation changed after compression. Reopen it to refresh.",
                    cx,
                );
                return;
            }
            Err(reason) => {
                self.model_compaction_failed(
                    key,
                    format!("Could not reload the compacted conversation · {reason}"),
                    cx,
                );
                return;
            }
        };
        self.snapshot(key, Ok(hydrated), false, cx);
        if let Some(tile) = self.tile_mut(key)
            && !tile.running
            && !tile.refreshing
            && tile.generation == receipt.execution_generation
            && let Some(ask) = &mut tile.model_confirm
            && ask.session == receipt.session_id
            && let ModelConfirmPhase::Compacting(draft) =
                std::mem::replace(&mut ask.phase, ModelConfirmPhase::Ready)
        {
            self.switch_confirmed_model(key, draft, false, cx);
        } else {
            self.model_compaction_failed(key, "Conversation changed after compression", cx);
        }
    }

    fn model_compaction_failed(
        &mut self,
        key: u64,
        reason: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tile) = self.tile_mut(key)
            && let Some(ask) = tile.model_confirm.take()
        {
            if matches!(ask.phase, ModelConfirmPhase::Compacting(_)) {
                tile.refreshing = false;
            }
            tile.notice = Some(reason.into());
        }
        cx.notify();
    }

    pub(super) fn send_confirmed_draft(
        &mut self,
        key: u64,
        draft: ModelDraft,
        cx: &mut Context<Self>,
    ) {
        if !draft.has_message() {
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        if self.boot == Boot::Ready
            && self.can_send_tile(tile)
            && !tile.running
            && tile.editing_message.is_none()
            && ModelDraft::read(tile, cx) == draft
        {
            self.send_tile(key, true, cx);
        } else if let Some(tile) = self.tile_mut(key) {
            tile.notice = Some("Model switched. The draft is ready to send.".into());
        }
    }
}
