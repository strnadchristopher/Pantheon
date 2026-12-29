//! Messages between agents (`hermes_desktop_gpui::agent_messages`): the row for one another agent sent
//! this thread, and the card for one this thread's agent sent.
use crate::{
    agent_avatar_ui::{INLINE, agent_ink, avatar},
    theme::Palette,
    ui::{column, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    agent_messages::{Sender, Sent},
    landing::PROMPT_CLEARANCE,
};

/// How strong the agent's colour is in its bubble: told apart at a glance, its text still reads.
const TINT: f32 = 0.18;

/// `palette` with the sender's colour as the bubble. A wash of its own: the usual bubble is nearly
/// transparent, and a colour blended into it would be too.
pub(crate) fn tinted(sender: &Sender, palette: Palette) -> Palette {
    Palette {
        bubble: agent_ink(&sender.name, palette).opacity(TINT),
        ..palette
    }
}

/// Lines of a sent message shown before a click unfolds the rest.
const SENT_LINES: usize = 4;

/// "in <project>" after an agent's name.
fn place(project: Option<String>, palette: Palette) -> Option<Div> {
    project.map(|name| {
        div()
            .text_color(palette.muted)
            .child(SharedString::from(format!("in {name}")))
    })
}

impl Workspace {
    /// The shared session-link action, with the same keyboard affordances as other buttons.
    pub(crate) fn agent_session_link(
        &self,
        tile: &crate::workspace::Tile,
        id: SharedString,
        name: String,
        session: String,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = tile.conclave_link_focus(id.clone(), cx);
        let marker = focus.as_ref().map(|focus| crate::probe::Control {
            role: "link",
            name: name.clone(),
            focus: focus.clone(),
            disabled: false,
        });
        crate::ui::button(id.clone(), "", palette)
            .relative()
            .when_some(focus, |button, focus| button.track_focus(&focus))
            .children(crate::probe::region(&self.probe, id.to_string(), marker))
            .h(px(21.))
            .px(px(4.))
            .min_w_0()
            .text_color(palette.muted)
            .text_size(crate::theme::scaled(12.))
            .active(move |style| style.bg(palette.selected))
            .child(div().min_w_0().truncate().child(name))
            .on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                app.open_session_link(session.clone(), window, cx);
            }))
    }

    /// The other agent's project, when it is not the one this thread is in.
    fn elsewhere(&self, key: u64, project: Option<String>) -> Option<String> {
        let here = self
            .tile_ref(key)
            .and_then(|tile| self.tile_project(tile))
            .map(|project| project.name);
        project.filter(|name| here.as_ref() != Some(name))
    }

    /// What a tool call sent another agent: "To <agent>", which opens that agent's thread, over the
    /// words. On the reply's side, since this thread's agent wrote it.
    pub(crate) fn sent_message_card(
        &self,
        key: u64,
        id: String,
        sent: Sent,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = crate::activity_rows::expanded(&id, cx);
        let ink = agent_ink(&sent.to, palette);
        let project = self.elsewhere(key, sent.project);
        let record = self.probe.clone().map(|probe| {
            let name = format!("agent-message-sent/{}", sent.session);
            let shown = serde_json::json!({"text": sent.text, "to": sent.to, "project": project, "open": open});
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(name.clone(), bounds, None, Some(shown.clone()))
                },
            )
            .absolute()
            .inset_0()
        });
        let session = sent.session;
        let label = row()
            .id(SharedString::from(format!("{id}-to")))
            .relative()
            .gap(px(5.))
            .cursor_pointer()
            .text_size(crate::theme::scaled(12.))
            .children(record)
            .child(div().text_color(palette.muted).child("To"))
            .children(avatar(&sent.to, INLINE))
            .child(
                div()
                    .text_color(ink)
                    .hover(|name| name.underline())
                    .child(SharedString::from(sent.to)),
            )
            .children(place(project, palette))
            .on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                app.open_session_link(session.clone(), window, cx);
            }));
        let words = div()
            .id(SharedString::from(id.clone()))
            .w_full()
            .min_w_0()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(10.))
            .bg(ink.opacity(TINT))
            .cursor_pointer()
            .text_size(crate::theme::scaled(13.))
            .line_height(crate::theme::scaled(20.))
            .text_color(palette.ink)
            .child(
                div()
                    .w_full()
                    .when(!open, |text| text.line_clamp(SENT_LINES))
                    .child(SharedString::from(sent.text)),
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.toggle_row_in_place(Some(key), id.clone(), px(0.), cx);
            }));
        column()
            .w_full()
            .min_w_0()
            .py(px(4.))
            .gap(px(4.))
            .child(row().w_full().child(label))
            .child(words)
            .into_any_element()
    }

    /// The bubble under its sender's avatar and name; the name opens the sender's thread.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_message_row(
        &self,
        key: u64,
        msg_ix: usize,
        sender: Sender,
        text: &str,
        bubble: Div,
        came: Option<Div>,
        running: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The bubble's row keeps its clearance above; the label sits in it, close to the bubble.
        let lift = if running || palette.classic {
            0.
        } else {
            PROMPT_CLEARANCE - 3.
        };
        let project = self.elsewhere(key, sender.project);
        let record = self.probe.clone().map(|probe| {
            let shown =
                serde_json::json!({"text": text, "sender": sender.name, "project": project});
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(
                        format!("agent-message/{msg_ix}"),
                        bounds,
                        None,
                        Some(shown.clone()),
                    )
                },
            )
            .absolute()
            .inset_0()
        });
        let ink = agent_ink(&sender.name, palette);
        let label = row()
            .id(("agent-message-sender", msg_ix))
            .relative()
            .gap(px(5.))
            .cursor_pointer()
            .text_size(crate::theme::scaled(12.))
            .children(record)
            .children(avatar(&sender.name, INLINE))
            .child(
                div()
                    .text_color(ink)
                    .hover(|name| name.underline())
                    .child(SharedString::from(sender.name.clone())),
            )
            .children(place(project, palette))
            .on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                app.open_session_link(sender.session.clone(), window, cx);
            }));
        column()
            .id(("agent-message", msg_ix))
            .group("message")
            .w_full()
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .pr(px(2.))
                    .pt(px(4.))
                    .mb(px(-lift))
                    .child(label),
            )
            .child(bubble)
            .children(came.map(|came| {
                row()
                    .h(px(28.))
                    .justify_end()
                    .opacity(0.)
                    .group_hover("message", |s| s.opacity(1.))
                    .child(came)
            }))
            .into_any_element()
    }
}
