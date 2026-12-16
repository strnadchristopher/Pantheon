//! The predicted next prompt in an empty composer (`hermes_desktop_gpui::next_prompt`).
//! It rides the editor's ghost text with an empty base, so it paints where the placeholder
//! would and is never part of the draft: Enter never sends it, Right/End/Tab take it.
use super::{Operation, Workspace};
use crate::editor::Ghost;
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Reply,
    next_prompt::{SuggestNext, Suggestion},
    wire::Event,
    workspace_lifecycle::Boot,
};

impl Workspace {
    /// `message.start` and `message.complete` for tile `key`: forget the old guess, and after a
    /// reply that settled normally ask once for the next one.
    pub(super) fn next_prompt_turn_edge(
        &mut self,
        key: u64,
        event: &Event,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let Some(session) = tile.session.as_ref().map(|s| s.session_id.clone()) else {
            return;
        };
        let draft = tile.draft.clone();
        let quiet = !tile.interrupting && tile.recorder.is_none() && !tile.transcribing;
        self.next_prompts.clear(&session);
        draft.update(cx, |editor, cx| {
            if editor.text.is_empty() && editor.ghost().is_some_and(|ghost| ghost.takeable) {
                editor.set_ghost(None, cx);
            }
        });
        if event.kind != "message.complete"
            || !self.ui_settings.suggest_next
            || self.boot != Boot::Ready
        {
            return;
        }
        let settled = event.text("status") == Some("complete")
            && event.payload["paused"].as_bool() != Some(true)
            && quiet;
        // Only a reply the gateway persisted can be read back; a typed draft wins outright.
        let Some(after) = event.payload["persisted_turn"]["final_assistant_row_id"]
            .as_u64()
            .filter(|&id| id > 0)
            .map(|id| id.to_string())
        else {
            return;
        };
        if !settled || !draft.read(cx).text.is_empty() || !self.next_prompts.begin(&session, &after)
        {
            return;
        }
        if !self.call(
            Operation::SuggestNext {
                session: session.clone(),
                after: after.clone(),
            },
            SuggestNext {
                session_id: session.clone(),
                after: after.clone(),
            },
            cx,
        ) {
            self.next_prompts.failed(&session, &after, "");
        }
    }

    pub(super) fn finish_next_prompt(
        &mut self,
        session: String,
        after: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let answer = match reply.decode::<SuggestNext>() {
            Ok(answer) => answer,
            Err(reason) => {
                self.next_prompts.failed(&session, &after, &reason);
                return;
            }
        };
        let answer = Suggestion {
            session_id: session.clone(),
            after,
            ..answer
        };
        let Some(text) = self.next_prompts.finish(&answer).map(str::to_owned) else {
            return;
        };
        self.paint_next_prompt(&session, text, cx);
    }

    fn paint_next_prompt(&mut self, session: &str, text: String, cx: &mut Context<Self>) {
        let Some(tile) = self.tabs.iter().find(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|s| s.session_id == session)
        }) else {
            return;
        };
        // A turn that started, a draft that was typed or a microphone that opened since the
        // request all outrank the guess.
        if tile.running || tile.recorder.is_some() || tile.transcribing || tile.slash.open() {
            return;
        }
        let draft = tile.draft.clone();
        draft.update(cx, |editor, cx| {
            if editor.text.is_empty() && editor.ghost().is_none_or(|ghost| ghost.takeable) {
                editor.set_ghost(Some(next_ghost(text)), cx);
            }
        });
    }

    /// The guess for `session`, to show again when a draft is emptied.
    pub(super) fn next_prompt_ghost(&self, session: Option<&str>) -> Option<Ghost> {
        if !self.ui_settings.suggest_next {
            return None;
        }
        self.next_prompts
            .current(session?)
            .map(|text| next_ghost(text.to_owned()))
    }

    /// Turning the feature off takes every shown guess away at once.
    pub(crate) fn clear_next_prompt_ghosts(&mut self, cx: &mut Context<Self>) {
        for tile in &self.tabs {
            tile.draft.update(cx, |editor, cx| {
                if editor.text.is_empty() && editor.ghost().is_some_and(|ghost| ghost.takeable) {
                    editor.set_ghost(None, cx);
                }
            });
        }
        self.next_prompts = Default::default();
    }

    pub(crate) fn next_prompt_observation(&self) -> serde_json::Value {
        let tile = self.tile();
        let session = tile.session.as_ref().map(|s| s.session_id.as_str());
        serde_json::json!({
            "enabled": self.ui_settings.suggest_next,
            "unsupported": self.next_prompts.unsupported,
            "suggestion": session.and_then(|s| self.next_prompts.current(s)),
        })
    }
}

fn next_ghost(text: String) -> Ghost {
    Ghost {
        base: String::new(),
        text: text.into(),
        takeable: true,
    }
}
