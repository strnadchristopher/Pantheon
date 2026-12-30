//! An agent's ask that only the person can settle, in the main agent's chat: the question, its
//! choices as buttons, and a field for an answer in his own words. One at a time, oldest first,
//! so what he types always belongs to the ask he reads. The rows come from `home.attention`.
use super::Workspace;
use super::approval_ui::{heading, note, receipt_line, shell};
use super::attention_ui::action;
use super::board_ui::status_tone;
use crate::{editor::Editor, probe, theme::Palette, ui::row};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    approvals::WaitKind,
    oracle_attention::{Choice, Shown},
    project_board::Status,
    project_manager::clip,
    wire::thread_label,
};
use std::collections::HashMap;

/// The answer being written, and the ask it is for.
#[derive(Default)]
pub(crate) struct AskDraft {
    ask: Option<String>,
    pub editor: Option<Entity<Editor>>,
    /// Words written for asks not on show, by ask: one whose answer failed gets them back.
    kept: HashMap<String, String>,
}

impl Workspace {
    pub(crate) fn ask_answer_editor(&self) -> Option<&Entity<Editor>> {
        self.home.attention.answer.editor.as_ref()
    }

    fn asks(&self) -> impl Iterator<Item = Shown> {
        self.home
            .attention
            .groups()
            .into_iter()
            .flat_map(|group| group.projects)
            .flat_map(|project| project.rows)
            .filter(|shown| shown.row.is_person_ask())
    }

    /// The ask on show and how many wait, itself included. One just answered is not waiting,
    /// whatever the gateway has said yet; one being written to keeps its place.
    fn open_ask(&self, cx: &App) -> Option<(Shown, usize)> {
        let draft = &self.home.attention.answer;
        let writing = draft.ask.as_ref().filter(|_| {
            draft
                .editor
                .as_ref()
                .is_some_and(|editor| !editor.read(cx).text.trim().is_empty())
        });
        let elsewhere = |shown: &Shown| {
            writing.is_some()
                && shown
                    .row
                    .ask
                    .as_ref()
                    .and_then(|ask| ask.prompt_id.as_ref())
                    != writing
        };
        let mut asks: Vec<Shown> = self.asks().filter(|shown| !shown.pending).collect();
        asks.sort_by(|a, b| {
            elsewhere(a)
                .cmp(&elsewhere(b))
                .then_with(|| a.row.since.total_cmp(&b.row.since))
                .then_with(|| a.row.key.cmp(&b.row.key))
        });
        let count = asks.len();
        asks.into_iter().next().map(|ask| (ask, count))
    }

    /// The ask on show may have changed: words written for one never reach another.
    pub(super) fn follow_ask(&mut self, cx: &mut Context<Self>) {
        let id = self
            .open_ask(cx)
            .and_then(|(ask, _)| ask.row.ask?.prompt_id);
        let waiting: Vec<String> = self
            .asks()
            .filter_map(|shown| shown.row.ask?.prompt_id)
            .collect();
        let draft = &mut self.home.attention.answer;
        draft.kept.retain(|ask, _| waiting.contains(ask));
        if draft.ask == id {
            return;
        }
        let editor = draft
            .editor
            .get_or_insert_with(|| cx.new(|cx| Editor::new(cx, "Write your own answer", true)));
        let left = editor.read(cx).text.clone();
        if let Some(ask) = draft
            .ask
            .take()
            .filter(|ask| !left.trim().is_empty() && waiting.contains(ask))
        {
            draft.kept.insert(ask, left);
        }
        let words = id
            .as_ref()
            .and_then(|ask| draft.kept.remove(ask))
            .unwrap_or_default();
        draft.ask = id;
        editor.update(cx, |editor, cx| editor.set_text(words, cx));
    }

    /// The card goes at once; with no other ask behind it the keys return to the composer.
    fn answer_ask(
        &mut self,
        key: String,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.attention_answer(key, choice, cx);
        if self.open_ask(cx).is_none() && !self.board_open() {
            self.focus_draft(window, cx);
        }
        cx.notify();
    }

    /// Sends what is written. True: the field had the keys, so nothing else takes the Enter.
    pub(super) fn send_ask_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let focused = self
            .home
            .attention
            .answer
            .editor
            .as_ref()
            .is_some_and(|editor| editor.read(cx).focus.is_focused(window));
        if focused {
            self.submit_ask_answer(window, cx);
        }
        focused
    }

    fn submit_ask_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((ask, _)) = self.open_ask(cx) else {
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
        if editor.is_composing() || text.is_empty() {
            return;
        }
        let choice = Choice {
            id: text.clone(),
            label: text,
        };
        self.answer_ask(ask.row.key, choice, window, cx);
    }

    pub(super) fn ask_card(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some((shown, count)) = self.open_ask(cx) else {
            return self.answered_ask(palette);
        };
        let editor = self.home.attention.answer.editor.clone()?;
        let ask = shown.row.ask.as_ref()?;
        let key = shown.row.key.clone();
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
                let (key, choice) = (key.clone(), choice.clone());
                button
                    .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                        // A double click's second half lands on the ask that took this one's place.
                        if event.click_count() < 2 {
                            app.answer_ask(key.clone(), choice.clone(), window, cx)
                        }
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
                        .child(send.on_click(
                            cx.listener(|app, _, window, cx| app.submit_ask_answer(window, cx)),
                        )),
                )
                .children(
                    shown
                        .refused
                        .clone()
                        .map(|why| note(why, palette).text_color(palette.error)),
                )
                .children(shown.retry.clone().map(|choice| {
                    let (key, choice_label) = (shown.row.key.clone(), choice.label.clone());
                    let again = action("ask-retry", "Try again", false, palette)
                        .children(probe::region(&self.probe, "ask-retry", None))
                        .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                            if event.click_count() < 2 {
                                app.answer_ask(key.clone(), choice.clone(), window, cx)
                            }
                        }));
                    let kept = format!("Not sent: “{}”", clip(&choice_label, 80));
                    row()
                        .gap(px(8.))
                        .child(note(kept, palette).flex_1().min_w_0())
                        .child(again)
                }))
                .into_any_element(),
        )
    }

    /// The answer just given, in the card's place while it is on its way.
    fn answered_ask(&self, palette: Palette) -> Option<AnyElement> {
        let sent = self.asks().find(|shown| shown.pending)?;
        let given = self.home.attention.overlay.given.get(&sent.row.key)?;
        Some(
            receipt_line(
                "circle-check",
                palette.online,
                "Answered",
                given.choice.label.clone(),
                palette,
            )
            .children(probe::region(&self.probe, "ask-answered", None))
            .into_any_element(),
        )
    }
}
