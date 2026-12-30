//! A chat's open approvals and questions, drawn above its composer, and what became of the last
//! approval: a receipt for a moment, or a notice that stays when nobody answered in time. Also the
//! small label every Needs You list puts on a row (`wait_label`).
use super::attention_ui::action;
use super::board_ui::{disabled, status_tone};
use super::{Operation, Tile, Workspace};
use crate::{
    icons, probe,
    scrollbar::{Scrollbar, Scrolls},
    theme::{Palette, scaled},
    ui::{column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    approvals::{
        self as model, Answers, HURRY, Missed, Outcome, RECEIPT_FOR, Receipt, Subject, WaitKind,
    },
    gateway::Reply,
    project_board::Status,
    project_manager::clip,
    wire::{PendingPrompt, PromptKind, SettleMissed},
};
use std::time::{Duration, Instant};

/// Prompts shown at once; the rest wait their turn.
const SHOWN: usize = 3;
const CODE: &str = "JetBrains Mono";

/// What a chat shows around its open prompts (which stay in `Tile::prompts`).
#[derive(Default)]
pub(crate) struct PromptState {
    pub(super) answers: Answers,
    receipt: Option<Receipt>,
    missed: Option<Missed>,
    /// `ask_again` or `dismiss`, while the gateway settles the missed approval.
    settling: Option<&'static str>,
    error: Option<&'static str>,
    ticking: bool,
}

impl PromptState {
    /// The snapshot's word on a missed approval replaces this window's.
    pub(super) fn install(&mut self, missed: Option<Missed>) {
        if self.missed.as_ref().map(|held| &held.prompt_id)
            != missed.as_ref().map(|held| &held.prompt_id)
        {
            self.settling = None;
            self.error = None;
        }
        self.missed = missed;
    }

    /// The person wrote in the chat: whatever was missed is behind them.
    pub(super) fn moved_on(&mut self) {
        self.install(None);
    }

    /// The connection is gone, and with it every answer on its way.
    pub(super) fn disconnected(&mut self) {
        if self.answers.waiting() {
            self.receipt = None;
        }
        self.answers.disconnected();
        self.settling = None;
    }

    fn live(&self, prompts: &[PendingPrompt]) -> bool {
        let now = Instant::now();
        self.receipt.is_some()
            || prompts.iter().any(|prompt| {
                counts_down(prompt).is_some() || self.answers.hides(&prompt.prompt_id, now)
            })
    }
}

fn counts_down(prompt: &PendingPrompt) -> Option<u64> {
    (prompt.kind == PromptKind::Approval)
        .then(|| model::remaining(prompt, Instant::now()))
        .flatten()
}

impl Tile {
    /// The prompts still waiting for the person: one just answered is not among them.
    pub(super) fn open_prompts(&self) -> impl Iterator<Item = &PendingPrompt> {
        let now = Instant::now();
        self.prompts
            .iter()
            .filter(move |prompt| !self.approvals.answers.hides(&prompt.prompt_id, now))
    }

    /// The person answered: the prompt gives way to its receipt before the gateway has a word.
    pub(super) fn prompt_answering(&mut self, prompt_id: &str, value: &str) {
        let now = Instant::now();
        let Some(prompt) = self.prompts.iter().find(|p| p.prompt_id == prompt_id) else {
            return;
        };
        let (outcome, line) = match prompt.kind {
            PromptKind::Approval => (Outcome::of_choice(value), Subject::of(prompt).line()),
            PromptKind::Clarify if value.is_empty() => (
                Outcome::Skipped,
                prompt.question.clone().unwrap_or_default(),
            ),
            PromptKind::Clarify => (Outcome::Answered, value.to_owned()),
        };
        if self.approvals.answers.begin(prompt_id, value, now) {
            self.approvals.receipt = Some(Receipt {
                prompt_id: prompt_id.to_owned(),
                outcome,
                line,
                at: now,
            });
        }
    }

    pub(super) fn prompt_opened(&mut self, prompt: PendingPrompt) {
        if self
            .approvals
            .missed
            .as_ref()
            .is_some_and(|missed| missed.command == prompt.command)
        {
            self.approvals.install(None);
        }
        self.approvals.receipt = None;
        self.prompts
            .retain(|other| other.prompt_id != prompt.prompt_id);
        self.prompts.push(prompt);
    }

    /// A prompt left the table. The gateway says how an approval ended; one without a word
    /// (an older gateway, or a turn that stopped) just goes.
    pub(super) fn prompt_settled(&mut self, prompt_id: &str, outcome: Option<Outcome>) {
        let Some(index) = self
            .prompts
            .iter()
            .position(|prompt| prompt.prompt_id == prompt_id)
        else {
            return;
        };
        let prompt = self.prompts.remove(index);
        let own = self
            .approvals
            .answers
            .out(prompt_id)
            .map(Outcome::of_choice);
        self.approvals.answers.accepted(prompt_id, Instant::now());
        match outcome.filter(|_| prompt.kind == PromptKind::Approval) {
            Some(Outcome::Timeout) => {
                self.drop_receipt(prompt_id);
                self.approvals.install(Some(prompt.into()));
            }
            // Its receipt has been up since the click.
            Some(outcome) if own == Some(outcome) => {}
            Some(outcome) => {
                self.approvals.receipt = Some(Receipt {
                    prompt_id: prompt_id.to_owned(),
                    outcome,
                    line: Subject::of(&prompt).line(),
                    at: Instant::now(),
                })
            }
            None => {}
        }
    }

    fn drop_receipt(&mut self, prompt_id: &str) {
        self.approvals
            .receipt
            .take_if(|receipt| receipt.prompt_id == prompt_id);
    }

    /// The answer did not go through: the prompt is back, and typed words are back in its field.
    pub(super) fn answer_refused(&mut self, prompt_id: &str, cx: &mut App) {
        let Some(value) = self.approvals.answers.refused(prompt_id) else {
            return;
        };
        self.drop_receipt(prompt_id);
        let typed = self
            .prompts
            .iter()
            .any(|prompt| prompt.prompt_id == prompt_id && prompt.choices.is_empty());
        if typed && self.clarify.read(cx).text.is_empty() {
            self.clarify
                .update(cx, |editor, cx| editor.set_text(value, cx));
        }
    }

    /// This window's own answer came back.
    pub(super) fn prompt_answered(&mut self, prompt_id: &str, status: &str) {
        if status != "resolved" {
            self.drop_receipt(prompt_id);
            self.notice = Some("Already settled, so your answer was not used.".into());
        }
        self.prompt_settled(prompt_id, None);
    }
}

impl Workspace {
    fn answer_from(
        &mut self,
        prompt_id: String,
        choice: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer(prompt_id.clone(), choice, cx);
        // The buttons went: the keys return to the composer (a board's panel keeps them, see
        // `answer`).
        if self.tile().approvals.answers.out(&prompt_id).is_some() && !self.board_open() {
            self.focus_draft(window, cx);
        }
    }

    /// Repaint once a second while a countdown or a receipt shows in this chat.
    pub(super) fn tick_prompts(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.approvals.ticking || !tile.approvals.live(&tile.prompts) {
            return;
        }
        tile.approvals.ticking = true;
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let more = app.update(cx, |app, cx| {
                    let Some(tile) = app.tile_mut(key) else {
                        return false;
                    };
                    let state = &mut tile.approvals;
                    if state
                        .receipt
                        .as_ref()
                        .is_some_and(|receipt| receipt.at.elapsed() >= RECEIPT_FOR)
                    {
                        state.receipt = None;
                    }
                    state.ticking = state.live(&tile.prompts);
                    let more = state.ticking;
                    cx.notify();
                    more
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn settle_missed(
        &mut self,
        key: u64,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let (Some(session), Some(missed)) = (&tile.session, &tile.approvals.missed) else {
            return;
        };
        if tile.approvals.settling.is_some() {
            return;
        }
        let params = SettleMissed {
            session_id: session.session_id.clone(),
            prompt_id: missed.prompt_id.clone(),
            action,
        };
        let sent = self.call(
            Operation::SettleMissed(key, params.prompt_id.clone()),
            params,
            cx,
        );
        if let Some(tile) = self.tile_mut(key) {
            tile.approvals.settling = sent.then_some(action);
            tile.approvals.error = (!sent).then_some("Reconnect, then try again.");
        }
        if sent && !self.board_open() {
            self.focus_draft(window, cx);
        }
        cx.notify();
    }

    pub(super) fn missed_settled(&mut self, key: u64, prompt_id: String, reply: Reply) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let state = &mut tile.approvals;
        if state.missed.as_ref().map(|missed| &missed.prompt_id) != Some(&prompt_id) {
            return;
        }
        state.settling = None;
        match reply.decode::<SettleMissed>() {
            Ok(_) => state.install(None),
            Err(_) => state.error = Some("That didn’t go through. Try again."),
        }
    }

    // --- drawing -----------------------------------------------------------------------------

    /// Everything a chat asks the person for now, above its composer.
    pub(crate) fn prompt_cards(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let state = &tile.approvals;
        let mut cards: Vec<AnyElement> = Vec::new();
        if let Some(missed) = &state.missed {
            cards.push(self.missed_card(tile, missed, palette, cx));
        }
        if let Some(receipt) = state
            .receipt
            .as_ref()
            .filter(|_| tile.open_prompts().next().is_none())
        {
            cards.push(self.receipt_card(receipt, palette));
        }
        cards.extend(
            tile.open_prompts()
                .take(SHOWN)
                .map(|prompt| self.prompt_card(tile, prompt, palette, cx)),
        );
        if self.is_home(tile) {
            cards.extend(self.ask_card(palette, cx));
        }
        // Clear of the tile's edges, in line with the composer's own controls.
        cards
            .into_iter()
            .map(|card| div().w_full().px(px(12.)).child(card).into_any_element())
            .collect()
    }

    fn prompt_card(
        &self,
        tile: &Tile,
        prompt: &PendingPrompt,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let approval = prompt.kind == PromptKind::Approval;
        let warm = status_tone(Status::NeedsYou, palette);
        let subject = approval.then(|| Subject::of(prompt));
        let title = match &subject {
            Some(subject) => format!("{}?", subject.action),
            None => prompt.question.clone().unwrap_or_default(),
        };
        let kind = if approval {
            WaitKind::Approval
        } else {
            WaitKind::Clarify
        };
        let clock = counts_down(prompt).map(|left| {
            div()
                .relative()
                .flex_none()
                .text_size(scaled(12.))
                .line_height(scaled(20.))
                .text_color(if left <= HURRY {
                    palette.ink
                } else {
                    palette.muted
                })
                .when(left <= HURRY, |clock| clock.font_weight(FontWeight::MEDIUM))
                .children(probe::region(&self.probe, "composer-prompt-clock", None))
                .child(if left == 0 {
                    "Timing out…".to_owned()
                } else {
                    format!("Times out in {}", model::countdown(left))
                })
        });
        let elsewhere = if prompt.edit.is_some() {
            Some("Answer this in the editor that asked.")
        } else if prompt.multi_select == Some(true) {
            Some("Answer this in Hermes Desktop.")
        } else {
            None
        };
        shell(palette)
            .children(probe::region(&self.probe, "composer-prompt", None))
            .child(heading(kind, title, warm, palette).children(clock))
            .children(
                subject
                    .as_ref()
                    .map(|subject| body(&prompt.prompt_id, &subject.detail, palette)),
            )
            .children(
                subject
                    .and_then(|subject| subject.why)
                    .map(|why| note(why, palette)),
            )
            .child(match elsewhere {
                Some(text) => note(text, palette).into_any_element(),
                None if !approval && prompt.choices.is_empty() => {
                    self.free_answer(tile, prompt, palette, cx)
                }
                None => self.prompt_choices(tile, prompt, palette, cx),
            })
            .children(
                tile.approvals
                    .answers
                    .failed(&prompt.prompt_id)
                    .map(|value| self.retry_line(tile, prompt, value, palette, cx)),
            )
            .into_any_element()
    }

    /// An answer that did not go through, and the way to send it again.
    fn retry_line(
        &self,
        tile: &Tile,
        prompt: &PendingPrompt,
        value: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = if value.is_empty() {
            "Skip"
        } else if prompt.choices.is_empty() {
            value
        } else {
            model::choice_label(prompt.kind, value)
        };
        let again = action("prompt-retry", "Try again", false, palette).children(probe::region(
            &self.probe,
            "composer-prompt-retry",
            None,
        ));
        let (id, value) = (prompt.prompt_id.clone(), value.to_owned());
        row()
            .gap(px(8.))
            .child(
                note(format!("Not sent: “{}”", clip(label, 80)), palette)
                    .flex_1()
                    .min_w_0(),
            )
            .child(if tile.refreshing {
                disabled(again).tab_stop(false)
            } else {
                again.on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                    if event.click_count() < 2 {
                        app.answer_from(id.clone(), value.clone(), window, cx)
                    }
                }))
            })
    }

    fn prompt_choices(
        &self,
        tile: &Tile,
        prompt: &PendingPrompt,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let approval = prompt.kind == PromptKind::Approval;
        let busy = tile.refreshing;
        // Approve leads an approval; a question's choices are equals.
        let lead = prompt
            .choices
            .iter()
            .position(|choice| approval && choice != "deny");
        row()
            .pt(px(4.))
            .gap(px(8.))
            .flex_wrap()
            .children(prompt.choices.iter().enumerate().map(|(index, choice)| {
                let label = model::choice_label(prompt.kind, choice).to_owned();
                let id = prompt.prompt_id.clone();
                let control = action(
                    SharedString::from(format!("choice:{id}:{index}")),
                    label,
                    lead == Some(index),
                    palette,
                )
                .when(approval && choice == "deny", |button| {
                    button.text_color(palette.muted)
                })
                .children(probe::region(
                    &self.probe,
                    format!("composer-prompt/{choice}"),
                    None,
                ));
                if busy {
                    return disabled(control).tab_stop(false).into_any_element();
                }
                let choice = choice.clone();
                control
                    .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                        // A double click's second half lands on the prompt behind this one.
                        if event.click_count() < 2 {
                            app.answer_from(id.clone(), choice.clone(), window, cx)
                        }
                    }))
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn free_answer(
        &self,
        tile: &Tile,
        prompt: &PendingPrompt,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = tile.refreshing;
        let (id, skip) = (prompt.prompt_id.clone(), prompt.prompt_id.clone());
        let send = action("answer", "Answer", true, palette).children(probe::region(
            &self.probe,
            "composer-prompt-answer",
            None,
        ));
        let pass = action("skip-answer", "Skip", false, palette)
            .text_color(palette.muted)
            .children(probe::region(&self.probe, "composer-prompt-skip", None));
        row()
            .pt(px(4.))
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
                    .children(probe::region(&self.probe, "composer-prompt-field", None))
                    .child(tile.clarify.clone()),
            )
            .child(if busy {
                disabled(send).tab_stop(false)
            } else {
                send.on_click(cx.listener(move |app, event: &ClickEvent, _, cx| {
                    if event.click_count() < 2 {
                        app.send_clarification(id.clone(), cx)
                    }
                }))
            })
            .child(if busy {
                disabled(pass).tab_stop(false)
            } else {
                pass.on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                    if event.click_count() < 2 {
                        app.answer_from(skip.clone(), String::new(), window, cx)
                    }
                }))
            })
            .into_any_element()
    }

    /// How the last approval ended, for a moment.
    fn receipt_card(&self, receipt: &Receipt, palette: Palette) -> AnyElement {
        let approved = matches!(receipt.outcome, Outcome::Approved | Outcome::Answered);
        let (icon, tone) = if approved {
            ("circle-check", palette.online)
        } else {
            ("circle-cross", palette.muted)
        };
        receipt_line(
            icon,
            tone,
            receipt.outcome.label(),
            receipt.line.clone(),
            palette,
        )
        .children(probe::region(&self.probe, "composer-prompt-receipt", None))
        .into_any_element()
    }

    /// An approval that ran out: what it was for, and the way back to it.
    fn missed_card(
        &self,
        tile: &Tile,
        missed: &Missed,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let subject = missed.subject();
        let (key, state) = (tile.key, &tile.approvals);
        let control = |act: &'static str, label: &'static str, lead: bool| {
            let id = if lead {
                "composer-prompt/ask-again"
            } else {
                "composer-prompt/dismiss"
            };
            let label = if state.settling == Some(act) && lead {
                "Asking…"
            } else {
                label
            };
            let button = action(id, label, lead, palette)
                .when(!lead, |button| button.text_color(palette.muted))
                .children(probe::region(&self.probe, id, None));
            if state.settling.is_some() || tile.session.is_none() {
                button
                    .tab_stop(false)
                    .when(state.settling != Some(act), disabled)
            } else {
                button.on_click(
                    cx.listener(move |app, _, window, cx| app.settle_missed(key, act, window, cx)),
                )
            }
        };
        let actions = [
            control("ask_again", "Ask again", true),
            control("dismiss", "Dismiss", false),
        ];
        shell(palette)
            .children(probe::region(&self.probe, "composer-prompt-missed", None))
            .child(heading(
                WaitKind::ApprovalTimeout,
                Outcome::Timeout.label().to_owned(),
                status_tone(Status::NeedsYou, palette),
                palette,
            ))
            .child(body(&missed.prompt_id, &subject.detail, palette))
            .child(note(missed.sentence(), palette))
            .children(
                state
                    .error
                    .map(|error| note(error, palette).text_color(palette.error)),
            )
            .child(row().pt(px(4.)).gap(px(8.)).flex_wrap().children(actions))
            .into_any_element()
    }

    /// For the UI journey.
    pub(crate) fn prompts_observation(&self, tile: &Tile) -> serde_json::Value {
        let state = &tile.approvals;
        serde_json::json!({
            "open": tile.open_prompts().map(|prompt| match prompt.kind {
                PromptKind::Approval => format!("{}?", Subject::of(prompt).action),
                PromptKind::Clarify => prompt.question.clone().unwrap_or_default(),
            }).collect::<Vec<_>>(),
            "left": tile.open_prompts().next().and_then(counts_down),
            "answering": state.answers.waiting(),
            "failed": tile.prompts.iter().find_map(|prompt| state.answers.failed(&prompt.prompt_id)),
            "receipt": state.receipt.as_ref().map(|receipt| [receipt.outcome.label(), &receipt.line]),
            "missed": state.missed.as_ref().map(|missed| missed.subject().line()),
            "settling": state.settling,
            "error": state.error,
        })
    }
}

/// One quiet line in a card's place: what the person just chose.
pub(super) fn receipt_line(
    icon: &'static str,
    tone: Hsla,
    label: &'static str,
    line: String,
    palette: Palette,
) -> Div {
    shell(palette).child(
        row()
            .gap(px(8.))
            .min_w_0()
            .text_size(scaled(13.))
            .line_height(scaled(20.))
            .child(icons::icon(icon, tone, 14.))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.muted)
                    .child(line),
            ),
    )
}

pub(super) fn shell(palette: Palette) -> Div {
    column()
        .relative()
        .w_full()
        .min_w_0()
        .px(px(16.))
        .py(px(12.))
        .gap(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(palette.line)
        .bg(palette.elevated)
}

pub(super) fn heading(kind: WaitKind, title: String, tone: Hsla, palette: Palette) -> Div {
    row()
        .items_start()
        .gap(px(8.))
        .min_w_0()
        .child(icons::icon(kind.icon(), tone, 16.).mt(px(2.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(scaled(14.))
                .line_height(scaled(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.ink)
                .child(title),
        )
}

/// What the approval touches, whole: a long command scrolls rather than hiding its end.
fn body(id: &str, lines: &[String], palette: Palette) -> Scrollbar {
    div()
        .id(SharedString::from(format!("prompt-body:{id}")))
        .w_full()
        .max_h(px(132.))
        .overflow_y_scroll()
        .px(px(12.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(palette.ink.opacity(0.05))
        .font_family(CODE)
        .text_size(scaled(12.5))
        .line_height(scaled(19.))
        .text_color(palette.ink.opacity(0.88))
        .children(lines.iter().cloned().map(|line| div().child(line)))
        .scrollbar(palette)
}

pub(super) fn note(text: impl Into<SharedString>, palette: Palette) -> Div {
    div()
        .text_size(scaled(12.5))
        .line_height(scaled(19.))
        .text_color(palette.muted)
        .child(text.into())
}

/// What a Needs You row waits on: its icon and a word, before the row's own line.
pub(crate) fn wait_label(kind: WaitKind, palette: Palette) -> Option<Div> {
    let label = kind.label()?;
    Some(
        row()
            .flex_none()
            .gap(px(5.))
            .text_size(scaled(12.))
            .line_height(scaled(17.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.ink.opacity(0.82))
            .child(icons::icon(
                kind.icon(),
                status_tone(Status::NeedsYou, palette),
                12.,
            ))
            .child(label),
    )
}
