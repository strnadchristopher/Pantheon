//! `/` completion above the composer: built-in commands and skills.
//!
//! The list comes from the gateway's `complete.slash` (the RPC Electron's
//! popover uses) and follows Electron's trigger rules: a leading `/name` offers
//! commands and skills, a `/name` typed mid-message offers skills only, the
//! token under the caret is what gets replaced. An already typed name stays in
//! the list as its first row, but leaves Enter/Space alone (Enter runs it) unless
//! the highlight was moved with the arrow keys. Tab takes the highlight. Sending `/skill args` resolves through `command.dispatch`,
//! exactly as Electron does, and submits the expanded skill body while the
//! bubble keeps the typed invocation. A built-in command never becomes a
//! message: `/new` (and its alias `/reset`) starts the chat over in the same
//! tile, as the CLI's `/new` does, and a bare `/model` opens the window's model
//! picker (one action, one home); every other command goes to `command.dispatch`
//! and its directive is followed (output shown as a quiet row, `send`/`skill`
//! submitted, `prefill` put in the draft).
use super::{Boot, Operation, Tile, Workspace};
use crate::{
    editor::Editor,
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{gateway::Reply, wire::Method};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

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
const CLIENT_COMMANDS: &[&str] = &["new", "reset", "model"];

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

/// `commands.catalog`: which registry commands the desktop offers.
#[derive(Serialize)]
struct CommandsCatalog {
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

impl Method for CommandsCatalog {
    const NAME: &'static str = "commands.catalog";
    type Reply = CatalogPage;
}

#[derive(Deserialize)]
struct CatalogPage {
    #[serde(default)]
    commands: HashMap<String, CatalogCommand>,
    #[serde(default)]
    canon: HashMap<String, String>,
    #[serde(default)]
    retired: HashMap<String, Value>,
}

#[derive(Deserialize)]
struct CatalogCommand {
    #[serde(default)]
    desktop: Option<String>,
    #[serde(default)]
    desktop_subcommands: Option<Vec<String>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GateState {
    #[default]
    Idle,
    Loading,
    Loaded,
    Failed,
}

/// Electron's `isDesktopSlashSuggestion`: the popover offers a registry command only
/// when the desktop runs it (no `desktop=` disposition), hides aliases unless typed
/// exactly, and hides retired names. Skills and other extensions always show.
#[derive(Default)]
pub(crate) struct Gate {
    state: GateState,
    /// `/name` → offered on desktop.
    offered: HashMap<String, bool>,
    /// `/alias` → `/canonical`.
    canon: HashMap<String, String>,
    retired: HashSet<String>,
}

impl Gate {
    fn load(&mut self, page: CatalogPage) {
        self.offered = page
            .commands
            .into_iter()
            .map(|(name, meta)| {
                let offered = meta.desktop.is_none()
                    && !meta.desktop_subcommands.is_some_and(|subs| subs.is_empty());
                (name.to_lowercase(), offered)
            })
            .collect();
        self.canon = page
            .canon
            .into_iter()
            .map(|(name, canonical)| (name.to_lowercase(), canonical.to_lowercase()))
            .collect();
        self.retired = page
            .retired
            .into_keys()
            .map(|name| name.to_lowercase())
            .collect();
        self.state = GateState::Loaded;
    }

    /// Whether `item` belongs in the list for the typed `/query`.
    fn offers(&self, item: &SlashItem, query: &str) -> bool {
        if item.is_skill() || self.state != GateState::Loaded {
            return true;
        }
        let key = format!("/{}", item.name().to_lowercase());
        if self.retired.contains(&key) {
            return false;
        }
        let offered = self.offered.get(&key).copied();
        let alias = self
            .canon
            .get(&key)
            .is_some_and(|canonical| *canonical != key);
        if alias {
            return offered == Some(true) && query.eq_ignore_ascii_case(item.name());
        }
        offered.unwrap_or(true)
    }
}

/// The `/token` before the caret, on Electron's terms (`detectTrigger`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Trigger {
    /// Byte offset of the `/`.
    start: usize,
    /// The name typed after it (no slash).
    query: String,
    /// A `/skill` reference mid-message (skills only) rather than a leading command.
    inline: bool,
}

impl Trigger {
    fn end(&self) -> usize {
        self.start + 1 + self.query.len()
    }

    fn request(&self) -> String {
        format!("/{}", self.query)
    }
}

fn name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

/// `[\s\uFFFC]/([a-zA-Z][\w-]*)?$` (inline) first, then `^/([a-zA-Z][\w-]*)?$` (leading).
/// A leading command past its name (`/goal ship it`) has no list here: the
/// popover offers command and skill names, never argument values.
fn detect_trigger(before: &str) -> Option<Trigger> {
    let tail = before.len() - before.trim_end_matches(name_char).len();
    let slash = before.len() - tail;
    let query = &before[slash..];
    if !(query.is_empty() || query.starts_with(|ch: char| ch.is_ascii_alphabetic())) {
        return None;
    }
    if !before[..slash].ends_with('/') {
        return None;
    }
    let start = slash - 1;
    let inline = match before[..start].chars().next_back() {
        None => false,
        Some(ch) if ch.is_whitespace() || ch == '\u{FFFC}' => true,
        Some(_) => return None,
    };
    Some(Trigger {
        start,
        query: query.to_owned(),
        inline,
    })
}

/// Electron's `implicitSlashAcceptIndex`: the row Enter or Space takes. A highlight the
/// person moved to wins; otherwise an exact name, then the highlighted row if it still
/// extends what's typed, then a lone prefix match. `None` leaves the keypress alone.
fn implicit_accept(query: &str, names: &[&str], selected: usize, explicit: bool) -> Option<usize> {
    if explicit && selected < names.len() {
        return Some(selected);
    }
    let typed = query.trim().to_lowercase();
    if typed.is_empty() {
        return None;
    }
    let token = |name: &str| name.trim().to_lowercase();
    if let Some(exact) = names.iter().position(|name| token(name) == typed) {
        return Some(exact);
    }
    if names
        .get(selected)
        .is_some_and(|name| token(name).starts_with(&typed))
    {
        return Some(selected);
    }
    let mut hits = names
        .iter()
        .enumerate()
        .filter(|(_, name)| token(name).starts_with(&typed));
    match (hits.next(), hits.next()) {
        (Some((index, _)), None) => Some(index),
        _ => None,
    }
}

/// Orders the offered rows: the exact name first, its group (commands or skills)
/// ahead of the other, each group otherwise in the gateway's ranked order, without
/// duplicate names. Also reports whether the typed token names a row exactly.
fn rank(mut items: Vec<SlashItem>, query: &str) -> (Vec<SlashItem>, bool) {
    let exact = |item: &SlashItem| item.name().eq_ignore_ascii_case(query);
    let exact_group = items
        .iter()
        .find(|item| exact(item))
        .map(SlashItem::is_skill);
    let lead = exact_group.unwrap_or(false);
    items.sort_by_key(|item| (item.is_skill() != lead, !exact(item)));
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.name().to_lowercase()));
    (items, exact_group.is_some())
}

/// Per-tile completion state.
pub(crate) struct Slash {
    /// The token under the caret.
    trigger: Option<Trigger>,
    /// The `complete.slash` text `page` answers, and the one in flight.
    answered: Option<String>,
    pending: Option<String>,
    page: Vec<SlashItem>,
    /// The request `page` answers (an earlier prefix while the current one is in flight).
    shown: Option<String>,
    /// Enter pressed before the rows for this request landed: take the pick when they do.
    queued_enter: Option<String>,
    /// `page` filtered for the trigger and the desktop gate, commands before skills.
    items: Vec<SlashItem>,
    /// The typed token already names an eligible item (ranked first in `items`).
    exact_match: bool,
    selected: usize,
    /// The highlight was moved by the arrow keys, not inherited as the first row.
    explicit: bool,
    /// Escape (or a pick) hides the list until the token changes.
    dismissed: Option<Trigger>,
    /// The draft the trigger was read from, to recognize a Space typed after a token.
    text: String,
    scroll: ScrollHandle,
}

impl Default for Slash {
    fn default() -> Self {
        Self {
            trigger: None,
            answered: None,
            pending: None,
            page: Vec::new(),
            shown: None,
            queued_enter: None,
            items: Vec::new(),
            exact_match: false,
            selected: 0,
            explicit: false,
            dismissed: None,
            text: String::new(),
            scroll: ScrollHandle::new(),
        }
    }
}

impl Slash {
    pub(super) fn open(&self) -> bool {
        self.trigger.is_some()
            && self.dismissed != self.trigger
            && (self.answered.is_some() || self.pending.is_some())
    }

    fn loading(&self) -> bool {
        self.pending.is_some() && self.pending != self.answered
    }

    /// Acceptance probe: the token, the lookups and the highlight.
    pub(crate) fn probe(&self) -> Value {
        serde_json::json!({
            "trigger": self.trigger.as_ref().map(Trigger::request),
            "inline": self.trigger.as_ref().is_some_and(|trigger| trigger.inline),
            "pending": self.pending,
            "answered": self.answered,
            "shown": self.shown,
            "page": self.page.len(),
            "selected": self.selected,
            "open": self.open(),
        })
    }

    pub(crate) fn names(&self) -> Vec<&str> {
        if self.open() {
            self.items.iter().map(SlashItem::name).collect()
        } else {
            Vec::new()
        }
    }

    /// Re-derive `items` from the last page for the current trigger.
    fn rebuild(&mut self, gate: &Gate) {
        let Some(trigger) = &self.trigger else {
            self.items.clear();
            self.exact_match = false;
            return;
        };
        let query = trigger.query.as_str();
        let items: Vec<SlashItem> = self
            .page
            .iter()
            .filter(|item| !item.name().is_empty())
            .filter(|item| !trigger.inline || item.is_skill())
            .filter(|item| gate.offers(item, query))
            .cloned()
            .collect();
        (self.items, self.exact_match) = rank(items, query);
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    fn reset_highlight(&mut self) {
        self.selected = 0;
        self.explicit = false;
        self.scroll.scroll_to_item(0);
    }

    /// The list's child index of row `index`: group headers sit between rows.
    fn child_index(&self, index: usize) -> usize {
        let second_group = self
            .items
            .get(index)
            .zip(self.items.first())
            .is_some_and(|(item, first)| item.is_skill() != first.is_skill());
        index + 1 + usize::from(second_group)
    }

    fn implicit(&self) -> Option<usize> {
        if self.exact_match && !self.explicit {
            return None;
        }
        let trigger = self.trigger.as_ref()?;
        let names: Vec<&str> = self.items.iter().map(SlashItem::name).collect();
        implicit_accept(&trigger.query, &names, self.selected, self.explicit)
    }
}

/// `previous` followed by a Space typed right after `trigger`'s token.
fn typed_space_after(previous: &str, current: &str, caret: usize, trigger: &Trigger) -> bool {
    let end = trigger.end();
    caret == end + 1
        && current.len() == previous.len() + 1
        && previous.is_char_boundary(end)
        && current.get(end..end + 1) == Some(" ")
        && current.get(..end) == previous.get(..end)
        && current.get(end + 1..) == previous.get(end..)
}

/// `/name rest` → (name, rest) when the first token names a known skill.
pub(super) fn skill_invocation<'a>(
    text: &'a str,
    known: &std::collections::BTreeSet<String>,
) -> Option<(&'a str, &'a str)> {
    invocation(text).filter(|(name, _)| known.contains(&name.to_lowercase()))
}

/// `/name args`, whatever the name is.
pub(super) fn invocation(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim().strip_prefix('/')?;
    Some(
        rest.split_once(char::is_whitespace)
            .map_or((rest, ""), |(name, arg)| (name, arg.trim())),
    )
}

/// What an expanded `/skill` says to the model.
pub(super) fn skill_message(reply: Reply) -> Result<String, String> {
    let value = reply.decode::<DispatchSkill>()?;
    let field = |name| value.get(name).and_then(Value::as_str).unwrap_or_default();
    let message = field("message").trim();
    if matches!(field("type"), "skill" | "send") && !message.is_empty() {
        Ok(message.to_owned())
    } else {
        Err("Skill could not be loaded".to_owned())
    }
}

impl Workspace {
    /// Called from the draft observer on every editor change (text or caret).
    pub(super) fn slash_changed(&mut self, draft: &Entity<Editor>, cx: &mut Context<Self>) {
        let editor = draft.read(cx);
        let text = editor.text.clone();
        let caret = editor.caret().min(text.len());
        let trigger = if editor.has_selection() || editor.is_composing() {
            None
        } else {
            text.get(..caret).and_then(detect_trigger)
        };
        let ready = self.boot == Boot::Ready;
        let Some(index) = self.tabs.iter().position(|tile| &tile.draft == draft) else {
            return;
        };

        // Space right after a token takes the pick Enter would (`/hermes-ag` + Space →
        // `/hermes-agent `), as Electron's popover does.
        let previous = std::mem::replace(&mut self.tabs[index].slash.text, text.clone());
        if let Some(before) = self.tabs[index].slash.trigger.clone()
            && self.tabs[index].slash.open()
            && !before.query.is_empty()
            && typed_space_after(&previous, &text, caret, &before)
            && let Some(pick) = self.tabs[index].slash.implicit()
        {
            let name = self.tabs[index].slash.items[pick].name().to_owned();
            if name != before.query {
                // The token and the typed Space become `/name ` in one edit.
                let range = before.start..before.end() + 1;
                draft.update(cx, |editor, cx| {
                    editor.replace_range(range, &format!("/{name} "), cx);
                });
                cx.notify();
                return;
            }
        }

        let tile = &mut self.tabs[index];
        if tile.slash.trigger == trigger {
            return;
        }
        let was_open = tile.slash.open();
        let appeared = tile.slash.trigger.is_none() && trigger.is_some();
        let request = trigger.as_ref().map(Trigger::request);
        let changed_request = tile.slash.trigger.as_ref().map(Trigger::request) != request;
        tile.slash.trigger = trigger;
        if tile.slash.dismissed.is_some() && tile.slash.dismissed != tile.slash.trigger {
            tile.slash.dismissed = None;
        }
        if changed_request {
            tile.slash.reset_highlight();
            tile.slash.queued_enter = None;
        }
        let key = tile.key;
        let session_id = tile
            .session
            .as_ref()
            .map(|snapshot| snapshot.session_id.clone());
        let fetch = match &request {
            Some(text) if ready => {
                tile.slash.answered.as_ref() != Some(text)
                    && tile.slash.pending.as_ref() != Some(text)
            }
            _ => false,
        };
        if request.is_none() || !ready {
            tile.slash.answered = None;
            tile.slash.pending = None;
            tile.slash.shown = None;
            tile.slash.page.clear();
        }
        tile.slash.rebuild(&self.slash_gate);
        if fetch && let Some(text) = request {
            self.tabs[index].slash.pending = Some(text.clone());
            let sent = self.call(
                Operation::Slash(key, text.clone()),
                CompleteSlash {
                    text,
                    session_id: session_id.clone(),
                },
                cx,
            );
            if !sent && let Some(tile) = self.tile_mut(key) {
                tile.slash.pending = None;
            }
        }
        if appeared && ready && matches!(self.slash_gate.state, GateState::Idle | GateState::Failed)
        {
            self.slash_gate.state = GateState::Loading;
            if !self.call(Operation::SlashCatalog, CommandsCatalog { session_id }, cx) {
                self.slash_gate.state = GateState::Failed;
            }
        }
        let open = self.tile_ref(key).is_some_and(|tile| tile.slash.open());
        if was_open || open {
            cx.notify();
        }
    }

    pub(super) fn slash_completed(
        &mut self,
        key: u64,
        query: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let page = reply.decode::<CompleteSlash>();
        if let Ok(page) = &page {
            for item in page.items.iter().filter(|item| !item.name().is_empty()) {
                let name = item.name().to_lowercase();
                if item.is_skill() {
                    self.known_skills.insert(name);
                } else {
                    self.known_commands.insert(name);
                }
            }
        }
        let gate = &self.slash_gate;
        let Some(tile) = self.tabs.iter_mut().find(|tile| tile.key == key) else {
            return;
        };
        if tile.slash.pending.as_deref() == Some(query.as_str()) {
            tile.slash.pending = None;
        }
        let Some(current) = tile.slash.trigger.as_ref().map(Trigger::request) else {
            return;
        };
        // A failed lookup reads as no matches rather than a list stuck loading.
        let items = page.map(|page| page.items).unwrap_or_default();
        if current == query {
            tile.slash.page = items;
            tile.slash.shown = Some(query.clone());
            let queued = tile
                .slash
                .queued_enter
                .take()
                .is_some_and(|text| text == query);
            tile.slash.answered = Some(query);
            tile.slash.rebuild(gate);
            tile.slash.reset_highlight();
            if queued && let Some(pick) = tile.slash.implicit() {
                self.slash_accept(key, pick, None, cx);
            }
            cx.notify();
            return;
        } else {
            // Typing outran the gateway: an answer for an earlier prefix of the token stands
            // in until the current one lands, so Enter on a fast `/explain` still finds it.
            let newer = tile.slash.shown.as_ref().is_none_or(|shown| {
                !current.starts_with(shown.as_str()) || query.len() > shown.len()
            });
            if !current.starts_with(&query)
                || tile.slash.answered.as_ref() == Some(&current)
                || !newer
            {
                return;
            }
            tile.slash.page = items;
            tile.slash.shown = Some(query);
        }
        tile.slash.rebuild(gate);
        tile.slash.reset_highlight();
        cx.notify();
    }

    pub(super) fn slash_catalog_loaded(&mut self, reply: Reply, cx: &mut Context<Self>) {
        match reply.decode::<CommandsCatalog>() {
            Ok(page) => self.slash_gate.load(page),
            Err(_) => self.slash_gate.state = GateState::Failed,
        }
        let gate = &self.slash_gate;
        for tile in &mut self.tabs {
            tile.slash.rebuild(gate);
        }
        cx.notify();
    }

    /// Arrow keys move the highlight while the list has rows.
    fn slash_step(&mut self, key: u64, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self
            .tile_mut(key)
            .filter(|tile| tile.slash.open() && !tile.slash.items.is_empty())
        else {
            return false;
        };
        let count = tile.slash.items.len();
        tile.slash.selected = if down {
            (tile.slash.selected + 1) % count
        } else {
            (tile.slash.selected + count - 1) % count
        };
        tile.slash.explicit = true;
        let child = tile.slash.child_index(tile.slash.selected);
        tile.slash.scroll.scroll_to_item(child);
        cx.notify();
        true
    }

    /// Replace the `/token` before the caret with `/name`, then a space unless one follows.
    fn slash_accept(
        &mut self,
        key: u64,
        index: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.tile_mut(key).filter(|tile| tile.slash.open()) else {
            return false;
        };
        let (Some(trigger), Some(item)) = (
            tile.slash.trigger.clone(),
            tile.slash.items.get(index).cloned(),
        ) else {
            return false;
        };
        let name = item.name().to_owned();
        // The finished `/name` is not a query: keep the list shut while the caret rests on it.
        tile.slash.dismissed = Some(Trigger {
            start: trigger.start,
            query: name.clone(),
            inline: trigger.inline,
        });
        let draft = tile.draft.clone();
        draft.update(cx, |editor, cx| {
            let end = trigger.end().min(editor.text.len());
            let followed = editor.text[end..].starts_with(char::is_whitespace);
            let text = if followed {
                format!("/{name}")
            } else {
                format!("/{name} ")
            };
            editor.replace_range(trigger.start..end, &text, cx);
            if let Some(window) = window {
                editor.focus.focus(window);
            }
        });
        cx.notify();
        true
    }

    fn slash_dismiss(&mut self, key: u64, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_mut(key).filter(|tile| tile.slash.open()) else {
            return false;
        };
        tile.slash.dismissed = tile.slash.trigger.clone();
        cx.notify();
        true
    }

    /// Enter takes the implicit pick (or sends, when there is none to take). While the
    /// token's rows are still in flight it is queued and takes the pick when they land,
    /// rather than sending a half-typed `/name`.
    fn slash_enter(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_ref(key).filter(|tile| tile.slash.open()) else {
            return false;
        };
        match tile.slash.implicit() {
            Some(pick) => self.slash_accept(key, pick, Some(window), cx),
            None if tile.slash.loading() && !tile.slash.exact_match => {
                let pending = tile.slash.pending.clone();
                if let Some(tile) = self.tile_mut(key) {
                    tile.slash.queued_enter = pending;
                }
                true
            }
            None => false,
        }
    }

    /// Tab always takes the highlight; while rows are still loading it is swallowed so
    /// focus doesn't leave the composer mid-completion.
    fn slash_tab(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tile) = self.tile_ref(key).filter(|tile| tile.slash.open()) else {
            return false;
        };
        if tile.slash.items.is_empty() {
            return tile.slash.loading();
        }
        let selected = tile.slash.selected;
        self.slash_accept(key, selected, Some(window), cx)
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
                    if app.slash_tab(key, window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(move |app, _: &crate::ui::Send, window, cx| {
                if app.slash_enter(key, window, cx) {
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

    /// The completion list, anchored above the composer card.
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
        let label = |text: &'static str, first: bool| {
            div()
                .px(px(10.))
                .pt(px(if first { 4. } else { 8. }))
                .pb(px(2.))
                .text_size(crate::theme::scaled(11.))
                .text_color(palette.muted)
                .child(text)
        };
        let mut children: Vec<AnyElement> = Vec::new();
        let mut group: Option<bool> = None;
        for (index, item) in tile.slash.items.iter().enumerate() {
            let skill = item.is_skill();
            if group != Some(skill) {
                children.push(
                    label(if skill { "Skills" } else { "Commands" }, group.is_none())
                        .into_any_element(),
                );
                group = Some(skill);
            }
            let chosen = index == selected;
            children.push(
                row()
                    .id(("slash-item", index))
                    .w_full()
                    .px(px(10.))
                    .py(px(6.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(chosen, |row| row.bg(palette.selected))
                    .when(!chosen, |row| row.hover(|row| row.bg(palette.hover)))
                    .child(crate::icons::icon(
                        if skill { "sparkle" } else { "terminal" },
                        if skill {
                            palette.brand_ink
                        } else {
                            palette.muted
                        },
                        14.,
                    ))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.5))
                            .text_size(crate::theme::scaled(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.ink)
                            .truncate()
                            .child(format!("/{}", item.name())),
                    )
                    .when(!item.description().is_empty(), |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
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
                            app.slash_accept(key, index, Some(window), cx);
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element(),
            );
        }
        let quiet = |text: SharedString| {
            div()
                .px(px(10.))
                .py(px(6.))
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.muted)
                .child(text)
        };
        if children.is_empty() {
            let inline = tile.slash.trigger.as_ref().is_some_and(|t| t.inline);
            children.push(if tile.slash.loading() {
                quiet("Looking up…".into()).into_any_element()
            } else if inline {
                quiet("No matching skills.".into()).into_any_element()
            } else {
                quiet("No matches. Try /help.".into()).into_any_element()
            });
        }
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
                column()
                    .id(("slash-list", key))
                    .w_full()
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .children(children)
                    .scrollbar_on(&tile.slash.scroll, palette),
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
        let tile = self.tabs.iter().find(|tile| tile.key == key)?;
        // The slash list may not be loaded yet after a restart; this one was a skill when sent.
        let waited = tile.sending_held_skill();
        let (name, arg) = if waited {
            invocation(text)?
        } else {
            skill_invocation(text, &self.known_skills)?
        };
        let session_id = tile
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
                if !waited && editor.text == text && !editor.is_composing() {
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
        if draft.read(cx).is_composing() || tile.own_images().next().is_some() {
            return false;
        }
        let Some((name, arg)) = command_invocation(&text, &self.known_commands, &self.known_skills)
        else {
            return false;
        };
        let (name, arg) = (name.to_lowercase(), arg.to_owned());
        let session_id = tile.session.as_ref().map(|s| s.session_id.clone());
        let clear = |cx: &mut Context<Self>| {
            draft.update(cx, |editor, cx| {
                editor.last_sent = editor.text.clone();
                editor.set_text(String::new(), cx);
            });
        };
        match (name.as_str(), arg.is_empty()) {
            // Starts over in this tile, the CLI's `/new`: never a new tile or window.
            ("new" | "reset", _) => {
                if self.reset_in_place(key, &text, cx) {
                    clear(cx);
                }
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
                            if output.is_empty() {
                                "Done.".into()
                            } else {
                                output
                            },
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
        // The chat ran out of usage meanwhile: it waits like any other message.
        if self.tile_ref(key).is_some_and(Tile::waits_for_usage) {
            self.hold_optimistic_send(key, cx);
            return;
        }
        match skill_message(reply) {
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
    use super::{
        Directive, Gate, SlashItem, Trigger, command_invocation, detect_trigger, directive,
        implicit_accept, rank, skill_invocation, typed_space_after,
    };
    use std::collections::BTreeSet;

    #[test]
    fn commands_run_and_skills_expand() {
        let commands = BTreeSet::from(["compress".to_owned(), "yolo".to_owned()]);
        let skills = BTreeSet::from(["hermes-agent".to_owned()]);
        assert_eq!(
            command_invocation("/compress", &commands, &skills),
            Some(("compress", ""))
        );
        assert_eq!(
            command_invocation(" /YOLO on ", &commands, &skills),
            Some(("YOLO", "on"))
        );
        // The window's own commands work before the catalog arrives.
        assert_eq!(
            command_invocation("/new", &BTreeSet::new(), &skills),
            Some(("new", ""))
        );
        assert_eq!(
            command_invocation("/hermes-agent go", &commands, &skills),
            None
        );
        assert_eq!(command_invocation("/unknown", &commands, &skills), None);
        assert_eq!(
            command_invocation("/compress\nmore", &commands, &skills),
            None
        );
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
        assert_eq!(
            directive(&json!({"type": "send"})),
            Directive::Show("Nothing to send.".into())
        );
    }

    #[test]
    fn triggers_follow_electron() {
        let t = |before: &str| detect_trigger(before).map(|t| (t.start, t.query, t.inline));
        assert_eq!(t("/"), Some((0, "".into(), false)));
        assert_eq!(t("/herm"), Some((0, "herm".into(), false)));
        assert_eq!(t("fix this with /herm"), Some((14, "herm".into(), true)));
        assert_eq!(t("line\n/"), Some((5, "".into(), true)));
        assert_eq!(t("/goal ship it"), None);
        assert_eq!(t("/hermes-agent "), None);
        assert_eq!(t("a/b"), None);
        assert_eq!(t("https://x"), None);
        assert_eq!(t("//path"), None);
        assert_eq!(t("/1x"), None);
        assert_eq!(t("é/x"), None);
        assert_eq!(t("é /x"), Some((3, "x".into(), true)));
        assert_eq!(t("/goal and /sk"), Some((10, "sk".into(), true)));
    }

    #[test]
    fn enter_takes_only_what_matches_the_typed_token() {
        let names = ["compress", "hermes-agent", "help"];
        // Exact wins over the highlight.
        assert_eq!(implicit_accept("help", &names, 0, false), Some(2));
        // The highlighted row still extends the typed token.
        assert_eq!(implicit_accept("com", &names, 0, false), Some(0));
        // A lone prefix hit.
        assert_eq!(implicit_accept("herm", &names, 0, false), Some(1));
        // Ambiguous, fuzzy-only, or empty: Enter is left alone.
        assert_eq!(implicit_accept("h", &names, 0, false), None);
        assert_eq!(implicit_accept("agent", &names, 0, false), None);
        assert_eq!(implicit_accept("", &names, 0, false), None);
        // A row the person arrowed to always wins.
        assert_eq!(implicit_accept("", &names, 1, true), Some(1));
    }

    #[test]
    fn a_fully_typed_name_stays_and_ranks_first() {
        let item = |name: &str, kind: &str| SlashItem {
            text: format!("/{name}"),
            meta: String::new(),
            kind: kind.into(),
        };
        let names = |query: &str, page: &[SlashItem]| {
            let (items, exact) = rank(page.to_vec(), query);
            let names: Vec<String> = items.iter().map(|i| i.name().to_owned()).collect();
            (names, exact)
        };
        let page = [
            item("news", "skill"),
            item("next", "command"),
            item("new", "command"),
            item("new-project", "skill"),
        ];
        // A partial name: commands before skills, gateway order kept.
        assert_eq!(
            names("ne", &page),
            (
                vec![
                    "next".into(),
                    "new".into(),
                    "news".into(),
                    "new-project".into()
                ],
                false
            )
        );
        // The full name stays, first.
        assert_eq!(
            names("new", &page),
            (
                vec![
                    "new".into(),
                    "next".into(),
                    "news".into(),
                    "new-project".into()
                ],
                true
            )
        );
        assert_eq!(
            names("NEW", &page).0.first().map(String::as_str),
            Some("new")
        );
        // A fully typed skill leads, and its group moves ahead of the commands.
        assert_eq!(
            names("new-project", &page),
            (
                vec![
                    "new-project".into(),
                    "news".into(),
                    "next".into(),
                    "new".into()
                ],
                true
            )
        );
        // Duplicates collapse to the first (exact) row.
        let dup = [item("new", "skill"), item("new", "command")];
        assert_eq!(names("new", &dup).0, vec!["new".to_owned()]);
    }

    #[test]
    fn space_after_the_token_is_recognized() {
        let trigger = Trigger {
            start: 3,
            query: "herm".into(),
            inline: true,
        };
        assert!(typed_space_after("do /herm", "do /herm ", 9, &trigger));
        assert!(typed_space_after(
            "do /herm now",
            "do /herm  now",
            9,
            &trigger
        ));
        assert!(!typed_space_after("do /herm", "do /hermx", 9, &trigger));
        assert!(!typed_space_after("do /her", "do /herm", 8, &trigger));
    }

    #[test]
    fn gate_hides_what_the_desktop_does_not_run() {
        use serde_json::json;
        let mut gate = Gate::default();
        gate.load(
            serde_json::from_value(json!({
                "commands": {
                    "/compress": {"desktop": null},
                    "/reset": {"desktop": null},
                    "/new": {"desktop": null},
                    "/exit": {"desktop": "terminal"},
                    "/secret": {"desktop": "hidden"},
                    "/tools": {"desktop": null, "desktop_subcommands": []}
                },
                "canon": {"/compress": "/compress", "/new": "/new", "/reset": "/new"},
                "retired": {"/old": "Use /new"}
            }))
            .unwrap(),
        );
        let item = |text: &str, kind: &str| SlashItem {
            text: text.into(),
            meta: String::new(),
            kind: kind.into(),
        };
        assert!(gate.offers(&item("/compress", "command"), "co"));
        assert!(!gate.offers(&item("/exit", "command"), "e"));
        assert!(!gate.offers(&item("/secret", "command"), "s"));
        assert!(!gate.offers(&item("/tools", "command"), "t"));
        assert!(!gate.offers(&item("/old", "command"), "o"));
        // Aliases surface only when typed exactly.
        assert!(!gate.offers(&item("/reset", "command"), "re"));
        assert!(gate.offers(&item("/reset", "command"), "reset"));
        // Skills and unknown extensions always show.
        assert!(gate.offers(&item("/exit", "skill"), "e"));
        assert!(gate.offers(&item("/my-quick", "command"), "my"));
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
