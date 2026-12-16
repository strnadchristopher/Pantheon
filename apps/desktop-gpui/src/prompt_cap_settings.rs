use super::{Operation, Workspace};
use crate::{
    editor::Editor,
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{ReadPromptCap, SetPromptCap},
};

const KEY: &str = "compression.max_prompt_tokens";

#[derive(Clone, Copy)]
pub(super) enum Action {
    Read,
    Save(u64),
}

pub(super) struct Settings {
    editor: Entity<Editor>,
    value: Option<u64>,
    pending: bool,
    error: Option<String>,
}

impl Settings {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        Self {
            editor: cx.new(|cx| Editor::new(cx, "", true)),
            value: None,
            pending: false,
            error: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.value = None;
        self.pending = false;
        self.error = None;
    }
}

impl Workspace {
    pub(super) fn request_prompt_cap(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.prompt_cap.pending {
            return;
        }
        self.prompt_cap.error = None;
        let operation = Operation::PromptCap(action);
        self.prompt_cap.pending = match action {
            Action::Read => self.call(operation, ReadPromptCap { key: KEY }, cx),
            Action::Save(value) => self.call(operation, SetPromptCap { key: KEY, value }, cx),
        };
        if !self.prompt_cap.pending {
            self.prompt_cap.error = Some("Could not reach the gateway".into());
        }
        cx.notify();
    }

    pub(super) fn finish_prompt_cap(
        &mut self,
        action: Action,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        self.prompt_cap.pending = false;
        let result = match action {
            Action::Read => reply.decode::<ReadPromptCap>(),
            Action::Save(_) => reply.decode::<SetPromptCap>(),
        };
        match result {
            Ok(setting) => {
                self.prompt_cap.value = Some(setting.value);
                self.prompt_cap.editor.update(cx, |editor, cx| {
                    editor.set_text(setting.value.to_string(), cx)
                });
            }
            Err(error) => self.prompt_cap.error = Some(error),
        }
        cx.notify();
    }

    pub(crate) fn prompt_cap_row(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let settings = &self.prompt_cap;
        let loaded = settings.value.is_some();
        column()
            .px(px(10.))
            .py(px(6.))
            .child(
                row()
                    .justify_between()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        column().child("Auto-compact at").child(
                            muted("Tokens · 0 disables the cap", palette)
                                .text_size(crate::theme::scaled(12.)),
                        ),
                    )
                    .child(
                        row()
                            .items_center()
                            .gap(px(8.))
                            .when(loaded, |controls| {
                                controls.child(
                                    div()
                                        .relative()
                                        .w(px(116.))
                                        .px(px(6.))
                                        .rounded(px(4.))
                                        .bg(palette.composer)
                                        .children(probe::region(
                                            &self.probe,
                                            "prompt-cap-value",
                                            None,
                                        ))
                                        .child(settings.editor.clone()),
                                )
                            })
                            .when(!settings.pending, |controls| {
                                controls.child(
                                    button(
                                        "prompt-cap-save",
                                        if loaded { "Save" } else { "Retry" },
                                        palette,
                                    )
                                    .relative()
                                    .children(probe::region(&self.probe, "prompt-cap-save", None))
                                    .on_click(cx.listener(
                                        move |app, _, _, cx| {
                                            if !loaded {
                                                app.request_prompt_cap(Action::Read, cx);
                                            } else if let Ok(value) = app
                                                .prompt_cap
                                                .editor
                                                .read(cx)
                                                .text
                                                .trim()
                                                .parse::<u64>()
                                            {
                                                app.request_prompt_cap(Action::Save(value), cx);
                                            } else {
                                                app.prompt_cap.error = Some(
                                                    "Enter a whole token count of 0 or more".into(),
                                                );
                                                cx.notify();
                                            }
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .when_some(settings.error.clone(), |column, error| {
                column.child(muted(error, palette).text_size(crate::theme::scaled(12.)))
            })
            .into_any_element()
    }
}
