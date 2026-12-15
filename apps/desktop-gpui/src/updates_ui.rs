use crate::{
    editor::Editor,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{
        DecideUpstream, FactTone, OpenUpdates, ReadUpstream, UpstreamGroup, UpstreamState,
        UpstreamStatus,
    },
};

use super::{Boot, Operation, Workspace};

const PAGE_SIZE: usize = 24;

pub(crate) struct Updates {
    pub(super) briefing: Option<UpstreamStatus>,
    pub(super) busy: bool,
    pub(super) opening: bool,
    pub(super) error: Option<String>,
    skip_group: Option<String>,
    reason: Entity<Editor>,
    visible: usize,
}

impl Updates {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        let reason = cx.new(|cx| Editor::new(cx, "Reason for skipping", true));
        cx.observe(&reason, |_, _, cx| cx.notify()).detach();
        Self {
            briefing: None,
            busy: false,
            opening: false,
            error: None,
            skip_group: None,
            reason,
            visible: PAGE_SIZE,
        }
    }

    pub(crate) fn badge(&self) -> Option<String> {
        self.briefing.as_ref().and_then(UpstreamStatus::badge)
    }
}

impl Workspace {
    pub(crate) fn upstream_observation(&self) -> serde_json::Value {
        let Some(briefing) = &self.updates.briefing else {
            return serde_json::Value::Null;
        };
        serde_json::json!({
            "scanned": briefing.scanned(),
            "moved": briefing.checkout_moved(),
            "groups": briefing.groups.iter().map(|group| serde_json::json!({
                "id": group.id,
                "state": group.state.label(),
                "facts": group.facts(briefing.head.as_deref()).into_iter().map(|(text, _)| text).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }

    pub(super) fn refresh_upstream(&mut self, cx: &mut Context<Self>) {
        // The watcher can signal a new ledger while an earlier read is in flight. Keep both
        // requests on the owning socket, whose responses follow request order.
        self.call(Operation::ReadUpstream, ReadUpstream {}, cx);
    }

    pub(crate) fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready || self.updates.opening {
            return;
        }
        self.dismiss(window, cx);
        self.updates.opening = self.call(Operation::OpenUpdates(self.active), OpenUpdates {}, cx);
        cx.notify();
    }

    pub(super) fn finish_updates_open(
        &mut self,
        origin: u64,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        self.updates.opening = false;
        match reply.decode::<OpenUpdates>() {
            Ok(session) if self.active == origin && self.current_overlay().is_none() => {
                let id = session.session_id;
                let tile = self.tile();
                let empty = tile.stored.is_none()
                    && tile.creating.is_none()
                    && !tile.has_thread()
                    && tile.draft.read(cx).text.is_empty();
                let already_open = self
                    .tabs
                    .iter()
                    .any(|tile| tile.stored.as_deref() == Some(&id));
                let key = if empty && !already_open {
                    let tile = self.tile_mut(origin).expect("the active chat");
                    tile.stored = Some(id);
                    tile.title = "Updates".into();
                    origin
                } else {
                    self.stored_tile(id, "Updates".into(), cx)
                };
                self.select_key(key, cx);
                self.refresh_upstream(cx);
            }
            Ok(_) => {}
            Err(error) => self.report_error(error),
        }
    }

    pub(super) fn finish_upstream_read(&mut self, reply: Reply) {
        match reply.decode::<ReadUpstream>() {
            Ok(briefing) => self.updates.briefing = Some(briefing),
            Err(error) if self.updates.briefing.is_none() => self.updates.error = Some(error),
            Err(_) => {}
        }
    }

    pub(super) fn finish_upstream_decision(&mut self, reply: Reply, cx: &mut Context<Self>) {
        self.updates.busy = false;
        match reply.decode::<DecideUpstream>() {
            Ok(briefing) => {
                self.updates.briefing = Some(briefing);
                self.updates.skip_group = None;
            }
            Err(error) => self.updates.error = Some(error),
        }
        cx.notify();
    }

    fn decide_upstream(
        &mut self,
        group: String,
        action: &'static str,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        if !self.updates.busy {
            self.updates.error = None;
            self.updates.busy = self.call(
                Operation::DecideUpstream,
                DecideUpstream {
                    group,
                    action,
                    reason,
                },
                cx,
            );
            cx.notify();
        }
    }

    pub(crate) fn upstream_briefing(
        &self,
        key: u64,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let groups = self
            .updates
            .briefing
            .as_ref()
            .map(|briefing| briefing.groups.as_slice())
            .unwrap_or_default();
        column()
            .gap(px(8.))
            .py(px(14.))
            .children(crate::probe::region(&self.probe, "upstream-briefing", None))
            .child(
                div()
                    .text_size(crate::theme::scaled(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Upstream briefing"),
            )
            .when_some(self.updates.briefing.as_ref(), |content, briefing| {
                content
                    .child(
                        muted(briefing.scanned(), palette)
                            .text_size(px(12.))
                            .children(crate::probe::region(&self.probe, "upstream-scanned", None)),
                    )
                    .when(briefing.checkout_moved(), |content| {
                        content.child(
                            muted(
                                "The checkout moved since the last scan, so some conflict checks below \
                                 are out of date. Rescan before taking those.",
                                palette,
                            )
                            .text_size(px(12.))
                            .text_color(palette.brand_ink)
                            .children(crate::probe::region(&self.probe, "upstream-moved", None)),
                        )
                    })
            })
            .when_some(self.updates.error.clone(), |content, error| {
                content.child(muted(error, palette).text_color(palette.error))
            })
            .when(
                groups.is_empty() && self.updates.error.is_none(),
                |content| {
                    content.child(muted(
                        if self.updates.briefing.is_some() {
                            "No upstream changes to review."
                        } else {
                            "Loading briefing"
                        },
                        palette,
                    ))
                },
            )
            .children(
                groups
                    .iter()
                    .take(self.updates.visible)
                    .map(|group| self.upstream_card(key, group, palette, cx)),
            )
            .when(groups.len() > self.updates.visible, |content| {
                content.child(
                    button("upstream-more", "Show more", palette).on_click(cx.listener(
                        |app, _, _, cx| {
                            app.updates.visible += PAGE_SIZE;
                            cx.notify();
                        },
                    )),
                )
            })
    }

    fn upstream_card(
        &self,
        key: u64,
        group: &UpstreamGroup,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let pending = group.state == group.category;
        let button_id = |action| SharedString::from(format!("upstream-{action}-{}", group.id));
        let take_id = group.id.clone();
        let skip_id = group.id.clone();
        let confirm_id = group.id.clone();
        let ask_id = group.id.clone();
        let busy = self.updates.busy;
        let can_ask = self.tabs.iter().any(|tile| {
            tile.key == key
                && !tile.running
                && tile.submission.pending().is_none()
                && tile.submission.recovery().is_none()
                && !tile.refreshing
        });
        let chip = |label: &'static str, color: Hsla| {
            div()
                .px(px(5.))
                .py(px(2.))
                .rounded(px(3.))
                .text_size(crate::theme::scaled(11.))
                .text_color(color)
                .bg(color.opacity(0.12))
                .child(label)
        };
        column().gap(px(7.)).py(px(12.)).border_t_1().border_color(palette.line)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(group.title.clone()))
            .child(row().gap(px(6.))
                .child(chip(group.category.label(), match group.category {
                    UpstreamState::Recommended => palette.online,
                    UpstreamState::Conflicts => palette.error,
                    _ => palette.muted,
                }))
                .when(group.conflict, |badges| badges.child(chip("Cherry-pick conflict", palette.error)))
                .when(!pending, |badges| badges.child(chip(group.state.label(), palette.brand_ink))))
            .child(muted(group.why.clone(), palette))
            .when(!group.files.is_empty(), |card| {
                card.child(muted(group.files.join(" · "), palette).font_family("JetBrains Mono").text_size(crate::theme::scaled(11.)))
            })
            .when(!pending, |card| card.child(muted(group.reason.clone(), palette)))
            .children({
                let head = self.updates.briefing.as_ref().and_then(|b| b.head.as_deref());
                let facts = group.facts(head);
                (!facts.is_empty()).then(|| {
                    column()
                        .gap(px(3.))
                        .children(crate::probe::region(&self.probe, format!("upstream-facts-{}", group.id), None))
                        .children(facts.into_iter().map(|(text, tone)| {
                            let line = muted(text, palette).text_size(px(12.));
                            match tone {
                                FactTone::Plain => line,
                                FactTone::Good => line.text_color(palette.online),
                                FactTone::Warn => line.text_color(palette.brand_ink),
                                FactTone::Code => line.font_family("JetBrains Mono").text_size(px(11.)),
                            }
                        }))
                })
            })
            .child(row().gap(px(6.))
                .when(pending && !busy, |actions| actions
                    .child(button(button_id("take"), "Take", palette)
                        .bg(palette.brand).text_color(palette.on_brand)
                        .children(crate::probe::region(&self.probe, format!("upstream-take-{}", group.id), None))
                        .on_click(cx.listener(move |app, _, _, cx| app.decide_upstream(take_id.clone(), "take", String::new(), cx))))
                    .child(button(button_id("skip"), "Skip", palette)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.updates.skip_group = Some(skip_id.clone());
                            app.updates.reason.update(cx, |editor, cx| {
                                editor.set_text(String::new(), cx);
                                editor.focus.focus(window);
                            });
                            cx.notify();
                        }))))
                .when(can_ask, |actions| actions.child(button(button_id("ask"), "Ask", palette)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.submit_text(key, format!("Tell me about upstream group {ask_id} and what it would change in Pantheon."), false, cx);
                        cx.notify();
                    })))))
            .when(pending && !busy && self.updates.skip_group.as_deref() == Some(&group.id), |card| {
                card.child(row().gap(px(8.))
                    .child(div().flex_1().bg(palette.composer).p(px(6.)).rounded(px(3.)).child(self.updates.reason.clone()))
                    .when(!self.updates.reason.read(cx).text.trim().is_empty(), |form| {
                        form.child(button(button_id("confirm"), "Skip", palette)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let reason = app.updates.reason.read(cx).text.trim().to_owned();
                                app.decide_upstream(confirm_id.clone(), "skip", reason, cx);
                            })))
                    })
                    .child(button(button_id("cancel"), "Cancel", palette)
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.updates.skip_group = None;
                            cx.notify();
                        }))))
            })
    }
}
