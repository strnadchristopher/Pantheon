//! The composer's past-prompt suggestion, the CLI's history auto-suggest:
//! dim ghost text after the draft, taken with Right or End (see `Editor`).
//! Candidates are this chat's own prompts, newest first, then the profile's
//! shared prompt history. The cache is bound to one machine and profile.
use super::{Operation, Workspace};
use crate::editor::{Editor, Ghost};
use gpui::{Context, Entity};
use hermes_desktop_gpui::{
    gateway::Reply,
    prompt_history::{AddPromptHistory, ListPromptHistory, suggest},
};
use std::time::Instant;

impl Workspace {
    /// The machine and profile this connection serves, as the draft store keys it.
    pub(super) fn prompt_scope(&self) -> Option<String> {
        let identity = self.identity.as_ref()?;
        Some(match &self.launch.remote {
            Some(remote) => format!("{}\n{}", remote.base, identity.profile_id),
            None => identity.profile_id.clone(),
        })
    }

    /// Re-derive a draft's suggestion after it changed.
    pub(super) fn suggestion_changed(&mut self, draft: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(tile) = self.tabs.iter().find(|tile| &tile.draft == draft) else {
            return;
        };
        // Dictation's live words own the ghost while the microphone is on.
        if tile.recorder.is_some() || tile.transcribing {
            super::dictation::paint_live_words(tile, cx);
            return;
        }
        let editor = draft.read(cx);
        let text = editor.text.clone();
        let active = !text.trim().is_empty() && !editor.is_composing() && !tile.slash.open();
        let ghost = if active {
            let chat: Vec<_> = tile
                .messages
                .iter()
                .rev()
                .filter(|row| row.role == "user" && row.display_kind.is_none() && !row.archived)
                .map(|row| row.text_str())
                .collect();
            suggest(
                &text,
                chat.iter()
                    .map(|text| text.as_ref())
                    .chain(self.prompt_history.entries()),
            )
            .map(|rest| Ghost {
                base: text,
                text: rest.into(),
                takeable: true,
            })
        } else if text.is_empty() && !editor.is_composing() && !tile.slash.open() && !tile.running {
            // An emptied draft shows the predicted next prompt again, where the placeholder sits.
            self.next_prompt_ghost(tile.session.as_ref().map(|s| s.session_id.as_str()))
        } else {
            None
        };
        if active {
            self.read_prompt_history(cx);
        }
        draft.update(cx, |editor, cx| {
            if editor.ghost().is_none_or(|ghost| ghost.takeable) {
                editor.set_ghost(ghost, cx);
            }
        });
    }

    fn read_prompt_history(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.prompt_scope() else {
            return;
        };
        self.prompt_history.bind(&scope);
        if !self.prompt_history.due(Instant::now()) {
            return;
        }
        self.prompt_history.begin_read();
        if !self.call(
            Operation::PromptHistory(scope.clone()),
            ListPromptHistory {},
            cx,
        ) {
            self.prompt_history
                .finish_read(&scope, None, Instant::now());
        }
    }

    pub(super) fn prompt_history_read(
        &mut self,
        scope: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        // An owner without the method (or a refused principal) leaves only this chat's prompts.
        let entries = reply
            .decode::<ListPromptHistory>()
            .ok()
            .map(|reply| reply.entries);
        self.prompt_history
            .finish_read(&scope, entries, Instant::now());
        // The draft was typed before the history arrived: suggest from it now, not on the next key.
        if let Some(draft) = self.tile_ref(self.active).map(|tile| tile.draft.clone()) {
            self.suggestion_changed(&draft, cx);
        }
    }

    /// A prompt the user sent: it completes at once here and lands in the
    /// profile's shared history, as a CLI or TUI prompt does.
    pub(super) fn remember_prompt(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(scope) = self.prompt_scope() else {
            return;
        };
        self.prompt_history.bind(&scope);
        if let Some(text) = self.prompt_history.remember(text) {
            self.call(Operation::PromptHistoryAdd, AddPromptHistory { text }, cx);
        }
    }
}
