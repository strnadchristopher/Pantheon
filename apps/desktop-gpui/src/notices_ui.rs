//! Needs You and Done on this device (`docs/notifications-contract.md`). The gateway decides that
//! something notifies and with what words. This only picks where it shows: a small toast at the
//! bottom right while the window is focused, the system's own notification while it is not.
use super::{Boot, Operation, Overlay, Workspace};
use crate::{
    pages::Page,
    probe,
    theme::{Palette, scaled},
    ui::{button, row},
};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, WindowHandle, div, prelude::FluentBuilder, px,
};
use hermes_desktop_gpui::{
    clock,
    gateway::Reply,
    notifications::{self as model, Answer, Book, Changed, Clear, ClearReason, List, Notification},
    oracle_overview::Refresh,
    os_notice::{Button, Heard, Notice, OsNotices},
    wire::Event,
};
use std::collections::BTreeMap;
use std::time::Duration;
use uuid::Uuid;

/// Seen for this long in a focused window, a toast leaves. That is not a clear: Oracle's list still
/// has it.
const DONE_FOR: Duration = Duration::from_secs(8);
const NEEDS_FOR: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_secs(1);
/// Before the same tap goes out again to a gateway that was busy or silent.
const RESEND_AFTER: Duration = Duration::from_secs(2);
/// Older ones wait underneath until these leave.
const STACK: usize = 3;
const NOT_CONNECTED: &str = "Pantheon is not connected. Your answer was not sent.";
const NOT_ACCEPTED: &str = "Your answer was not accepted. Open the chat to answer.";

pub(super) enum Op {
    List,
    Clear,
    Answer(Answer),
}

/// One notification on screen, here or in the system's.
struct Shown {
    notification: Notification,
    /// What became of an answer that did nothing. It replaces the ask and its buttons, and stays
    /// when the gateway clears the notification itself.
    said: Option<String>,
    left: Duration,
}

impl Shown {
    fn new(notification: Notification, said: Option<String>) -> Self {
        let left = if notification.kind == model::Kind::Done {
            DONE_FOR
        } else {
            NEEDS_FOR
        };
        Self {
            notification,
            said,
            left,
        }
    }

    fn body(&self) -> &str {
        self.said.as_deref().unwrap_or(&self.notification.body)
    }

    fn answers(&self) -> &[model::Choice] {
        // One that never left can be given again right here.
        if self
            .said
            .as_deref()
            .is_some_and(|said| said != NOT_CONNECTED)
        {
            &[]
        } else {
            &self.notification.answers
        }
    }
}

pub(crate) struct Notices {
    book: Book,
    /// Oldest first.
    toasts: Vec<Shown>,
    raised: BTreeMap<String, Shown>,
    /// Taps not answered yet. One the connection dropped goes out again exactly as it was.
    sending: BTreeMap<String, (Answer, Notification)>,
    refresh: Refresh,
    system: Option<OsNotices>,
    window: Option<WindowHandle<Workspace>>,
    focused: bool,
    hovered: Option<String>,
    ticking: bool,
}

impl Notices {
    pub(super) fn new(state_dir: Option<&std::path::Path>) -> Self {
        Self {
            book: Book::load(state_dir),
            toasts: Vec::new(),
            raised: BTreeMap::new(),
            sending: BTreeMap::new(),
            refresh: Refresh::default(),
            system: None,
            window: None,
            focused: false,
            hovered: None,
            ticking: false,
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.refresh.reset();
    }

    /// Another machine or profile: nothing from the last one can be answered or opened here.
    pub(super) fn forget(&mut self) {
        self.refresh.reset();
        self.book.forget_open();
        self.toasts.clear();
        self.sending.clear();
        for id in std::mem::take(&mut self.raised).into_keys() {
            if let Some(system) = &self.system {
                system.clear(&id);
            }
        }
    }

    /// An answered one is off the screen while its answer travels, and back if that fails.
    fn waiting(&self) -> impl Iterator<Item = &Shown> {
        self.toasts
            .iter()
            .filter(|shown| !self.sending.contains_key(&shown.notification.id))
    }

    /// Off the screen, here and in the system.
    fn take_down(&mut self, id: &str) {
        self.toasts.retain(|shown| shown.notification.id != id);
        if self.raised.remove(id).is_some()
            && let Some(system) = &self.system
        {
            system.clear(id);
        }
    }

    /// The gateway cleared it. An explanation he asked for by answering stays to be read.
    fn cleared(&mut self, id: &str) {
        self.book.cleared(id);
        let explaining = self
            .toasts
            .iter()
            .chain(self.raised.values())
            .any(|shown| shown.notification.id == id && shown.said.is_some());
        if !explaining {
            self.take_down(id);
        }
    }

    fn find(&self, id: &str) -> Option<Notification> {
        self.raised
            .get(id)
            .or_else(|| self.toasts.iter().find(|shown| shown.notification.id == id))
            .map(|shown| &shown.notification)
            .or_else(|| self.book.get(id))
            .cloned()
    }

    pub(crate) fn observation(&self) -> serde_json::Value {
        let seen = |shown: &Shown| {
            serde_json::json!({
                "id": shown.notification.id, "title": shown.notification.shown_title(),
                "body": shown.body(), "answers": shown.answers().len(),
            })
        };
        serde_json::json!({
            "toasts": self.toasts.iter().map(seen).collect::<Vec<_>>(),
            "system": self.raised.values().map(seen).collect::<Vec<_>>(),
            "showing": self.waiting().map(|shown| &shown.notification.id).collect::<Vec<_>>(),
            "sending": self.sending.len(), "focused": self.focused,
        })
    }
}

impl Workspace {
    fn notices_supported(&self) -> bool {
        self.gateway_features.contains(model::FEATURE)
    }

    /// Each frame and on every focus change. A chat on screen in the focused window needs no
    /// notification about it, however he got there.
    pub(crate) fn sync_notices(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.notices.window = window.window_handle().downcast();
        let focused = window.is_window_active();
        let came_back = focused && !self.notices.focused;
        if std::mem::replace(&mut self.notices.focused, focused) != focused {
            cx.notify();
        }
        if !focused || !self.notices_supported() {
            return;
        }
        if came_back {
            self.read_notices(cx);
        }
        let seen = self.notices.book.about(&self.chats_in_view());
        if !seen.is_empty() {
            self.clear_notices(seen, ClearReason::Opened, cx);
        }
    }

    fn chats_in_view(&self) -> Vec<String> {
        if self.boot != Boot::Ready || self.page_covers() || self.screen.open {
            return Vec::new();
        }
        self.visible_chats()
    }

    pub(super) fn notices_connected(&mut self, cx: &mut Context<Self>) {
        if !self.notices_supported() {
            return;
        }
        if self.notices.system.is_none() {
            let (system, events) = OsNotices::start();
            self.notices.system = Some(system);
            cx.spawn(async move |app, cx| {
                while let Ok(heard) = events.recv().await {
                    let Ok(window) = app.update(cx, |app, _| app.notices.window) else {
                        return;
                    };
                    if let Some(window) = window {
                        let _ = window.update(cx, |app, window, cx| {
                            app.notice_heard(heard, window, cx);
                        });
                    }
                }
            })
            .detach();
        }
        let unanswered: Vec<Answer> = self
            .notices
            .sending
            .values()
            .map(|(answer, _)| answer.clone())
            .collect();
        for answer in unanswered {
            self.call(Operation::Notices(Op::Answer(answer.clone())), answer, cx);
        }
        self.read_notices(cx);
    }

    fn read_notices(&mut self, cx: &mut Context<Self>) {
        if !self.notices.refresh.request() {
            return;
        }
        if self.call(Operation::Notices(Op::List), List {}, cx) {
            self.notices.book.reading();
        } else {
            self.notices.refresh.reset();
        }
    }

    /// True: it was ours, whatever it said.
    pub(super) fn notice_event(&mut self, event: &Event, cx: &mut Context<Self>) -> bool {
        if event.kind != model::CHANGED {
            return false;
        }
        if self.notices_supported()
            && let Ok(changed) = serde_json::from_value::<Changed>(event.payload.clone())
        {
            let notification = changed.notification;
            if notification.state == model::State::Open
                && !(self.conclave_supported() && !notification.audience.is_main())
            {
                if let Some(notification) = self.notices.book.opened(notification) {
                    self.remember_notices();
                    self.show_notice(notification, None, cx);
                }
            } else {
                self.notices.cleared(&notification.id);
                self.remember_notices();
            }
            cx.notify();
        }
        true
    }

    fn remember_notices(&self) {
        self.notices.book.store(self.state_dir.as_deref());
    }

    fn show_notice(
        &mut self,
        notification: Notification,
        said: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let id = notification.id.clone();
        if self.notices.focused
            && said.is_none()
            && notification
                .session_id
                .as_ref()
                .is_some_and(|session| self.chats_in_view().contains(session))
        {
            self.clear_notices(vec![id], ClearReason::Opened, cx);
            return;
        }
        self.notices
            .toasts
            .retain(|held| held.notification.id != id);
        let shown = Shown::new(notification, said);
        if let Some(system) = self
            .notices
            .system
            .as_ref()
            .filter(|_| !self.notices.focused)
        {
            system.show(Notice {
                id: id.clone(),
                title: shown.notification.shown_title(),
                body: shown.body().to_owned(),
                buttons: shown
                    .answers()
                    .iter()
                    .map(|choice| Button {
                        id: choice.id.clone(),
                        label: choice.label.clone(),
                    })
                    .collect(),
            });
            self.notices.raised.insert(id, shown);
        } else {
            self.show_toast(shown, cx);
        }
        cx.notify();
    }

    fn show_toast(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.notices.toasts.push(shown);
        self.tick_toasts(cx);
    }

    /// Counts down only what he can see: the ones in view, in a focused window, not under the mouse.
    fn tick_toasts(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.notices.ticking, true) {
            return;
        }
        cx.spawn(async move |app, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let more = app.update(cx, |app, cx| {
                    let notices = &mut app.notices;
                    if notices.focused {
                        let hovered = notices.hovered.clone();
                        for shown in notices.toasts.iter_mut().rev().take(STACK) {
                            let id = &shown.notification.id;
                            if hovered.as_ref() != Some(id) && !notices.sending.contains_key(id) {
                                shown.left = shown.left.saturating_sub(TICK);
                            }
                        }
                        let before = notices.toasts.len();
                        notices.toasts.retain(|shown| !shown.left.is_zero());
                        if notices.toasts.len() != before {
                            cx.notify();
                        }
                    }
                    notices.ticking = !notices.toasts.is_empty();
                    notices.ticking
                });
                if !more.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    fn clear_notices(&mut self, ids: Vec<String>, reason: ClearReason, cx: &mut Context<Self>) {
        for id in &ids {
            self.notices.book.cleared(id);
            self.notices.take_down(id);
        }
        self.remember_notices();
        // One that cannot go out now goes with the next list, which still has it open.
        self.call(Operation::Notices(Op::Clear), Clear { ids, reason }, cx);
        cx.notify();
    }

    fn answer_notice(&mut self, id: &str, choice: String, cx: &mut Context<Self>) {
        // One tap at a time: a second while the first is out could only be told it came late.
        if self.notices.sending.contains_key(id) {
            return;
        }
        let Some(notification) = self.notices.find(id) else {
            return;
        };
        let answer = Answer {
            id: id.to_owned(),
            answer: choice,
            request_id: Uuid::new_v4().to_string(),
        };
        if self.call(
            Operation::Notices(Op::Answer(answer.clone())),
            answer.clone(),
            cx,
        ) {
            self.notices
                .sending
                .insert(id.to_owned(), (answer, notification));
            cx.notify();
        } else {
            self.show_notice(notification, Some(NOT_CONNECTED.into()), cx);
        }
    }

    fn resend_answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let generation = self.connection;
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(RESEND_AFTER).await;
            let _ = app.update(cx, |app, cx| {
                // A new connection has already sent every unanswered tap.
                if app.connection == generation && app.notices.sending.contains_key(&answer.id) {
                    app.call(Operation::Notices(Op::Answer(answer.clone())), answer, cx);
                }
            });
        })
        .detach();
    }

    fn open_notice(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(notification) = self.notices.find(id) else {
            return;
        };
        cx.activate(true);
        window.activate_window();
        if self.boot != Boot::Ready {
            return;
        }
        if let Some(session) = notification.session_id {
            self.open_stored(session, notification.session_name, window, cx);
        } else if let Some(routine) = notification.routine_id {
            self.routines.select(Some(routine));
            if self.visible_page() != Some(Page::Routines) {
                self.show(Overlay::Page(Page::Routines), window, cx);
            }
            self.refresh_routines(true, cx);
        }
        self.clear_notices(vec![id.to_owned()], ClearReason::Opened, cx);
    }

    fn dismiss_notice(&mut self, id: &str, cx: &mut Context<Self>) {
        self.clear_notices(vec![id.to_owned()], ClearReason::Dismissed, cx);
    }

    fn notice_heard(&mut self, heard: Heard, window: &mut Window, cx: &mut Context<Self>) {
        match heard {
            Heard::Open(id) => self.open_notice(&id, window, cx),
            Heard::Chose { id, button } => self.answer_notice(&id, button, cx),
            Heard::Dismissed(id) => {
                if self.notices.raised.contains_key(&id) {
                    self.dismiss_notice(&id, cx);
                }
            }
            Heard::Unshown { id, reason } => {
                eprintln!("No desktop notification, showing it in the window: {reason}");
                if let Some(shown) = self.notices.raised.remove(&id) {
                    self.show_toast(shown, cx);
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn finish_notices(&mut self, op: Op, reply: Reply, cx: &mut Context<Self>) {
        match op {
            Op::Clear => {}
            Op::List => {
                if let Ok(listed) = reply.decode::<List>() {
                    let notices = listed
                        .notifications
                        .into_iter()
                        .filter(|notice| !self.conclave_supported() || notice.audience.is_main())
                        .collect();
                    let result = self.notices.book.listed(notices, clock::now());
                    for id in &result.remove {
                        self.notices.cleared(id);
                    }
                    if !result.again.is_empty() {
                        self.clear_notices(result.again, ClearReason::Dismissed, cx);
                    }
                    self.remember_notices();
                    for notification in result.show {
                        self.show_notice(notification, None, cx);
                    }
                }
                if self.notices.refresh.finished() {
                    self.read_notices(cx);
                }
            }
            // It may have arrived: only the same tap again can tell (contract, section 5).
            Op::Answer(answer) if reply.retryable() => self.resend_answer(answer, cx),
            Op::Answer(answer) => {
                let Some((_, notification)) = self.notices.sending.remove(&answer.id) else {
                    return;
                };
                let said = match reply.decode::<Answer>() {
                    Ok(answered) => {
                        self.notices.book.cleared(&answer.id);
                        self.remember_notices();
                        answered.told()
                    }
                    Err(_) => Some(NOT_ACCEPTED.into()),
                };
                self.notices.take_down(&answer.id);
                if said.is_some() {
                    self.show_notice(notification, said, cx);
                }
            }
        }
        cx.notify();
    }

    /// Bottom right, above the status bar, newest lowest.
    pub(crate) fn notice_layer(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let toasts: Vec<&Shown> = self.notices.waiting().collect();
        if toasts.is_empty() {
            return None;
        }
        let skip = toasts.len().saturating_sub(STACK);
        Some(
            div()
                .absolute()
                // Clear of the file notice, which has the same corner.
                .bottom(px(if self.file_notice_shown() { 92. } else { 48. }))
                .right(px(16.))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(8.))
                .children(
                    toasts
                        .into_iter()
                        .skip(skip)
                        .map(|shown| self.notice_toast(shown, palette, cx)),
                )
                .into_any_element(),
        )
    }

    fn notice_toast(&self, shown: &Shown, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = shown.notification.id.clone();
        let key = |part: &str| format!("{part}/{id}");
        let (open, over, close) = (id.clone(), id.clone(), id.clone());
        let answers = shown.answers();
        div()
            .id(gpui::SharedString::from(key("notice")))
            .relative()
            .occlude()
            .w(px(320.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(12.))
            .rounded(px(12.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .shadow_lg()
            .font_family("Geist")
            .text_color(palette.ink)
            .cursor_pointer()
            .children(probe::region(&self.probe, key("notice"), None))
            // Its buttons leave with it, so a press never takes the keyboard from the composer.
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
            .on_hover(cx.listener(move |app, hovered: &bool, _, _| {
                if *hovered {
                    app.notices.hovered = Some(over.clone());
                } else if app.notices.hovered.as_ref() == Some(&over) {
                    app.notices.hovered = None;
                }
            }))
            .on_click(cx.listener(move |app, _, window, cx| app.open_notice(&open, window, cx)))
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(scaled(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(shown.notification.shown_title()),
                    )
                    .child(
                        button(gpui::SharedString::from(key("notice-close")), "", palette)
                            .relative()
                            .size(px(20.))
                            .flex_none()
                            .px(px(0.))
                            .justify_center()
                            .children(probe::region(&self.probe, key("notice-close"), None))
                            .child(crate::icons::icon("close", palette.muted, 12.))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                cx.stop_propagation();
                                app.dismiss_notice(&close, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(scaled(12.5))
                    .text_color(palette.muted)
                    .child(shown.body().to_owned()),
            )
            .when(!answers.is_empty(), |toast| {
                toast.child(
                    row()
                        .pt(px(6.))
                        .gap(px(6.))
                        .children(answers.iter().map(|choice| {
                            let (id, answer) = (id.clone(), choice.id.clone());
                            let name = format!("notice-{}/{id}", choice.id);
                            button(
                                gpui::SharedString::from(name.clone()),
                                choice.label.clone(),
                                palette,
                            )
                            .relative()
                            .h(px(26.))
                            .px(px(12.))
                            .rounded(px(7.))
                            .text_size(scaled(12.5))
                            .bg(palette.selected)
                            .children(probe::region(&self.probe, name, None))
                            .on_click(cx.listener(
                                move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    app.answer_notice(&id, answer.clone(), cx);
                                },
                            ))
                        })),
                )
            })
            .into_any_element()
    }
}
