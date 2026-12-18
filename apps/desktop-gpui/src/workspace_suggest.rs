//! The composer's ghost text. A typed draft is never completed from past
//! prompts: earlier sentences coming back as suggestions was unwanted, so a
//! typed draft shows no ghost. An empty draft can show the predicted next
//! prompt (Settings → Suggest my next message), and dictation's live words own
//! the ghost while the microphone is on. Slash commands and skills complete in
//! their own list (`slash_ui`).
//!
//! Sent prompts are still appended to the profile's shared prompt history
//! (`.hermes_history`), so the CLI's and TUI's Up-arrow recall sees them.
use super::{Operation, Workspace};
use crate::editor::Editor;
use gpui::{Context, Entity};
use hermes_desktop_gpui::prompt_history::AddPromptHistory;

impl Workspace {
    /// The machine and profile this connection serves, as the draft store keys it.
    pub(super) fn prompt_scope(&self) -> Option<String> {
        let identity = self.identity.as_ref()?;
        Some(match &self.launch.remote {
            Some(remote) => format!("{}\n{}", remote.base, identity.profile_id),
            None => identity.profile_id.clone(),
        })
    }

    /// Re-derive a draft's ghost after it changed.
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
        // Only an emptied draft shows a ghost: the predicted next prompt, where the placeholder sits.
        let ghost = if editor.text.is_empty()
            && !editor.is_composing()
            && !tile.slash.open()
            && !tile.running
        {
            self.next_prompt_ghost(tile.session.as_ref().map(|s| s.session_id.as_str()))
        } else {
            None
        };
        draft.update(cx, |editor, cx| {
            if editor.ghost().is_none_or(|ghost| ghost.takeable) {
                editor.set_ghost(ghost, cx);
            }
        });
    }

    /// A prompt the user sent lands in the profile's shared history, as a CLI or
    /// TUI prompt does. The composer never reads it back as a suggestion.
    pub(super) fn remember_prompt(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim();
        if text.is_empty() || self.identity.is_none() {
            return;
        }
        self.call(
            Operation::PromptHistoryAdd,
            AddPromptHistory {
                text: text.to_owned(),
            },
            cx,
        );
    }
}
