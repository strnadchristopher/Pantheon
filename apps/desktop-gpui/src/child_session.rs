//! A delegated session viewed in its parent's pane. Reads and steering retain the parent's
//! authority; the child never takes over the parent's subscription, composer, or navigation.
use super::{Operation, Tile, Workspace};
use crate::{
    editor::Editor,
    probe,
    scrollbar::Scrollbar,
    theme::Palette,
    ui::{button, column, muted, render_message, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    activity_state::{ReadChildTranscript, SteerChild},
    gateway::Reply,
    wire::Message,
    workspace_lifecycle::Boot,
};

pub(crate) struct View {
    owner: String,
    pub id: String,
    pub title: String,
    pub session: Option<String>,
    pub draft: Entity<Editor>,
    pub rows: Vec<Message>,
    list: ListState,
    cursor: Option<String>,
    caught_up: bool,
    reading: bool,
    pub running: bool,
    steering: bool,
    blocked: bool,
    error: Option<&'static str>,
    pub feedback: Option<&'static str>,
}

pub(super) struct Request {
    key: u64,
    view: EntityId,
    sent: Option<String>,
}

impl View {
    fn owned_by(&self, tile: &Tile) -> bool {
        tile.session
            .as_ref()
            .is_some_and(|parent| parent.session_id == self.owner)
    }

    pub(crate) fn can_steer(&self, tile: &Tile) -> bool {
        self.owned_by(tile)
            && !tile.refreshing
            && self.running
            && self.session.is_some()
            && self.error.is_none()
            && !self.steering
            && !self.blocked
            && tile
                .live_activity
                .subagents
                .get(&self.id)
                .is_some_and(|child| {
                    child.active()
                        && child.accepting_steer == Some(true)
                        && (child.child_session_id.is_empty()
                            || self.session.as_ref() == Some(&child.child_session_id))
                })
    }

    pub(super) fn disconnected(&mut self) {
        self.reading = false;
        if !self.caught_up {
            self.error = Some("Parent session disconnected");
        }
        if self.steering {
            self.steering = false;
            self.feedback = Some("Steering outcome unknown");
        }
    }
}

impl Workspace {
    pub(crate) fn open_child_session(
        &mut self,
        key: u64,
        id: &str,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(parent) = &tile.session else { return };
        // A pill can complete between mouse-down and click. The scoped read can still
        // retrieve the child's stored transcript, with steering disabled at settlement.
        if !tile.live_activity.subagents.contains_key(id) {
            return;
        }
        let draft = cx.new(|cx| Editor::new(cx, "Message Thrall", true));
        draft.read(cx).focus.focus(window);
        tile.child_session = Some(View {
            owner: parent.session_id.clone(),
            id: id.to_owned(),
            title,
            session: None,
            draft,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Bottom, px(400.)),
            cursor: None,
            caught_up: false,
            reading: false,
            running: false,
            steering: false,
            blocked: false,
            error: None,
            feedback: None,
        });
        self.activity_open = None;
        self.poll_child_session(key, cx);
        cx.notify();
    }

    pub(crate) fn close_child_session(
        &mut self,
        key: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tile) = self.tile_mut(key) {
            tile.child_session = None;
            tile.draft.read(cx).focus.focus(window);
            cx.notify();
        }
    }

    pub(super) fn poll_child_session(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let Some(view) = tile
            .child_session
            .as_ref()
            .filter(|view| view.owned_by(tile))
        else {
            return;
        };
        if tile.refreshing
            || view.reading
            || (view.caught_up
                && !tile
                    .live_activity
                    .subagents
                    .get(&view.id)
                    .is_some_and(|child| child.active()))
        {
            return;
        }
        let request = Request {
            key,
            view: view.draft.entity_id(),
            sent: None,
        };
        let params = ReadChildTranscript {
            session_id: view.owner.clone(),
            subagent_id: view.id.clone(),
            cursor: view.cursor.clone(),
        };
        let accepted = self.call(Operation::ChildSession(request), params, cx);
        if let Some(view) = self
            .tile_mut(key)
            .and_then(|tile| tile.child_session.as_mut())
        {
            view.reading = accepted;
            if !accepted {
                view.error = Some("Could not read the Thrall transcript");
            }
        }
    }

    pub(super) fn steer_child_session(&mut self, key: u64, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let Some(view) = tile
            .child_session
            .as_ref()
            .filter(|view| view.can_steer(tile))
        else {
            return;
        };
        let input = view.draft.read(cx);
        let text = input.text.trim().to_owned();
        if text.is_empty() || input.is_composing() {
            return;
        }
        let request = Request {
            key,
            view: view.draft.entity_id(),
            sent: Some(input.text.clone()),
        };
        let params = SteerChild {
            session_id: view.owner.clone(),
            subagent_id: view.id.clone(),
            text,
        };
        let accepted = self.call(Operation::ChildSession(request), params, cx);
        if let Some(view) = self
            .tile_mut(key)
            .and_then(|tile| tile.child_session.as_mut())
        {
            view.steering = accepted;
            view.feedback = Some(if accepted {
                "Sending…"
            } else {
                "Could not send message"
            });
        }
        cx.notify();
    }

    pub(super) fn finish_child_session(
        &mut self,
        request: Request,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(request.key) else {
            return;
        };
        let Some(view) = tile
            .child_session
            .as_ref()
            .filter(|view| view.owned_by(tile))
        else {
            return;
        };
        if view.draft.entity_id() != request.view {
            return;
        }
        let view = tile.child_session.as_mut().unwrap();
        if let Some(sent) = request.sent {
            view.steering = false;
            view.feedback = Some(match reply.decode::<SteerChild>() {
                Ok(receipt) if receipt.subagent_id == view.id && receipt.status == "queued" => {
                    view.draft.update(cx, |editor, cx| {
                        if editor.text == sent {
                            editor.set_text(String::new(), cx);
                        }
                    });
                    "Message queued"
                }
                Ok(receipt) if receipt.subagent_id == view.id && receipt.status == "rejected" => {
                    view.blocked = true;
                    "Thrall stopped accepting messages"
                }
                _ => "Steering outcome unknown",
            });
            cx.notify();
            return;
        }

        view.reading = false;
        match reply.decode::<ReadChildTranscript>() {
            Ok(page) if page.matches(&view.owner, &view.id) => {
                if !view.running && page.running {
                    view.blocked = false;
                    view.feedback = None;
                }
                view.running = page.running;
                if !page.available {
                    view.error = Some(if page.running {
                        "Waiting for the Thrall transcript…"
                    } else {
                        "Thrall transcript unavailable"
                    });
                    view.caught_up = !page.running;
                } else {
                    view.error = None;
                    view.session = page.child_session_id;
                    let more = page.next_cursor.is_some()
                        && page.next_cursor != view.cursor
                        && !page.rows.is_empty();
                    view.cursor = page.next_cursor;
                    let start = if page.reset { 0 } else { view.rows.len() };
                    let replaced = view.rows.len();
                    view.rows.truncate(start);
                    view.rows.extend(
                        page.rows
                            .into_iter()
                            .filter(|row| row.display_kind.as_deref() != Some("hidden")),
                    );
                    view.list.splice(start..replaced, view.rows.len() - start);
                    view.caught_up = !view.running && !more;
                    if more {
                        self.poll_child_session(request.key, cx);
                    }
                }
            }
            _ => {
                view.error = Some("Could not read the Thrall transcript");
                // A cursor rejected after a reconnect or lineage change can be rebuilt on the next poll.
                view.cursor = None;
            }
        }
        cx.notify();
    }

    pub(crate) fn child_session_body(
        &self,
        tile: &Tile,
        view: &View,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = tile.key;
        let connected = self.boot == Boot::Ready && view.owned_by(tile);
        let enabled = connected && view.can_steer(tile);
        let status = if !connected {
            "Parent session disconnected"
        } else if let Some(error) = view.error {
            error
        } else if view.reading && view.session.is_none() {
            "Opening transcript…"
        } else if view.running {
            "Live Thrall"
        } else {
            "Thrall ended"
        };
        column()
            .size_full()
            .min_h_0()
            .bg(palette.stage)
            .child(
                row()
                    .relative()
                    .flex_none()
                    .gap(px(10.))
                    .p(px(10.))
                    .border_b_1()
                    .border_color(palette.line)
                    .children(probe::region(&self.probe, "child-session-header", None))
                    .child(
                        button(("child-back", key), "Back", palette)
                            .flex_none()
                            .child(crate::icons::icon("chevron-left", palette.muted, 14.))
                            .children(probe::region(&self.probe, "child-session-back", None))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.close_child_session(key, window, cx)
                            })),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(view.title.clone()),
                            )
                            .child(muted(status, palette).text_size(px(12.)).truncate()),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(probe::region(&self.probe, "child-session-transcript", None))
                    .child(Scrollbar::list(
                        "child-session-scroll",
                        &view.list,
                        palette,
                        gpui::list(
                            view.list.clone(),
                            cx.processor(move |app, index: usize, _, _| {
                                let Some(message) = app
                                    .tile_ref(key)
                                    .and_then(|tile| tile.child_session.as_ref())
                                    .and_then(|child| child.rows.get(index))
                                else {
                                    return div().into_any_element();
                                };
                                div()
                                    .px(px(14.))
                                    .py(px(6.))
                                    .child(if message.role == "system" {
                                        muted(message.text(), palette)
                                    } else {
                                        render_message(
                                            message,
                                            None,
                                            palette,
                                            None,
                                            None,
                                            true,
                                            None,
                                            Default::default(),
                                        )
                                    })
                                    .into_any_element()
                            }),
                        )
                        .size_full(),
                    )),
            )
            .child(
                column()
                    .flex_none()
                    .gap(px(5.))
                    .p(px(10.))
                    .border_t_1()
                    .border_color(palette.line)
                    .when_some(view.feedback, |footer, feedback| {
                        footer.child(muted(feedback, palette).text_size(px(12.)))
                    })
                    .child(
                        row()
                            .gap(px(6.))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(6.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(palette.line)
                                    .children(probe::region(
                                        &self.probe,
                                        "child-session-draft",
                                        None,
                                    ))
                                    .child(view.draft.clone()),
                            )
                            .child(
                                button(("child-steer", key), "Send", palette)
                                    .relative()
                                    .flex_none()
                                    .rounded(px(8.))
                                    .bg(palette.brand)
                                    .text_color(palette.on_brand)
                                    .opacity(if enabled { 1. } else { 0.45 })
                                    .children(probe::region(
                                        &self.probe,
                                        "child-session-send",
                                        None,
                                    ))
                                    .when(enabled, |send| {
                                        send.on_click(cx.listener(move |app, _, _, cx| {
                                            app.steer_child_session(key, cx)
                                        }))
                                    }),
                            ),
                    ),
            )
    }
}
