//! Minimal session integration for the transcript-owned reasoning projection.
use super::Tile;
use gpui::{ListOffset, ListState, Pixels, point, px};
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

    /// Unfolds or folds a value inside a chat's row while everything above it stays put, also for
    /// a reader at the tail. A value folded from its middle, `above` pixels past its top, comes
    /// back with its top where the reader was.
    pub(crate) fn toggle_row_in_place(
        &mut self,
        tile: Option<u64>,
        id: String,
        above: Pixels,
        cx: &mut gpui::Context<Self>,
    ) {
        // Oracle's calls are drawn in its panel, not in the chat's own list.
        let held = tile
            .and_then(|key| self.tile_ref(key))
            .filter(|tile| !self.is_home(tile))
            .map(|tile| (tile.key, place(&tile.list)));
        self.toggle_transcript_row(id, cx);
        if let Some((key, mut top)) = held
            && let Some(tile) = self.tile_ref(key)
        {
            top.offset_in_item = (top.offset_in_item - above).max(px(0.));
            tile.list.scroll_to(top);
        }
    }
}

/// The first row in view and how far into it, spelled out for a list that follows its tail too.
fn place(list: &ListState) -> ListOffset {
    let top = list.logical_scroll_top();
    if top.item_ix < list.item_count() {
        return top;
    }
    let content = -list.scroll_px_offset_for_scrollbar().y;
    let past = content - list.viewport_bounds().size.height;
    if past <= px(1.) {
        return ListOffset::default();
    }
    // The very end would mean following the tail again.
    list.set_offset_from_scrollbar(point(px(0.), px(0.5) - past));
    list.logical_scroll_top()
}
