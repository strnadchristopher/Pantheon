use crate::{
    pages::Page,
    probe::{self, Control},
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::{Boot, Overlay, Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::landing;

impl Workspace {
    pub fn classic_setting(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        button(
            "theme-classic",
            if self.classic {
                "Switch to simplified interface"
            } else {
                "Switch to Classic"
            },
            palette,
        )
        .relative()
        .children(probe::region(&self.probe, "theme-classic", None))
        .on_click(cx.listener(|app, _, _, cx| {
            app.classic = !app.classic;
            cx.notify();
        }))
        .into_any_element()
    }

    pub fn classic_workspace(
        &self,
        palette: Palette,
        size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        column()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.sidebar, |frame| {
                        frame.child(self.classic_sidebar(palette, cx))
                    })
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .child(self.stage(palette, size, cx))
                            .when_some(self.overlay, |stage, overlay| {
                                if let Overlay::Page(page) = overlay {
                                    stage.child(self.page_overlay(page, palette, cx))
                                } else {
                                    stage
                                }
                            }),
                    ),
            )
            .child(
                row()
                    .h(px(22.))
                    .px(px(12.))
                    .gap(px(8.))
                    .bg(palette.canvas)
                    .child(
                        muted(
                            if self.boot == Boot::Ready {
                                "Backend ready"
                            } else {
                                "Gateway unavailable"
                            },
                            palette,
                        )
                        .text_size(px(11.)),
                    )
                    .children(self.session_cwd_chip(self.tile(), palette))
                    .child(div().flex_1())
                    .children(self.approval_chip(true, palette, cx)),
            )
    }

    fn classic_sidebar(&self, palette: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        column()
            .id("classic-sidebar")
            .relative()
            .w(px(260.))
            .flex_none()
            .min_h_0()
            .p(px(10.))
            .gap(px(3.))
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.line)
            .children(probe::region(&self.probe, "sidebar", None))
            .child(
                div()
                    .pt(px(22.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("SESSIONS"),
            )
            .child(
                button("classic-new", "New session", palette)
                    .on_click(cx.listener(|app, _, w, cx| app.new_chat(w, cx))),
            )
            .children(
                [
                    ("Capabilities", Overlay::Page(Page::Capabilities)),
                    ("Inbox", Overlay::Tray),
                    ("Artifacts", Overlay::Page(Page::Library)),
                    ("Scheduled jobs", Overlay::Page(Page::Routines)),
                    ("Search sessions…", Overlay::History),
                ]
                .into_iter()
                .map(|(label, overlay)| {
                    button(label, label, palette)
                        .text_size(px(12.))
                        .on_click(cx.listener(move |app, _, w, cx| app.show(overlay, w, cx)))
                }),
            )
            .child(
                div()
                    .pt(px(12.))
                    .text_size(px(11.))
                    .text_color(palette.brand_ink)
                    .child("SESSIONS"),
            )
            .child(
                column()
                    .id("classic-session-rows")
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.session_rows(false, palette, cx)),
            )
            .child(div().flex_1())
            .child(
                button("classic-settings", "Settings", palette)
                    .on_click(cx.listener(|app, _, w, cx| app.show(Overlay::Appearance, w, cx))),
            )
    }

    pub fn classic_band(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        let key = tile.key;
        row()
            .h(px(34.))
            .flex_none()
            .px(px(10.))
            .gap(px(4.))
            .bg(palette.canvas)
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .child(tile.title.clone()),
            )
            .child(
                button("classic-close", "×", palette)
                    .on_click(cx.listener(move |app, _, w, cx| app.close_tile(key, w, cx))),
            )
            .child(
                button("classic-history", "History", palette)
                    .on_click(cx.listener(|app, _, w, cx| app.show(Overlay::History, w, cx))),
            )
            .child(
                button("classic-notifications", "Notifications", palette)
                    .on_click(cx.listener(|app, _, w, cx| app.show(Overlay::Tray, w, cx))),
            )
    }

    pub fn classic_composer(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        let key = tile.key;
        let editor = tile.draft.read(cx);
        let disabled = !self.can_send_tile(tile) || editor.text.trim().is_empty();
        let model = tile
            .session
            .as_ref()
            .and_then(|session| session.info.model.as_deref())
            .or(self.landing_model.as_deref());
        column()
            .gap(px(4.))
            .children(self.classic_usage_strip(palette, cx))
            .child(
                row()
                    .relative()
                    .min_h(px(34.))
                    .px(px(8.))
                    .gap(px(6.))
                    .border_1()
                    .border_color(palette.brand_ink.opacity(0.75))
                    .bg(palette.composer)
                    .rounded(px(5.))
                    .child(div().flex_1().min_w_0().child(tile.draft.clone()))
                    .when_some(model, |header, model| {
                        header.child(muted(landing::model_label(model), palette))
                    })
                    .children(self.effort_chip(tile, palette, cx))
                    .child(
                        button(
                            ("classic-send", key),
                            if tile.running { "Stop" } else { "Send" },
                            palette,
                        )
                        .relative()
                        .track_focus(&tile.send_focus)
                        .children(probe::region(
                            &self.probe.clone().filter(|_| key == self.active),
                            if tile.running { "stop" } else { "send" },
                            Some(Control {
                                role: "button",
                                name: if tile.running { "Stop" } else { "Send" }.into(),
                                focus: tile.send_focus.clone(),
                                disabled: if tile.running {
                                    tile.interrupting
                                } else {
                                    disabled
                                },
                            }),
                        ))
                        .when(
                            (tile.running && !tile.interrupting) || !disabled,
                            |control| {
                                control.on_click(cx.listener(move |app, _, _, cx| {
                                    app.activate_tile(key, cx);
                                    if app.tile().running {
                                        app.interrupt(cx);
                                    } else {
                                        app.click_send(cx);
                                    }
                                }))
                            },
                        ),
                    ),
            )
    }
}
