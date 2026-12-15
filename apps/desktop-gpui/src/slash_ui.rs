//! `/` completion above the composer: built-in commands and skills.
//!
//! The list comes from the gateway's `complete.slash` (the RPC Electron's
//! popover uses). Sending `/skill args` resolves through `command.dispatch`,
//! exactly as Electron does, and submits the expanded skill body while the
//! bubble keeps the typed invocation. A built-in command never becomes a
//! message: `/new` and a bare `/model` run the window's own New chat and model
//! picker (one action, one home); every other command goes to `command.dispatch`
//! and its directive is followed (output shown as a quiet row, `send`/`skill`
//! submitted, `prefill` put in the draft).
use super::{Boot, Operation, Workspace};
use crate::{
    editor::Editor,
    probe,
    theme::Palette,
    ui::{column, row},
};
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

    fn is_skill(&self) -> bool {
        self.kind == "skill"
    }
}

/// Commands the window runs itself, so palette, key and `/` share one handler.
const CLIENT_COMMANDS: &[&str] = &["new", "model"];

/// `/name rest` → (name, rest) when the first token names a known built-in
/// command (and not a skill, which expands instead).
fn command_invocation<'a>(
    text: &'a str,
    commands: &std::collections::BTreeSet<String>,
    skills: &std::collections::BTreeSet<String>,
) -> Option<(&'a str, &'a str)> {
    let text = text.trim();
    let rest = text.strip_prefix('/')?;
    if rest.starts_with('/') || rest.contains('\n') {
        return None;
    }
    let (name, arg) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(name, arg)| (name, arg.trim()));
    let lower = name.to_lowercase();
    let known = commands.contains(&lower) || CLIENT_COMMANDS.contains(&lower.as_str());
    (known && !skills.contains(&lower) && !name.is_empty()).then_some((name, arg))
}

/// What `command.dispatch` asked the window to do.
#[derive(Debug, PartialEq)]
enum Directive {
    /// Show this text as the command's quiet result row.
    Show(String),
    /// Submit this text as the next prompt (the bubble keeps the typed command).
    Send(String),
    /// Put this text in the draft for the person to edit and send.
    Prefill(String),
}

fn directive(value: &Value) -> Directive {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    match value.get("type").and_then(Value::as_str).unwrap_or("exec") {
        "send" | "skill" => match text("message") {
            Some(message) => Directive::Send(message),
            None => Directive::Show(text("notice").unwrap_or_else(|| "Nothing to send.".into())),
        },
        "prefill" => match text("message") {
            Some(message) => Directive::Prefill(message),
            None => Directive::Show(text("notice").unwrap_or_default()),
        },
        "alias" => Directive::Show(
            text("notice")
                .or_else(|| text("target").map(|target| format!("Runs {target}")))
                .unwrap_or_default(),
        ),
        _ => Directive::Show(
            [text("output"), text("warning"), text("notice")]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n\n"),
        ),
    }
}

#[derive(Serialize)]
pub(super) struct DispatchSkill {
    name: String,
    arg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

impl DispatchSkill {
    /// `command.dispatch` for `/name arg` in a session (Settings → System's Restart uses it).
    pub(super) fn new(name: &str, arg: &str, session_id: Option<String>) -> Self {
        Self {
            name: name.to_owned(),
            arg: arg.to_owned(),
            session_id,
        }
    }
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
            .filter(|item| !item.name().is_empty())
            .collect();
        for item in &skills {
            let name = item.name().to_lowercase();
            if item.is_skill() {
                self.known_skills.insert(name);
            } else {
                self.known_commands.insert(name);
            }
        }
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
                    row()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(crate::theme::scaled(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.ink)
                                .truncate()
                                .child(format!("/{}", item.name())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(crate::theme::scaled(11.))
                                .text_color(palette.muted)
                                .child(if item.is_skill() { "Skill" } else { "Command" }),
                        ),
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
                    .child(if tile.slash.items.iter().all(SlashItem::is_skill) {
                        "Skills"
                    } else {
                        "Commands and skills"
                    }),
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

    /// Enter on `/command args`: run it instead of sending a message. True when the draft was a
    /// command (handled, refused or waiting), so the caller sends nothing.
    pub(super) fn run_builtin_command(
        &mut self,
        key: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.tile_ref(key) else {
            return false;
        };
        let draft = tile.draft.clone();
        let text = draft.read(cx).text.clone();
        if draft.read(cx).is_composing() || !tile.images.is_empty() {
            return false;
        }
        let Some((name, arg)) =
            command_invocation(&text, &self.known_commands, &self.known_skills)
        else {
            return false;
        };
        let (name, arg) = (name.to_lowercase(), arg.to_owned());
        let session_id = tile.session.as_ref().map(|s| s.session_id.clone());
        let running = tile.running;
        let clear = |cx: &mut Context<Self>| {
            draft.update(cx, |editor, cx| {
                editor.last_sent = editor.text.clone();
                editor.set_text(String::new(), cx);
            });
        };
        match (name.as_str(), arg.is_empty()) {
            ("new", _) => {
                clear(cx);
                self.new_chat(window, cx);
                return true;
            }
            ("model", true) => {
                clear(cx);
                self.open_model_picker(window, cx);
                return true;
            }
            _ => {}
        }
        if self.boot != Boot::Ready {
            return false;
        }
        let Some(session_id) = session_id else {
            if let Some(tile) = self.tile_mut(key) {
                tile.notice = Some(format!("/{name} needs a chat. Send a message first."));
            }
            cx.notify();
            return true;
        };
        // A running turn takes commands the way the gateway's busy contract allows; the
        // gateway answers with its own refusal otherwise, shown in place.
        let _ = running;
        let sent = self.call(
            Operation::Command {
                tile: key,
                text: text.trim().to_owned(),
            },
            DispatchSkill {
                name: name.clone(),
                arg,
                session_id: Some(session_id),
            },
            cx,
        );
        if sent {
            clear(cx);
            if let Some(tile) = self.tile_mut(key) {
                tile.notice = None;
            }
        } else if let Some(tile) = self.tile_mut(key) {
            tile.notice = Some("Reconnect to run commands.".into());
        }
        cx.notify();
        true
    }

    /// The gateway's answer to a built-in command.
    pub(super) fn command_dispatched(
        &mut self,
        key: u64,
        text: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let name = text
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        match reply.decode::<DispatchSkill>() {
            Err(reason) => {
                let line = reason.lines().next().unwrap_or(&reason).to_owned();
                if let Some(tile) = self.tile_mut(key) {
                    tile.notice = Some(format!("/{name} · {line}"));
                    // The typed command comes back so nothing is lost.
                    tile.draft.update(cx, |editor, cx| {
                        if editor.text.is_empty() {
                            editor.set_text(text.clone(), cx);
                        }
                    });
                }
            }
            Ok(value) => match directive(&value) {
                Directive::Send(message) => {
                    self.begin_optimistic_send(key, text.clone(), true, cx);
                    if !self.submit_prompt(key, text, Some(message), true, cx) {
                        self.fail_optimistic_send(key, true, cx);
                    }
                }
                Directive::Prefill(message) => {
                    if let Some(tile) = self.tile_ref(key) {
                        tile.draft.update(cx, |editor, cx| {
                            if editor.text.is_empty() {
                                editor.set_text(message, cx);
                            }
                        });
                    }
                }
                Directive::Show(output) => {
                    if let Some(tile) = self.tile_mut(key) {
                        let mut row = hermes_desktop_gpui::wire::Message::plain(
                            "tool",
                            if output.is_empty() { "Done.".into() } else { output },
                        );
                        // A local, quiet result row: named by the command, never sent anywhere.
                        row.name = Some(format!("/{name}"));
                        tile.push_message(row);
                    }
                }
            },
        }
        cx.notify();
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
    use super::{Directive, command_invocation, directive, skill_invocation, slash_query};
    use std::collections::BTreeSet;

    #[test]
    fn commands_run_and_skills_expand() {
        let commands = BTreeSet::from(["compress".to_owned(), "yolo".to_owned()]);
        let skills = BTreeSet::from(["hermes-agent".to_owned()]);
        assert_eq!(command_invocation("/compress", &commands, &skills), Some(("compress", "")));
        assert_eq!(command_invocation(" /YOLO on ", &commands, &skills), Some(("YOLO", "on")));
        // The window's own commands work before the catalog arrives.
        assert_eq!(command_invocation("/new", &BTreeSet::new(), &skills), Some(("new", "")));
        assert_eq!(command_invocation("/hermes-agent go", &commands, &skills), None);
        assert_eq!(command_invocation("/unknown", &commands, &skills), None);
        assert_eq!(command_invocation("/compress\nmore", &commands, &skills), None);
        assert_eq!(command_invocation("compress", &commands, &skills), None);
    }

    #[test]
    fn directives_follow_the_gateway() {
        use serde_json::json;
        assert_eq!(
            directive(&json!({"type": "exec", "output": "Compressed 12 turns"})),
            Directive::Show("Compressed 12 turns".into())
        );
        assert_eq!(
            directive(&json!({"type": "send", "message": "do it", "display": "/x"})),
            Directive::Send("do it".into())
        );
        assert_eq!(
            directive(&json!({"type": "prefill", "message": "draft"})),
            Directive::Prefill("draft".into())
        );
        assert_eq!(directive(&json!({"type": "send"})), Directive::Show("Nothing to send.".into()));
    }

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
