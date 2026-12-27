use crate::{
    pages::Page,
    probe::{self, Control},
    scrollbar::Scrolls,
    theme::{self, Palette},
    ui::{button, column, muted, row},
    workspace::{Boot, Overlay, Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::landing;

// The Simplified interface is the only one offered; nothing in the UI sets
// `Workspace::classic` any more. The Classic renderer stays compiled so it
// can be revived without archaeology.
impl Workspace {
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
                            .when_some(self.visible_page(), |stage, page| {
                                stage.child(self.page_overlay(
                                    page,
                                    f32::from(size.width) - 260.,
                                    palette,
                                    cx,
                                ))
                            }),
                    ),
            )
            .child(
                row()
                    .h(px(20.))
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
                        .text_size(crate::theme::scaled(11.)),
                    )
                    .children(self.session_cwd_chip(self.tile(), palette))
                    .child(div().flex_1())
                    .children(self.approval_chip(palette, cx)),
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
                    .text_size(crate::theme::scaled(11.))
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
                    ("Messaging", Overlay::Page(Page::Connections)),
                    ("Inbox", Overlay::Tray),
                    ("Artifacts", Overlay::Page(Page::Artifacts)),
                    ("Scheduled jobs", Overlay::Page(Page::Routines)),
                    ("Search sessions…", Overlay::History),
                ]
                .into_iter()
                .map(|(label, overlay)| {
                    button(label, label, palette)
                        .text_size(crate::theme::scaled(12.))
                        .on_click(cx.listener(move |app, _, w, cx| app.show(overlay, w, cx)))
                }),
            )
            .child(
                div()
                    .pt(px(12.))
                    .text_size(crate::theme::scaled(11.))
                    .text_color(palette.brand_ink)
                    .child("SESSIONS"),
            )
            .child(
                column()
                    .id("classic-session-rows")
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.session_rows(false, palette, cx))
                    .scrollbar(palette),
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
            .when(!self.sidebar, |band| band.pl(px(46.)))
            .gap(px(4.))
            .bg(palette.canvas)
            .child(
                div()
                    .w(relative(0.63))
                    .truncate()
                    .text_size(crate::theme::scaled(12.))
                    .flex()
                    .child(crate::ui::pantheon_ui::chat_name(
                        self.tile_project(tile).as_ref(),
                        self.tile_agent(tile).as_deref(),
                        self.tile_title(tile),
                        palette.ink,
                        palette,
                    )),
            )
            .child(
                button("classic-close", "", palette)
                    .child(crate::icons::icon("close", palette.muted, 14.))
                    .tooltip(crate::shell_widgets::tooltip("Close chat", palette))
                    .on_click(cx.listener(move |app, _, w, cx| app.close_tile(key, w, cx))),
            )
            .child(div().flex_1())
            .child(
                button("classic-history", "", palette)
                    .child(theme::icon("search", palette.ink, 14.))
                    .on_click(cx.listener(|app, _, w, cx| app.show(Overlay::History, w, cx))),
            )
            .child(
                button("classic-notifications", "", palette)
                    .child(theme::icon("bell", palette.ink, 14.))
                    .on_click(cx.listener(|app, _, w, cx| app.show(Overlay::Tray, w, cx))),
            )
            .child(
                button("classic-tiling", "", palette)
                    .child(theme::icon("layout", palette.ink, 14.))
                    .on_click(cx.listener(|app, _, w, cx| app.show(Overlay::Workspaces, w, cx))),
            )
            .child(
                button("classic-sidebar-toggle", "", palette)
                    .child(theme::icon("layout-sidebar-left", palette.ink, 14.))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.sidebar = !app.sidebar;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .w(px(if cfg!(target_os = "macos") { 8. } else { 0. }))
                    .flex_none(),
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
        let confirmation = self.model_confirmation(tile, palette, cx);
        let top = tile.composer_top.clone();
        let update = self.backend_update_bar(key == self.active, 8., palette, cx);
        column()
            .relative()
            .gap(px(4.))
            .children(confirmation)
            .child(
                column().w_full().children(update).child(
                    row()
                        .relative()
                        .child(
                            canvas(move |bounds, _, _| top.set(bounds.top()), |_, (), _, _| {})
                                .absolute()
                                .inset_0(),
                        )
                        .min_h(px(38.))
                        .px(px(8.))
                        .gap(px(6.))
                        .border_1()
                        .border_color(palette.brand_ink.opacity(0.75))
                        .bg(palette.composer)
                        .rounded(px(5.))
                        .child(theme::icon("plus", palette.muted, 16.))
                        .child(div().flex_1().min_w_0().child(tile.draft.clone()))
                        .when_some(model, |header, model| {
                            header.child(muted(landing::model_label(model), palette))
                        })
                        .children(self.effort_chip(tile, palette, cx))
                        .child(theme::icon("mic", palette.muted, 16.))
                        .child(
                            button(("classic-send", key), "", palette)
                                .child(crate::icons::icon(
                                    if tile.running { "stop" } else { "arrow-up" },
                                    palette.stage,
                                    14.,
                                ))
                                .size(px(26.))
                                .px_0()
                                .justify_center()
                                .rounded_full()
                                .bg(palette.ink)
                                .text_color(palette.stage)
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
                ),
            )
    }
}
