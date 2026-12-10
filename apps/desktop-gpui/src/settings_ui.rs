//! Settings → General: appearance, chats, status bar, connection, about.
//! Every boolean is a `Switch`; the color scheme is one segmented choice.
use super::{button, column, muted, row};
use crate::{
    probe,
    shell_widgets::{section, segmented, switch},
    theme::{ArchieColors, Palette},
    workspace::{Overlay, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::ui_settings::{Appearance, StatusItem, WindowLook};

impl Workspace {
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

    pub(super) fn settings_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let look = self.ui_settings.look();
        let mut rows = vec![section("Appearance", palette).pt(px(4.)).into_any_element()];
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
                .text_size(px(12.))
                .into_any_element(),
            );
        }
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

        rows.push(section("Chats", palette).into_any_element());
        rows.push(
            switch(
                "setting-auto-archive",
                "Auto Archive Inactive Chats",
                self.ui_settings.auto_archive_inactive,
                palette,
            )
            .description("Move chats you haven't touched in 24 hours to Archived.")
            .probe(probe::region(&self.probe, "setting-auto-archive", None))
            .on_toggle(self.act(cx, |app, _, cx| {
                let on = !app.ui_settings.auto_archive_inactive;
                app.set_auto_archive(on, cx);
            }))
            .into_any_element(),
        );
        rows.push(self.writing_style_rows(palette, cx));

        rows.push(section("Status bar", palette).into_any_element());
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

        if !crate::mvp::MVP {
            rows.extend(self.native_nav(
                hermes_desktop_gpui::native_plugins::Area::Settings,
                palette,
                cx,
            ));
        }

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
                .on_click(cx.listener(|app, _, window, cx| app.show(Overlay::Cleanup, window, cx)))
                .into_any_element(),
        );
        rows.push(
            nav_row("use-electron", "Use the Electron app instead", palette)
                .relative()
                .children(probe::region(&self.probe, "use-electron", None))
                .on_click(cx.listener(|app, _, _, cx| app.use_electron_instead(cx)))
                .into_any_element(),
        );
        rows.push(
            row()
                .mt(px(12.))
                .gap(px(12.))
                .px(px(10.))
                .py(px(10.))
                .border_t_1()
                .border_color(palette.hairline)
                .child(crate::brand::mark(palette.dark, 28.))
                .child(
                    column()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Pantheon"),
                        )
                        .child(
                            muted(format!("Version {}", env!("CARGO_PKG_VERSION")), palette)
                                .text_size(px(12.)),
                        ),
                )
                .into_any_element(),
        );
        rows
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
        .child(crate::theme::icon(
            "chevron-right",
            "›",
            palette.muted,
            14.,
            true,
        ))
}
