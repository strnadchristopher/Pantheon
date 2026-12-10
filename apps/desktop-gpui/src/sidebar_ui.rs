use super::{Layout, button, column, muted, probe, row};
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
            row()
                .h(px(52.))
                .flex_none()
                .px(px(16.))
                .gap(px(8.))
                .child(crate::brand::mark(palette.dark, 22.))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child(crate::brand::NAME),
                )
                .child(div().flex_1())
                .child(
                    row()
                        .gap(px(4.))
                        .flex_none()
                        .when(self.update_count() > 0, |actions| {
                            actions.child(
                                self.sidebar_icon_button(
                                    "sidebar-update",
                                    "download",
                                    "↓",
                                    palette.brand,
                                    palette,
                                )
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.show(Overlay::Updates, window, cx)
                                })),
                            )
                        })
                        .child(
                            self.sidebar_icon_button(
                                "sidebar-settings",
                                "settings-cog",
                                "⚙",
                                palette.ink.opacity(0.7),
                                palette,
                            )
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.show(Overlay::Appearance, window, cx)
                            })),
                        ),
                ),
        )
        .child(div().px(px(16.)).child(self.sidebar_tiling(palette, cx)))
        .child(
            column()
                .mx(px(16.))
                .mt(px(8.))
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
                .px(px(8.))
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

    fn sidebar_icon_button(
        &self,
        id: &'static str,
        icon: &'static str,
        fallback: &'static str,
        color: Hsla,
        palette: Palette,
    ) -> Stateful<Div> {
        button(id, "", palette)
            .relative()
            .size(px(28.))
            .flex_none()
            .px(px(0.))
            .justify_center()
            .children(probe::region(&self.probe, id, None))
            .child(crate::theme::icon(icon, fallback, color, 16., true))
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
