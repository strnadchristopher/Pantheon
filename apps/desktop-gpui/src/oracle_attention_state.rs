//! Oracle's attention panel (`home_attention`), its state: the feed read from `home.attention`
//! and read again on `home.attention.changed` (never polled), the live activity line from
//! `session.latest` (throttled), and the person's actions on a row: an answer through
//! `home.attention.answer`, a merge or Mark done through the board's own `projects.board.act`,
//! a Done row dismissed through `home.attention.dismiss`, a fold through `home.attention.fold`.
//! Each shows at once and is rolled back with a sentence when refused. Drawing lives in
//! `oracle_attention_ui.rs`, the pure pieces in `hermes_desktop_gpui::oracle_attention`.
use super::{Boot, Operation, Workspace};
use gpui::{Context, FocusHandle, ScrollHandle, Window};
use hermes_desktop_gpui::{
    gateway::Reply,
    live_progress::LiveProgress,
    oracle_attention::{self as model, Act, GroupKey, Primary},
    oracle_overview::Refresh,
    project_board::{self as board_model, Action},
    project_manager::clip,
    tiling::Direction,
    ui_settings::SessionGrouping,
    wire::{Event, SettleMissed, latest_line},
    work,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const ELAPSED_EVERY: Duration = Duration::from_secs(30);
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub(crate) enum Op {
    Read,
    /// The row key acted on.
    Act(String),
    Dismiss(Vec<String>),
    Reviewed(Vec<String>),
    Fold,
}

#[derive(Default)]
pub(crate) struct Attention {
    pub feed: Option<model::Feed>,
    pub error: Option<String>,
    refresh: Refresh,
    backoff: model::Backoff,
    stale: bool,
    pub reads: u64,
    pub overlay: model::Overlay,
    pub lines: model::LiveLines,
    /// What `session.progress` said since the feed was read; `None`: nothing to show any more.
    pub progress: HashMap<String, Option<LiveProgress>>,
    /// A repaint is booked for "Active 3 seconds ago".
    progress_due: bool,
    paint_due: bool,
    /// A repaint is booked, so the elapsed times keep moving while nothing else happens.
    tick_due: bool,
    /// The row the keyboard is on.
    pub selected: Option<String>,
    pub focus: Option<FocusHandle>,
    /// Each project's row order, held while the pointer is over the panel.
    pub held: Option<HashMap<String, Vec<String>>>,
    /// A row whose Merge asks once more before it goes.
    pub confirm_merge: Option<String>,
    /// What Review last opened (for the probe).
    pub reviewed: Option<String>,
    pub scroll: ScrollHandle,
    /// The asks open to their threads, by id.
    pub open: std::collections::BTreeSet<String>,
    /// The answer being written to an agent's ask, in the main agent's chat.
    pub answer: super::ask_card_ui::AskDraft,
}

impl Attention {
    pub(crate) fn loading(&self) -> bool {
        self.refresh.in_flight()
    }

    pub(crate) fn groups(&self) -> Vec<model::ShownGroup> {
        self.feed
            .as_ref()
            .map(|feed| model::shown(feed, &self.overlay, self.held.as_ref()))
            .unwrap_or_default()
    }

    /// Every chat of the feed with its own row, whatever ask it serves.
    pub(crate) fn chats(&self) -> Vec<model::Shown> {
        self.feed
            .as_ref()
            .map(|feed| model::shown_chats(feed, &self.overlay))
            .unwrap_or_default()
    }

    /// Whether any chat has progress to show.
    fn progressing(&self) -> bool {
        let rows = (self.feed.iter().flat_map(|feed| &feed.groups))
            .flat_map(|group| &group.projects)
            .flat_map(|project| &project.rows);
        self.progress.values().any(Option::is_some)
            || rows.into_iter().any(|row| row.progress.is_some())
    }

    /// The asks as shown, when the gateway lists them that way.
    pub(crate) fn asks(&self) -> Option<Vec<model::Shown>> {
        self.feed.as_ref()?.headline.as_ref()?;
        Some(
            self.groups()
                .into_iter()
                .flat_map(|group| group.projects)
                .flat_map(|project| project.rows)
                .collect(),
        )
    }

    /// Where the sidebar files each chat, with its row: its part of an ask says when it is Ready for Review.
    pub(crate) fn placed(&self) -> HashMap<String, model::Shown> {
        let mut placed: HashMap<String, model::Shown> = self
            .chats()
            .into_iter()
            .filter_map(|shown| Some((shown.row.session_id.clone()?, shown)))
            .collect();
        for ask in self.asks().unwrap_or_default() {
            let Some(item) = &ask.row.work else { continue };
            for part in &item.parts {
                let Some(session) = part.row.session_id.clone() else {
                    continue;
                };
                let shown = placed.entry(session).or_insert_with(|| model::Shown {
                    row: part.row.clone(),
                    group: part.key(),
                    ..ask.clone()
                });
                if item.many() {
                    shown.group = part.key();
                } else {
                    *shown = ask.clone();
                }
            }
        }
        placed
    }

    /// What waits on the person, as shown (an answered row no longer counts).
    pub(crate) fn needs_you(&self) -> usize {
        self.groups().first().map_or(0, model::ShownGroup::count)
    }

    fn row(&self, key: &str) -> Option<model::Row> {
        self.feed.as_ref()?.row(key).map(|(_, _, row)| row.clone())
    }

    fn project_name(&self, key: &str) -> String {
        self.feed
            .as_ref()
            .and_then(|feed| feed.row(key))
            .map(|(_, project, _)| project.to_owned())
            .unwrap_or_default()
    }
}

impl Workspace {
    /// Oracle's pane shows the attention panel: the gateway announces the feed.
    pub(crate) fn attention_supported(&self) -> bool {
        self.overview_supported()
            && match self.runtime {
                Some(_) => self.gateway_features.contains(model::FEATURE),
                None => self.home.offered.attention,
            }
    }

    // --- reading -----------------------------------------------------------------------------

    pub(crate) fn read_attention(&mut self, cx: &mut Context<Self>) {
        if self.home.attention.focus.is_none() {
            self.home.attention.focus = Some(cx.focus_handle());
        }
        if !self.attention_supported() || self.boot != Boot::Ready {
            return;
        }
        self.home.attention.stale = false;
        if self.home.attention.backoff.waiting() || !self.home.attention.refresh.request() {
            return;
        }
        if !self.call(
            Operation::Attention(Op::Read),
            model::ReadAttention {
                work: self.gateway_features.contains(work::FEATURE),
                ..Default::default()
            },
            cx,
        ) {
            self.home.attention.refresh.reset();
            self.home.attention.error = Some("Offline".into());
        }
    }

    fn finish_read(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let reply = reply.decode::<model::ReadAttention>();
        let attention = &mut self.home.attention;
        if reply.is_ok() {
            attention.backoff.reset();
        }
        match reply {
            Ok(feed) if feed.not_modified => {
                if let Some(feed) = &attention.feed {
                    attention.overlay.settle(feed, Instant::now());
                }
            }
            Ok(feed) => {
                let feed = feed.cleaned();
                attention.overlay.settle(&feed, Instant::now());
                // The feed reads each running row's newest line itself.
                attention.lines.clear();
                attention.progress.clear();
                if attention
                    .confirm_merge
                    .as_ref()
                    .is_some_and(|key| feed.row(key).is_none())
                {
                    attention.confirm_merge = None;
                }
                attention.feed = Some(feed);
                attention.error = None;
                attention.reads += 1;
            }
            Err(reason) => {
                attention.error = Some(board_model::short(&reason));
                self.read_attention_later(cx);
            }
        }
        self.follow_ask(cx);
        let attention = &mut self.home.attention;
        if attention.refresh.finished() {
            self.read_attention(cx);
        }
        cx.notify();
    }

    /// The read failed: try again after a wait, and send none before it.
    fn read_attention_later(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let until = self.home.attention.backoff.failed(now);
        let generation = self.connection;
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(until - now).await;
            let _ = app.update(cx, |app, cx| {
                if app.connection == generation && app.home.attention.backoff.due(until) {
                    app.attention_changed(cx);
                }
            });
        })
        .detach();
    }

    /// Something on screen is grouped by the feed: Oracle's list, or the sidebar's chats.
    fn attention_wanted(&self) -> bool {
        self.oracle_view()
            || self.tabs.iter().any(|tile| self.is_home(tile))
            || self.ui_settings.session_grouping == SessionGrouping::Status
    }

    /// The feed may have changed: read now if anything shows it, else when it next does.
    fn attention_changed(&mut self, cx: &mut Context<Self>) {
        if self.attention_wanted() {
            self.read_attention(cx);
        } else {
            self.home.attention.stale = true;
        }
    }

    pub(crate) fn retry_attention(&mut self, cx: &mut Context<Self>) {
        self.home.attention.error = None;
        self.home.attention.backoff.skip();
        self.read_attention(cx);
        cx.notify();
    }

    /// `home.attention.changed` (true: handled) and `session.latest` (the live line; the event
    /// still goes on to the sidebar and any tile showing that chat).
    pub(super) fn attention_event(&mut self, event: &Event, cx: &mut Context<Self>) -> bool {
        match event.kind.as_str() {
            model::CHANGED => {
                let profile = event.text("profile_id");
                if let (Some(profile), Some(identity)) = (profile, self.identity.as_ref())
                    && profile != identity.profile_id
                {
                    return true;
                }
                self.attention_changed(cx);
                true
            }
            "session.latest"
                if self.attention_supported() && self.home.attention.feed.is_some() =>
            {
                if let Some((session, line)) = latest_line(event)
                    && self.home.attention.lines.push(session, line)
                    && !self.home.attention.paint_due
                {
                    self.home.attention.paint_due = true;
                    let wait = self.home.attention.lines.wait(Instant::now());
                    let generation = self.connection;
                    cx.spawn(async move |app, cx| {
                        cx.background_executor().timer(wait).await;
                        let _ = app.update(cx, |app, cx| {
                            app.home.attention.paint_due = false;
                            if app.connection == generation
                                && app.home.attention.lines.flush(Instant::now())
                                && app.oracle_view()
                            {
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                false
            }
            "session.progress" => {
                if self.home.attention.feed.is_some()
                    && let Some(session) = event.text("session_id")
                {
                    let said = event.payload.get("progress").cloned().unwrap_or_default();
                    let said = serde_json::from_value(said).unwrap_or_default();
                    self.home
                        .attention
                        .progress
                        .insert(session.to_owned(), said);
                    // While a line shows progress the panel repaints each second anyway.
                    if !self.home.attention.progress_due && self.oracle_view() {
                        cx.notify();
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// A (re)connected gateway: read again when anything shows the feed.
    pub(crate) fn attention_connected(&mut self, cx: &mut Context<Self>) {
        self.home.attention.refresh.reset();
        self.home.attention.backoff.reset();
        self.home.attention.stale = true;
        if self.attention_wanted() {
            self.read_attention(cx);
        }
    }

    /// Nothing out will answer: actions in flight read as refused, folds wait for the next read.
    pub(super) fn attention_disconnected(&mut self, cx: &mut Context<Self>) {
        let attention = &mut self.home.attention;
        attention.refresh.reset();
        attention.backoff.reset();
        attention.stale = true;
        attention.paint_due = false;
        let now = Instant::now();
        let pending: Vec<(String, Act)> = attention
            .overlay
            .actions
            .iter()
            .filter(|(_, action)| action.outcome == model::Outcome::Pending)
            .map(|(key, action)| (key.clone(), action.act.clone()))
            .collect();
        for (key, act) in pending {
            attention
                .overlay
                .refused(&key, model::refusal(&act, "offline"), now);
        }
        self.follow_ask(cx);
    }

    /// Before layout: a stale feed is read once anything shows it.
    pub(super) fn advance_attention(&mut self, cx: &mut Context<Self>) {
        if self.home.attention.stale && self.attention_wanted() && self.boot == Boot::Ready {
            self.read_attention(cx);
        }
        // Elapsed times read in minutes: while the panel shows, one repaint each half minute.
        if self.oracle_view()
            && self.home.attention.feed.is_some()
            && !std::mem::replace(&mut self.home.attention.tick_due, true)
        {
            cx.spawn(async move |app, cx| {
                cx.background_executor().timer(ELAPSED_EVERY).await;
                let _ = app.update(cx, |app, cx| {
                    app.home.attention.tick_due = false;
                    if app.oracle_view() {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.tick_progress(cx);
    }

    /// "Active 3 seconds ago" counts seconds: one repaint each second while a line on screen says so.
    pub(crate) fn tick_progress(&mut self, cx: &mut Context<Self>) {
        if !self.oracle_view()
            || self.home.attention.progress_due
            || !self.home.attention.progressing()
        {
            return;
        }
        self.home.attention.progress_due = true;
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(PROGRESS_EVERY).await;
            let _ = app.update(cx, |app, cx| {
                app.home.attention.progress_due = false;
                if app.oracle_view() {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn finish_attention(&mut self, op: Op, reply: Reply, cx: &mut Context<Self>) {
        match op {
            Op::Read => return self.finish_read(reply, cx),
            Op::Fold => {
                // A refused fold still holds here; the next read says what every client sees.
                let _ = reply.decode::<model::Fold>();
            }
            Op::Dismiss(keys) => {
                let result = reply.decode::<model::Dismiss>().map(|_| ());
                self.settle_rows(keys, &Act::Dismiss, result);
            }
            Op::Reviewed(keys) => {
                let result = reply.decode::<work::Reviewed>().map(|_| ());
                self.settle_rows(keys, &Act::Reviewed, result);
            }
            Op::Act(key) => {
                let act = self
                    .home
                    .attention
                    .overlay
                    .actions
                    .get(&key)
                    .map(|action| action.act.clone());
                let result = match act {
                    Some(Act::Answer { .. }) => reply
                        .decode::<model::Answer>()
                        .map(|answered| answered.status),
                    // The list re-reads the card; only a refusal matters here.
                    Some(_) => match reply {
                        Reply::Refused(reason) => Err(reason),
                        _ => Ok("resolved".to_owned()),
                    },
                    None => Ok(String::new()),
                };
                match (result, act) {
                    // Answered in the chat or on another client first: say so, and let the
                    // read that follows put the row where it is now.
                    (Ok(status), _) if status == "already_resolved" => {
                        let overlay = &mut self.home.attention.overlay;
                        overlay.given.remove(&key);
                        overlay.refused(&key, model::ALREADY_ANSWERED.into(), Instant::now());
                    }
                    (Ok(_), act) => {
                        self.home.attention.overlay.applied(&key, Instant::now());
                        if matches!(act, Some(Act::Answer { .. })) {
                            self.recheck_answer(key, cx);
                        }
                    }
                    (Err(reason), Some(act)) => {
                        let why = model::refusal(&act, &reason);
                        self.home
                            .attention
                            .overlay
                            .refused(&key, why, Instant::now());
                    }
                    (Err(_), None) => {}
                }
            }
        }
        self.follow_ask(cx);
        // Read what is true now; a push follows too, but this answer is the person's own.
        self.read_attention(cx);
        cx.notify();
    }

    /// One answer for several rows.
    fn settle_rows(&mut self, keys: Vec<String>, act: &Act, result: Result<(), String>) {
        let (now, overlay) = (Instant::now(), &mut self.home.attention.overlay);
        for key in keys {
            match &result {
                Ok(()) => overlay.applied(&key, now),
                Err(reason) => overlay.refused(&key, model::refusal(act, reason), now),
            }
        }
    }

    /// An accepted answer hides its question only so long: a gateway still asking then is right.
    fn recheck_answer(&mut self, key: String, cx: &mut Context<Self>) {
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(model::ANSWER_HELD).await;
            let _ = app.update(cx, |app, cx| {
                if app.home.attention.overlay.actions.contains_key(&key) {
                    app.read_attention(cx);
                }
            });
        })
        .detach();
    }

    // --- the person's actions ----------------------------------------------------------------

    fn begin(&mut self, key: &str, act: Act, cx: &mut Context<Self>) -> bool {
        if self.boot != Boot::Ready {
            return false;
        }
        let revision = self
            .home
            .attention
            .feed
            .as_ref()
            .map(|feed| feed.revision.clone())
            .unwrap_or_default();
        let begun = self
            .home
            .attention
            .overlay
            .begin(key, act, &revision, Instant::now());
        if begun {
            cx.notify();
        }
        begun
    }

    /// An action that could not be sent is refused on its row.
    fn refuse_offline(&mut self, key: &str, act: &Act) {
        let why = model::refusal(act, "offline");
        self.home
            .attention
            .overlay
            .refused(key, why, Instant::now());
    }

    /// Approve, Deny, or one of a question's choices.
    pub(crate) fn attention_answer(
        &mut self,
        key: String,
        choice: model::Choice,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.home.attention.row(&key) else {
            return;
        };
        let Some(ask) = row.ask.clone() else { return };
        let (Some(session), Some(prompt), Some(generation)) = (
            ask.session_id.clone().or(row.session_id.clone()),
            ask.prompt_id.clone(),
            ask.execution_generation,
        ) else {
            return;
        };
        let approval = ask.kind == model::AskKind::Approval;
        let deny = approval && model::denies(&choice);
        let label = if approval {
            match choice.id.as_str() {
                "deny" => "Denied".to_owned(),
                "once" => "Approved".to_owned(),
                _ => choice.label.clone(),
            }
        } else {
            format!("Answered “{}”", clip(&choice.label, 40))
        };
        let act = Act::Answer { label, deny };
        if !self.begin(&key, act.clone(), cx) {
            return;
        }
        self.home.attention.overlay.given.insert(
            key.clone(),
            model::Given {
                prompt: prompt.clone(),
                choice: choice.clone(),
            },
        );
        let params = model::Answer {
            session_id: session,
            execution_generation: generation,
            prompt_id: prompt,
            kind: if approval { "approval" } else { "clarify" },
            choice: approval.then(|| choice.id.clone()),
            answer: (!approval).then(|| choice.id.clone()),
        };
        if !self.call(Operation::Attention(Op::Act(key.clone())), params, cx) {
            self.refuse_offline(&key, &act);
        }
        self.follow_ask(cx);
    }

    /// Merge asks once more on the row ("Merge PR #41 into main?"), then goes through the
    /// board's own merge at the head and base the row shows.
    pub(crate) fn attention_merge(&mut self, key: String, cx: &mut Context<Self>) {
        if self.home.attention.confirm_merge.as_deref() != Some(key.as_str()) {
            self.home.attention.confirm_merge = Some(key);
            cx.notify();
            return;
        }
        self.home.attention.confirm_merge = None;
        let Some(row) = self.home.attention.row(&key) else {
            return;
        };
        let (Some(card), Some(pr)) = (
            row.card.clone(),
            row.ask.as_ref().and_then(|ask| ask.pr.clone()),
        ) else {
            return;
        };
        if !pr.merge_ready() || !self.begin(&key, Act::Merge, cx) {
            return;
        }
        self.card_act(key, card, Action::Merge, Some(pr), cx);
    }

    pub(crate) fn attention_cancel_merge(&mut self, cx: &mut Context<Self>) {
        if self.home.attention.confirm_merge.take().is_some() {
            cx.notify();
        }
    }

    /// Finished work the person has read: the board's Mark done.
    pub(crate) fn attention_mark_done(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(card) = self.home.attention.row(&key).and_then(|row| row.card) else {
            return;
        };
        if self.begin(&key, Act::MarkDone, cx) {
            self.card_act(key, card, Action::Complete, None, cx);
        }
    }

    /// "Looks good": the person has seen these results.
    pub(crate) fn attention_reviewed(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        let (mut ids, mut begun) = (Vec::new(), Vec::new());
        for key in keys {
            let item = self.home.attention.row(&key).and_then(|row| row.work);
            if let Some(item) = item.filter(|item| item.key() == GroupKey::Review)
                && self.begin(&key, Act::Reviewed, cx)
            {
                ids.push(item.id.clone());
                begun.push(key);
            }
        }
        if ids.is_empty() {
            return;
        }
        if !self.call(
            Operation::Attention(Op::Reviewed(begun.clone())),
            work::Reviewed { ids },
            cx,
        ) {
            for key in begun {
                self.refuse_offline(&key, &Act::Reviewed);
            }
        }
    }

    /// Everything Ready for Review. A pull request still waiting to be merged stays.
    pub(crate) fn attention_review_all(&mut self, cx: &mut Context<Self>) {
        let keys = self
            .home
            .attention
            .asks()
            .unwrap_or_default()
            .into_iter()
            .filter(|shown| model::primary(&shown.row) == Primary::Reviewed && !shown.pending)
            .map(|shown| shown.row.key)
            .collect();
        self.attention_reviewed(keys, cx);
    }

    /// Show or hide the threads of an ask.
    pub(crate) fn toggle_ask(&mut self, id: &str, cx: &mut Context<Self>) {
        let open = &mut self.home.attention.open;
        if !open.remove(id) {
            open.insert(id.to_owned());
        }
        cx.notify();
    }

    /// An approval nobody answered in time: ask for it again, or let it go (`approval.missed`).
    pub(crate) fn attention_missed(&mut self, key: String, act: Act, cx: &mut Context<Self>) {
        let Some(row) = self.home.attention.row(&key) else {
            return;
        };
        let Some((session, prompt)) = row.missed() else {
            return;
        };
        if !self.begin(&key, act.clone(), cx) {
            return;
        }
        let params = SettleMissed {
            session_id: session.to_owned(),
            prompt_id: prompt.to_owned(),
            action: if act == Act::AskAgain {
                "ask_again"
            } else {
                "dismiss"
            },
        };
        if !self.call(Operation::Attention(Op::Act(key.clone())), params, cx) {
            self.refuse_offline(&key, &act);
        }
    }

    fn card_act(
        &mut self,
        key: String,
        card: model::CardRef,
        action: Action,
        pr: Option<model::Pr>,
        cx: &mut Context<Self>,
    ) {
        let act = if action == Action::Merge {
            Act::Merge
        } else {
            Act::MarkDone
        };
        let params = board_model::ActOnCard {
            project_id: card.project_id,
            id: card.id,
            revision: card.revision,
            action,
            expected_head_sha: pr.as_ref().map(|pr| pr.head_sha.clone()),
            expected_base: pr.as_ref().map(|pr| pr.base.clone()),
            model: None,
            provider: None,
        };
        if !self.call(Operation::Attention(Op::Act(key.clone())), params, cx) {
            self.refuse_offline(&key, &act);
        }
    }

    /// Done rows leave the list here and on every client, until they finish again.
    pub(crate) fn attention_dismiss(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready {
            return;
        }
        let rows: Vec<model::DismissRow> = keys
            .iter()
            .filter_map(|key| {
                let row = self.home.attention.row(key)?;
                (row.dismissible && !self.home.attention.overlay.in_flight(key)).then(|| {
                    model::DismissRow {
                        key: row.key,
                        since: row.since,
                    }
                })
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let keys: Vec<String> = rows.iter().map(|row| row.key.clone()).collect();
        // An ask goes with every thread that served it.
        let threads = |key: &String| self.home.attention.row(key).and_then(|row| row.work);
        let served: Vec<model::DismissRow> = (keys.iter().filter_map(threads))
            .flat_map(|item| item.parts.clone())
            .map(|part| model::DismissRow {
                key: part.row.key,
                since: part.row.since,
            })
            .collect();
        let mut rows = rows;
        rows.extend(served.into_iter().filter(|row| !keys.contains(&row.key)));
        for key in &keys {
            self.begin(key, Act::Dismiss, cx);
        }
        if self
            .home
            .attention
            .selected
            .as_ref()
            .is_some_and(|key| keys.contains(key))
        {
            self.home.attention.selected = None;
        }
        if !self.call(
            Operation::Attention(Op::Dismiss(keys.clone())),
            model::Dismiss { rows },
            cx,
        ) {
            for key in keys {
                self.refuse_offline(&key, &Act::Dismiss);
            }
        }
    }

    /// Every Done row the panel shows.
    pub(crate) fn attention_dismiss_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<String> = self
            .home
            .attention
            .groups()
            .into_iter()
            .filter(|group| group.key == GroupKey::Done)
            .flat_map(|group| group.projects)
            .flat_map(|project| project.rows)
            .filter(|shown| shown.row.dismissible && !shown.pending)
            .map(|shown| shown.row.key)
            .collect();
        self.attention_dismiss(keys, cx);
    }

    /// A group (`needs_you`) or a project in it (`needs_you:<project>`) folds or opens, here at
    /// once and on every client through the gateway.
    pub(crate) fn attention_fold(&mut self, key: String, collapsed: bool, cx: &mut Context<Self>) {
        self.home
            .attention
            .overlay
            .folds
            .insert(key.clone(), collapsed);
        if self.boot == Boot::Ready {
            self.call(
                Operation::Attention(Op::Fold),
                model::Fold { key, collapsed },
                cx,
            );
        }
        cx.notify();
    }

    /// Open the row's chat over the panel, Oracle's conversation still beside it. A row with no
    /// chat yet (a board task that has not started) is only selected.
    pub(crate) fn attention_open(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.home.attention.row(&key) else {
            return;
        };
        self.home.attention.selected = Some(key.clone());
        let Some(session) = row.session_id else {
            cx.notify();
            return;
        };
        let context = self.home.attention.project_name(&key);
        self.open_oracle_thread(session, row.title, context, window, cx);
    }

    /// Review: a pull request opens in the browser; a file opens in the viewer over its chat.
    pub(crate) fn attention_review(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = self.home.attention.row(&key).and_then(|row| row.review) else {
            return self.attention_open(key, window, cx);
        };
        if review.is_pr() {
            cx.open_url(&review.target);
            self.home.attention.reviewed = Some(review.target);
            return;
        }
        self.attention_open(key, window, cx);
        if self.home.overview.thread.is_some()
            && let Some(tile) = self.boards.shown
        {
            self.open_artifact(tile, review.target.clone(), cx);
            self.home.attention.reviewed = Some(review.target);
        }
    }

    /// The row's primary action (the filled button, and Ctrl+Enter on the selected row).
    pub(crate) fn attention_primary(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.home.attention.row(&key) else {
            return;
        };
        if self.home.attention.overlay.in_flight(&key) {
            return;
        }
        match model::primary(&row) {
            Primary::Choice(choice) => self.attention_answer(key, choice, cx),
            Primary::Merge => self.attention_merge(key, cx),
            Primary::MarkDone => self.attention_mark_done(key, cx),
            Primary::Reviewed => self.attention_reviewed(vec![key], cx),
            Primary::Review => self.attention_review(key, window, cx),
            Primary::AskAgain => self.attention_missed(key, Act::AskAgain, cx),
            Primary::Dismiss => self.attention_dismiss(vec![key], cx),
            Primary::Answer | Primary::Open => self.attention_open(key, window, cx),
        }
    }

    // --- the keyboard ------------------------------------------------------------------------

    pub(crate) fn attention_step(&mut self, down: bool, cx: &mut Context<Self>) {
        let rows = model::keyboard_rows(&self.home.attention.groups());
        let next = model::step(&rows, self.home.attention.selected.as_deref(), down);
        if next != self.home.attention.selected {
            self.home.attention.selected = next;
            self.home.attention.confirm_merge = None;
            cx.notify();
        }
    }

    /// Ctrl+Alt+Right gives the panel the keys (shown first if it was hidden) and Ctrl+Alt+Left
    /// gives them back. True: Oracle's view took the move, so no chat under it moves.
    pub(crate) fn attention_move(
        &mut self,
        direction: Direction,
        swap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.attention_supported() || !self.oracle_view() || self.home.overview.thread.is_some()
        {
            return false;
        }
        let focused = self.attention_focused(window);
        match direction {
            Direction::Right if !swap && !focused => {
                if let Some(focus) = self.home.attention.focus.clone() {
                    self.reveal_pane(super::manager::Pane::Oracle, cx);
                    focus.focus(window);
                    if self.home.attention.selected.is_none() {
                        self.attention_step(true, cx);
                    }
                    self.attention_scroll_to_selected();
                    cx.notify();
                }
            }
            Direction::Left if !swap && focused => self.attention_escape(window, cx),
            _ => {}
        }
        true
    }

    /// `Cancel` (Escape) while the panel has the keys. True: handled.
    pub(crate) fn attention_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.attention_focused(window) {
            return false;
        }
        self.attention_escape(window, cx);
        true
    }

    /// Escape in the panel: the keys go back to Oracle's composer.
    pub(crate) fn attention_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.home.attention.confirm_merge = None;
        self.home.attention.selected = None;
        if let Some(tile) = self.home.saved.key.and_then(|key| self.tile_ref(key)) {
            let focus = tile.draft.read(cx).focus.clone();
            focus.focus(window);
        }
        cx.notify();
    }

    /// The pointer is over the panel: rows hold their places until it leaves.
    pub(crate) fn attention_hover(&mut self, over: bool, cx: &mut Context<Self>) {
        let attention = &mut self.home.attention;
        match (over, attention.held.is_some()) {
            (true, false) => {
                attention.held = Some(model::order_of(&attention.groups()));
            }
            (false, true) => {
                attention.held = None;
                cx.notify();
            }
            _ => {}
        }
    }

    pub(crate) fn attention_focused(&self, window: &Window) -> bool {
        (self.home.attention.focus.as_ref()).is_some_and(|focus| focus.is_focused(window))
    }

    pub(crate) fn attention_observation(&self) -> serde_json::Value {
        let attention = &self.home.attention;
        let now = crate::status_stack_ui::epoch_seconds();
        let groups: Vec<serde_json::Value> = attention
            .groups()
            .iter()
            .map(|group| {
                serde_json::json!({
                    "key": group.key.id(),
                    "label": group.key.label(),
                    "count": group.count(),
                    "collapsed": group.collapsed,
                    "projects": group.projects.iter().map(|project| serde_json::json!({
                        "key": project.key,
                        "name": project.name,
                        "collapsed": project.collapsed,
                        "rows": project.rows.iter().map(|shown| {
                            let line = self.attention_line(&shown.row);
                            serde_json::json!({
                                "key": shown.row.key,
                                "title": shown.row.title,
                                "line": line,
                                "waiting": shown.row.waiting_on.and_then(|kind| kind.label()),
                                "ask": shown.row.ask.as_ref().map(|ask| format!("{:?}", ask.kind).to_lowercase()),
                                "checks": shown.row.ask.as_ref().and_then(|ask| ask.pr.as_ref()).map(|pr| pr.checks.id()),
                                "dots": shown.row.work.as_ref().map(|item| item.dots().0.iter().map(|key| key.id()).collect::<Vec<_>>()),
                                "pending": shown.pending,
                                "refused": shown.refused,
                                "elapsed": model::elapsed(shown.row.since, now),
                            })
                        }).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::json!({
            "supported": self.attention_supported(),
            "loaded": attention.feed.is_some(),
            "loading": attention.loading(),
            "reads": attention.reads,
            "error": attention.error,
            "needsYou": attention.needs_you(),
            "headline": attention.feed.as_ref().and_then(|feed| feed.headline.clone()),
            "open": attention.open,
            "selected": attention.selected,
            "held": attention.held.is_some(),
            "confirmMerge": attention.confirm_merge,
            "reviewed": attention.reviewed,
            "groups": groups,
        })
    }

    /// A row's second line now: a running row's live line, else the feed's.
    pub(crate) fn attention_line(&self, row: &model::Row) -> String {
        if row.state == "running"
            && matches!(row.line_kind.as_str(), "action" | "thinking")
            && let Some(line) = row
                .session_id
                .as_deref()
                .and_then(|sid| self.home.attention.lines.line(sid))
        {
            return line.to_owned();
        }
        row.line.clone()
    }
}
