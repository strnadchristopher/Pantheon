//! `@session:` references in transcript text, shown by their session's title.
//! The workspace owns the lookups: it drains `wanted` and records what each
//! token resolves to; the text element only reads the answers.
use super::{Operation, Workspace};
use crate::theme::Palette;
use gpui::{
    AnyElement, App, BorrowAppContext as _, Context, Global, PathBuilder, Window, canvas, div,
    point, prelude::*, px,
};
use hermes_desktop_gpui::{
    delivery::retry_delay,
    gateway::Reply,
    markdown::{MdBlock, Style, about},
    session_ref::{self, Lookup, Shown},
    wire::{Method, SessionPage},
};
use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
};

pub(crate) use session_ref::UNAVAILABLE;

/// The stored listing asked for one id. It also matches every chat that mentions the id, newest
/// first, so the chat itself may be pages down. An archived or hidden chat still opens from its link.
#[derive(serde::Serialize)]
struct FindSession {
    scope: &'static str,
    archived: &'static str,
    include_hidden: bool,
    limit: u32,
    query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
}

impl Method for FindSession {
    const NAME: &'static str = "session.list";
    type Reply = SessionPage;
}

/// A lookup until the gateway settles it: every token form awaiting it, and the failures so far.
#[derive(Default)]
struct Asking {
    tokens: Vec<String>,
    failures: u8,
}

#[derive(Default)]
pub(crate) struct SessionLinks {
    shown: HashMap<String, Shown>,
    wanted: BTreeSet<String>,
    /// Lookups not settled yet, by session id.
    asking: HashMap<String, Asking>,
}
impl Global for SessionLinks {}

impl SessionLinks {
    pub(crate) fn take_wanted(cx: &mut App) -> BTreeSet<String> {
        if cx
            .try_global::<Self>()
            .is_none_or(|links| links.wanted.is_empty())
        {
            return BTreeSet::new();
        }
        cx.update_global(|links: &mut Self, _| std::mem::take(&mut links.wanted))
    }

    pub(crate) fn record(answers: Vec<(String, Shown)>, cx: &mut App) {
        if !answers.is_empty() {
            cx.update_global(|links: &mut Self, _| links.shown.extend(answers));
        }
    }

    /// What another form of a reference to `id` (bare or profile-qualified) already resolved to.
    fn answered(id: &str, cx: &App) -> Option<Shown> {
        cx.try_global::<Self>()?
            .shown
            .iter()
            .find_map(|(token, shown)| match shown {
                Shown::Open(_) if session_ref::parts(token).is_some_and(|(_, at)| at == id) => {
                    Some(shown.clone())
                }
                Shown::Unavailable(text)
                    if text == UNAVAILABLE
                        && session_ref::parts(token).is_some_and(|(_, at)| at == id) =>
                {
                    Some(shown.clone())
                }
                _ => None,
            })
    }

    /// Adds `token` to the lookup already asking for `id`; false when none is.
    fn join(id: &str, token: &str, cx: &mut App) -> bool {
        if !cx
            .try_global::<Self>()
            .is_some_and(|links| links.asking.contains_key(id))
        {
            return false;
        }
        cx.update_global(|links: &mut Self, _| {
            if let Some(asking) = links.asking.get_mut(id) {
                asking.tokens.push(token.to_owned());
            }
        });
        true
    }

    /// What a chip for `token` is called. An unseen reference is asked for, and its chip is
    /// renamed by `resolve_session_links` when the answer lands.
    pub(crate) fn chip_name(token: &str, cx: &mut App) -> String {
        if let Some(id) = token.strip_prefix(hermes_desktop_gpui::card_ref::PREFIX) {
            return format!("Card {id}");
        }
        if let Some(name) = Self::shown_name(token, cx) {
            return name;
        }
        cx.default_global::<Self>().wanted.insert(token.to_owned());
        session_ref::PENDING_LABEL.to_owned()
    }

    fn shown_name(token: &str, cx: &App) -> Option<String> {
        match cx.try_global::<Self>()?.shown.get(token)? {
            Shown::Open(title) => {
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                Some(if title.is_empty() {
                    "Untitled chat".into()
                } else {
                    title
                })
            }
            Shown::Unavailable(label) => Some(label.clone()),
            Shown::Pending => None,
        }
    }

    /// The title a resolved reference to `id` showed, for opening its tile.
    pub(crate) fn title(id: &str, cx: &App) -> Option<String> {
        cx.try_global::<Self>()?
            .shown
            .iter()
            .find_map(|(token, shown)| match shown {
                Shown::Open(title) if session_ref::parts(token).is_some_and(|(_, at)| at == id) => {
                    Some(title.clone())
                }
                _ => None,
            })
    }
}

type Line = (
    String,
    Vec<(Range<usize>, Style)>,
    Vec<(Range<usize>, String)>,
);

/// `text` with its references swapped for titles, or `None` when it has none.
/// Tokens never seen before are queued for the workspace to resolve.
pub(crate) fn present(
    text: &str,
    spans: &[(Range<usize>, Style)],
    links: &[(Range<usize>, String)],
    cx: &mut App,
) -> Option<Line> {
    if !links
        .iter()
        .any(|(_, url)| url.starts_with(session_ref::PREFIX))
    {
        return None;
    }
    let state = cx.default_global::<SessionLinks>();
    let mut missing = Vec::new();
    let line = session_ref::present(
        text,
        spans,
        links,
        |token| match state.shown.get(token) {
            Some(shown) => shown.clone(),
            None => {
                if !state.wanted.contains(token) {
                    missing.push(token.to_owned());
                }
                Shown::Pending
            }
        },
        // Openable references are links like any other; the rest stay quiet text.
        |style, open| {
            if open {
                Style {
                    link: true,
                    ..style
                }
            } else {
                Style {
                    italic: true,
                    link: false,
                    ..style
                }
            }
        },
    );
    if !missing.is_empty() {
        cx.update_global(|links: &mut SessionLinks, _| links.wanted.extend(missing));
    }
    Some(line)
}

/// `text` as one plain line, its references read as titles: for rows that are one click target.
pub(crate) fn plain(text: String, cx: &mut App) -> String {
    let links: Vec<_> = session_ref::find(&text)
        .into_iter()
        .map(|at| (at.clone(), text[at].to_owned()))
        .collect();
    present(&text, &[], &links, cx).map_or(text, |(line, ..)| line)
}

/// Height of the chat line; it fits the gap above every message.
const LINE: f32 = 18.;
/// Where the title starts, past the connector.
const TITLE_INSET: f32 = 20.;

/// The chat a message is about, as one quiet line that a small curve ties to the message.
/// It hangs in the gap above, so neither its arrival nor its title moves the transcript.
/// The message's own link asks for the title; this only reads the answer.
pub(crate) fn chat_line(
    blocks: &[MdBlock],
    own: Option<&str>,
    ix: usize,
    palette: Palette,
    probe: Option<&crate::probe::Probe>,
    cx: &App,
) -> Option<AnyElement> {
    let token = about(blocks, own)?;
    let id = session_ref::parts(token)?.1.to_owned();
    let shown = cx
        .try_global::<SessionLinks>()
        .and_then(|links| links.shown.get(token))
        .cloned()
        .unwrap_or(Shown::Pending);
    let (label, opens) = match shown {
        Shown::Open(title) => (title.split_whitespace().collect::<Vec<_>>().join(" "), true),
        Shown::Pending => (session_ref::PENDING_LABEL.to_owned(), false),
        Shown::Unavailable(label) => (label, false),
    };
    let record = probe.cloned().map(|probe| {
        let (name, text) = (
            format!("chat-line/{id}"),
            serde_json::json!({"text": label}),
        );
        canvas(
            |_, _, _| (),
            move |bounds, _, _, _| probe.record(name, bounds, None, Some(text)),
        )
        .absolute()
        .inset_0()
    });
    let color = palette.muted.opacity(0.6);
    let connector = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            // Up from the message, one round corner, then right to the title.
            let at = |x: f32, y: f32| point(bounds.left() + px(x), bounds.top() + px(y));
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(at(3., LINE - 1.));
            path.curve_to(at(11., LINE / 2.), at(3., LINE / 2.));
            path.line_to(at(14., LINE / 2.));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0();
    let title = div()
        .id(("chat-line", ix))
        .relative()
        .min_w_0()
        .truncate()
        .text_size(crate::theme::scaled(12.5))
        .line_height(px(LINE))
        .text_color(palette.muted)
        .children(record)
        .child(label)
        .when(opens, |title| {
            title
                .cursor_pointer()
                .hover(move |s| s.text_color(palette.ink))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    open(id.clone(), window, cx);
                })
        });
    Some(
        div()
            .absolute()
            .top(px(-LINE))
            .left_0()
            .right_0()
            .h(px(LINE))
            .flex()
            .pl(px(TITLE_INSET))
            .child(connector)
            .child(title)
            .into_any_element(),
    )
}

/// Opens a clicked reference through the workspace's stored-chat path.
pub(crate) fn open(id: String, window: &mut Window, cx: &mut App) {
    if let Some(Some(app)) = window.root::<Workspace>() {
        app.update(cx, |app, cx| app.open_session_link(id, window, cx));
    }
}

impl Workspace {
    fn name_pending_chips(&mut self, cx: &mut Context<Self>) {
        for image in self.tabs.iter_mut().flat_map(|tile| &mut tile.images) {
            if image.name == session_ref::PENDING_LABEL
                && let Some(name) = image
                    .reference
                    .as_deref()
                    .and_then(|token| SessionLinks::shown_name(token, cx))
            {
                image.name = name;
                cx.notify();
            }
        }
    }

    /// Answers newly seen references: other profiles and chats the window
    /// already lists resolve at once; the rest ask the stored listing by id.
    pub(super) fn resolve_session_links(&mut self, cx: &mut Context<Self>) {
        self.name_pending_chips(cx);
        let wanted = SessionLinks::take_wanted(cx);
        let mut answers = Vec::new();
        for token in wanted {
            let Some((profile, id)) = session_ref::parts(&token) else {
                answers.push((token, Shown::Unavailable(UNAVAILABLE.into())));
                continue;
            };
            let shown = if let Some(profile) = profile.filter(|profile| {
                self.profile_name
                    .as_deref()
                    .is_some_and(|mine| mine != *profile)
            }) {
                Shown::Unavailable(format!("Session in {profile}"))
            } else if let Some(title) = self.known_session_title(id) {
                Shown::Open(title.to_owned())
            } else if let Some(shown) = SessionLinks::answered(id, cx) {
                shown
            } else if SessionLinks::join(id, &token, cx) {
                // `@session:x` and `@session:me/x` share one lookup.
                Shown::Pending
            } else if self.find_session(id, None, cx) {
                cx.update_global(|links: &mut SessionLinks, _| {
                    links.asking.insert(
                        id.to_owned(),
                        Asking {
                            tokens: vec![token.clone()],
                            failures: 0,
                        },
                    );
                });
                Shown::Pending
            } else {
                // Not connected: the next paint of the reference asks again.
                continue;
            };
            answers.push((token, shown));
        }
        if !answers.is_empty() {
            SessionLinks::record(answers, cx);
            cx.notify();
        }
    }

    fn find_session(&mut self, id: &str, cursor: Option<String>, cx: &mut Context<Self>) -> bool {
        self.call(
            Operation::SessionLink(id.to_owned()),
            FindSession {
                scope: "stored",
                archived: "include",
                include_hidden: true,
                limit: 100,
                query: id.to_owned(),
                cursor,
            },
            cx,
        )
    }

    /// Only the whole listing without the chat makes a reference unavailable. An error or a
    /// timeout says nothing about the chat: the reference stays pending and is asked for again.
    pub(super) fn finish_session_link(&mut self, id: String, reply: Reply, cx: &mut Context<Self>) {
        match session_ref::looked_up(&id, reply.decode::<FindSession>()) {
            Lookup::Settled(shown) => {
                let asked = cx
                    .default_global::<SessionLinks>()
                    .asking
                    .remove(&id)
                    .unwrap_or_default();
                SessionLinks::record(
                    asked
                        .tokens
                        .into_iter()
                        .map(|token| (token, shown.clone()))
                        .collect(),
                    cx,
                );
                cx.notify();
            }
            Lookup::More(cursor) => {
                if !self.find_session(&id, Some(cursor), cx) {
                    self.retry_session_link(id, cx);
                }
            }
            Lookup::Failed => self.retry_session_link(id, cx),
        }
    }

    fn retry_session_link(&mut self, id: String, cx: &mut Context<Self>) {
        let links = cx.default_global::<SessionLinks>();
        let Some(asking) = links.asking.get_mut(&id) else {
            return;
        };
        let wait = retry_delay(asking.failures, 0);
        asking.failures = asking.failures.saturating_add(1);
        let generation = self.connection;
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(wait).await;
            let _ = app.update(cx, |app, cx| {
                // A new connection asks again by itself.
                if app.connection == generation && !app.find_session(&id, None, cx) {
                    app.retry_session_link(id, cx);
                }
            });
        })
        .detach();
    }

    /// The old connection's lookups will never answer: ask again on this one.
    pub(super) fn session_links_connected(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = cx
            .default_global::<SessionLinks>()
            .asking
            .keys()
            .cloned()
            .collect();
        for id in ids {
            if !self.find_session(&id, None, cx) {
                self.retry_session_link(id, cx);
            }
        }
    }

    /// A clicked reference opens like a sidebar row.
    pub(crate) fn open_session_link(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The main agent's chat lives in its home, not in a tile.
        if self.home_session(&id) {
            return self.open_home(window, cx);
        }
        let title = self
            .known_session_title(&id)
            .map(str::to_owned)
            .or_else(|| SessionLinks::title(&id, cx))
            .unwrap_or_else(|| session_ref::PENDING_LABEL.into());
        self.open_stored(id, title, window, cx);
    }
}
