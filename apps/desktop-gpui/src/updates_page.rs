//! Settings → Updates: the release channels and updater cards on the left, patch notes on the
//! right. Patch notes are the commits between this build and the one the app channel offers;
//! with nothing offered they are what this build recently shipped.
use super::Workspace;
use crate::{
    shell_widgets::section,
    theme::Palette,
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Mode,
    native_update::{self, Channel},
    patch_notes::{self, Kind, PatchNotes},
};

/// Head and base commits the notes were read for.
type Key = (String, Option<String>);

#[derive(Default)]
pub(crate) struct Notes {
    key: Option<Key>,
    loading: bool,
    result: Option<Result<PatchNotes, String>>,
}

impl Workspace {
    /// What the notes describe: (head, base, an update is offered).
    fn patch_notes_target(&self) -> (Key, bool) {
        let installed = native_update::installed_commit();
        match self
            .native_update
            .release
            .as_ref()
            .filter(|_| self.release_available.is_some())
        {
            Some(release) => ((release.identity.commit.clone(), installed), true),
            None => {
                let head = installed.unwrap_or_else(|| {
                    match self.update_channel() {
                        Channel::Beta => "beta",
                        Channel::Stable => "main",
                    }
                    .to_owned()
                });
                ((head, None), false)
            }
        }
    }

    /// Where notes come from: GitHub, or a loopback fixture endpoint. None: no notes in this
    /// fixture run.
    fn patch_notes_source(&self) -> Option<Option<String>> {
        if !matches!(self.launch.mode, Mode::Fixture { .. }) {
            return Some(None);
        }
        std::env::var("PANTHEON_PATCH_NOTES_URL")
            .ok()
            .filter(|url| url.starts_with("http://127.0.0.1:"))
            .map(Some)
    }

    /// Read the notes for the current offer, once per (head, base).
    pub(crate) fn load_patch_notes(&mut self, cx: &mut Context<Self>) {
        let Some(endpoint) = self.patch_notes_source() else {
            return;
        };
        let (key, _) = self.patch_notes_target();
        let notes = &mut self.patch_notes;
        if notes.key.as_ref() == Some(&key)
            && (notes.loading || matches!(notes.result, Some(Ok(_))))
        {
            return;
        }
        notes.key = Some(key.clone());
        notes.loading = true;
        cx.notify();
        cx.spawn(async move |app, cx| {
            let (head, base) = key.clone();
            let result = cx
                .background_executor()
                .spawn(
                    async move { patch_notes::fetch(endpoint.as_deref(), &head, base.as_deref()) },
                )
                .await;
            let _ = app.update(cx, |app, cx| {
                // A newer offer replaced this request.
                if app.patch_notes.key.as_ref() == Some(&key) {
                    app.patch_notes.loading = false;
                    app.patch_notes.result = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The whole page: controls left, notes right. Narrow windows stack them.
    pub(crate) fn updates_page(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut controls = vec![
            section("Release channel", palette)
                .px_0()
                .pt(px(4.))
                .into_any_element(),
            muted(
                "Stable follows tested releases. Beta follows the latest commits.",
                palette,
            )
            .pb(px(6.))
            .text_size(crate::theme::scaled(12.))
            .into_any_element(),
            self.channel_row(
                "Desktop app",
                "update-channel",
                self.update_channel(),
                palette,
                cx,
                |app, channel, cx| app.set_update_channel(channel, cx),
            ),
            self.channel_row(
                "Backend",
                "backend-update-channel",
                self.backend_update_channel(),
                palette,
                cx,
                |app, channel, cx| app.set_backend_update_channel(channel, cx),
            ),
            section("Updates", palette).px_0().into_any_element(),
        ];
        controls.extend(self.update_rows(palette, cx));
        div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(28.))
            .children(crate::probe::region(&self.probe, "updates-page", None))
            .child(
                column()
                    .flex_1()
                    .min_w(px(320.))
                    .gap(px(10.))
                    .children(controls),
            )
            .child(self.patch_notes_column(palette))
            .into_any_element()
    }

    fn patch_notes_column(&self, palette: Palette) -> Div {
        let (_, offered) = self.patch_notes_target();
        let notes = &self.patch_notes;
        let subtitle = if offered {
            "What the update brings"
        } else {
            "Recent changes in this build"
        };
        let body: AnyElement = match &notes.result {
            _ if notes.loading => muted("Loading patch notes…", palette).into_any_element(),
            None if self.patch_notes_source().is_none() => {
                muted("Patch notes aren't available here.", palette).into_any_element()
            }
            None => muted("Loading patch notes…", palette).into_any_element(),
            Some(Err(error)) => muted(error.clone(), palette).into_any_element(),
            Some(Ok(list)) if list.notes.is_empty() => {
                muted("No changes to list.", palette).into_any_element()
            }
            Some(Ok(list)) => column()
                .gap(px(10.))
                .children(list.notes.iter().map(|note| {
                    let tint = match note.kind {
                        Kind::Feature => palette.brand_ink,
                        Kind::Fix => palette.ink.opacity(0.7),
                        Kind::Other => palette.muted,
                    };
                    row()
                        .items_start()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_none()
                                .w(px(52.))
                                .pt(px(1.))
                                .text_size(crate::theme::scaled(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tint)
                                .child(note.kind.label()),
                        )
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(crate::theme::scaled(13.))
                                        .text_color(palette.ink)
                                        .child(note.text.clone()),
                                )
                                .child(
                                    muted(format!("{} · {}", note.date, note.sha), palette)
                                        .text_size(crate::theme::scaled(11.)),
                                ),
                        )
                }))
                .when(list.truncated, |list| {
                    list.child(
                        muted("And older changes.", palette).text_size(crate::theme::scaled(12.)),
                    )
                })
                .into_any_element(),
        };
        column()
            .flex_1()
            .min_w(px(300.))
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(palette.hairline)
            .children(crate::probe::region(
                &self.probe,
                "update-patch-notes",
                None,
            ))
            .child(
                column()
                    .gap(px(2.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Patch notes"))
                    .child(muted(subtitle, palette).text_size(crate::theme::scaled(12.))),
            )
            .child(body)
    }
}
