//! An agent's ask that only the person can settle, in the main agent's chat: the question, its
//! choices as buttons, and a field for an answer in his own words. One at a time, oldest first,
//! so what he types always belongs to the ask he reads. The rows come from `home.attention`.
use super::Workspace;
use super::approval_ui::{heading, note, shell};
use super::attention_ui::action;
use super::board_ui::{disabled, status_tone};
use crate::{editor::Editor, probe, theme::Palette, ui::row};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    approvals::WaitKind,
    oracle_attention::{Choice, Shown},
    project_board::Status,
    wire::thread_label,
};

/// The answer being written, and the ask it is for.
#[derive(Default)]
pub(crate) struct AskDraft {
    ask: Option<String>,
    pub editor: Option<Entity<Editor>>,
}

impl Workspace {
    pub(crate) fn ask_answer_editor(&self) -> Option<&Entity<Editor>> {
        self.home.attention.answer.editor.as_ref()
    }

    /// The ask on show and how many wait, itself included.
    fn open_ask(&self) -> Option<(Shown, usize)> {
        let mut asks: Vec<Shown> = self
            .home
            .attention
            .groups()
            .into_iter()
            .flat_map(|group| group.projects)
            .flat_map(|project| project.rows)
            .filter(|shown| shown.row.is_person_ask())
            .collect();
        asks.sort_by(|a, b| {
            a.row
                .since
                .total_cmp(&b.row.since)
                .then_with(|| a.row.key.cmp(&b.row.key))
        });
        let count = asks.len();
        asks.into_iter().next().map(|ask| (ask, count))
    }

    /// The feed changed: words written for an ask that is gone never reach the next one.
    pub(super) fn follow_ask(&mut self, cx: &mut Context<Self>) {
        let id = self.open_ask().and_then(|(ask, _)| ask.row.ask?.prompt_id);
        let draft = &mut self.home.attention.answer;
        if draft.ask == id {
            return;
        }
        draft.ask = id;
        let editor = draft
            .editor
            .get_or_insert_with(|| cx.new(|cx| Editor::new(cx, "Write your own answer", true)));
        editor.update(cx, |editor, cx| editor.set_text(String::new(), cx));
    }

    /// Sends what is written. True: the field had the keys, so nothing else takes the Enter.
    pub(super) fn send_ask_answer(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let focused = self
            .home
            .attention
            .answer
            .editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).focus.is_focused(window));
        if focused {
            self.submit_ask_answer(cx);
        }
        focused
    }

    fn submit_ask_answer(&mut self, cx: &mut Context<Self>) {
        let Some((ask, _)) = self.open_ask() else {
            return;
        };
        let draft = &self.home.attention.answer;
        let shown = ask.row.ask.as_ref().and_then(|ask| ask.prompt_id.as_ref());
        let Some(editor) = draft
            .editor
            .as_ref()
            .filter(|_| draft.ask.as_ref() == shown)
        else {
            return;
        };
        let editor = editor.read(cx);
        let text = editor.text.trim().to_owned();
        if ask.pending || editor.is_composing() || text.is_empty() {
            return;
        }
        let choice = Choice {
            id: text.clone(),
            label: text,
        };
        self.attention_answer(ask.row.key, choice, cx);
    }

    pub(super) fn ask_card(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (shown, count) = self.open_ask()?;
        let editor = self.home.attention.answer.editor.clone()?;
        let ask = shown.row.ask.as_ref()?;
        let key = shown.row.key.clone();
        let busy = shown.pending;
        let mut from = thread_label(shown.row.agent_name.as_deref(), &shown.row.title).to_string();
        if count > 1 {
            from.push_str(&format!(" · 1 of {count}"));
        }
        let choices: Vec<AnyElement> = ask
            .choices
            .iter()
            .enumerate()
            .map(|(index, choice)| {
                let button = action(
                    SharedString::from(format!("ask-choice:{key}:{index}")),
                    choice.label.clone(),
                    false,
                    palette,
                )
                .children(probe::region(
                    &self.probe,
                    format!("ask-choice/{}", choice.id),
                    None,
                ));
                if busy {
                    return disabled(button).tab_stop(false).into_any_element();
                }
                let (key, choice) = (key.clone(), choice.clone());
                button
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.attention_answer(key.clone(), choice.clone(), cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let send = action("ask-send", "Send", true, palette).children(probe::region(
            &self.probe,
            "ask-send",
            None,
        ));
        Some(
            shell(palette)
                .children(probe::region(&self.probe, "ask-card", None))
                .child(heading(
                    WaitKind::Clarify,
                    shown.row.line.clone(),
                    status_tone(Status::NeedsYou, palette),
                    palette,
                ))
                .child(note(from, palette))
                .child(row().gap(px(8.)).flex_wrap().children(choices))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(7.))
                                .border_1()
                                .border_color(palette.line)
                                .children(probe::region(&self.probe, "ask-answer", None))
                                .child(editor),
                        )
                        .child(if busy {
                            disabled(send).tab_stop(false)
                        } else {
                            send.on_click(cx.listener(|app, _, _, cx| app.submit_ask_answer(cx)))
                        }),
                )
                .children(
                    shown
                        .refused
                        .clone()
                        .map(|why| note(why, palette).text_color(palette.error)),
                )
                .into_any_element(),
        )
    }
}
