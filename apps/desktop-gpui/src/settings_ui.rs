//! Settings tabs for appearance, chats, status bar, system, voice, updates, about, and errors.
//! Every boolean is a `Switch`; the color scheme is one segmented choice.
use super::{ERRORS_TAB, UPDATES_TAB, button, column, muted, row};
use crate::{
    probe,
    scrollbar::Scrolls,
    shell_widgets::{section, segmented, switch},
    theme::{ArchieColors, Palette},
    workspace::{
        Overlay, Workspace, approval_settings::APPROVALS_TAB, credentials_ui::CREDENTIALS_TAB,
    },
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    native_update::Channel,
    ui_settings::{Appearance, Backdrop, SessionGrouping, StatusItem, TextSize, WindowLook},
};

/// The widest a settings tab's column grows. Grids (background thumbnails,
/// the error list) use all of it; a label and its control stay within
/// `SETTINGS_ROW` so they never drift far apart.
const SETTINGS_COLUMN: f32 = 880.;
/// Updates sets its controls beside the patch notes, so it takes the pane's width.
const UPDATES_COLUMN: f32 = 1200.;
const SETTINGS_ROW: f32 = 600.;

impl Workspace {
    /// Settings → Text size and the palette's "Text size: …" rows both land here.
    pub(crate) fn set_text_size(
        &mut self,
        size: TextSize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ui_settings.text_size = size;
        self.sync_text_size(window);
        self.save_ui_settings(cx);
        cx.notify();
    }

    /// Applies the saved text size (also when the gateway's settings arrive):
    /// every transcript is remeasured and cached views are redrawn.
    pub(crate) fn sync_text_size(&mut self, window: &mut Window) {
        let scale = self.ui_settings.text_size.scale();
        if hermes_desktop_gpui::ui_settings::set_text_scale(scale) {
            for tile in self.tabs.iter().chain(self.closing.iter()) {
                tile.remeasure();
            }
            // Cached views skip a plain redraw; this one rebuilds them all.
            window.on_next_frame(|window, _| window.refresh());
        }
    }

    /// Applies the saved choice (also when the gateway's settings arrive). A name's avatar takes
    /// room in its line, so transcripts are remeasured as for a text size.
    pub(crate) fn sync_agent_avatars(&mut self, window: &mut Window) {
        if hermes_desktop_gpui::ui_settings::set_agent_avatars(self.ui_settings.agent_avatars) {
            for tile in self.tabs.iter().chain(self.closing.iter()) {
                tile.remeasure();
            }
            window.on_next_frame(|window, _| window.refresh());
        }
    }

    fn text_size_row(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(10.))
            .pb(px(6.))
            .child(
                div()
                    .text_size(crate::theme::scaled(13.))
                    .child("Text size"),
            )
            .child(div().w(px(320.)).child(segmented(
                "text-size",
                &TextSize::ALL.map(|choice| (choice, choice.label())),
                self.ui_settings.text_size,
                palette,
                |label| {
                    probe::region(
                        &self.probe,
                        format!("text-size-{}", label.to_lowercase()),
                        None,
                    )
                },
                move |size, window, cx| {
                    let _ = this.update(cx, |app, cx| app.set_text_size(size, window, cx));
                },
            )))
            .into_any_element()
    }

    /// Wraps a workspace mutation for widgets that only get `Window`/`App`.
    pub(crate) fn act(
        &self,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |window, cx| {
            let _ = this.update(cx, |app, cx| f(app, window, cx));
        }
    }

    /// Settings at its full size: a tab rail on the left and the chosen tab
    /// in a readable column that scrolls on its own.
    pub(super) fn settings_body(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.settings_tabs(p, cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .children(probe::region(&self.probe, "settings-content", None))
                    .child(
                        column()
                            .id(("overlay-content", 1 + self.settings_tab))
                            .size_full()
                            .overflow_y_scroll()
                            .child(
                                column()
                                    .w_full()
                                    .max_w(px(if self.settings_tab == UPDATES_TAB {
                                        UPDATES_COLUMN
                                    } else {
                                        SETTINGS_COLUMN
                                    }))
                                    .px(px(28.))
                                    .pt(px(14.))
                                    .pb(px(28.))
                                    .gap(px(4.))
                                    // Errors fills the pane; its list scrolls inside.
                                    .when(self.settings_tab == ERRORS_TAB, |column| column.h_full())
                                    .children(self.settings_rows(p, cx)),
                            )
                            .map(|content| {
                                if self.settings_tab == 1 {
                                    content.scrollbar_on(&self.pantheon.projects_place.scroll, p)
                                } else {
                                    content.scrollbar(p)
                                }
                            }),
                    ),
            )
    }

    pub(super) fn settings_tabs(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        // In the order shown; each tab keeps its own number.
        let mut tabs = vec![
            (0, "Appearance"),
            (1, "Chats"),
            (APPROVALS_TAB, "Approvals"),
            (2, "Status bar"),
            (3, "System"),
            (4, "Voice"),
            (CREDENTIALS_TAB, "Credentials"),
            (UPDATES_TAB, "Updates"),
            (6, "About"),
        ];
        if !self.errors.is_empty() || self.settings_tab == ERRORS_TAB {
            tabs.push((ERRORS_TAB, "Errors"));
        }
        let order: Vec<usize> = tabs.iter().map(|(index, _)| *index).collect();
        let count = order.len();
        column()
            .flex_none()
            .w(px(184.))
            .p(px(10.))
            .gap(px(2.))
            .border_r_1()
            .border_color(p.hairline)
            .children(tabs.into_iter().enumerate().map(|(place, (index, label))| {
                let order = order.clone();
                let selected = index == self.settings_tab;
                let errors = index == ERRORS_TAB;
                button(("settings-tab", index), "", p)
                    .relative()
                    .flex_none()
                    .h(px(34.))
                    .px(px(12.))
                    .rounded(px(7.))
                    .text_size(crate::theme::scaled(13.))
                    .justify_between()
                    .when(errors, |tab| tab.mt(px(10.)))
                    .track_focus(&self.settings_focus[index])
                    .tab_stop(selected)
                    .when(selected, |tab| tab.bg(p.selected))
                    .text_color(if selected { p.ink } else { p.muted })
                    .child(label)
                    .when(errors, |tab| {
                        tab.child(
                            div()
                                .text_size(crate::theme::scaled(12.))
                                .text_color(p.muted)
                                .child(self.errors.len().to_string()),
                        )
                    })
                    .children(probe::region(
                        &self.probe,
                        format!("settings-tab-{index}"),
                        Some(probe::Control {
                            role: "tab",
                            name: label.into(),
                            focus: self.settings_focus[index].clone(),
                            disabled: false,
                        }),
                    ))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        app.settings_tab = index;
                        app.settings_focus[index].focus(w);
                        app.settings_tab_shown(cx);
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(move |app, event: &KeyDownEvent, w, cx| {
                        let next = match event.keystroke.key.as_str() {
                            "up" | "left" => super::step_cursor(place, -1, count),
                            "down" | "right" => super::step_cursor(place, 1, count),
                            "home" => 0,
                            "end" => count - 1,
                            _ => return,
                        };
                        let next = order[next];
                        app.settings_tab = next;
                        app.settings_focus[next].focus(w);
                        app.settings_tab_shown(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
            }))
    }

    pub(super) fn settings_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        // Rows that span the full column; every other row stays row-width.
        let mut wide = Vec::new();
        match self.settings_tab {
            ERRORS_TAB => {
                wide.push(rows.len());
                rows.push(self.error_rows(palette, cx));
            }
            UPDATES_TAB => {
                wide.push(rows.len());
                rows.push(self.updates_page(palette, cx));
            }
            0 => {
                let look = self.ui_settings.look();
                let this = cx.entity().downgrade();
                rows.push(
                    div()
                        .px(px(10.))
                        .pb(px(6.))
                        .child(segmented(
                            "appearance",
                            &Appearance::ALL.map(|choice| (choice, choice.label())),
                            look.appearance,
                            palette,
                            |label| {
                                probe::region(
                                    &self.probe,
                                    format!("appearance-{}", label.to_lowercase()),
                                    None,
                                )
                            },
                            move |appearance, _, cx| {
                                let _ = this.update(cx, |app, cx| {
                                    let look = WindowLook {
                                        appearance,
                                        ..app.ui_settings.look()
                                    };
                                    app.set_look(look, cx);
                                });
                            },
                        ))
                        .into_any_element(),
                );
                if self.shell.walglass_missing {
                    rows.push(
                        muted(
                            if ArchieColors::available() {
                                "The wallpaper palette couldn't be read, so Dark colors are used."
                            } else {
                                "No wallpaper palette yet, so Dark colors are used."
                            },
                            palette,
                        )
                        .px(px(10.))
                        .pb(px(4.))
                        .text_size(crate::theme::scaled(12.))
                        .into_any_element(),
                    );
                }
                rows.push(self.text_size_row(palette, cx));
                rows.push(
                    switch(
                        "setting-agent-avatars",
                        "Agent avatars",
                        self.ui_settings.agent_avatars,
                        palette,
                    )
                    .description("Show each agent's creature beside its name.")
                    .probe(probe::region(&self.probe, "setting-agent-avatars", None))
                    .on_toggle(self.act(cx, |app, _, cx| {
                        app.ui_settings.agent_avatars = !app.ui_settings.agent_avatars;
                        app.save_ui_settings(cx);
                        cx.notify();
                    }))
                    .into_any_element(),
                );
                if self.ui_settings.agent_avatars {
                    rows.extend(self.avatar_setting_rows(palette, cx));
                }
                // The heading, then the thumbnail grid.
                wide.push(rows.len() + 1);
                rows.extend(self.backdrop_rows(palette, cx));
                let painted = look.backdrop.artwork().is_some();
                if painted {
                    rows.push(self.background_slider(look, palette, cx));
                }
                // Transparent and Blur shape the window look; a painting replaces it.
                if !painted {
                    rows.push(
                        switch(
                            "setting-transparent",
                            "Transparent",
                            look.transparent,
                            palette,
                        )
                        .description("Let the desktop show through the window.")
                        .probe(probe::region(&self.probe, "setting-transparent", None))
                        .on_toggle(self.act(cx, |app, _, cx| {
                            let look = app.ui_settings.look();
                            app.set_look(
                                WindowLook {
                                    transparent: !look.transparent,
                                    ..look
                                },
                                cx,
                            );
                        }))
                        .into_any_element(),
                    );
                    if look.appearance == Appearance::Walglass
                        && look.transparent
                        && self.archie.is_some()
                        && !self.classic
                    {
                        rows.push(self.background_slider(look, palette, cx));
                    }
                    rows.push(
                        switch(
                            "setting-blur",
                            "Blur",
                            look.transparent && look.blur,
                            palette,
                        )
                        .description("Soften what shows through. Needs Transparent.")
                        .disabled(!look.transparent)
                        .probe(probe::region(&self.probe, "setting-blur", None))
                        .on_toggle(self.act(cx, |app, _, cx| {
                            let look = app.ui_settings.look();
                            app.set_look(
                                WindowLook {
                                    blur: !look.blur,
                                    ..look
                                },
                                cx,
                            );
                        }))
                        .into_any_element(),
                    );
                }
            }
            1 => {
                rows.push(self.prompt_cap_row(palette, cx));
                rows.push(
                    switch(
                        "noah-setting",
                        format!("Show {} in sidebar", self.home_name()),
                        self.home_enabled(),
                        palette,
                    )
                    .probe(probe::region(&self.probe, "noah-setting", None))
                    .on_toggle(self.act(cx, |app, _, cx| app.toggle_home(cx)))
                    .into_any_element(),
                );
                rows.push(
                    switch(
                        "setting-auto-archive",
                        "Auto Archive Inactive Chats",
                        self.auto_archive_on(),
                        palette,
                    )
                    .description("Move chats you haven't touched in 24 hours to Archived.")
                    .probe(probe::region(&self.probe, "setting-auto-archive", None))
                    .on_toggle(self.act(cx, |app, _, cx| {
                        let on = !app.auto_archive_on();
                        app.set_auto_archive(on, cx);
                    }))
                    .into_any_element(),
                );
                rows.push(
                    switch(
                        "setting-expand-thinking",
                        "Expand thinking",
                        self.ui_settings.expand_thinking,
                        palette,
                    )
                    .description("Show the model's thinking in full in sessions.")
                    .probe(probe::region(&self.probe, "setting-expand-thinking", None))
                    .on_toggle(self.act(cx, |app, _, cx| {
                        let on = !app.ui_settings.expand_thinking;
                        app.set_expand_thinking(on, cx);
                    }))
                    .into_any_element(),
                );
                rows.push(
                    switch(
                        "setting-suggest-next",
                        "Suggest my next message",
                        self.ui_settings.suggest_next,
                        palette,
                    )
                    .description(
                        "After a reply, an empty message box shows a likely follow-up. Tab or → \
                         takes it. Each guess is one small helper-model call on the last exchange.",
                    )
                    .probe(probe::region(&self.probe, "setting-suggest-next", None))
                    .on_toggle(self.act(cx, |app, _, cx| {
                        app.ui_settings.suggest_next = !app.ui_settings.suggest_next;
                        if !app.ui_settings.suggest_next {
                            app.clear_next_prompt_ghosts(cx);
                        }
                        app.save_ui_settings(cx);
                        cx.notify();
                    }))
                    .into_any_element(),
                );
                rows.push(
                    switch(
                        "setting-composer-context",
                        "Context meter in the message box",
                        self.ui_settings.composer_context_meter,
                        palette,
                    )
                    .description("A small ring beside Live voice showing context use and quota.")
                    .probe(probe::region(&self.probe, "setting-composer-context", None))
                    .on_toggle(self.act(cx, |app, _, cx| {
                        app.ui_settings.composer_context_meter =
                            !app.ui_settings.composer_context_meter;
                        app.save_ui_settings(cx);
                        cx.notify();
                    }))
                    .into_any_element(),
                );
                let this = cx.entity().downgrade();
                rows.push(
                    row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(10.))
                        .child(
                            div()
                                .text_size(crate::theme::scaled(13.))
                                .child("Group chats by"),
                        )
                        .child(div().w(px(180.)).child(segmented(
                            "session-grouping",
                            &SessionGrouping::ALL.map(|choice| (choice, choice.label())),
                            self.ui_settings.session_grouping,
                            palette,
                            |label| {
                                probe::region(
                                    &self.probe,
                                    format!("session-grouping-{}", label.to_lowercase()),
                                    None,
                                )
                            },
                            move |grouping, _, cx| {
                                let _ = this.update(cx, |app, cx| {
                                    app.ui_settings.session_grouping = grouping;
                                    app.save_ui_settings(cx);
                                    cx.notify();
                                });
                            },
                        )))
                        .into_any_element(),
                );
                rows.push(self.writing_style_rows(palette, cx));
                rows.extend(self.board_settings_rows(palette, cx));
                rows.extend(self.project_settings_rows(palette, cx));
            }
            APPROVALS_TAB => {
                rows.extend(self.approval_settings_rows(palette, cx));
                rows.extend(self.user_device_rows(palette, cx));
            }
            CREDENTIALS_TAB => rows.extend(self.credential_rows(palette, cx)),
            2 => {
                rows.extend(StatusItem::ALL.into_iter().map(|item| {
                    switch(
                        SharedString::from(format!("status-item-{}", item.label())),
                        item.label(),
                        self.ui_settings.shows(item),
                        palette,
                    )
                    .on_toggle(self.act(cx, move |app, _, cx| {
                        app.ui_settings.toggle(item);
                        app.save_ui_settings(cx);
                        cx.notify();
                    }))
                    .into_any_element()
                }));
                rows.push(
                    switch(
                        "status-item-context-use",
                        "Context use",
                        self.ui_settings.context_meter,
                        palette,
                    )
                    .on_toggle(self.act(cx, |app, _, cx| {
                        app.ui_settings.context_meter = !app.ui_settings.context_meter;
                        if !app.ui_settings.context_meter {
                            app.context_use.open = false;
                        }
                        app.save_ui_settings(cx);
                        cx.notify();
                    }))
                    .into_any_element(),
                );
            }
            3 => {
                rows.extend(self.native_nav(
                    hermes_desktop_gpui::native_plugins::Area::Settings,
                    palette,
                    cx,
                ));

                rows.extend(self.system_rows(palette, cx));

                rows.push(section("More", palette).into_any_element());
                rows.push(
                    nav_row("settings-machines", "Machines", palette)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.show(Overlay::Page(crate::pages::Page::Machines), window, cx)
                        }))
                        .into_any_element(),
                );
                rows.push(
                    nav_row("open-cleanup-settings", "Disk cleanup", palette)
                        .relative()
                        .children(probe::region(&self.probe, "cleanup-settings", None))
                        .on_click(
                            cx.listener(|app, _, window, cx| {
                                app.show(Overlay::Cleanup, window, cx)
                            }),
                        )
                        .into_any_element(),
                );
            }
            crate::workspace::voice_settings::VOICE_TAB => {
                rows.extend(self.stt_settings_rows(palette, cx));
                rows.extend(self.live_provider_rows(palette, cx));
                rows.extend(self.live_voice_account_rows(palette, cx));
            }
            _ => {
                rows.push(
                    row()
                        .mt(px(12.))
                        .gap(px(12.))
                        .px(px(10.))
                        .py(px(10.))
                        .child(crate::brand::mark(palette.dark, 28.))
                        .child(
                            column()
                                .gap(px(2.))
                                .child(crate::brand::wordmark(
                                    palette.dark,
                                    crate::brand::WORDMARK_HEIGHT,
                                ))
                                .child(
                                    muted(
                                        format!("Version {}", env!("CARGO_PKG_VERSION")),
                                        palette,
                                    )
                                    .text_size(crate::theme::scaled(12.)),
                                ),
                        )
                        .into_any_element(),
                );
                rows.push(muted("Pantheon is an independent fork of Hermes Agent by Nous Research and contributors. It is not affiliated with or endorsed by Nous Research.",palette).px(px(10.)).into_any_element());
            }
        }
        rows.into_iter()
            .enumerate()
            .map(|(index, row)| {
                if wide.contains(&index) {
                    row
                } else {
                    div()
                        .w_full()
                        .max_w(px(SETTINGS_ROW))
                        .child(row)
                        .into_any_element()
                }
            })
            .collect()
    }
}

impl Workspace {
    /// Open Settings on `tab` (or switch to it while Settings is open).
    pub(crate) fn show_settings_tab(
        &mut self,
        tab: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_overlay() != Some(Overlay::Appearance) {
            self.show(Overlay::Appearance, window, cx);
        }
        self.settings_tab = tab;
        self.settings_focus[tab].focus(window);
        self.settings_tab_shown(cx);
        cx.notify();
    }

    /// A tab that reads gateway settings loads them when it is shown.
    pub(crate) fn settings_tab_shown(&mut self, cx: &mut Context<Self>) {
        self.credentials.forget_secrets();
        if self.settings_tab == CREDENTIALS_TAB {
            self.load_credentials(cx);
        }
        if self.settings_tab == APPROVALS_TAB {
            self.load_approval_settings(cx);
        }
        if self.settings_tab == UPDATES_TAB {
            self.refresh_updates(cx);
            self.load_patch_notes(cx);
        }
        if self.settings_tab == crate::workspace::voice_settings::VOICE_TAB {
            self.read_stt_providers(cx);
            self.read_live_default(cx);
            self.request_voice_access(crate::workspace::voice_settings::Action::Read, cx);
        }
    }

    /// One "who follows which channel" row: a label and a Stable/Beta choice.
    pub(crate) fn channel_row(
        &self,
        label: &'static str,
        id: &'static str,
        selected: Channel,
        palette: Palette,
        cx: &mut Context<Self>,
        choose: fn(&mut Self, Channel, &mut Context<Self>),
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(10.))
            .pb(px(6.))
            .child(div().text_size(crate::theme::scaled(13.)).child(label))
            .child(div().w(px(180.)).child(segmented(
                id,
                &Channel::ALL.map(|choice| (choice, choice.label())),
                selected,
                palette,
                |choice| {
                    probe::region(&self.probe, format!("{id}-{}", choice.to_lowercase()), None)
                },
                move |channel, _, cx| {
                    let _ = this.update(cx, |app, cx| choose(app, channel, cx));
                },
            )))
            .into_any_element()
    }
}

/// The Veil's stops, in percent of the theme's canvas over the painting.
const VEIL_STOPS: [u8; 5] = [35, 48, 62, 76, 90];

impl Workspace {
    /// Background: the window look (glass over the wallpaper, or plain) and
    /// Pantheon's paintings, as a wrapping row of named thumbnails. A choice
    /// applies on click; the profile save follows in the background.
    fn backdrop_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let look = self.ui_settings.look();
        let this = cx.entity().downgrade();
        let choose = |backdrop: Backdrop, transparent: Option<bool>| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |app, cx| {
                    let look = app.ui_settings.look();
                    app.set_look(
                        WindowLook {
                            backdrop,
                            transparent: transparent.unwrap_or(look.transparent),
                            ..look
                        },
                        cx,
                    );
                });
            }
        };
        let opaque = palette.backdrop.opacity(1.);
        let glass_preview = div()
            .size_full()
            .relative()
            .bg(linear_gradient(
                150.,
                linear_color_stop(rgb(0x8a9cc8), 0.),
                linear_color_stop(rgb(0x3a2f5c), 1.),
            ))
            .child(
                div()
                    .absolute()
                    .left(px(58.))
                    .top(px(-14.))
                    .size(px(56.))
                    .rounded_full()
                    .bg(rgb(0xe8b98a)),
            )
            .child(div().absolute().inset_0().bg(opaque.opacity(0.55)))
            .into_any_element();
        let plain_preview = div()
            .size_full()
            .bg(opaque)
            .border_1()
            .border_color(palette.line)
            .rounded(px(7.))
            .into_any_element();
        let mut tiles = vec![
            (
                "glass",
                "Glass",
                glass_preview,
                look.backdrop == Backdrop::Window && look.transparent,
                choose(Backdrop::Window, Some(true)),
            ),
            (
                "plain",
                "Plain",
                plain_preview,
                look.backdrop == Backdrop::Window && !look.transparent,
                choose(Backdrop::Window, Some(false)),
            ),
        ];
        for art in Backdrop::ARTWORKS {
            let Some(thumb) = crate::portal_background::backdrop_thumb(art) else {
                continue;
            };
            tiles.push((
                art.artwork().unwrap_or_default(),
                art.label(),
                thumb,
                look.backdrop == art,
                choose(art, None),
            ));
        }
        let tiles = tiles
            .into_iter()
            .map(|(key, label, preview, chosen, pick)| {
                let id = SharedString::from(format!("backdrop-{key}"));
                let pick = std::rc::Rc::new(pick);
                let key_pick = pick.clone();
                crate::portal_background::backdrop_tile(id.clone(), label, preview, chosen, palette)
                    .children(probe::region(&self.probe, id.to_string(), None))
                    .tooltip(crate::shell_widgets::tooltip(
                        if chosen {
                            format!("{label} · in use")
                        } else {
                            format!("Use {label}")
                        },
                        palette,
                    ))
                    .on_click(move |_, window, cx| pick(window, cx))
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                            cx.stop_propagation();
                            key_pick(window, cx);
                        }
                    })
                    .into_any_element()
            });
        vec![
            div()
                .px(px(10.))
                .pt(px(10.))
                .pb(px(8.))
                .text_size(crate::theme::scaled(13.))
                .text_color(palette.ink)
                .child("Background")
                .into_any_element(),
            div()
                .px(px(10.))
                .pb(px(8.))
                .flex()
                .flex_wrap()
                .gap(px(10.))
                .children(tiles)
                .into_any_element(),
        ]
    }

    fn set_backdrop_veil(&mut self, level: u8, cx: &mut Context<Self>) {
        let mut look = self.ui_settings.look();
        look.backdrop_veil = level;
        self.set_look(look, cx);
    }

    fn background_slider(
        &self,
        look: WindowLook,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let glass = look.backdrop == Backdrop::Window;
        let (id, label, stops, value) = if glass {
            (
                "walglass-transparency",
                "Transparency",
                [1, 2, 3, 4, 5],
                look.walglass_transparency,
            )
        } else {
            ("backdrop-veil", "Veil", VEIL_STOPS, look.backdrop_veil)
        };
        let current = stops
            .iter()
            .enumerate()
            .min_by_key(|(_, stop)| stop.abs_diff(value))
            .map_or(2, |(index, _)| index);
        const STOP: f32 = 24.;
        let track = div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .flex_none()
            .tab_index(0)
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .focus(move |track| track.border_color(palette.ink.opacity(0.28)))
            .children(probe::region(&self.probe, id, None))
            .child(
                // The rail between the first and last stop.
                div()
                    .absolute()
                    .left(px(STOP / 2.))
                    .right(px(STOP / 2.))
                    .top(px(STOP / 2. - 1.))
                    .h(px(2.))
                    .rounded_full()
                    .bg(palette.ink.opacity(0.14)),
            )
            .children(stops.iter().enumerate().map(|(index, stop)| {
                let level = *stop;
                let on = index == current;
                div()
                    .id((id, index))
                    .relative()
                    .size(px(STOP))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .children(probe::region(&self.probe, format!("{id}-{stop}"), None))
                    .child(
                        div()
                            .rounded_full()
                            .when(on, |knob| {
                                knob.size(px(12.))
                                    .bg(palette.ink)
                                    .border_2()
                                    .border_color(palette.backdrop.opacity(1.))
                            })
                            .when(!on, |dot| {
                                dot.size(px(5.)).bg(palette.ink.opacity(if index < current {
                                    0.55
                                } else {
                                    0.25
                                }))
                            }),
                    )
                    .when(glass, |dot| {
                        dot.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |app, _, _, cx| {
                                app.shell.dragging_transparency = true;
                                app.set_transparency(level, cx);
                            }),
                        )
                        .on_mouse_move(cx.listener(
                            move |app, event: &MouseMoveEvent, _, cx| {
                                if event.dragging() && app.shell.dragging_transparency {
                                    app.set_transparency(level, cx);
                                }
                            },
                        ))
                    })
                    .when(!glass, |dot| {
                        dot.on_click(cx.listener(move |app, _, _, cx| {
                            app.set_backdrop_veil(level, cx);
                        }))
                    })
            }))
            .when(glass, |track| {
                track
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|app, _, _, _| app.shell.dragging_transparency = false),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|app, _, _, _| app.shell.dragging_transparency = false),
                    )
            })
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
                let index = match event.keystroke.key.as_str() {
                    "home" if glass => 0,
                    "end" if glass => stops.len() - 1,
                    "left" | "down" => current.saturating_sub(1),
                    "right" | "up" => (current + 1).min(stops.len() - 1),
                    _ => return,
                };
                if glass {
                    app.set_transparency(stops[index], cx);
                } else {
                    app.set_backdrop_veil(stops[index], cx);
                }
                cx.stop_propagation();
            }));
        row()
            .px(px(10.))
            .py(px(8.))
            .gap(px(16.))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().text_size(crate::theme::scaled(14.)).child(label))
                    .when(!glass, |column| {
                        column.child(
                            muted("Dims the painting so text stays easy to read.", palette)
                                .text_size(crate::theme::scaled(12.)),
                        )
                    }),
            )
            .child(track)
            .into_any_element()
    }
}

/// A row that opens another page: label left, chevron right.
fn nav_row(id: &'static str, label: &'static str, palette: Palette) -> Stateful<Div> {
    button(id, "", palette)
        .h(px(40.))
        .px(px(10.))
        .rounded(px(8.))
        .justify_between()
        .child(label)
        .child(crate::theme::icon("chevron-right", palette.muted, 14.))
}
