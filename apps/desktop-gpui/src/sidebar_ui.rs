use super::{Layout, button, column, heading, muted, probe, row};
use crate::{
    portal_background::sidebar_surface,
    theme::Palette,
    workspace::{Boot, Overlay, Workspace},
};
use gpui::{prelude::*, *};

impl Workspace {
    pub(super) fn sidebar(
        &self,
        palette: Palette,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let online = self.boot != Boot::Offline && self.identity.is_some();
        let no_chats = !self.listing && self.rows.is_empty() && self.parked_drafts.is_empty();
        let header_left = px(30.);
        let header_right = px(28.);
        let search_size = px(30.);
        (if self.archie.is_some() {
            div().relative().overflow_hidden().bg(palette.panel)
        } else {
            sidebar_surface(width, self.stage_height + px(48.), palette.dark, true)
        })
            .flex()
            .flex_col()
            .id("sessions-sidebar")
            .children(probe::region(&self.probe, "sidebar", None))
            .w(width)
            .max_w_full()
            .flex_none()
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .w(px(1.))
                    .bg(palette.line),
            )
            .child(
                column()
                    .pt(px(30.))
                    .pb(px(14.))
                    .pl(header_left)
                    .pr(header_right)
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .child(
                                column()
                                    .w((width - header_left - header_right - search_size).max(px(0.)))
                                    .gap(px(10.))
                                    .child(heading(crate::brand::NAME, 30.).line_height(px(36.)))
                                    .child(
                                        muted("// A Fork of Nous Research's Hermes", palette)
                                            .w_full()
                                            .overflow_hidden()
                                            // Allow GPUI to remeasure the text at the resolved width.
                                            .text_ellipsis()
                                            .text_size(px(12.))
                                            .line_height(px(16.)),
                                    ),
                            )
                            .child(
                                button("sidebar-search", "", palette)
                                    .size(search_size)
                                    .flex_none()
                                    .justify_center()
                                    .px(px(0.))
                                    .bg(palette.ink.opacity(0.02))
                                    .child(crate::theme::icon(
                                        "search",
                                        "⌕",
                                        palette.ink.opacity(0.70),
                                        16.,
                                        self.portal_icons,
                                    ))
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.show(Overlay::History, window, cx)
                                    })),
                            ),
                    )
                    .child(self.sidebar_tiling(palette, cx)),
            )
            .children(self.native_nav(hermes_desktop_gpui::native_plugins::Area::Page,palette,cx))
            .child(
                column()
                    .mx(px(20.))
                    .mt(px(16.))
                    .gap(px(16.))
                    .child(
                        button("new-chat", "", palette)
                            .track_focus(&self.new_chat_focus)
                            .h(px(40.))
                            .px(px(12.))
                            .gap(px(10.))
                            .font_weight(FontWeight::MEDIUM)
                            .bg(palette.ink.opacity(if palette.dark { 0.05 } else { 0.02 }))
                            .child(crate::theme::icon(
                                "message",
                                "▤",
                                palette.ink,
                                16.,
                                self.portal_icons,
                            ))
                            .child(div().child("New chat"))
                            .child(
                                div()
                                    .ml_auto()
                                    .font_family("JetBrains Mono")
                                    .text_size(px(11.))
                                    .text_color(palette.ink.opacity(0.6))
                                    .child(if cfg!(target_os = "macos") {
                                        "⌘  N"
                                    } else {
                                        "CTRL  N"
                                    }),
                            )
                            .on_click(cx.listener(|app, _, window, cx| app.new_chat(window, cx))),
                    )
                    .when(!online, |column| {
                        column.child(
                            row()
                                .gap(px(8.))
                                .px(px(4.))
                                .child(div().size(px(5.)).rounded_full().bg(palette.muted))
                                .child(muted(self.machine_status(), palette).text_size(px(12.))),
                        )
                    }),
            )
            .child(
                column()
                    .id("session-rows")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .pt(px(8.))
                    .pb(px(16.))
                    .children(self.session_rows(false, palette, cx)),
            )
            .when(no_chats, |sidebar| {
                sidebar.child(
                    muted("No chats yet", palette)
                        .mx(px(32.))
                        .pb(px(12.))
                        .text_size(px(12.)),
                )
            })
    }

    fn sidebar_tiling(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        // Electron's tiling controls (features/tiling/controls.tsx) draw these
        // Codicons at 16px; Unicode stand-ins depended on the system's fallback fonts.
        let glyph = palette.ink.opacity(0.70);
        let icon_button = |id, icon: &str| {
            button(id, "", palette)
                .relative()
                .size(px(28.))
                .flex_none()
                .px(px(0.))
                .justify_center()
                .child(crate::theme::icon(icon, "", glyph, 16., true))
        };
        row()
            .pt(px(8.))
            .gap(px(2.))
            .child(
                row()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(palette.line)
                    .children(
                        [
                            (Layout::Grid, "layout"),
                            (Layout::Master, "layout-sidebar-left"),
                            (Layout::Dwindle, "split-horizontal"),
                            (Layout::Columns, "three-bars"),
                        ]
                        .into_iter()
                        .map(|(layout, glyph)| {
                            icon_button(layout.label(), glyph)
                                .children(probe::region(
                                    &self.probe,
                                    format!("layout-{}", layout.label()),
                                    None,
                                ))
                                .when(
                                    self.layout == layout && self.fullscreen.is_none(),
                                    |button| button.bg(palette.selected),
                                )
                                .on_click(
                                    cx.listener(move |app, _, _, cx| {
                                        app.set_tile_layout(layout, cx)
                                    }),
                                )
                        }),
                    ),
            )
            .child(
                icon_button("flip-layout", "arrow-swap")
                    .children(probe::region(&self.probe, "flip", None))
                    .when(self.flipped, |button| button.bg(palette.selected))
                    .on_click(cx.listener(|app, _, _, cx| app.flip_tiles(cx))),
            )
            .child(
                icon_button("fullscreen-tile", "screen-full")
                    .children(probe::region(&self.probe, "fullscreen", None))
                    .when(self.fullscreen.is_some(), |button| {
                        button.bg(palette.selected)
                    })
                    .on_click(cx.listener(|app, _, _, cx| app.fullscreen_tile(cx))),
            )
            .child(self.tiling_menu_button(palette, cx))
    }
}
