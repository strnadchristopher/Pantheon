//! `/` skill completion above the composer, and skill expansion on send.
//!
//! The list comes from the gateway's `complete.slash` (the RPC Electron's
//! popover uses), narrowed to skills: built-in commands have no GPUI handler
//! yet. Sending `/skill args` resolves through `command.dispatch`, exactly as
//! Electron does, and submits the expanded skill body while the bubble keeps
//! the typed invocation.
use super::{Boot, Operation, Workspace};
use crate::{editor::Editor, probe, theme::Palette, ui::column};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{gateway::Reply, wire::Method};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Serialize)]
struct CompleteSlash {
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

impl Method for CompleteSlash {
    const NAME: &'static str = "complete.slash";
    type Reply = SlashPage;
}

#[derive(Deserialize)]
struct SlashPage {
    #[serde(default)]
    items: Vec<SlashItem>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct SlashItem {
    text: String,
    #[serde(default)]
    meta: String,
    #[serde(default)]
    kind: String,
}

impl SlashItem {
    fn name(&self) -> &str {
        self.text.trim().trim_start_matches('/')
    }

    fn description(&self) -> &str {
        self.meta.trim_start_matches('⚡').trim()
    }
}

#[derive(Serialize)]
struct DispatchSkill {
    name: String,
    arg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

impl Method for DispatchSkill {
    const NAME: &'static str = "command.dispatch";
    type Reply = Value;
}

/// Per-tile completion state.
pub(crate) struct Slash {
    /// The `/token` the shown items answer (or the one in flight).
    query: Option<String>,
    items: Vec<SlashItem>,
    selected: usize,
    /// Escape hides the list until the token changes.
    dismissed: Option<String>,
    scroll: ScrollHandle,
}

impl Default for Slash {
    fn default() -> Self {
        Self {
            query: None,
            items: Vec::new(),
            selected: 0,
            dismissed: None,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Slash {
    pub(super) fn open(&self) -> bool {
        !self.items.is_empty() && self.query.is_some() && self.dismissed != self.query
    }

    pub(crate) fn names(&self) -> Vec<&str> {
        if self.open() {
            self.items.iter().map(SlashItem::name).collect()
        } else {
            Vec::new()
        }
    }
}

/// The completion token: a lone `/word` with the caret still on it.
fn slash_query(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    (!rest.starts_with('/') && !rest.contains(char::is_whitespace)).then_some(text)
}

/// `/name rest` → (name, rest) when the first token names a known skill.
fn skill_invocation<'a>(
    text: &'a str,
    known: &std::collections::BTreeSet<String>,
) -> Option<(&'a str, &'a str)> {
    let text = text.trim();
    let rest = text.strip_prefix('/')?;
    let (name, arg) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(name, arg)| (name, arg.trim()));
    known.contains(&name.to_lowercase()).then_some((name, arg))
}

impl Workspace {
    /// Called from the draft observer on every editor change.
    pub(super) fn slash_changed(&mut self, draft: &Entity<Editor>, cx: &mut Context<Self>) {
        let query = slash_query(&draft.read(cx).text).map(str::to_owned);
        let ready = self.boot == Boot::Ready;
        let Some(tile) = self.tabs.iter_mut().find(|tile| &tile.draft == draft) else {
            return;
        };
        if tile.slash.query == query {
            return;
        }
        let was_open = tile.slash.open();
        tile.slash.query = query.clone();
        let key = tile.key;
        let session_id = tile
            .session
            .as_ref()
            .map(|snapshot| snapshot.session_id.clone());
        match query {
            Some(text) if ready => {
                self.call(
                    Operation::Slash(key, text.clone()),
                    CompleteSlash { text, session_id },
                    cx,
                );
            }
            _ => {
                tile.slash.items.clear();
                tile.slash.dismissed = None;
                if was_open {
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn slash_completed(
        &mut self,
        key: u64,
        query: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Ok(page) = reply.decode::<CompleteSlash>() else {
            return;
        };
        let skills: Vec<SlashItem> = page
            .items
            .into_iter()
            .filter(|item| item.kind == "skill" && !item.name().is_empty())
            .collect();
        self.known_skills
            .extend(skills.iter().map(|item| item.name().to_lowercase()));
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.slash.query.as_deref() != Some(query.as_str()) {
            return;
        }
        tile.slash.items = skills;
        tile.slash.selected = 0;
        tile.slash.scroll.scroll_to_item(0);
        cx.notify();
    }

    /// Arrow keys move the highlight while the list is open.
    fn slash_step(&mut self, key: u64, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_mut(key).filter(|tile| tile.slash.open()) else {
            return false;
        };
        let count = tile.slash.items.len();
        tile.slash.selected = if down {
            (tile.slash.selected + 1) % count
        } else {
            (tile.slash.selected + count - 1) % count
        };
        tile.slash.scroll.scroll_to_item(tile.slash.selected);
        cx.notify();
        true
    }

    /// Put `/name ` in the composer; the space ends the token and closes the list.
    fn slash_accept(
        &mut self,
        key: u64,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.tile_mut(key).filter(|tile| tile.slash.open()) else {
            return false;
        };
        let Some(item) = tile
            .slash
            .items
            .get(index.unwrap_or(tile.slash.selected))
            .cloned()
        else {
            return false;
        };
        tile.slash.items.clear();
        let draft = tile.draft.clone();
        draft.update(cx, |editor, cx| {
            editor.set_text(format!("/{} ", item.name()), cx);
            editor.focus.focus(window);
        });
        cx.notify();
        true
    }

    fn slash_dismiss(&mut self, key: u64, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_mut(key).filter(|tile| tile.slash.open()) else {
            return false;
        };
        tile.slash.dismissed = tile.slash.query.clone();
        cx.notify();
        true
    }

    /// Wraps the draft editor so the open list owns Up, Down, Tab, Enter and Escape.
    pub(crate) fn slash_keys(&self, key: u64, editor: AnyElement, cx: &mut Context<Self>) -> Div {
        div()
            .w_full()
            .capture_action(cx.listener(move |app, _: &crate::editor::Up, _, cx| {
                if app.slash_step(key, false, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |app, _: &crate::editor::Down, _, cx| {
                if app.slash_step(key, true, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(
                cx.listener(move |app, _: &crate::editor::Indent, window, cx| {
                    if app.slash_accept(key, None, window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(move |app, _: &crate::ui::Send, window, cx| {
                if app.slash_accept(key, None, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |app, _: &crate::ui::Cancel, _, cx| {
                if app.slash_dismiss(key, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(editor)
    }

    /// The skill list, anchored above the composer card.
    pub(crate) fn slash_popover(
        &self,
        tile: &super::Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !tile.slash.open() {
            return None;
        }
        let key = tile.key;
        let selected = tile.slash.selected;
        let rows = tile.slash.items.iter().enumerate().map(|(index, item)| {
            let chosen = index == selected;
            column()
                .id(("slash-item", index))
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .gap(px(2.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(chosen, |row| row.bg(palette.selected))
                .when(!chosen, |row| row.hover(|row| row.bg(palette.hover)))
                .child(
                    div()
                        .text_size(crate::theme::scaled(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.ink)
                        .truncate()
                        .child(format!("/{}", item.name())),
                )
                .when(!item.description().is_empty(), |row| {
                    row.child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .truncate()
                            .child(item.description().to_owned()),
                    )
                })
                .on_mouse_move(cx.listener(move |app, _: &MouseMoveEvent, _, cx| {
                    if let Some(tile) = app.tile_mut(key)
                        && tile.slash.selected != index
                    {
                        tile.slash.selected = index;
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, _, window, cx| {
                        app.slash_accept(key, Some(index), window, cx);
                        cx.stop_propagation();
                    }),
                )
        });
        let panel = column()
            .id(("slash-popover", key))
            .occlude()
            .w_full()
            .p(px(4.))
            .rounded(px(10.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .child(
                div()
                    .px(px(10.))
                    .pt(px(4.))
                    .pb(px(2.))
                    .text_size(crate::theme::scaled(11.))
                    .text_color(palette.muted)
                    .child("Skills"),
            )
            .child(
                column()
                    .id(("slash-list", key))
                    .w_full()
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .track_scroll(&tile.slash.scroll)
                    .children(rows),
            )
            .on_mouse_down_out(cx.listener(move |app, _, _, cx| {
                app.slash_dismiss(key, cx);
            }));
        let panel = if crate::shell_widgets::reduced_motion() {
            panel.into_any_element()
        } else {
            panel
                .with_animation(
                    ("slash-popover-in", key),
                    Animation::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
                    |panel, t| panel.mb(px(4. * (1. - t))),
                )
                .into_any_element()
        };
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(1.))
                .pb(px(6.))
                .when(tile.key == self.active, |anchor| {
                    anchor.children(probe::region(&self.probe, "composer-slash-popover", None))
                })
                .child(panel)
                .into_any_element(),
        )
    }

    /// `/skill args` on send: expand through `command.dispatch`, then submit the
    /// body. Returns `None` when the text isn't a known skill invocation.
    pub(super) fn dispatch_skill(
        &mut self,
        key: u64,
        text: &str,
        typed: bool,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let (name, arg) = skill_invocation(text, &self.known_skills)?;
        let session_id = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)?
            .session
            .as_ref()
            .map(|snapshot| snapshot.session_id.clone());
        let sent = self.call(
            Operation::SkillDispatch {
                tile: key,
                text: text.to_owned(),
                typed,
            },
            DispatchSkill {
                name: name.to_owned(),
                arg: arg.to_owned(),
                session_id,
            },
            cx,
        );
        if let Some(tile) = self.tile_mut(key) {
            if let Some(send) = &mut tile.optimistic {
                send.phase = hermes_desktop_gpui::optimistic_send::Phase::Sending;
            }
            tile.draft.update(cx, |editor, cx| {
                if editor.text == text && !editor.is_composing() {
                    editor.last_sent = editor.text.clone();
                    editor.set_text(String::new(), cx);
                }
            });
            tile.notice = None;
        }
        if !sent {
            self.fail_optimistic_send(key, true, cx);
        }
        Some(sent)
    }

    pub(super) fn skill_dispatched(
        &mut self,
        key: u64,
        text: String,
        typed: bool,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let message = reply.decode::<DispatchSkill>().and_then(|value| {
            let kind = value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if matches!(kind, "skill" | "send") && !message.is_empty() {
                Ok(message.to_owned())
            } else {
                Err("Skill could not be loaded".to_owned())
            }
        });
        match message {
            Ok(message) => {
                if !self.submit_prompt(key, text, Some(message), typed, cx) {
                    self.fail_optimistic_send(key, true, cx);
                }
            }
            Err(reason) => {
                if let Some(tile) = self.tile_mut(key) {
                    tile.notice = Some(format!("{reason} · try again"));
                }
                self.fail_optimistic_send(key, false, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{skill_invocation, slash_query};
    use std::collections::BTreeSet;

    #[test]
    fn query_is_a_lone_slash_token() {
        assert_eq!(slash_query("/"), Some("/"));
        assert_eq!(slash_query("/herm"), Some("/herm"));
        assert_eq!(slash_query("/hermes-agent "), None);
        assert_eq!(slash_query("hi /herm"), None);
        assert_eq!(slash_query("//path"), None);
        assert_eq!(slash_query("/a\nb"), None);
    }

    #[test]
    fn invocation_needs_a_known_skill() {
        let known = BTreeSet::from(["hermes-agent".to_owned()]);
        assert_eq!(
            skill_invocation("/hermes-agent fix the config", &known),
            Some(("hermes-agent", "fix the config"))
        );
        assert_eq!(
            skill_invocation("/Hermes-Agent", &known),
            Some(("Hermes-Agent", ""))
        );
        assert_eq!(skill_invocation("/new chat", &known), None);
        assert_eq!(skill_invocation("hermes-agent", &known), None);
    }
}
