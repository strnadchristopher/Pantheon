//! Settings → Credentials. Typed secrets live in masked editors that go with their form; a shown API key
//! is held for `SHOWN_FOR`. Leaving the page drops both (`forget_secrets`). `Action`, which waits in the
//! request table, names items and keys and never carries a value.
use super::attention_ui::action;
use super::{Operation, Overlay, Workspace};
use crate::{
    editor::Editor,
    icons, probe,
    shell_widgets::{section, segmented, switch},
    theme::{Palette, scaled},
    ui::{column, muted, row, tint_editor},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    credentials::{
        AddItem, COMMON, Entry, Field, IDENTIFIER, IdentifierType, Item, KeyRow, Kind, LABEL,
        ListItems, ListSources, LockSource, ORIGIN, OTP, ReadKeys, RemoveItem, RemoveKey,
        RevealKey, Secret, SetKey, SetSource, Source, SourceState, UnlockSource, UpdateItem,
        custom_key, fields, shown_keys,
    },
    delivery::UNANSWERED,
    gateway::Reply,
    wire::Method,
};
use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    time::Duration,
};

pub(crate) const CREDENTIALS_TAB: usize = 9;
const SHOWN_FOR: Duration = Duration::from_secs(30);
const CLIPBOARD_FOR: Duration = Duration::from_secs(60);
/// An unlocked password manager can list hundreds.
const FIRST_ITEMS: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Items,
    Sources,
    Keys,
    Save,
    Remove(String),
    Toggle(String, bool),
    Unlock(String),
    Lock(String),
    SetKey(String),
    RemoveKey(String),
    Reveal(String),
}

struct Form {
    /// The item being changed; none for a new one.
    id: Option<String>,
    kind: Kind,
    identifier_type: IdentifierType,
    has_otp: bool,
    remove_otp: bool,
    inputs: Vec<(&'static Field, Entity<Editor>)>,
    error: Option<String>,
    saving: bool,
}

struct Shown {
    key: String,
    value: Secret,
    turn: u64,
    copied: bool,
}

#[derive(Default)]
pub(crate) struct State {
    items: Option<Vec<Item>>,
    sources: Option<Vec<Source>>,
    keys: Option<BTreeMap<String, KeyRow>>,
    /// Reads that failed; what was read before stays on screen.
    unread: Vec<Action>,
    /// The gateway has no `vault.*`.
    older: bool,
    all_items: bool,
    search: Option<Entity<Editor>>,
    form: Option<Form>,
    unlock: Option<(String, Entity<Editor>)>,
    key_edit: Option<(String, Entity<Editor>)>,
    confirm: Option<Action>,
    /// The one write or reveal on its way.
    pending: Option<Action>,
    failed: Option<(Action, String)>,
    /// The key asked for; an answer nobody waits for any more is dropped.
    wanted: Option<String>,
    shown: Option<Shown>,
    turn: u64,
    /// The control with the keyboard went away; the next frame gives its focus to the tab.
    refocus: bool,
}

impl State {
    /// Drops every typed or shown secret.
    pub(crate) fn forget_secrets(&mut self) {
        self.form = None;
        self.unlock = None;
        self.key_edit = None;
        self.confirm = None;
        self.failed = None;
        self.wanted = None;
        self.shown = None;
        self.search = None;
    }
}

fn editor(
    hint: &'static str,
    masked: bool,
    text: String,
    cx: &mut Context<Workspace>,
) -> Entity<Editor> {
    let input = cx.new(|cx| {
        let mut editor = Editor::new(cx, hint, true);
        editor.masked = masked;
        editor.set_text(text, cx);
        editor
    });
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    input
}

/// Our own words for a refusal: the gateway's text is never shown beside a secret.
fn refusal(reason: &str, otherwise: &str) -> String {
    if reason.starts_with(UNANSWERED) {
        "The gateway didn't answer. Check the list before trying again.".into()
    } else {
        otherwise.into()
    }
}

impl Workspace {
    pub(crate) fn load_credentials(&mut self, cx: &mut Context<Self>) {
        if self.credentials.search.is_none() {
            let input = editor("Find or add a key", false, String::new(), cx);
            self.credentials.search = Some(input);
        }
        for read in [Action::Items, Action::Sources, Action::Keys] {
            self.read_credentials(read, cx);
        }
    }

    fn read_credentials(&mut self, read: Action, cx: &mut Context<Self>) {
        self.credentials.unread.retain(|failed| *failed != read);
        let operation = Operation::Credentials(read.clone());
        let sent = match read {
            Action::Sources if self.credentials.older => return,
            Action::Sources => self.call(operation, ListSources {}, cx),
            Action::Keys => self.call(operation, ReadKeys {}, cx),
            _ if self.credentials.older => return,
            _ => self.call(operation, ListItems {}, cx),
        };
        if !sent {
            self.credentials.unread.push(read);
        }
        cx.notify();
    }

    /// Escape and Tab need something on screen that has the focus.
    pub(crate) fn settle_credentials_focus(&mut self, window: &mut Window) {
        if std::mem::take(&mut self.credentials.refocus)
            && self.current_overlay() == Some(Overlay::Appearance)
            && self.settings_tab == CREDENTIALS_TAB
        {
            self.settings_focus[CREDENTIALS_TAB].focus(window);
        }
    }

    /// One write at a time, so an answer can only be about the thing on screen.
    fn write_credentials<M: Method>(
        &mut self,
        action: Action,
        params: M,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.credentials.pending.is_some() {
            return false;
        }
        if self.credentials.confirm.take().is_some() {
            self.credentials.refocus = true;
        }
        let sent = self.call(Operation::Credentials(action.clone()), params, cx);
        self.credentials.failed =
            (!sent).then(|| (action.clone(), "Not connected to the gateway.".into()));
        self.credentials.pending = sent.then_some(action);
        cx.notify();
        sent
    }

    pub(super) fn finish_credentials(
        &mut self,
        action: Action,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.credentials;
        if state.pending.as_ref() == Some(&action) {
            state.pending = None;
        }
        match action {
            Action::Items => match reply.decode::<ListItems>() {
                Ok(list) => state.items = Some(list.items),
                Err(reason) if reason.contains("unknown method") => state.older = true,
                Err(_) => state.unread.push(Action::Items),
            },
            Action::Sources => match reply.decode::<ListSources>() {
                Ok(list) => state.sources = Some(list.sources),
                Err(reason) if reason.contains("unknown method") => state.older = true,
                Err(_) => state.unread.push(Action::Sources),
            },
            Action::Keys => match reply.decode::<ReadKeys>() {
                Ok(keys) => state.keys = Some(keys),
                Err(_) => state.unread.push(Action::Keys),
            },
            Action::Reveal(key) => {
                if state.wanted.as_ref() == Some(&key) {
                    state.wanted = None;
                    match reply.decode::<RevealKey>() {
                        Ok(answer) if answer.key == key => self.show_key(key, answer.value, cx),
                        Ok(_) => {}
                        Err(reason) => {
                            let line = if reason == "http 429" {
                                "Too many keys shown at once. Try again in 30 seconds."
                            } else {
                                "Couldn't show this key."
                            };
                            state.failed = Some((Action::Reveal(key), line.into()));
                        }
                    }
                }
            }
            write => self.finish_credential_write(write, reply, cx),
        }
        cx.notify();
    }

    fn finish_credential_write(&mut self, write: Action, reply: Reply, cx: &mut Context<Self>) {
        let state = &mut self.credentials;
        let refused = match reply {
            Reply::Refused(reason) => Some(reason),
            _ => None,
        };
        if let Some(reason) = refused {
            let otherwise = match &write {
                Action::Save => "The vault didn't accept this. Check the fields and try again.",
                Action::Remove(_) => "Couldn't delete this item.",
                Action::Unlock(_) => "Couldn't unlock it. Check the master password.",
                Action::SetKey(_) => "Couldn't save this key.",
                Action::RemoveKey(_) => "Couldn't remove this key.",
                _ => "Couldn't change this password manager.",
            };
            let line = refusal(&reason, otherwise);
            match state.form.as_mut().filter(|form| form.saving) {
                Some(form) if write == Action::Save => {
                    form.saving = false;
                    form.error = Some(line);
                }
                _ => state.failed = Some((write, line)),
            }
            return;
        }
        match write {
            Action::Save => {
                state.refocus |= state.form.take_if(|form| form.saving).is_some();
                self.read_credentials(Action::Items, cx);
            }
            Action::Remove(_) => self.read_credentials(Action::Items, cx),
            Action::SetKey(key) => {
                state.refocus |= state.key_edit.take_if(|(name, _)| *name == key).is_some();
                state.shown.take_if(|shown| shown.key == key);
                self.read_credentials(Action::Keys, cx);
            }
            Action::RemoveKey(key) => {
                state.shown.take_if(|shown| shown.key == key);
                self.read_credentials(Action::Keys, cx);
            }
            other => {
                state.refocus |= matches!(other, Action::Lock(_));
                self.read_credentials(Action::Sources, cx);
                self.read_credentials(Action::Items, cx);
            }
        }
    }

    fn show_key(&mut self, key: String, value: Secret, cx: &mut Context<Self>) {
        self.credentials.turn += 1;
        let turn = self.credentials.turn;
        self.credentials.shown = Some(Shown {
            key,
            value,
            turn,
            copied: false,
        });
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(SHOWN_FOR).await;
            let _ = app.update(cx, |app, cx| {
                app.credentials.shown.take_if(|shown| shown.turn == turn);
                cx.notify();
            });
        })
        .detach();
    }

    /// The copy is taken back after a minute, unless something else was copied since. Only a keyed hash
    /// waits for that.
    fn copy_shown_key(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.credentials.shown else {
            return;
        };
        shown.copied = true;
        let hasher = RandomState::new();
        let copied = hasher.hash_one(shown.value.expose());
        cx.write_to_clipboard(ClipboardItem::new_string(shown.value.expose().to_owned()));
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(CLIPBOARD_FOR).await;
            let _ = cx.update(|cx| {
                let ours = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .is_some_and(|text| hasher.hash_one(text.as_str()) == copied);
                if ours {
                    cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_credential_form(
        &mut self,
        item: Option<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = item
            .as_ref()
            .and_then(|item| Kind::parse(&item.kind))
            .unwrap_or(Kind::Login);
        let editing = item.is_some();
        let mut inputs = Vec::new();
        for field in COMMON.iter().chain(fields(kind)) {
            let saved = item.as_ref().and_then(|item| match field.name {
                LABEL => Some(item.label.clone()),
                ORIGIN => item.origin.clone(),
                IDENTIFIER => item.identifier.clone(),
                _ => None,
            });
            inputs.push((field, form_input(field, editing, saved, cx)));
        }
        inputs[0].1.read(cx).focus.focus(window);
        self.credentials.failed = None;
        self.credentials.confirm = None;
        self.credentials.form = Some(Form {
            kind,
            identifier_type: IdentifierType::parse(
                item.as_ref()
                    .and_then(|item| item.identifier_type.as_deref())
                    .unwrap_or_default(),
            ),
            has_otp: item.as_ref().is_some_and(|item| item.has_otp == Some(true)),
            id: item.map(|item| item.id),
            remove_otp: false,
            inputs,
            error: None,
            saving: false,
        });
        cx.notify();
    }

    /// A new item's kind: the label and site stay, the rest starts empty.
    fn pick_credential_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let Some(form) = &mut self.credentials.form else {
            return;
        };
        if form.id.is_none() && !form.saving && form.kind != kind {
            form.kind = kind;
            form.error = None;
            form.inputs.truncate(COMMON.len());
            for field in fields(kind) {
                form.inputs
                    .push((field, form_input(field, false, None, cx)));
            }
            cx.notify();
        }
    }

    fn save_credential_form(&mut self, cx: &mut Context<Self>) {
        if self.credentials.pending.is_some() {
            return;
        }
        let Some(form) = &mut self.credentials.form else {
            return;
        };
        let values: Vec<_> = form
            .inputs
            .iter()
            .map(|(field, input)| (field.name, input.read(cx).text.clone()))
            .collect();
        let draft = Entry {
            kind: form.kind,
            identifier_type: form.identifier_type,
            editing: form.id.is_some(),
            remove_otp: form.remove_otp,
            values: &values,
        }
        .draft();
        let draft = match draft {
            Ok(draft) => draft,
            Err(line) => {
                form.error = Some(line);
                cx.notify();
                return;
            }
        };
        form.error = None;
        let (kind, id) = (form.kind, form.id.clone());
        let (label, origin, secret) = (draft.label, draft.origin, draft.secret);
        let sent = match id {
            Some(id) => {
                let params = UpdateItem {
                    id,
                    label,
                    origin,
                    secret,
                };
                self.write_credentials(Action::Save, params, cx)
            }
            None => {
                let params = AddItem {
                    kind,
                    label,
                    origin,
                    secret,
                };
                self.write_credentials(Action::Save, params, cx)
            }
        };
        let failed = self.credentials.failed.take();
        if let Some(form) = &mut self.credentials.form {
            form.saving = sent;
            form.error = failed.map(|(_, line)| line);
        }
    }

    fn unlock_source(&mut self, cx: &mut Context<Self>) {
        if self.credentials.pending.is_some() {
            return;
        }
        let Some((name, input)) = &self.credentials.unlock else {
            return;
        };
        let password = input.read(cx).text.clone();
        if password.is_empty() {
            return;
        }
        // Handed over once: a wrong one is typed again.
        let name = name.clone();
        self.credentials.unlock = None;
        self.credentials.refocus = true;
        let params = UnlockSource {
            name: name.clone(),
            password: Secret::new(password),
        };
        self.write_credentials(Action::Unlock(name), params, cx);
    }

    fn edit_key(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = editor("Paste the key", true, String::new(), cx);
        input.read(cx).focus.focus(window);
        self.credentials.failed = None;
        self.credentials.confirm = None;
        self.credentials.key_edit = Some((key, input));
        cx.notify();
    }

    fn save_key(&mut self, cx: &mut Context<Self>) {
        let Some((key, input)) = &self.credentials.key_edit else {
            return;
        };
        let value = input.read(cx).text.trim().to_owned();
        if !value.is_empty() {
            let key = key.clone();
            let params = SetKey {
                key: key.clone(),
                value: Secret::new(value),
            };
            self.write_credentials(Action::SetKey(key), params, cx);
        }
    }

    fn toggle_shown_key(&mut self, key: String, cx: &mut Context<Self>) {
        let was = self.credentials.shown.take();
        if was.is_none_or(|shown| shown.key != key) {
            let params = RevealKey { key: key.clone() };
            if self.write_credentials(Action::Reveal(key.clone()), params, cx) {
                self.credentials.wanted = Some(key);
            }
        }
        cx.notify();
    }

    /// What the page shows, for the journeys: names, counts and states, never a value.
    pub(crate) fn credentials_observation(&self, cx: &App) -> serde_json::Value {
        let state = &self.credentials;
        serde_json::json!({
            "items": state.items.as_ref().map(|items| items.iter().map(|item| &item.label).collect::<Vec<_>>()),
            "sources": state.sources.as_ref().map(|sources| sources.iter()
                .map(|source| (source.name.clone(), format!("{:?}", source.state()))).collect::<BTreeMap<_, _>>()),
            "keysSet": state.keys.as_ref().map(|keys| shown_keys(keys, "").into_iter().map(|(name, _)| name).collect::<Vec<_>>()),
            "unread": state.unread.len(), "older": state.older, "pending": state.pending.is_some(),
            "failed": state.failed.as_ref().map(|(_, line)| line),
            "form": state.form.as_ref().map(|form| format!("{:?}", form.kind)),
            "filled": state.form.as_ref().map(|form| form.inputs.iter()
                .filter(|(_, input)| !input.read(cx).text.is_empty()).map(|(field, _)| field.name).collect::<Vec<_>>()),
            "label": state.form.as_ref().map(|form| form.inputs[0].1.read(cx).text.clone()),
            "formError": state.form.as_ref().and_then(|form| form.error.as_ref()),
            "unlocking": state.unlock.as_ref().map(|(name, _)| name),
            "keyEdit": state.key_edit.as_ref().map(|(name, _)| name),
            "shown": state.shown.as_ref().map(|shown| &shown.key),
        })
    }

    pub(crate) fn credential_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if self.credentials.older {
            rows.push(section("Passwords", palette).into_any_element());
            rows.push(
                note(
                    "Update the gateway to manage saved passwords here.",
                    palette,
                )
                .into_any_element(),
            );
        } else {
            self.item_rows(&mut rows, palette, cx);
            self.source_rows(&mut rows, palette, cx);
        }
        self.key_rows(&mut rows, palette, cx);
        rows
    }

    fn item_rows(&self, rows: &mut Vec<AnyElement>, palette: Palette, cx: &mut Context<Self>) {
        let state = &self.credentials;
        rows.push(
            row()
                .items_end()
                .justify_between()
                .child(section("Passwords", palette))
                .when(state.form.is_none(), |head| {
                    head.child(
                        self.credential_button("credential-add", "Add", false, palette)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.open_credential_form(None, window, cx)
                            })),
                    )
                })
                .into_any_element(),
        );
        rows.push(
            note(
                "Logins, cards and addresses the agent can fill in for you. They are encrypted on the gateway's machine, and the model never sees them.",
                palette,
            )
            .pb(px(8.))
            .into_any_element(),
        );
        if let Some(form) = state.form.as_ref().filter(|form| form.id.is_none()) {
            rows.push(self.credential_form(form, palette, cx));
        }
        self.unread_row(rows, Action::Items, "Couldn't read the vault.", palette, cx);
        let Some(items) = &state.items else {
            if !state.unread.contains(&Action::Items) {
                rows.push(note("Loading…", palette).into_any_element());
            }
            return;
        };
        if items.is_empty() && state.form.is_none() {
            rows.push(
                note(
                    "Nothing saved yet. The agent asks for a login the first time it needs one.",
                    palette,
                )
                .relative()
                .children(probe::region(&self.probe, "credentials-empty", None))
                .into_any_element(),
            );
        }
        let count = if state.all_items {
            items.len()
        } else {
            items.len().min(FIRST_ITEMS)
        };
        for item in &items[..count] {
            match &state.form {
                Some(form) if form.id.as_ref() == Some(&item.id) => {
                    rows.push(self.credential_form(form, palette, cx));
                }
                _ => rows.push(self.item_row(item, palette, cx)),
            }
        }
        if count < items.len() {
            let label = format!("Show all {}", items.len());
            rows.push(
                row()
                    .px(px(10.))
                    .pt(px(6.))
                    .child(
                        self.credential_button("credentials-all", label, false, palette)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.credentials.all_items = true;
                                app.credentials.refocus = true;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
    }

    fn item_row(&self, item: &Item, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let kind = Kind::parse(&item.kind);
        let kind_name = Kind::ALL
            .iter()
            .find(|(value, _)| Some(*value) == kind)
            .map_or("Other", |(_, name)| *name);
        let mut facts = vec![kind_name.to_owned()];
        if item.has_otp == Some(true) {
            facts.push("2FA codes".into());
        }
        if !item.local() {
            let sources = self.credentials.sources.iter().flatten();
            let source = sources
                .into_iter()
                .find(|source| source.name == item.backend);
            facts.push(source.map_or(item.backend.clone(), |source| source.display_name.clone()));
        }
        let line = item.line();
        if !line.is_empty() {
            facts.push(line);
        }
        let remove = Action::Remove(item.id.clone());
        let buttons = item.local().then(|| {
            let (change, gone) = (item.clone(), item.id.clone());
            row()
                .flex_none()
                .gap(px(6.))
                .when(kind.is_some(), |buttons| {
                    buttons.child(
                        self.credential_button(
                            format!("credential-edit-{}", item.id),
                            "Edit",
                            false,
                            palette,
                        )
                        .on_click(cx.listener(
                            move |app, _, window, cx| {
                                app.open_credential_form(Some(change.clone()), window, cx)
                            },
                        )),
                    )
                })
                .child(
                    self.removal(&remove, "Delete", palette, cx, move |app, cx| {
                        let params = RemoveItem { id: gone.clone() };
                        app.write_credentials(Action::Remove(gone.clone()), params, cx);
                    }),
                )
        });
        self.credential_line(
            item.label.clone(),
            facts.join(" · "),
            false,
            buttons,
            palette,
        )
        .when(self.credentials.pending.as_ref() == Some(&remove), |line| {
            line.opacity(0.5)
        })
        .children(self.failure(&[remove], palette))
        .into_any_element()
    }

    /// Delete asks once more, in place.
    fn removal(
        &self,
        action: &Action,
        label: &'static str,
        palette: Palette,
        cx: &mut Context<Self>,
        confirmed: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Div {
        let name = match action {
            Action::Remove(id) | Action::RemoveKey(id) => id.as_str(),
            _ => "",
        };
        let asked = self.credentials.confirm.as_ref() == Some(action);
        let ask = action.clone();
        row()
            .gap(px(6.))
            .when(asked, |buttons| {
                buttons
                    .child(
                        self.credential_button(
                            format!("credential-confirm-{name}"),
                            format!("{label} for good"),
                            true,
                            palette,
                        )
                        .on_click(cx.listener(move |app, _, _, cx| confirmed(app, cx))),
                    )
                    .child(
                        self.credential_button(
                            format!("credential-keep-{name}"),
                            "Keep",
                            false,
                            palette,
                        )
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.credentials.confirm = None;
                            app.credentials.refocus = true;
                            cx.notify();
                        })),
                    )
            })
            .when(!asked, |buttons| {
                buttons.child(
                    self.credential_button(
                        format!("credential-remove-{name}"),
                        label,
                        false,
                        palette,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.credentials.confirm = Some(ask.clone());
                        app.credentials.refocus = true;
                        cx.notify();
                    })),
                )
            })
    }

    fn credential_form(&self, form: &Form, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let editing = form.id.is_some();
        let this = cx.entity().downgrade();
        let types = this.clone();
        column()
            .relative()
            .mx(px(10.))
            .my(px(6.))
            .p(px(14.))
            .gap(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(palette.line)
            .children(probe::region(&self.probe, "credential-form", None))
            .when(!editing, |card| {
                card.child(segmented(
                    "credential-kind",
                    &Kind::ALL,
                    form.kind,
                    palette,
                    |label| self.credential_region(format!("credential-kind-{label}")),
                    move |kind, _, cx| {
                        let _ = this.update(cx, |app, cx| app.pick_credential_kind(kind, cx));
                    },
                ))
            })
            .child(
                row()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap_y(px(12.))
                    .children(form.inputs.iter().map(|(field, input)| {
                        let half = matches!(
                            field.name,
                            "exp_month"
                                | "exp_year"
                                | "cvc"
                                | "billing_postal_code"
                                | "city"
                                | "state"
                                | "postal_code"
                                | "country"
                        );
                        let label = if field.required {
                            field.label.to_owned()
                        } else {
                            format!("{} (optional)", field.label)
                        };
                        column()
                            .w(relative(if half { 0.485 } else { 1. }))
                            .gap(px(5.))
                            .child(muted(label, palette).text_size(scaled(12.)))
                            .when(field.name == IDENTIFIER, |cell| {
                                let types = types.clone();
                                cell.child(segmented(
                                    "credential-identifier-type",
                                    &IdentifierType::ALL,
                                    form.identifier_type,
                                    palette,
                                    |_| None,
                                    move |value, _, cx| {
                                        let _ = types.update(cx, |app, cx| {
                                            if let Some(form) = &mut app.credentials.form {
                                                form.identifier_type = value;
                                            }
                                            cx.notify();
                                        });
                                    },
                                ))
                            })
                            .child(self.credential_input(
                                format!("credential-field-{}", field.name),
                                input,
                                palette,
                                cx,
                                |app, _, cx| app.save_credential_form(cx),
                            ))
                            .when(field.name == OTP && form.has_otp, |cell| {
                                cell.child(
                                    switch(
                                        "credential-remove-otp",
                                        "Remove the saved authenticator key",
                                        form.remove_otp,
                                        palette,
                                    )
                                    .on_toggle(self.act(
                                        cx,
                                        |app, _, cx| {
                                            if let Some(form) = &mut app.credentials.form {
                                                form.remove_otp = !form.remove_otp;
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                    })),
            )
            .when(editing && form.kind != Kind::Login, |card| {
                card.child(note("A field left blank keeps what is saved.", palette).px(px(0.)))
            })
            .when_some(form.error.clone(), |card, line| {
                card.child(self.error_line(line, palette))
            })
            .child(
                row()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        self.credential_button("credential-cancel", "Cancel", false, palette)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.credentials.form = None;
                                app.credentials.refocus = true;
                                cx.notify();
                            })),
                    )
                    .child(
                        self.credential_button(
                            "credential-save",
                            if form.saving { "Saving…" } else { "Save" },
                            true,
                            palette,
                        )
                        .on_click(cx.listener(|app, _, _, cx| app.save_credential_form(cx))),
                    ),
            )
            .into_any_element()
    }

    fn source_rows(&self, rows: &mut Vec<AnyElement>, palette: Palette, cx: &mut Context<Self>) {
        let state = &self.credentials;
        self.unread_row(
            rows,
            Action::Sources,
            "Couldn't read the password managers.",
            palette,
            cx,
        );
        let managers: Vec<_> = state
            .sources
            .iter()
            .flatten()
            .filter(|source| source.needs_unlock)
            .collect();
        if managers.is_empty() {
            return;
        }
        rows.push(section("Password managers", palette).into_any_element());
        for source in managers {
            rows.push(self.source_row(source, palette, cx));
        }
    }

    fn source_row(&self, source: &Source, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let state = source.state();
        let name = source.name.clone();
        let line = match state {
            SourceState::Missing => format!(
                "Not detected. Install the {} command-line tool on the gateway's machine and sign in to it.",
                source.display_name
            ),
            SourceState::Off => "Detected, and turned off.".into(),
            SourceState::Locked => {
                "Locked. The agent asks you to unlock it when it needs a login.".into()
            }
            SourceState::Unlocked => "Unlocked. It locks itself after 30 minutes idle.".into(),
        };
        let unlocking = self.credentials.unlock.as_ref();
        let input = unlocking.filter(|(open, _)| *open == name);
        let busy = self.credentials.pending == Some(Action::Unlock(name.clone()));
        let (lock, open, on) = (name.clone(), name.clone(), source.enabled);
        let toggled = name.clone();
        let control = switch(
            SharedString::from(format!("credential-source-{name}")),
            source.display_name.clone(),
            on,
            palette,
        )
        .description(line.clone())
        .probe(self.credential_region(format!("credential-source-{name}")))
        .on_toggle(self.act(cx, move |app, _, cx| {
            let params = SetSource {
                name: toggled.clone(),
                enabled: !on,
            };
            app.write_credentials(Action::Toggle(toggled.clone(), !on), params, cx);
        }));
        column()
            .map(|cell| {
                if state == SourceState::Missing {
                    let label = source.display_name.clone();
                    cell.child(self.credential_line(label, line, false, None, palette))
                } else {
                    cell.child(control)
                }
            })
            .when(state == SourceState::Unlocked, |cell| {
                cell.child(
                    row().px(px(10.)).pb(px(6.)).child(
                        self.credential_button(
                            format!("credential-lock-{name}"),
                            "Lock now",
                            false,
                            palette,
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let params = LockSource { name: lock.clone() };
                            app.write_credentials(Action::Lock(lock.clone()), params, cx);
                        })),
                    ),
                )
            })
            .when(state == SourceState::Locked && input.is_none(), |cell| {
                cell.child(
                    row().px(px(10.)).pb(px(6.)).child(
                        self.credential_button(
                            format!("credential-unlock-{name}"),
                            if busy { "Unlocking…" } else { "Unlock" },
                            false,
                            palette,
                        )
                        .on_click(cx.listener(
                            move |app, _, window, cx| {
                                if app.credentials.pending.is_none() {
                                    let input = editor("Master password", true, String::new(), cx);
                                    input.read(cx).focus.focus(window);
                                    app.credentials.failed = None;
                                    app.credentials.unlock = Some((open.clone(), input));
                                    cx.notify();
                                }
                            },
                        )),
                    ),
                )
            })
            .when_some(input, |cell, (_, input)| {
                cell.child(self.secret_entry(
                    "credential-master",
                    "Unlock",
                    input,
                    palette,
                    cx,
                    |app, cx| app.unlock_source(cx),
                    |app| app.credentials.unlock = None,
                ))
                .child(note("It goes to the password manager and is not kept.", palette).pb(px(8.)))
            })
            .children(self.failure(
                &[
                    Action::Unlock(name.clone()),
                    Action::Lock(name.clone()),
                    Action::Toggle(name, !on),
                ],
                palette,
            ))
            .into_any_element()
    }

    fn key_rows(&self, rows: &mut Vec<AnyElement>, palette: Palette, cx: &mut Context<Self>) {
        let state = &self.credentials;
        rows.push(section("API keys", palette).into_any_element());
        rows.push(
            note(
                "Keys for models and tools, kept in this profile's .env.",
                palette,
            )
            .pb(px(8.))
            .into_any_element(),
        );
        self.unread_row(rows, Action::Keys, "Couldn't read the keys.", palette, cx);
        let Some(keys) = &state.keys else {
            if !state.unread.contains(&Action::Keys) {
                rows.push(note("Loading…", palette).into_any_element());
            }
            return;
        };
        let mut query = String::new();
        if let Some(input) = &state.search {
            query = input.read(cx).text.clone();
            rows.push(
                div()
                    .px(px(10.))
                    .pb(px(4.))
                    .child(self.credential_input(
                        "credential-key-search".into(),
                        input,
                        palette,
                        cx,
                        |_, _, _| {},
                    ))
                    .into_any_element(),
            );
        }
        let shown = shown_keys(keys, &query);
        let own = custom_key(keys, &query);
        if shown.is_empty() && own.is_none() {
            let line = if query.trim().is_empty() {
                "No keys set."
            } else {
                "No match. Type a whole name like MY_SERVICE_KEY to add your own."
            };
            rows.push(note(line, palette).into_any_element());
        }
        for (name, key) in shown {
            rows.push(self.key_row(name, key.line(), key.is_set, palette, cx));
        }
        if let Some(name) = own {
            rows.push(self.key_row(&name, "A key of your own", false, palette, cx));
        }
    }

    fn key_row(
        &self,
        name: &str,
        line: &str,
        set: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.credentials;
        let shown = state.shown.as_ref().filter(|shown| shown.key == name);
        let edit = state.key_edit.as_ref().filter(|(key, _)| key == name);
        let (reveal, change, gone) = (name.to_owned(), name.to_owned(), name.to_owned());
        let buttons = row()
            .flex_none()
            .gap(px(6.))
            .when(set, |buttons| {
                buttons.child(
                    self.credential_button(
                        format!("credential-show-{name}"),
                        if shown.is_some() { "Hide" } else { "Show" },
                        false,
                        palette,
                    )
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.toggle_shown_key(reveal.clone(), cx)),
                    ),
                )
            })
            .child(
                self.credential_button(
                    format!("credential-set-{name}"),
                    if set { "Replace" } else { "Set" },
                    false,
                    palette,
                )
                .on_click(
                    cx.listener(move |app, _, window, cx| app.edit_key(change.clone(), window, cx)),
                ),
            )
            .when(set, |buttons| {
                let action = Action::RemoveKey(name.to_owned());
                buttons.child(
                    self.removal(&action, "Remove", palette, cx, move |app, cx| {
                        let params = RemoveKey { key: gone.clone() };
                        app.write_credentials(Action::RemoveKey(gone.clone()), params, cx);
                    }),
                )
            });
        self.credential_line(
            name.to_owned(),
            line.to_owned(),
            true,
            Some(buttons),
            palette,
        )
        .when_some(shown, |cell, shown| {
            cell.child(
                row()
                    .relative()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(10.))
                    .pb(px(8.))
                    .children(probe::region(&self.probe, "credential-shown", None))
                    .child(
                        div()
                            .min_w_0()
                            .font_family("JetBrains Mono")
                            .text_size(scaled(12.))
                            .child(shown.value.expose().to_owned()),
                    )
                    .child(
                        self.credential_button(
                            "credential-copy",
                            if shown.copied { "Copied" } else { "Copy" },
                            false,
                            palette,
                        )
                        .on_click(cx.listener(|app, _, _, cx| app.copy_shown_key(cx))),
                    ),
            )
        })
        .when_some(edit, |cell, (_, input)| {
            cell.child(self.secret_entry(
                "credential-key-value",
                "Save",
                input,
                palette,
                cx,
                |app, cx| app.save_key(cx),
                |app| app.credentials.key_edit = None,
            ))
        })
        .children(self.failure(
            &[
                Action::SetKey(name.to_owned()),
                Action::RemoveKey(name.to_owned()),
                Action::Reveal(name.to_owned()),
            ],
            palette,
        ))
        .into_any_element()
    }

    /// One masked input with its own two buttons.
    #[allow(clippy::too_many_arguments)]
    fn secret_entry(
        &self,
        id: &'static str,
        label: &'static str,
        input: &Entity<Editor>,
        palette: Palette,
        cx: &mut Context<Self>,
        submit: fn(&mut Self, &mut Context<Self>),
        cancel: fn(&mut Self),
    ) -> Div {
        row()
            .gap(px(8.))
            .px(px(10.))
            .pb(px(8.))
            .child(div().flex_1().min_w_0().child(self.credential_input(
                id.into(),
                input,
                palette,
                cx,
                move |app, _, cx| submit(app, cx),
            )))
            .child(
                self.credential_button(format!("{id}-submit"), label, true, palette)
                    .on_click(cx.listener(move |app, _, _, cx| submit(app, cx))),
            )
            .child(
                self.credential_button(format!("{id}-cancel"), "Cancel", false, palette)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cancel(app);
                        app.credentials.refocus = true;
                        cx.notify();
                    })),
            )
    }

    fn credential_input(
        &self,
        id: String,
        input: &Entity<Editor>,
        palette: Palette,
        cx: &mut Context<Self>,
        enter: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        tint_editor(input, palette, cx);
        let typing = input.clone();
        div()
            .relative()
            .w_full()
            .px(px(10.))
            .py(px(7.))
            .rounded(px(5.))
            .border_1()
            .border_color(palette.line)
            .bg(palette.composer)
            .children(self.credential_region(id))
            // Enter is the composer's Send wherever nothing closer takes it.
            .on_action(cx.listener(move |app, _: &crate::ui::Send, window, cx| {
                if !typing.read(cx).is_composing() {
                    enter(app, window, cx);
                }
            }))
            .child(input.clone())
    }

    fn credential_line(
        &self,
        title: String,
        line: String,
        code: bool,
        buttons: Option<Div>,
        palette: Palette,
    ) -> Div {
        column().border_b_1().border_color(palette.hairline).child(
            row()
                .justify_between()
                .gap(px(12.))
                .px(px(10.))
                .py(px(8.))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .truncate()
                                .text_size(scaled(if code { 12. } else { 13. }))
                                .when(code, |name| name.font_family("JetBrains Mono"))
                                .child(title),
                        )
                        .when(!line.is_empty(), |text| {
                            text.child(muted(line, palette).text_size(scaled(12.)))
                        }),
                )
                .children(buttons),
        )
    }

    fn credential_region(&self, id: String) -> Option<AnyElement> {
        probe::region(&self.probe, id, None)
    }

    fn credential_button(
        &self,
        id: impl Into<String>,
        label: impl Into<SharedString>,
        filled: bool,
        palette: Palette,
    ) -> Stateful<Div> {
        let id = id.into();
        action(SharedString::from(id.clone()), label, filled, palette)
            .children(self.credential_region(id))
    }

    fn error_line(&self, line: String, palette: Palette) -> Div {
        row()
            .relative()
            .gap(px(6.))
            .text_size(scaled(12.))
            .text_color(palette.error)
            .children(self.credential_region("credential-error".into()))
            .child(icons::icon("circle-cross", palette.error, 14.))
            .child(div().min_w_0().child(line))
    }

    fn failure(&self, actions: &[Action], palette: Palette) -> Option<Div> {
        let (failed, line) = self.credentials.failed.as_ref()?;
        actions.contains(failed).then(|| {
            self.error_line(line.clone(), palette)
                .px(px(10.))
                .pb(px(8.))
        })
    }

    fn unread_row(
        &self,
        rows: &mut Vec<AnyElement>,
        read: Action,
        line: &'static str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) {
        if self.credentials.unread.contains(&read) {
            let id = format!("credentials-reload-{read:?}").to_lowercase();
            rows.push(
                row()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(10.))
                    .py(px(6.))
                    .child(div().min_w_0().text_size(scaled(13.)).child(line))
                    .child(
                        self.credential_button(id, "Try again", false, palette)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.credentials.refocus = true;
                                app.read_credentials(read.clone(), cx);
                            })),
                    )
                    .into_any_element(),
            );
        }
    }
}

fn form_input(
    field: &'static Field,
    editing: bool,
    saved: Option<String>,
    cx: &mut Context<Workspace>,
) -> Entity<Editor> {
    let hint = if editing && field.masked {
        "Leave blank to keep what is saved"
    } else {
        field.hint
    };
    editor(hint, field.masked, saved.unwrap_or_default(), cx)
}

fn note(text: impl Into<SharedString>, palette: Palette) -> Div {
    muted(text, palette).px(px(10.)).text_size(scaled(12.))
}
