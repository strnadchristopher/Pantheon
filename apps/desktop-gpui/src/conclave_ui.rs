use super::{Tile, Workspace};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    agent_messages,
    conclave::{Header, View},
};

impl Workspace {
    pub(super) fn conclave_sidebar(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let selected = self.is_home(self.tile()) && self.tile().showing_conclave();
        let focus = self
            .home
            .conclave_focus
            .get_or_init(|| cx.focus_handle())
            .clone();
        let link = button("conclave-home", "Conclave", palette)
            .track_focus(&focus)
            .relative()
            .h(px(28.))
            .min_w_0()
            .flex_1()
            .rounded(px(7.))
            .text_size(crate::theme::scaled(13.))
            .text_color(if selected { palette.ink } else { palette.muted })
            .active(move |style| style.bg(palette.ink.opacity(0.15)))
            .when(selected, |link| link.bg(palette.selected))
            .children(probe::region(
                &self.probe,
                "conclave-home",
                Some(probe::Control {
                    role: "button",
                    name: "Conclave".into(),
                    focus,
                    disabled: false,
                }),
            ))
            .on_click(
                cx.listener(|app, _, window, cx| app.open_home_view(View::Conclave, window, cx)),
            );
        row()
            .relative()
            .w_full()
            .pl(px(30.))
            .child(
                div()
                    .absolute()
                    .left(px(19.))
                    .top_0()
                    .w(px(15.))
                    .h(px(14.))
                    .border_l_1()
                    .border_b_1()
                    .rounded_bl(px(6.))
                    .border_color(palette.line),
            )
            .child(link)
    }

    pub(crate) fn conclave_author(
        &self,
        tile: &Tile,
        id: &'static str,
        index: usize,
        header: &Header,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = header.label();
        // Use the configured name for Home itself; never substitute a default agent name.
        let label = if header.role == hermes_desktop_gpui::conclave::Role::Main && label.is_empty()
        {
            self.home_name().to_owned()
        } else {
            label
        };
        let element_id = SharedString::from(format!("{id}/{}/{index}", tile.key));
        div()
            .w_full()
            .pl(px(12.))
            .pt(px(3.))
            .child(self.agent_session_link(
                tile,
                element_id,
                label,
                header.session_id.clone(),
                palette,
                cx,
            ))
            .into_any_element()
    }

    pub(crate) fn conclave_sent(
        &self,
        tile: &Tile,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &tile.messages[index];
        let sent = agent_messages::sent(&tile.messages, index);
        let bodies: Vec<_> = item
            .recipients
            .iter()
            .enumerate()
            .map(|(at, recipient)| {
                let text = sent
                    .get(at)
                    .filter(|entry| entry.session == recipient.session_id)
                    .or_else(|| {
                        sent.iter()
                            .find(|entry| entry.session == recipient.session_id)
                    })
                    .map(|entry| entry.text.clone())
                    .or_else(|| {
                        let args = agent_messages::call_args(item.tool_args.as_ref()?, at)?;
                        args["text"].as_str().map(str::to_owned)
                    });
                let id =
                    SharedString::from(format!("conclave-recipient/{}/{index}/{at}", tile.key));
                column()
                    .gap(px(4.))
                    .child(self.agent_session_link(
                        tile,
                        id,
                        format!("To {}", recipient.label()),
                        recipient.session_id.clone(),
                        palette,
                        cx,
                    ))
                    .children(text.map(|text| {
                        div()
                            .px(px(6.))
                            .text_color(palette.ink)
                            .text_size(crate::theme::scaled(13.))
                            .child(text)
                    }))
            })
            .collect();
        div()
            .w_full()
            .pl(px(12.))
            .child(column().gap(px(4.)).children(bodies))
            .when(item.recipients.is_empty(), |view| {
                view.children(sent.into_iter().enumerate().map(|(at, sent)| {
                    self.sent_message_card(
                        tile.key,
                        format!("conclave-sent/{}/{index}/{at}", tile.key),
                        sent,
                        palette,
                        cx,
                    )
                }))
            })
            .into_any_element()
    }
}
