//! The row for a message another project agent sent this thread (`hermes_desktop_gpui::agent_messages`).
use crate::{
    agent_avatar_ui::{INLINE, agent_ink, avatar},
    theme::Palette,
    ui::{column, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{agent_messages::Sender, landing::PROMPT_CLEARANCE};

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

impl Workspace {
    /// The bubble under its sender's avatar and name; the name opens the sender's thread.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_message_row(
        &self,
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
        let record = self.probe.clone().map(|probe| {
            let shown = serde_json::json!({"text": text, "sender": sender.name});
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
            .children(record)
            .children(avatar(&sender.name, INLINE))
            .child(
                div()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(ink)
                    .hover(|name| name.underline())
                    .child(SharedString::from(sender.name.clone())),
            )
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
