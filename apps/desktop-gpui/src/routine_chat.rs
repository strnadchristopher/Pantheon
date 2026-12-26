//! The open job's own chat: which conversation is on its page, and the tile that holds it.
//! Reconciled once a frame against the page and the job on it, so every way in and out of a job
//! (a card, a notice, Escape, another page) ends in the same place.
use super::{Boot, Operation, Overlay, Tile, Workspace, routine_hub::Request};
use crate::pages::Page;
use gpui::{Context, Window};
use hermes_desktop_gpui::{
    gateway::Reply,
    project_board as model,
    routines::{ResolveChat, Source},
};
use std::{cell::Cell, collections::HashMap};

/// The job chat composer's placeholder.
pub(crate) const JOB_HINT: &str = "Ask about this job, or say what to change";

struct Shown {
    job: String,
    key: u64,
    /// The chat that had the keys before this one, and gets them back.
    before: u64,
    running: bool,
    /// Just opened: typing goes to it once it is drawn.
    fresh: bool,
}

#[derive(Default)]
pub(crate) struct Chat {
    sessions: HashMap<String, String>,
    resolving: Option<(String, u64)>,
    token: u64,
    error: Option<(String, String)>,
    shown: Option<Shown>,
    /// The tile made for the conversation. One a person already had open is only borrowed.
    owned: Option<u64>,
    /// On a page too narrow for both, the chat is showing instead of the details.
    pub(super) in_front: bool,
    /// The last frame drew the chat, rather than only the details of a narrow page.
    pub(super) drawn: Cell<bool>,
}

impl Chat {
    pub(super) fn disconnect(&mut self) {
        self.resolving = None;
    }

    pub(super) fn key(&self) -> Option<u64> {
        self.shown.as_ref().map(|shown| shown.key)
    }

    pub(super) fn owns(&self, key: u64) -> bool {
        self.owned == Some(key)
    }

    pub(super) fn error(&self, job: &str) -> Option<&str> {
        self.error
            .as_ref()
            .filter(|(failed, _)| failed == job)
            .map(|(_, why)| why.as_str())
    }
}

impl Workspace {
    pub(super) fn job_chat_supported(&self, source: Source) -> bool {
        source == Source::Cron && self.gateway_features.contains("routine_chat")
    }

    /// The job's chat, while its page is showing.
    pub(crate) fn job_chat_key(&self) -> Option<u64> {
        self.job_chat
            .key()
            .filter(|_| self.visible_page() == Some(Page::Routines))
    }

    pub(crate) fn is_job_chat(&self, key: u64) -> bool {
        self.job_chat.key() == Some(key)
    }

    /// What covers the active chat. A job's page is an overlay that has the chat on it.
    pub(crate) fn chat_overlay(&self) -> Option<Overlay> {
        self.current_overlay().filter(|overlay| {
            *overlay != Overlay::Page(Page::Routines)
                || self.job_chat_key().is_none()
                || !self.job_chat.drawn.get()
        })
    }

    /// The active tile of the sessions, which a job's chat only stands in for.
    pub(super) fn active_under_job_chat(&self) -> u64 {
        self.job_chat
            .shown
            .as_ref()
            .filter(|shown| shown.key == self.active)
            .map_or(self.active, |shown| shown.before)
    }

    fn job_wanting_chat(&self) -> Option<String> {
        if self.visible_page() != Some(Page::Routines) || !self.management_form_closed() {
            return None;
        }
        let id = self.routines.selected.as_ref()?;
        // Offline, the conversation already on the page stays there.
        if self
            .job_chat
            .shown
            .as_ref()
            .is_some_and(|shown| shown.job == *id)
            && self.boot != Boot::Ready
        {
            return Some(id.clone());
        }
        self.routines
            .snapshot
            .as_ref()?
            .routines
            .iter()
            .find(|job| job.id == *id)
            .filter(|job| self.job_chat_supported(job.source))
            .map(|job| job.id.clone())
    }

    pub(crate) fn advance_job_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.job_wanting_chat();
        if let Some(shown) = &self.job_chat.shown
            && (wanted.as_ref() != Some(&shown.job) || self.tile_ref(shown.key).is_none())
        {
            self.release_job_chat(cx);
        }
        let Some(job) = wanted else {
            return;
        };
        if self.job_chat.shown.is_none() {
            if let Some(sid) = self.job_chat.sessions.get(&job).cloned() {
                self.show_job_chat(job, sid, cx);
                window.request_animation_frame();
            } else {
                self.resolve_job_chat(job, cx);
            }
            return;
        }
        let fresh = self
            .job_chat
            .shown
            .as_mut()
            .is_some_and(|shown| std::mem::take(&mut shown.fresh));
        // Unless the person is already using something else on the page.
        if fresh && self.job_chat.drawn.get() && self.overlay_focus.is_focused(window) {
            self.focus_draft(window, cx);
        }
        // A finished reply may have changed the job: the details beside it catch up.
        let running = self
            .job_chat
            .key()
            .and_then(|key| self.tile_ref(key))
            .is_some_and(|tile| tile.running);
        if let Some(shown) = &mut self.job_chat.shown
            && std::mem::replace(&mut shown.running, running)
            && !running
        {
            self.routines.dirty = true;
            self.refresh_routines(true, cx);
        }
    }

    fn resolve_job_chat(&mut self, job: String, cx: &mut Context<Self>) {
        if self.boot != Boot::Ready
            || self.job_chat.error(&job).is_some()
            || self
                .job_chat
                .resolving
                .as_ref()
                .is_some_and(|(asked, _)| *asked == job)
        {
            return;
        }
        self.job_chat.token += 1;
        let token = self.job_chat.token;
        if self.call(
            Operation::Routines(Request::Chat(token)),
            ResolveChat { id: job.clone() },
            cx,
        ) {
            self.job_chat.resolving = Some((job, token));
        } else {
            self.job_chat.error = Some((job, "Offline".into()));
        }
    }

    pub(super) fn finish_job_chat(&mut self, token: u64, reply: Reply, cx: &mut Context<Self>) {
        let Some((job, _)) = self.job_chat.resolving.take_if(|(_, sent)| *sent == token) else {
            return;
        };
        match reply.decode::<ResolveChat>() {
            Ok(found) => {
                self.job_chat.sessions.insert(job, found.session_id);
            }
            Err(reason) => self.job_chat.error = Some((job, model::short(&reason))),
        }
        cx.notify();
    }

    pub(super) fn retry_job_chat(&mut self, cx: &mut Context<Self>) {
        self.job_chat.error = None;
        cx.notify();
    }

    fn show_job_chat(&mut self, job: String, sid: String, cx: &mut Context<Self>) {
        let open = self
            .tabs
            .iter()
            .find(|tile| tile.stored.as_deref() == Some(sid.as_str()))
            .map(|tile| (tile.key, tile.session.is_none()));
        let (key, resume) = if let Some((key, resume)) = open {
            // Let go of a moment ago and still closing: it is this page's again.
            if self.boards.retired.contains(&key) {
                self.boards.retired.retain(|other| *other != key);
                self.job_chat.owned = Some(key);
            }
            (key, resume)
        } else {
            let parked = self
                .parked_drafts
                .iter()
                .position(|draft| draft.stored.as_deref() == Some(sid.as_str()));
            let key = if let Some(index) = parked {
                let saved = self.parked_drafts.remove(index);
                let key = saved.key;
                self.tabs.push(Self::restore_tile(saved, cx));
                key
            } else {
                self.next_tile += 1;
                let mut tile = Tile::new(self.next_tile, cx);
                tile.title = "Job chat".into();
                tile.stored = Some(sid);
                Self::watch_draft(&tile.draft, cx);
                self.tabs.push(tile);
                self.next_tile
            };
            self.job_chat.owned = Some(key);
            (key, true)
        };
        if resume {
            self.resume(key, cx);
        }
        self.activity_open = None;
        self.end_voice(None);
        self.job_chat.shown = Some(Shown {
            job,
            key,
            before: self.active,
            running: false,
            fresh: true,
        });
        self.active = key;
        cx.notify();
    }

    /// Give the keys back to the chat that had them. Unsent words are parked for this one.
    fn release_job_chat(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.job_chat.shown.take() else {
            return;
        };
        self.job_chat.in_front = false;
        if self.active == shown.key {
            self.activity_open = None;
            self.end_voice(None);
            if self.tile_ref(shown.before).is_some() {
                self.active = shown.before;
            }
        }
        if let Some(key) = self.job_chat.owned.take() {
            self.boards.retired.push(key);
            self.settle_active();
            self.retire_board_tiles(cx);
        }
        cx.notify();
    }

    /// Escape on a job's page belongs to what is open in its chat first.
    pub(super) fn job_chat_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.job_chat_key().is_none() || self.chat_overlay().is_some() {
            return false;
        }
        if self.close_composer_menu(window, cx) {
            return true;
        }
        if self.activity_open.is_some() || self.tile().child_session.is_some() {
            self.dismiss(window, cx);
            return true;
        }
        false
    }

    pub(super) fn suggest_job_chat(
        &mut self,
        text: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.job_chat_key().and_then(|key| self.tile_ref(key)) else {
            return;
        };
        tile.draft
            .clone()
            .update(cx, |draft, cx| draft.set_text(text.to_owned(), cx));
        self.focus_draft(window, cx);
        cx.notify();
    }
}
