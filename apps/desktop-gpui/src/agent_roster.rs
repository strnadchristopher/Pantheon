//! Who is working on what: every named agent with a thread to open. Chat text reads it to turn
//! names into links, and the card under a hovered name shows it.
use super::{Workspace, board_ui::status_tone};
use crate::{agent_avatar_ui, theme::Palette};
use gpui::{App, Context, FontWeight, Global, Render, SharedString, Window, div, prelude::*, px};
use hermes_desktop_gpui::{
    agent_mentions as mentions, markdown::Style, oracle_attention::GroupKey, project_board::Status,
    session_ref::AGENT, ui_settings::agent_avatars,
};
use std::{collections::HashMap, ops::Range, time::Duration};

/// How long the pointer rests on a name before its card shows.
pub(crate) const REST: Duration = Duration::from_millis(280);

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Agent {
    pub name: String,
    pub session: String,
    pub title: String,
    pub project: Option<String>,
    /// `None`: nothing is running and no board tracks it.
    pub status: Option<Status>,
    pub activity: String,
}

impl Agent {
    pub(crate) fn status_label(&self) -> &'static str {
        match self.status {
            Some(Status::NeedsYou) => "Needs you",
            Some(Status::Running) => "Working",
            Some(Status::Triage) => "Starting",
            Some(Status::Todo) => "To do",
            Some(Status::PrOpen) => "PR open",
            Some(Status::Done) => "Done",
            Some(Status::Unknown) | None => "Idle",
        }
    }

    /// A name can own an old thread and a new one: the one still being worked on wins.
    fn active(&self) -> bool {
        !matches!(self.status, None | Some(Status::Done | Status::Unknown))
    }
}

#[derive(Default)]
pub(crate) struct Roster {
    /// By the first word of the name.
    agents: HashMap<String, Agent>,
    palette: Option<Palette>,
}
impl Global for Roster {}

fn first_word(name: &str) -> &str {
    name.split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or(name)
}

fn offer(agents: &mut HashMap<String, Agent>, agent: Agent) {
    let key = first_word(&agent.name);
    if key.is_empty() || agent.session.is_empty() {
        return;
    }
    if agents
        .get(key)
        .is_none_or(|known| agent.active() && !known.active())
    {
        agents.insert(key.to_owned(), agent);
    }
}

pub(crate) fn palette(cx: &App) -> Option<Palette> {
    cx.try_global::<Roster>()?.palette
}

/// Every agent with a thread, by name.
pub(crate) fn names(cx: &App) -> Vec<String> {
    let mut names: Vec<_> = cx
        .try_global::<Roster>()
        .into_iter()
        .flat_map(|roster| roster.agents.values().map(|agent| agent.name.clone()))
        .collect();
    names.sort_unstable();
    names
}

/// The agent whose thread is `session`.
pub(crate) fn agent(session: &str, cx: &App) -> Option<Agent> {
    cx.try_global::<Roster>()?
        .agents
        .values()
        .find(|agent| agent.session == session)
        .cloned()
}

type Line = (
    String,
    Vec<(Range<usize>, Style)>,
    Vec<(Range<usize>, String)>,
);

/// `text` with every agent named before `end` made a link to its thread, or `None` when it names
/// none. A chat never links to itself (`own`), and an agent without a thread stays plain text.
pub(crate) fn present(
    text: &str,
    spans: &[(Range<usize>, Style)],
    links: &[(Range<usize>, String)],
    end: usize,
    own: Option<&str>,
    cx: &App,
) -> Option<Line> {
    let agents = &cx.try_global::<Roster>()?.agents;
    if agents.is_empty() {
        return None;
    }
    let skip: Vec<_> = spans
        .iter()
        .filter(|(_, style)| style.code)
        .map(|(range, _)| range.clone())
        .chain(links.iter().map(|(range, _)| range.clone()))
        .collect();
    let named = |word: &str| {
        agents
            .get(word)
            .filter(|agent| own != Some(agent.session.as_str()))
    };
    let names = mentions::find(text, end, &skip, |word| {
        named(word).map(|agent| agent.name.as_str())
    });
    if names.is_empty() {
        return None;
    }
    // The mark holds the avatar's place, so without avatars there is none.
    let mark = if agent_avatars() { mentions::MARK } else { "" };
    let moved = |range: &Range<usize>| {
        mentions::shifted(range.start, &names, mark)..mentions::shifted(range.end, &names, mark)
    };
    let spans = spans
        .iter()
        .map(|(range, style)| (moved(range), *style))
        .collect();
    let links = links
        .iter()
        .map(|(range, url)| (moved(range), url.clone()))
        .chain(names.iter().filter_map(|range| {
            let agent = named(first_word(&text[range.clone()]))?;
            Some((moved(range), format!("{AGENT}{}", agent.session)))
        }))
        .collect();
    Some((mentions::marked(text, &names, mark), spans, links))
}

/// The card under a hovered name: who, on which thread, and what they are doing now.
pub(crate) struct AgentCard {
    pub agent: Agent,
    pub palette: Palette,
}

impl Render for AgentCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (agent, palette) = (&self.agent, self.palette);
        let tone = agent
            .status
            .map_or(palette.muted, |status| status_tone(status, palette));
        let line = |size: f32, height: f32| {
            div()
                .w_full()
                .line_clamp(2)
                .text_ellipsis()
                .text_size(crate::theme::scaled(size))
                .line_height(crate::theme::scaled(height))
        };
        div()
            .mt(px(4.))
            .w(px(280.))
            .p(px(12.))
            .flex()
            .items_start()
            .gap(px(11.))
            .rounded(px(10.))
            // Opaque, so it reads over glass.
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .shadow_md()
            .font_family("Geist")
            .children(agent_avatar_ui::avatar(&agent.name, 32.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(crate::theme::scaled(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(agent_avatar_ui::agent_ink(&agent.name, palette))
                                    .child(agent.name.clone()),
                            )
                            .child(div().flex_none().size(px(6.)).rounded_full().bg(tone))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(palette.muted)
                                    .child(agent.status_label()),
                            ),
                    )
                    .child(
                        line(13.5, 18.)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.ink)
                            .child(SharedString::from(agent.title.clone())),
                    )
                    .when(!agent.activity.is_empty(), |card| {
                        card.child(
                            line(12., 16.)
                                .text_color(palette.muted)
                                .child(SharedString::from(agent.activity.clone())),
                        )
                    })
                    .when_some(agent.project.clone(), |card, project| {
                        card.child(
                            div()
                                .truncate()
                                .text_size(crate::theme::scaled(11.5))
                                .text_color(palette.muted.opacity(0.75))
                                .child(project),
                        )
                    }),
            )
    }
}

impl Workspace {
    /// Brings the roster up to what this window knows, before any chat text is laid out.
    pub(crate) fn sync_roster(&self, palette: Palette, cx: &mut Context<Self>) {
        let mut agents = HashMap::new();
        let project = |id: Option<&str>| {
            id.and_then(|id| self.pantheon.project(id))
                .map(|project| project.name.clone())
        };
        let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        for group in self
            .home
            .attention
            .feed
            .iter()
            .flat_map(|feed| &feed.groups)
        {
            let status = GroupKey::ALL
                .into_iter()
                .find(|key| key.id() == group.key)
                .map(|key| match key {
                    GroupKey::NeedsYou => Status::NeedsYou,
                    GroupKey::Running => Status::Running,
                    GroupKey::Review | GroupKey::Done => Status::Done,
                });
            for row in group.projects.iter().flat_map(|project| &project.rows) {
                if let (Some(name), Some(session)) = (&row.agent_name, &row.session_id) {
                    offer(
                        &mut agents,
                        Agent {
                            name: name.trim().to_owned(),
                            session: session.clone(),
                            title: one_line(&row.title),
                            project: project(row.project_id.as_deref()),
                            status,
                            activity: one_line(&self.attention_line(row)),
                        },
                    );
                }
            }
        }
        for card in self.boards.boards.values().flat_map(|board| board.cards()) {
            if let (Some(name), Some(session)) = (&card.agent_name, &card.session_id) {
                offer(
                    &mut agents,
                    Agent {
                        name: name.trim().to_owned(),
                        session: session.clone(),
                        title: one_line(&card.title),
                        project: project(Some(&card.project_id)),
                        status: Some(card.status),
                        activity: one_line(
                            card.activity
                                .as_deref()
                                .or(card.detail.as_deref())
                                .unwrap_or_default(),
                        ),
                    },
                );
            }
        }
        for row in self.rows.iter().chain(&self.history.rows) {
            if let Some(name) = &row.agent_name {
                offer(
                    &mut agents,
                    Agent {
                        name: name.trim().to_owned(),
                        session: row.session_id.clone(),
                        title: one_line(&row.display_title()),
                        project: row.project.as_ref().map(|project| project.name.clone()),
                        status: row.running.then_some(Status::Running),
                        activity: one_line(row.latest.as_deref().unwrap_or_default()),
                    },
                );
            }
        }
        // The main agent answers to its own name, whatever a thread's agent is called.
        if self.home_enabled()
            && let Some(session) = self.home.saved.session.clone()
        {
            let name = self.home_name().trim().to_owned();
            let row = self.rows.iter().find(|row| row.session_id == session);
            agents.insert(
                first_word(&name).to_owned(),
                Agent {
                    name,
                    session,
                    title: "Main chat".into(),
                    project: None,
                    status: row
                        .is_some_and(|row| row.running)
                        .then_some(Status::Running),
                    activity: row
                        .and_then(|row| row.latest.as_deref())
                        .map(one_line)
                        .unwrap_or_default(),
                },
            );
        }
        let roster = cx.default_global::<Roster>();
        roster.palette = Some(palette);
        if roster.agents != agents {
            roster.agents = agents;
        }
    }
}
