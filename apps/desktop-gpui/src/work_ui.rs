//! What the person asked for, drawn (`work`): one line for each ask and one dot for each piece of work, the
//! same in the sidebar and in the main agent's list. A line with several threads opens to show them.
use crate::{
    activity_ui::activity_color,
    icons, probe,
    shell_widgets::{reduced_motion, tooltip},
    theme::{Palette, scaled},
    ui::{
        SESSION_ROW_PILLS, SESSION_ROW_TWO_LINE_HEIGHT, button, column, muted, row, row_title,
        sidebar_ui::RowAction,
    },
    workspace::{
        Overlay, Workspace,
        attention_ui::{action, group_tone},
        live_progress_ui::progress_time,
        pantheon_state::RowView,
        shell_state,
    },
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    oracle_attention::{GroupKey, Shown},
    wire::{ActivityState, ProjectRef, SessionRow},
    work::{Delivered, WorkItem, kind_label},
};
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

const DOT: f32 = 7.;

/// A chat of the sidebar: its row, what it shows, and the group it is filed in.
pub(crate) type Chat<'a> = (&'a SessionRow, RowView, GroupKey);

/// An ask with a line of its own in the sidebar.
pub(crate) struct AskLine {
    pub shown: Shown,
    pub item: std::sync::Arc<WorkItem>,
    pub project: Option<ProjectRef>,
}

impl AskLine {
    pub(crate) fn serves(&self, session: &str) -> bool {
        self.item
            .parts
            .iter()
            .any(|part| part.row.session_id.as_deref() == Some(session))
    }
}

/// One line of the sidebar's list.
pub(crate) enum Line<'a> {
    Chat(Chat<'a>),
    Ask(AskLine),
}

impl Line<'_> {
    pub(crate) fn id(&self) -> String {
        match self {
            Self::Chat((session, ..)) => shell_state::session_id(session),
            Self::Ask(ask) => format!("ask:{}", ask.item.id),
        }
    }

    pub(crate) fn status(&self) -> GroupKey {
        match self {
            Self::Chat((.., status)) => *status,
            Self::Ask(ask) => ask.shown.group,
        }
    }

    pub(crate) fn title(&self) -> &str {
        match self {
            Self::Chat((_, view, _)) => &view.title,
            Self::Ask(ask) => &ask.item.title,
        }
    }

    pub(crate) fn project(&self) -> Option<&str> {
        match self {
            Self::Chat((_, view, _)) => view.project.as_ref(),
            Self::Ask(ask) => ask.project.as_ref(),
        }
        .map(|project| project.id.as_str())
    }

    pub(crate) fn project_ref(&self) -> Option<ProjectRef> {
        match self {
            Self::Chat((_, view, _)) => view.project.clone(),
            Self::Ask(ask) => ask.project.clone(),
        }
    }

    pub(crate) fn pinned(&self) -> bool {
        matches!(self, Self::Chat((_, view, _)) if view.pinned)
    }

    pub(crate) fn unread(&self) -> bool {
        matches!(self, Self::Chat((_, view, _)) if view.unread)
    }
}

/// One dot: orange needs the person, breathing is working, solid is finished, faint was seen.
fn dot(id: String, state: GroupKey, palette: Palette) -> AnyElement {
    let dot = div()
        .flex_none()
        .size(px(DOT))
        .rounded_full()
        .bg(group_tone(state, palette));
    if state != GroupKey::Running || reduced_motion() {
        return dot.into_any_element();
    }
    dot.with_animation(
        SharedString::from(format!("work-dot:{id}")),
        Animation::new(Duration::from_millis(1600))
            .repeat()
            .with_easing(pulsating_between(0.5, 1.)),
        |dot, delta| dot.opacity(delta),
    )
    .into_any_element()
}

/// An ask's dots, in the order its threads began.
pub(crate) fn strand(item: &WorkItem, place: &str, palette: Palette) -> Div {
    let (dots, more) = item.dots();
    row()
        .flex_none()
        .gap(px(3.))
        .children(
            dots.into_iter()
                .enumerate()
                .map(|(index, state)| dot(format!("{place}:{}:{index}", item.id), state, palette)),
        )
        .when(more > 0, |strand| {
            strand.child(muted(format!("+{more}"), palette).text_size(scaled(11.)))
        })
}

/// "New", "Better" or "Fix" on a result.
pub(crate) fn kind_chip(label: &'static str, palette: Palette) -> Div {
    let tone = group_tone(GroupKey::Review, palette);
    row()
        .flex_none()
        .h(px(18.))
        .px(px(7.))
        .rounded(px(5.))
        .bg(tone.opacity(0.14))
        .text_size(scaled(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(tone)
        .child(label)
}

impl Workspace {
    /// The asks the sidebar gives a line of their own: several threads, or a chat it does not list.
    pub(crate) fn own_lines(&self, listed: impl Fn(&str) -> bool) -> Vec<AskLine> {
        let asks = self.home.attention.asks().unwrap_or_default();
        asks.into_iter()
            .filter_map(|shown| {
                let item = shown.row.work.clone()?;
                let session = item.session_id.as_deref();
                if session.is_some_and(|sid| self.home_session(sid)) {
                    return None;
                }
                let unlisted = shown.group != GroupKey::Done && !session.is_some_and(&listed);
                let project = (item.project_id.as_deref())
                    .and_then(|id| self.pantheon.project(id))
                    .map(|project| project.reference());
                (item.many() || unlisted).then_some(AskLine {
                    shown,
                    item,
                    project,
                })
            })
            .collect()
    }

    /// Each chat the feed knows, filed where its ask stands.
    pub(crate) fn placed_chats(&self) -> HashMap<String, Shown> {
        self.home.attention.placed()
    }

    /// The whole list in one sentence, over the sidebar's chats.
    pub(crate) fn work_headline(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let headline = self.home.attention.feed.as_ref()?.headline.clone()?;
        Some(
            button("work-headline", headline, palette)
                .relative()
                .flex_none()
                .w_full()
                .h(px(28.))
                .px(px(6.))
                .mb(px(4.))
                .rounded(px(7.))
                .text_size(scaled(12.5))
                .text_color(palette.muted)
                .children(probe::region(&self.probe, "work-headline", None))
                .tooltip(tooltip(
                    "History: what you asked for, and what came of it",
                    palette,
                ))
                .on_click(cx.listener(|app, _, window, cx| {
                    app.show(Overlay::Page(crate::pages::Page::Results), window, cx)
                }))
                .into_any_element(),
        )
    }

    /// An ask in the sidebar: whose it is, what it is, how it stands, and its dots.
    pub(crate) fn ask_line(
        &self,
        ask: &AskLine,
        by_project: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &ask.item;
        let (id, many) = (item.id.clone(), item.many());
        let open = many && self.home.attention.open.contains(&id);
        let pills = ask.project.as_ref().filter(|_| !by_project).map(|project| {
            crate::ui::pantheon_ui::owner_pills(Some(project), None, palette).mb(px(3.))
        });
        let height = SESSION_ROW_TWO_LINE_HEIGHT
            + if pills.is_some() {
                SESSION_ROW_PILLS
            } else {
                0.
            };
        let (target, title) = (item.session_id.clone(), item.title.clone());
        button(SharedString::from(format!("ask:{id}")), "", palette)
            .relative()
            .h(px(height))
            .w_full()
            .flex_none()
            .gap(px(8.))
            .rounded(px(8.))
            .children(probe::region(&self.probe, format!("ask:{id}"), None))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(px(12.))
                    .right(px(10.))
                    .h(px(1.))
                    .bg(palette.ink.opacity(0.065)),
            )
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .justify_center()
                    .gap(px(1.))
                    .children(pills)
                    .child(row_title(hermes_desktop_gpui::wire::thread_label(
                        ask.shown.row.agent_name.as_deref(),
                        &item.title,
                    )))
                    .child(
                        div()
                            .w_full()
                            .h(px(16.))
                            .min_w_0()
                            .line_clamp(1)
                            .text_ellipsis()
                            .line_height(px(16.))
                            .text_size(scaled(12.))
                            .text_color(palette.muted)
                            .child(ask.shown.row.quiet_line().to_owned()),
                    ),
            )
            .child(strand(item, "side", palette))
            .when(many, |line| {
                line.child(icons::icon(
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    palette.muted,
                    14.,
                ))
            })
            .on_click(cx.listener(move |app, _, window, cx| {
                if many {
                    app.toggle_ask(&id, cx);
                } else if let Some(session) = target.clone() {
                    app.open_stored(session, title.clone(), window, cx);
                }
            }))
            .into_any_element()
    }

    /// The threads under an open ask. One the list has not paged in yet still opens its chat.
    pub(crate) fn ask_threads(
        &self,
        ask: &AskLine,
        threads: &[Chat],
        open: &BTreeSet<String>,
        placed: &HashMap<String, Shown>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !ask.item.many() || !self.home.attention.open.contains(&ask.item.id) {
            return Vec::new();
        }
        let mut rows = Vec::new();
        for part in &ask.item.parts {
            let Some(session) = part.row.session_id.as_deref() else {
                continue;
            };
            let listed = threads.iter().find(|(row, ..)| {
                shell_state::session_id(row) == session || row.session_id == session
            });
            let thread = match listed {
                Some((row, view, of)) => {
                    let chat = (*row, view.clone(), *of);
                    self.listed_chat_row(chat, placed.get(session), open, true, palette, cx)
                }
                None => self.thread_line(part, "side", palette, cx),
            };
            let thread = div().w_full().flex_none().pl(px(14.)).child(thread);
            rows.push(self.moving_row(session, thread.into_any_element()));
        }
        rows
    }

    /// One thread of an ask: its dot, its agent and name, and what it says.
    pub(crate) fn thread_line(
        &self,
        part: &hermes_desktop_gpui::work::Part,
        place: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let data = &part.row;
        let (key, title) = (data.key.clone(), data.title.clone());
        let name = hermes_desktop_gpui::wire::thread_label(data.agent_name.as_deref(), &data.title);
        let (session, home) = (data.session_id.clone(), place == "panel");
        let id = format!("thread:{place}:{key}");
        let now = crate::status_stack_ui::epoch_seconds();
        let progress = self.live_progress(data).filter(|_| home);
        let body = progress.map(|progress| {
            (self.progress_body(&format!("{place}:{key}"), progress, now, palette))
                .pl(px(25.))
                .pr(px(10.))
                .pb(px(6.))
        });
        let line = if progress.is_some() {
            self.attention_line(data)
        } else {
            data.quiet_line().to_owned()
        };
        let thread = button(SharedString::from(id.clone()), "", palette)
            .relative()
            .w_full()
            .h(px(30.))
            .flex_none()
            .gap(px(8.))
            .rounded(px(7.))
            .children(probe::region(&self.probe, id, None))
            .child(dot(format!("{place}:{key}"), part.key(), palette))
            .child(
                div()
                    .flex_none()
                    .text_size(scaled(12.5))
                    .child(crate::workspace::page_ui::brief(&name, 32)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_clamp(1)
                    .text_ellipsis()
                    .text_size(scaled(12.))
                    .text_color(palette.muted)
                    .child(line),
            )
            .children(progress.and_then(|progress| progress_time(progress, now, palette)))
            .on_click(cx.listener(move |app, _, window, cx| {
                cx.stop_propagation();
                if home {
                    app.attention_open(key.clone(), window, cx);
                } else if let Some(session) = session.clone() {
                    app.open_stored(session, title.clone(), window, cx);
                }
            }));
        match body {
            Some(body) => column().child(thread).child(body).into_any_element(),
            None => thread.into_any_element(),
        }
    }

    /// What the main agent's list says under an ask: the person's words, how to use what came of it, and its
    /// threads while it is open.
    pub(crate) fn ask_details(
        &self,
        item: &WorkItem,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let review = item.key() == GroupKey::Review;
        let open = self.home.attention.open.contains(&item.id);
        let asked = item.asked.as_ref().filter(|_| review || open);
        let how = Some(&item.how).filter(|how| (review || open) && !how.is_empty());
        if asked.is_none() && how.is_none() && !open {
            return None;
        }
        let said = |label: &'static str, text: &str| {
            row()
                .items_start()
                .gap(px(8.))
                .text_size(scaled(12.5))
                .line_height(scaled(18.))
                .child(muted(label, palette).flex_none().w(px(76.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!open, |text| text.line_clamp(3).text_ellipsis())
                        .text_color(palette.ink.opacity(0.82))
                        .child(text.to_owned()),
                )
        };
        Some(
            column()
                .pt(px(4.))
                .gap(px(4.))
                .children(asked.map(|asked| said("You asked", asked)))
                .children(how.map(|how| said("How to use", how)))
                .when(open, |details| {
                    details.children(
                        (item.parts.iter())
                            .filter(|part| part.row.session_id.is_some())
                            .map(|part| self.thread_line(part, "panel", palette, cx)),
                    )
                }),
        )
    }

    /// The results an ask left to open, as buttons.
    pub(crate) fn delivered_buttons(
        &self,
        item: &WorkItem,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        (item.delivered.iter().enumerate())
            .map(|(index, made)| {
                let id = format!("delivered:{}:{index}", item.id);
                let label: String = if made.label.is_empty() {
                    "Open".into()
                } else {
                    made.label.clone()
                };
                let made = made.clone();
                action(SharedString::from(id.clone()), label, false, palette)
                    .max_w(px(220.))
                    .children(probe::region(&self.probe, id, None))
                    .tooltip(tooltip(made.target.clone(), palette))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.open_delivered(&made, cx)
                    }))
                    .into_any_element()
            })
            .collect()
    }

    pub(crate) fn open_delivered(&mut self, made: &Delivered, cx: &mut Context<Self>) {
        match &made.session_id {
            Some(session) if made.kind != "pr" => {
                self.open_stored_file(made.target.clone(), made.label.clone(), session.clone(), cx)
            }
            _ if made.target.starts_with("https://") => cx.open_url(&made.target),
            _ => {}
        }
        self.home.attention.reviewed = Some(made.target.clone());
    }

    /// The result's kind over its line, in the main agent's list.
    pub(crate) fn result_kind(&self, item: &WorkItem, palette: Palette) -> Option<Div> {
        (item.kind.as_deref().and_then(kind_label)).map(|label| kind_chip(label, palette))
    }

    /// One chat of the sidebar with what it is doing at its end.
    pub(crate) fn listed_chat_row(
        &self,
        chat: Chat,
        shown: Option<&Shown>,
        open: &BTreeSet<String>,
        by_project: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (session, mut view, of) = chat;
        if by_project {
            // The line above it already names the project.
            view.project = None;
        }
        let kind = shown
            .filter(|shown| shown.group == of)
            .map_or("", |shown| shown.row.line_kind.as_str());
        let sid = session
            .resolved_id
            .clone()
            .unwrap_or_else(|| session.session_id.clone());
        // The dot says what the line under it says.
        let state = match (of, kind, self.row_activity(session)) {
            (GroupKey::Running, "stalled", _) => ActivityState::Stalled,
            (GroupKey::Running, "status", ActivityState::Working) => {
                ActivityState::WaitingOnBackground
            }
            (_, _, state) => state,
        };
        let waiting = self
            .waiting
            .get(&sid)
            .and_then(|kind| crate::workspace::approval_ui::wait_label(*kind, palette));
        let waits = waiting.is_some();
        // An ask with one thread is this row: its one dot says how the ask stands.
        let ask = (shown.filter(|shown| shown.group == of && of != GroupKey::Done))
            .and_then(|shown| shown.row.work.as_deref());
        let serves = ask.is_none()
            && of != GroupKey::Done
            && shown.is_some_and(|shown| shown.group == of)
            && (self.home.attention.feed.as_ref()).is_some_and(|feed| feed.headline.is_some());
        let status = row()
            .gap(px(8.))
            .children(self.native_session_tag(&sid))
            // Waiting on the person says for what; the dot is for work in motion.
            .children(waiting.map(|label| {
                label.relative().children(probe::region(
                    &self.probe,
                    format!("session-waiting/{sid}"),
                    None,
                ))
            }))
            .when_some(ask, |status, ask| {
                status.child(strand(ask, "side", palette))
            })
            // A thread of a larger ask has the same dot it has on the ask's own line.
            .when(ask.is_none() && serves, |status| {
                status.child(dot(format!("side:{sid}"), of, palette))
            })
            // Idle is the norm; only a chat doing something gets a dot.
            .when(
                state != ActivityState::Idle && !waits && ask.is_none() && !serves,
                |status| {
                    status.child(
                        div()
                            .flex_none()
                            .size(px(7.))
                            .rounded_full()
                            .bg(activity_color(state, palette)),
                    )
                },
            )
            // Finished and not read yet: the rows a Done heading counts as new.
            .when(
                of == GroupKey::Done
                    && state == ActivityState::Idle
                    && view.unread
                    && self.pantheon_supported(),
                |status| {
                    status.child(
                        div()
                            .relative()
                            .flex_none()
                            .size(px(7.))
                            .rounded_full()
                            .bg(palette.brand_ink)
                            .children(probe::region(&self.probe, format!("unread:{sid}"), None)),
                    )
                },
            )
            // Open in this window: a mark on the row, which stays in its group.
            .when(
                open.contains(&sid) || open.contains(&session.session_id),
                |status| {
                    status.child(
                        div()
                            .relative()
                            .flex_none()
                            .children(probe::region(&self.probe, format!("open-here:{sid}"), None))
                            .child(crate::theme::icon("split", palette.muted, 14.)),
                    )
                },
            )
            .into_any_element();
        let control = self.native_session_control(&sid, palette, cx);
        self.session_row(
            sid,
            view,
            Some(status),
            control,
            RowAction::Archive,
            palette,
            cx,
        )
    }
}
