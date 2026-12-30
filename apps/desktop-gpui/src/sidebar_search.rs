//! The sidebar's search field: one field above the chat list that searches every stored chat on
//! the gateway (`session.list` with a query, the same read History uses) and shows the results in
//! place of the list. Typing waits a moment before asking; Escape or the clear button returns to
//! the ordinary list. Pinned chats that match lead the results.
use super::Workspace;
use crate::{
    editor::Editor,
    probe,
    shell_widgets::tooltip_with,
    theme::Palette,
    ui::{button, muted, row},
};
use gpui::{prelude::*, *};
use std::time::Duration;

/// Typing settles before the gateway is asked.
const SEARCH_AFTER: Duration = Duration::from_millis(220);
const QUERY_CHARS: usize = 200;

/// The sidebar's own search field: typing searches every stored chat on the gateway and the list
/// shows the results in place.
pub(crate) struct SidebarSearch {
    pub(crate) input: Entity<Editor>,
    /// The query the sidebar's results answer ("" shows the ordinary list).
    query: String,
    /// Counts edits, so only the last one asks the gateway.
    token: u64,
}

impl SidebarSearch {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            input: cx.new(|cx| Editor::new(cx, "Search chats", true)),
            query: String::new(),
            token: 0,
        }
    }
}

/// What the field's text asks for: trimmed and bounded; empty shows the ordinary list.
pub(crate) fn sidebar_query(text: &str) -> String {
    text.trim().chars().take(QUERY_CHARS).collect()
}

impl Workspace {
    pub(super) fn sidebar_search_changed(&mut self, cx: &mut Context<Self>) {
        let editor = self.sidebar_search.input.read(cx);
        if editor.is_composing() {
            return;
        }
        let query = sidebar_query(&editor.text);
        if query == self.sidebar_search.query {
            return;
        }
        self.sidebar_search.query = query.clone();
        self.sidebar_search.token += 1;
        cx.notify();
        if query.is_empty() {
            return;
        }
        let token = self.sidebar_search.token;
        let generation = self.connection;
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(SEARCH_AFTER).await;
            let _ = app.update(cx, |app, cx| {
                // Only the newest text asks, and only on the connection it was typed for.
                if app.sidebar_search.token == token && app.connection == generation {
                    app.run_history_search(Some(query), false, cx);
                }
            });
        })
        .detach();
    }

    /// Whether the list shows search results now.
    pub(crate) fn sidebar_searching(&self) -> bool {
        !self.sidebar_search.query.is_empty()
    }

    pub(crate) fn clear_sidebar_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_search.input.update(cx, |editor, cx| {
            editor.set_text(String::new(), cx);
            editor.focus.focus(window);
        });
        self.sidebar_search.query.clear();
        self.sidebar_search.token += 1;
        cx.notify();
    }

    /// The field, under New chat and directly above Home and Projects.
    pub(crate) fn sidebar_search_field(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        crate::ui::tint_editor(&self.sidebar_search.input, palette, cx);
        let searching = self.sidebar_searching();
        row()
            .id("sidebar-search")
            .relative()
            .h(px(32.))
            .pl(px(10.))
            .pr(px(4.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(palette.ink.opacity(if palette.dark { 0.05 } else { 0.04 }))
            .children(probe::region(&self.probe, "sidebar-search", None))
            .child(crate::icons::icon("search", palette.muted, 14.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .child(self.sidebar_search.input.clone()),
            )
            .when(searching, |field| {
                field.child(
                    button("sidebar-search-clear", "", palette)
                        .relative()
                        .size(px(24.))
                        .px(px(0.))
                        .rounded(px(6.))
                        .justify_center()
                        .children(probe::region(&self.probe, "sidebar-search-clear", None))
                        .child(crate::icons::icon("close", palette.muted, 12.))
                        .tooltip(tooltip_with("Clear search", Some("Esc"), palette))
                        .on_click(
                            cx.listener(|app, _, window, cx| app.clear_sidebar_search(window, cx)),
                        ),
                )
            })
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && app.sidebar_searching() {
                    cx.stop_propagation();
                    app.clear_sidebar_search(window, cx);
                }
            }))
            .into_any_element()
    }

    /// The results, in the list's place. Results for an older query are not shown as current.
    pub(crate) fn sidebar_search_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let note = |text: String| {
            muted(text, palette)
                .flex_none()
                .px(px(10.))
                .py(px(8.))
                .text_size(px(12.))
                .into_any_element()
        };
        let current = self.history.query == self.sidebar_search.query;
        if !current || (self.history.loading && self.history.rows.is_empty()) {
            return vec![note("Searching…".into())];
        }
        if let Some(error) = &self.history.error {
            return vec![note(format!("Search failed. {error}"))];
        }
        if self.history.rows.is_empty() {
            return vec![note(format!(
                "No chats match “{}”.",
                self.sidebar_search.query
            ))];
        }
        let mut rows = vec![
            muted("Results", palette)
                .relative()
                .children(probe::region(&self.probe, "group-Results", None))
                .flex_none()
                .h(px(26.))
                .px(px(10.))
                .pt(px(4.))
                .text_size(px(12.))
                .into_any_element(),
        ];
        rows.extend(self.session_rows(true, palette, cx));
        rows
    }

    pub(crate) fn sidebar_search_observation(
        &self,
        window: &Window,
        cx: &App,
    ) -> serde_json::Value {
        serde_json::json!({
            "text": self.sidebar_search.input.read(cx).text,
            "query": self.sidebar_search.query,
            "current": self.history.query == self.sidebar_search.query,
            "loading": self.history.loading,
            "results": self.history.rows.len(),
            "focused": self.sidebar_search.input.read(cx).focus.is_focused(window),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::sidebar_query;

    #[test]
    fn the_query_is_trimmed_and_bounded() {
        assert_eq!(sidebar_query("  launch email \n"), "launch email");
        assert_eq!(sidebar_query("   "), "");
        assert_eq!(sidebar_query(&"é".repeat(500)).chars().count(), 200);
    }
}
