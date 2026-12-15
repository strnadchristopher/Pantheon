//! Settings → Voice. Speech-to-text lists exactly the providers the backend
//! reports for this profile, each ready or not with the reason. A pick writes
//! through the backend and the list re-reads, so the page only ever shows what
//! the backend says it wrote. Native voice and dictation capture through this
//! computer's default microphone and speaker, so device choice stays with the
//! system rather than duplicating it here.
use super::{Operation, Workspace};
use crate::{
    probe,
    shell_widgets::section,
    theme::Palette,
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    stt_settings::{PickSttProvider, ReadSttProviders, SttRow},
};

impl Workspace {
    pub(crate) fn read_stt_providers(&mut self, cx: &mut Context<Self>) {
        if self.stt.loading {
            return;
        }
        // A list read for another machine or profile is never shown for this one.
        let scope = self.prompt_scope();
        if self.stt_scope != scope {
            self.stt = Default::default();
            self.stt_scope = scope;
        }
        self.stt.loading = true;
        if !self.call(Operation::ReadStt, ReadSttProviders {}, cx) {
            self.stt.loading = false;
            self.stt.error = Some("Connect to a backend to choose speech-to-text.".into());
        }
    }

    pub(super) fn stt_read(&mut self, reply: Reply) {
        self.stt.loading = false;
        match reply.decode::<ReadSttProviders>() {
            Ok(config) => {
                self.stt.config = Some(config);
                self.stt.error = None;
            }
            Err(reason) => {
                // Reply codes arrive with their underscores as spaces (`gateway::refused_from_error`).
                self.stt.error = Some(match reason.as_str() {
                    "http 404" | "http 405" | "stt providers unsupported" | "unsupported request" => {
                        "This backend does not list speech-to-text providers. Update it to choose one here."
                    }
                    _ => "Could not read the speech-to-text providers. Reopen Settings to try again.",
                }
                .into())
            }
        }
    }

    fn pick_stt(&mut self, name: String, cx: &mut Context<Self>) {
        if self.stt.picking.is_some() {
            return;
        }
        self.stt.error = None;
        self.stt.picking = Some(name.clone());
        if !self.call(
            Operation::PickStt(name.clone()),
            PickSttProvider { provider: name },
            cx,
        ) {
            self.stt.picking = None;
            self.stt.error = Some("Connect to a backend to choose speech-to-text.".into());
        }
        cx.notify();
    }

    pub(super) fn stt_picked(&mut self, name: String, reply: Reply, cx: &mut Context<Self>) {
        self.stt.picking = None;
        match reply.decode::<PickSttProvider>() {
            Ok(picked) if picked.needs_nous_auth => {
                self.stt.error = Some(format!(
                    "{name} is chosen, but it needs a Nous sign-in on a plan that includes it."
                ))
            }
            Ok(picked) if picked.ok => {}
            Ok(_) | Err(_) => {
                self.stt.error = Some(format!("Could not switch to {name}. Try again."))
            }
        }
        // Whatever happened, show what the backend now holds.
        self.read_stt_providers(cx);
    }

    pub(crate) fn stt_settings_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = vec![section("Speech-to-text", palette).into_any_element()];
        let config = self
            .stt
            .config
            .as_ref()
            .filter(|_| self.stt_scope == self.prompt_scope());
        let note = match config {
            Some(config) => config.default_note().unwrap_or_else(|| {
                "Dictation and voice notes use the provider chosen here.".into()
            }),
            None if self.stt.loading => "Reading this profile's providers…".into(),
            None => String::new(),
        };
        if !note.is_empty() {
            rows.push(
                muted(note, palette)
                    .relative()
                    .px(px(10.))
                    .pb(px(6.))
                    .text_size(crate::theme::scaled(12.))
                    .children(probe::region(&self.probe, "stt-default-note", None))
                    .into_any_element(),
            );
        }
        if let Some(config) = config {
            rows.extend(
                config
                    .providers
                    .iter()
                    .enumerate()
                    .map(|(index, row)| self.stt_row(index, row, palette, cx)),
            );
        }
        if let Some(error) = &self.stt.error {
            rows.push(
                muted(error.clone(), palette)
                    .relative()
                    .px(px(10.))
                    .pt(px(6.))
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.error)
                    .children(probe::region(&self.probe, "stt-error", None))
                    .into_any_element(),
            );
        }
        rows.push(section("Microphone and speaker", palette).into_any_element());
        rows.push(
            muted(
                "Voice and dictation use this computer's default microphone and speaker. Change them in your system sound settings.",
                palette,
            )
            .px(px(10.))
            .pb(px(6.))
            .text_size(crate::theme::scaled(12.))
            .into_any_element(),
        );
        rows
    }

    /// One provider, in the shape of a settings switch row: name and badge,
    /// what it is, then whether it can run (and why not). The chosen row takes
    /// the segmented control's raised fill and a check.
    fn stt_row(
        &self,
        index: usize,
        provider: &SttRow,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = provider.is_active;
        let reason = provider.reason();
        let name = provider.name.clone();
        let pick = name.clone();
        let key_pick = name.clone();
        let busy = self.stt.picking.is_some();
        div()
            .id(("stt-provider", index))
            .relative()
            .flex()
            .items_center()
            .gap(px(16.))
            .w_full()
            .min_h(px(44.))
            .px(px(10.))
            .py(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(gpui::transparent_black())
            .tab_index(0)
            .when(chosen, |item| {
                item.bg(palette.ink.opacity(if palette.dark { 0.14 } else { 0.10 }))
                    .border_color(palette.line)
            })
            .when(!chosen && !busy, |item| {
                item.cursor_pointer().hover(move |item| item.bg(palette.hover))
            })
            .when(crate::ui::keyboard_focus(), |item| {
                item.focus(move |item| item.border_color(palette.ink.opacity(0.28)))
            })
            .children(probe::region(
                &self.probe,
                format!("stt-provider/{name}"),
                None,
            ))
            .children(probe::region(
                &self.probe,
                format!(
                    "{}/{name}",
                    if reason.is_none() { "stt-ready" } else { "stt-not-ready" }
                ),
                None,
            ))
            .when(chosen, |item| {
                item.children(probe::region(&self.probe, "stt-provider-chosen", None))
            })
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        row()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(14.))
                                    .text_color(palette.ink)
                                    .when(chosen, |name| name.font_weight(FontWeight::MEDIUM))
                                    .child(name.clone()),
                            )
                            .when(!provider.badge.is_empty(), |line| {
                                line.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(crate::theme::scaled(12.))
                                        .text_color(palette.muted)
                                        .child(provider.badge.clone()),
                                )
                            }),
                    )
                    .when(!provider.tag.is_empty(), |text| {
                        text.child(
                            div()
                                .text_size(crate::theme::scaled(12.))
                                .line_height(crate::theme::scaled(17.))
                                .text_color(palette.muted)
                                .child(provider.tag.clone()),
                        )
                    })
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .line_height(crate::theme::scaled(17.))
                            .text_color(if reason.is_some() {
                                palette.error
                            } else {
                                palette.muted
                            })
                            .child(match &reason {
                                Some(reason) => format!("Not ready · {reason}"),
                                None => "Ready".into(),
                            }),
                    ),
            )
            // A fixed slot, so choosing never moves the text.
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .when(chosen, |slot| {
                        slot.child(crate::icons::icon("check", palette.ink, 16.))
                    }),
            )
            .when(!chosen && !busy, |item| {
                item.on_click(cx.listener(move |app, _, _, cx| app.pick_stt(pick.clone(), cx)))
                    .on_key_down(cx.listener(move |app, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                            cx.stop_propagation();
                            app.pick_stt(key_pick.clone(), cx);
                        }
                    }))
            })
            .into_any_element()
    }
}
