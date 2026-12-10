//! Minimal session integration for the transcript-owned reasoning projection.
use super::Tile;
use hermes_desktop_gpui::{transcript::thinking, wire::Message};
use std::time::Instant;

impl Tile {
    /// Tool and reasoning frames can beat admission. Replay them in wire order
    /// after the optimistic user row receives its canonical place in history.
    pub(super) fn flush_transcript_activity(&mut self) {
        for (kind, payload) in std::mem::take(&mut self.live_activity.deferred_tools) {
            match kind.as_str() {
                "reasoning.delta" | "reasoning.available" => {
                    if let Some(text) = payload["text"].as_str() {
                        self.reasoning_delta(text, kind == "reasoning.available");
                    }
                }
                "reasoning.end" => self.finish_reasoning(),
                "tool.progress" | "tool.output" | "tool.delta" => self.tool_output(&payload),
                _ => {
                    if kind == "tool.start" {
                        self.finish_reasoning();
                    }
                    self.live_activity.deferred_tools.push((kind, payload));
                    self.flush_activity_tools();
                }
            }
        }
    }

    pub(super) fn tool_output(&mut self, payload: &serde_json::Value) {
        if hermes_desktop_gpui::transcript::tool::append_output(&mut self.messages, payload) {
            self.reset_activity_list();
        }
    }

    pub(super) fn reasoning_delta(&mut self, text: &str, replace: bool) {
        if text.is_empty() {
            return;
        }
        // Use push_message for a new row so all existing list anchors are spliced
        // in place, rather than resetting follow while the reader is detached.
        if !self
            .messages
            .iter()
            .any(|m| m.thinking_started_at.is_some())
        {
            let mut rows = Vec::new();
            thinking::append(&mut rows, text, replace, Instant::now());
            self.push_message(rows.pop().expect("reasoning row"));
        } else {
            thinking::append(&mut self.messages, text, replace, Instant::now());
            self.reset_activity_list();
        }
    }
    pub(super) fn finish_reasoning(&mut self) {
        if self
            .live_activity
            .deferred_tools
            .iter()
            .any(|(kind, _)| kind.starts_with("reasoning."))
        {
            self.live_activity
                .deferred_tools
                .push(("reasoning.end".into(), serde_json::Value::Null));
        }

        if self
            .messages
            .iter()
            .any(|m| m.thinking_started_at.is_some())
        {
            thinking::finish(&mut self.messages, Instant::now());
            self.reset_activity_list();
        }
    }
}

pub(super) fn has_reasoning(message: &Message) -> bool {
    !message.reasoning_text().trim().is_empty()
}

impl super::Workspace {
    pub(crate) fn toggle_transcript_row(&mut self, id: String, cx: &mut gpui::Context<Self>) {
        let positions: Vec<_> = self
            .tabs
            .iter()
            .map(|t| t.list.logical_scroll_top())
            .collect();
        self.toggle_activity_row(id, cx);
        for (tile, position) in self.tabs.iter().zip(positions) {
            tile.list.scroll_to(position);
        }
    }
}
