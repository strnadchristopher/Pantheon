//! The transcript: one row per message, tool run, prompt or notice (`render_thread_entry`), and the
//! cached `ThreadView` that scrolls them. Message text and markdown are drawn in `ui.rs`.

use super::*;
use crate::scrollbar::Scrollbar;
use hermes_desktop_gpui::user_images;

impl Workspace {
    /// The transcript scroller. It renders inside a cached [`ThreadView`], so keystrokes
    /// in the composer (which only dirty the editor) do not rebuild every message.
    pub(crate) fn thread_column(
        &self,
        key: u64,
        list_state: ListState,
        pane_focus: FocusHandle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = self.palette_for(window.appearance());
        let selection = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .unwrap()
            .selection
            .clone();
        let focus = selection.read(cx).focus.clone();
        let offset = list_state.logical_scroll_top();
        let faded = list_state.max_offset_for_scrollbar().height > px(0.)
            && (offset.item_ix > 0 || offset.offset_in_item > px(0.));
        let blank = selection.clone();
        let release = selection.clone();
        let release_outside = selection.clone();
        let keys = list_state.clone();
        let app = cx.entity();
        let workspace = app.clone();
        div()
            .id(("thread", key as usize))
            .relative()
            .overflow_hidden()
            .track_focus(&focus)
            .on_key_down(move |event, window, cx| {
                let keystroke = &event.keystroke;
                let modifiers = &event.keystroke.modifiers;
                let copy = ((modifiers.control || modifiers.platform)
                    && event.keystroke.key == "c")
                    || (modifiers.control && event.keystroke.key == "insert");
                let state = selection.read(cx);
                if copy && !modifiers.alt && state.anchor != state.end {
                    selection.update(cx, |_, cx| cx.emit(CopySelection));
                    cx.stop_propagation();
                    return;
                }
                // A focused transcript reads from the keyboard, to its very top.
                let page = (window.viewport_size().height * 0.8).max(px(40.));
                match keystroke.key.as_str() {
                    "home" => {
                        keys.scroll_to(ListOffset {
                            item_ix: 0,
                            offset_in_item: px(0.),
                        });
                        app.update(cx, |app, cx| app.read_to_start(key, cx));
                    }
                    "end" => keys.scroll_to(ListOffset {
                        item_ix: keys.item_count(),
                        offset_in_item: px(0.),
                    }),
                    "pageup" => keys.scroll_by(-page),
                    "pagedown" => keys.scroll_by(page),
                    "up" => keys.scroll_by(px(-48.)),
                    "down" => keys.scroll_by(px(48.)),
                    _ => return,
                }
                window.refresh();
                cx.stop_propagation();
            })
            .w_full()
            .flex_1()
            .min_h_0()
            // Text blocks claim their own presses; a press on blank transcript
            // space drops a stale selection and keeps the pane's shortcuts.
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if !event.modifiers.shift {
                    blank.update(cx, |s, cx| {
                        if s.anchor.is_some() || s.menu.is_some() {
                            s.clear();
                            cx.notify();
                        }
                    });
                }
                pane_focus.focus(window)
            })
            .capture_any_mouse_up(move |event, _, cx| {
                if event.button == MouseButton::Left && release.read(cx).dragging {
                    let release = release.clone();
                    // Complete after child dispatch so text links still receive their click.
                    cx.defer(move |cx| release.update(cx, |s, _| s.dragging = false));
                }
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                release_outside.update(cx, |s, _| s.dragging = false);
            })
            .when(self.active == key, |thread| {
                thread.children(probe::region(&self.probe, "transcript-viewport", None))
            })
            .child(Scrollbar::list(
                "transcript-scroll",
                &list_state,
                palette,
                transcript_edge::Scope {
                    content: gpui::list(
                        list_state.clone(),
                        cx.processor(move |app, ix, window, cx| {
                            app.render_thread_item(key, ix, window, cx)
                        }),
                    )
                    .size_full()
                    .into_any_element(),
                    list: list_state.clone(),
                    joined: Box::new(move |cx| {
                        workspace
                            .read(cx)
                            .tile_ref(key)
                            .map_or(0, |tile| tile.older.prepended)
                    }),
                },
            ))
            .when(faded, |thread| {
                thread.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(40.))
                        .children(probe::region(&self.probe, "transcript-top-fade", None)),
                )
            })
    }

    /// The plugin boards a message's directives mount, by block index.
    fn native_boards(
        &self,
        blocks: &[crate::markdown::MdBlock],
        tile: &Tile,
        palette: Palette,
        probe: Option<&probe::Probe>,
        cx: &mut Context<Self>,
    ) -> Vec<(usize, Div)> {
        blocks
            .iter()
            .enumerate()
            .filter_map(|(ix, block)| {
                let crate::markdown::MdBlock::NativeDirective { name, resource, .. } = block else {
                    return None;
                };
                self.native_directive(name, resource, tile.stored.clone(), palette, probe, cx)
                    .map(|board| (ix, board))
            })
            .collect()
    }

    pub(super) fn render_thread_item(
        &mut self,
        key: u64,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(entry) = self
            .tabs
            .iter()
            .find(|tile| tile.key == key)
            .and_then(|tile| tile.thread_item_at(ix))
        else {
            return div().into_any_element();
        };
        let author = self
            .tile_ref(key)
            .filter(|tile| tile.showing_conclave())
            .and_then(|tile| {
                let fallback = || tile.stored.as_deref().map(|id| self.home_header(id));
                let header = match entry {
                    crate::workspace::ThreadItem::Message(index) => {
                        let message = &tile.messages[index];
                        message
                            .header
                            .clone()
                            .or_else(|| (message.role != "user").then(fallback).flatten())
                            .map(|header| ("conclave-author", index, header))
                    }
                    crate::workspace::ThreadItem::Stream => {
                        fallback().map(|header| ("conclave-reply", 0, header))
                    }
                    _ => None,
                }?;
                Some(self.thread_row_tight(self.conclave_author(
                    tile,
                    header.0,
                    header.1,
                    &header.2,
                    self.palette_for(window.appearance()),
                    cx,
                )))
            });
        // The first item keeps clear of the stage's top edge (and its scroll fade), so the
        // transcript's top reads in full. A row that older ones will join above gets no such
        // room: losing it when they land would move the page under the reader.
        let first = ix == 0
            && self
                .tile_ref(key)
                .is_some_and(|tile| tile.older.cursor.is_none());
        if first || author.is_some() {
            let inner = self.render_thread_entry(key, entry, window, cx);
            return column()
                .w_full()
                .when(first, |item| item.pt(px(14.)))
                .children(author)
                .child(inner)
                .into_any_element();
        }
        self.render_thread_entry(key, entry, window, cx)
    }

    pub(super) fn render_thread_entry(
        &mut self,
        key: u64,
        entry: crate::workspace::ThreadItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette_for(window.appearance());
        let Some(tile) = self.tile_ref(key) else {
            return div().into_any_element();
        };
        let main_chat = self.is_home(tile) && !tile.showing_conclave();
        let palette = if main_chat {
            palette.main_chat()
        } else {
            palette
        };
        let entering = main_chat
            .then(|| self.entrance(tile, &entry, window))
            .flatten();
        let probe = (tile.key == self.active)
            .then_some(self.probe.as_ref())
            .flatten();
        let inner = match entry {
            crate::workspace::ThreadItem::Updates => self.upstream_briefing(key, palette, cx),
            crate::workspace::ThreadItem::Message(msg_ix) => {
                let item = &tile.messages[msg_ix];
                if tile.showing_conclave() && item.role == "tool" {
                    return self.thread_row(self.conclave_sent(tile, msg_ix, palette, cx));
                }
                if item.role == hermes_desktop_gpui::voice::ROLE {
                    // Display-only: what a live call said that is not the agent's answer.
                    let line = self.spoken_row(msg_ix, item, palette, probe);
                    let last = tile
                        .messages
                        .get(msg_ix + 1)
                        .is_none_or(|next| next.role != hermes_desktop_gpui::voice::ROLE);
                    return if last {
                        self.thread_row(line)
                    } else {
                        self.thread_row_tight(line)
                    };
                }
                let manager = self.is_manager_tile(tile.key);
                if manager && let Some(task) = transcript::TaskNotice::from_message(item) {
                    let card = self.task_notice_card(msg_ix, task, manager, palette, cx);
                    return self.thread_row(card);
                }
                // Home holds only messages: a notice shows as its words, or not at all.
                let worded = if self.is_home(tile) {
                    use hermes_desktop_gpui::oracle_overview::{HomeRow, home_row};
                    let reads = if main_chat {
                        hermes_desktop_gpui::main_chat::row(item)
                    } else {
                        home_row(item)
                    };
                    match reads {
                        HomeRow::Message => None,
                        HomeRow::Quiet => return div().into_any_element(),
                        HomeRow::Words(text) => {
                            let mut shown =
                                hermes_desktop_gpui::wire::Message::plain("assistant", text);
                            shown.timestamp = item.timestamp;
                            Some(shown)
                        }
                    }
                } else {
                    None
                };
                let conclave_words = (tile.showing_conclave())
                    .then(|| {
                        let (_, text) = hermes_desktop_gpui::agent_messages::agent_message(item)?;
                        let mut row = item.clone();
                        row.content = None;
                        row.original_text = None;
                        row.text = Some(text);
                        Some(row)
                    })
                    .flatten();
                let item = conclave_words.as_ref().or(worded.as_ref()).unwrap_or(item);
                // The message with its words replaced, rendered plain.
                let plain = |text: String, palette: Palette, cx: &App| {
                    let mut shown = item.clone();
                    shown.text = Some(text);
                    shown.content = None;
                    shown.original_text = None;
                    render_message(
                        &shown,
                        None,
                        palette,
                        probe,
                        self.highlighting.as_ref().map(|model| (model, cx)),
                        None,
                        Default::default(),
                    )
                };
                // What Oracle told a Project Manager on the person's behalf, labelled as Oracle's.
                if let Some(text) = hermes_desktop_gpui::oracle_overview::oracle_handoff(item) {
                    let bubble = plain(text.clone(), palette, cx);
                    return self.thread_row(self.oracle_handoff_row(
                        msg_ix,
                        &text,
                        bubble,
                        came_through(item, msg_ix, palette, probe),
                        self.turn_shown(tile),
                        palette,
                    ));
                }
                // What another project agent sent this thread: in that agent's colour, linked to it.
                if let Some((sender, text)) =
                    hermes_desktop_gpui::agent_messages::agent_message(item)
                    && !tile.showing_conclave()
                {
                    let tinted = crate::agent_message_ui::tinted(&sender, palette);
                    let bubble = plain(text.clone(), tinted, cx);
                    let came = came_through(item, msg_ix, palette, probe);
                    let running = self.turn_shown(tile);
                    return self.thread_row(self.agent_message_row(
                        tile.key, msg_ix, sender, &text, bubble, came, running, palette, cx,
                    ));
                }
                // Thinking reads as its own row (open per the Expand thinking
                // setting); each tool call as one quiet explanation line
                // ("Read the Home directory") that unfolds its details.
                let step = hermes_desktop_gpui::praxis::step_at(
                    &tile.messages,
                    msg_ix,
                    self.turn_shown(tile),
                );
                let step_only =
                    item.role == "tool" || (item.text_str().trim().is_empty() && step.is_some());
                if step_only {
                    let Some(step) = step else {
                        return div().into_any_element();
                    };
                    let (body, end) = match step.kind {
                        hermes_desktop_gpui::praxis::Kind::Thinking => {
                            (self.thinking_row(key, msg_ix, item, palette, cx), msg_ix)
                        }
                        hermes_desktop_gpui::praxis::Kind::Tool => {
                            // A settled group's later calls have no rows of
                            // their own: this row carries every call's line.
                            let group = if hermes_desktop_gpui::activity_state::group_tools(
                                &tile.messages,
                                msg_ix,
                                self.turn_shown(tile),
                            ) {
                                hermes_desktop_gpui::activity_state::tool_group_indices(
                                    &tile.messages,
                                    msg_ix,
                                )
                            } else {
                                vec![msg_ix]
                            };
                            let end = group.last().copied().unwrap_or(msg_ix).max(msg_ix);
                            let lines: Vec<AnyElement> = group
                                .into_iter()
                                .filter_map(|index| {
                                    hermes_desktop_gpui::praxis::step_at(
                                        &tile.messages,
                                        index,
                                        self.turn_shown(tile),
                                    )
                                })
                                .map(|step| self.tool_line(key, &step, &tile.messages, palette, cx))
                                .collect();
                            (column().w_full().children(lines).into_any_element(), end)
                        }
                    };
                    // The last step before the reply keeps the turn gap.
                    return if hermes_desktop_gpui::praxis::next_is_step(&tile.messages, end) {
                        self.thread_row_tight(body)
                    } else {
                        self.thread_row(body)
                    };
                }
                let animate = !main_chat
                    && msg_ix >= tile.animated_from
                    && matches!(item.role.as_str(), "user" | "assistant");
                if transcript::is_machine_notice(item) {
                    // Same inset as tool rows: activity lines share one left edge.
                    return column()
                        .w_full()
                        .px(px(16.))
                        .py(px(8.))
                        .children(probe.map(|p| p.region("transcript-background-result", None)))
                        .children(probe.map(|p| p.region("activity-result", None)))
                        .child(crate::activity_rows::render_background_result(
                            item, &palette, probe, cx,
                        ))
                        .into_any_element();
                }
                let cached = (worded.is_none()
                    && matches!(item.role.as_str(), "assistant" | "user"))
                .then(|| tile.parsed_blocks(msg_ix));
                let blocks = cached.as_deref().map_or(&[][..], Vec::as_slice);
                let native = self
                    .native_boards(blocks, tile, palette, probe, cx)
                    .into_iter()
                    .collect();
                let rendered = render_message(
                    item,
                    cached.as_deref().map(Vec::as_slice),
                    palette,
                    probe,
                    self.highlighting.as_ref().map(|model| (model, &**cx)),
                    Some((&tile.selection, msg_ix, &**cx)),
                    native,
                );
                let actions = (matches!(item.role.as_str(), "user" | "assistant")
                    && !item.text_str().is_empty())
                .then(|| {
                    let user = item.role == "user";
                    let source = item.text();
                    // Each action refuses by itself while the chat is being read again.
                    let enabled = !self.turn_shown(tile) && !item.archived && item.row_id.is_some();
                    let mut came = came_through(item, msg_ix, palette, probe);
                    let mut actions = row()
                        .gap(px(2.))
                        .h(px(crate::ui::ACTIONS_ROW))
                        .items_center()
                        .when(user, |row| row.justify_end())
                        .opacity(0.)
                        .group_hover("message", |s| s.opacity(1.))
                        .children(
                            probe.map(|p| p.region(format!("message-actions/{msg_ix}"), None)),
                        )
                        // The person's own row ends at the right edge, so its time leads.
                        .when(user, |row| row.children(came.take()))
                        .child(
                            message_action_button(
                                ("message-copy", msg_ix),
                                "copy",
                                "Copy",
                                palette,
                            )
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
                                cx.stop_propagation();
                            }),
                        )
                        .children(came);
                    if enabled {
                        if user {
                            actions =
                                actions
                                    .child(
                                        message_action_button(
                                            ("message-edit", msg_ix),
                                            "edit",
                                            "Edit",
                                            palette,
                                        )
                                        .children(probe.map(|p| {
                                            p.region(format!("message-edit/{msg_ix}"), None)
                                        }))
                                        .on_click(
                                            cx.listener(move |app, _, window, cx| {
                                                app.edit_message(key, msg_ix, window, cx);
                                                cx.stop_propagation();
                                            }),
                                        ),
                                    )
                                    .child(
                                        message_action_button(
                                            ("message-fork", msg_ix),
                                            "fork",
                                            "Fork into a new chat",
                                            palette,
                                        )
                                        .children(probe.map(|p| {
                                            p.region(format!("message-fork/{msg_ix}"), None)
                                        }))
                                        .on_click(
                                            cx.listener(move |app, _, _, cx| {
                                                app.fork_message(key, msg_ix, cx);
                                                cx.stop_propagation();
                                            }),
                                        ),
                                    );
                        } else {
                            actions = actions.child(
                                message_action_button(
                                    ("message-retry", msg_ix),
                                    "retry",
                                    "Retry",
                                    palette,
                                )
                                .children(
                                    probe
                                        .map(|p| p.region(format!("message-retry/{msg_ix}"), None)),
                                )
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        app.retry_message(key, msg_ix, cx);
                                        cx.stop_propagation();
                                    },
                                )),
                            );
                        }
                    }
                    actions
                });
                // "Enhanced": what the model got, one quiet click away.
                let enhanced = self.enhanced_text(item);
                let enhanced_open =
                    enhanced.is_some() && self.pantheon.enhanced_open.contains(&(key, msg_ix));
                let sent_panel = enhanced.clone().filter(|_| enhanced_open).map(|sent| {
                    row().w_full().justify_end().child(
                        column()
                            .min_w_0()
                            .max_w_full()
                            .gap(px(4.))
                            .mt(px(6.))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(10.))
                            .bg(palette.hover)
                            .relative()
                            .children(
                                probe.map(|p| p.region(format!("enhanced-text/{msg_ix}"), None)),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(11.5))
                                    .text_color(palette.muted)
                                    .child("Sent to the model"),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(13.))
                                    .line_height(crate::theme::scaled(19.))
                                    .text_color(palette.ink.opacity(0.72))
                                    .child(sent),
                            ),
                    )
                });
                let footer: Option<AnyElement> = match (enhanced.is_some(), actions) {
                    (true, actions) => Some(
                        row()
                            .h(px(28.))
                            .gap(px(4.))
                            .justify_end()
                            .children(actions)
                            .child(
                                div()
                                    .id(("message-enhanced", msg_ix))
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .h(px(24.))
                                    .px(px(6.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(palette.muted)
                                    .hover(move |s| s.bg(palette.hover))
                                    .children(probe.map(|p| {
                                        p.region(format!("message-enhanced/{msg_ix}"), None)
                                    }))
                                    .child(crate::icons::icon("sparkle", palette.muted, 12.))
                                    .child("Enhanced")
                                    .tooltip(crate::shell_widgets::tooltip(
                                        if enhanced_open {
                                            "Hide the sent text"
                                        } else {
                                            "Show the text sent to the model"
                                        },
                                        palette,
                                    ))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.stop_propagation();
                                        let open = &mut app.pantheon.enhanced_open;
                                        if !open.remove(&(key, msg_ix)) {
                                            open.insert((key, msg_ix));
                                        }
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    ),
                    (false, actions) => actions.map(IntoElement::into_any_element),
                };
                let chat_line = (item.role == "assistant")
                    .then(|| {
                        let parsed;
                        let blocks = if worded.is_some() {
                            parsed = crate::markdown::parse_assistant(&item.text());
                            &parsed[..]
                        } else {
                            blocks
                        };
                        crate::workspace::session_links::chat_line(
                            blocks,
                            tile.stored.as_deref(),
                            msg_ix,
                            palette,
                            probe,
                            cx,
                        )
                    })
                    .flatten();
                let reasoning = step
                    .filter(|step| step.kind == hermes_desktop_gpui::praxis::Kind::Thinking)
                    .map(|_| self.thinking_row(key, msg_ix, item, palette, cx));
                let rendered = div().w_full().child(
                    div()
                        .id(("message", msg_ix))
                        .group("message")
                        .relative()
                        .w_full()
                        .children(
                            probe.map(|p| p.region(format!("transcript-message/{msg_ix}"), None)),
                        )
                        .children(chat_line)
                        .children(reasoning)
                        .child(rendered)
                        .children(sent_panel)
                        .children(footer),
                );
                if animate {
                    div().w_full().child(
                        rendered.with_animation(
                            ("msg-in", msg_ix),
                            Animation::new(std::time::Duration::from_millis(180))
                                .with_easing(ease_out_quint()),
                            |el, t| el.opacity(t).mt(px(6. * (1. - t))),
                        ),
                    )
                } else {
                    rendered
                }
            }
            crate::workspace::ThreadItem::PendingSubmission => {
                match self.pending_submission_row(tile, palette, cx) {
                    Some(row) => row,
                    None => return div().into_any_element(),
                }
            }
            crate::workspace::ThreadItem::Stream => {
                let revealed = tile.revealed_stream();
                let visible = tile.shown_stream(revealed).to_owned();
                let live = self.turn_shown(tile) || !tile.reveal.done(&tile.stream);
                // A reference still arriving would paint its raw id, then jump to a title.
                let visible = if live {
                    hermes_desktop_gpui::session_ref::settled_prefix(&visible)
                } else {
                    &visible
                };
                let blocks = crate::markdown::parse_live(visible, !live);
                // The reveal starts a frame after the reply does. Until it shows a letter the working
                // line keeps its place, or the transcript drops a line and jumps back.
                if blocks.is_empty()
                    && tile.tool.is_none()
                    && let Some(label) = self.working_label(tile, palette)
                {
                    return self.thread_row(label.into_any_element());
                }
                // A board pasted mid-stream mounts as soon as its tag line ends.
                let native = self
                    .native_boards(&blocks, tile, palette, probe, cx)
                    .into_iter()
                    .map(|(ix, board)| {
                        let region = probe.map(|p| p.region("stream-plugin-block", None));
                        (ix, board.children(region))
                    })
                    .collect();
                let chat_line = crate::workspace::session_links::chat_line(
                    &blocks,
                    tile.stored.as_deref(),
                    tile.messages.len(),
                    palette,
                    probe,
                    cx,
                );
                div()
                    .relative()
                    .w_full()
                    .children(chat_line)
                    .child(render_stream_message(
                        &blocks,
                        &tile.reveal.tail_alphas(),
                        palette,
                        probe,
                        self.highlighting.as_ref().map(|model| (model, &**cx)),
                        Some((&tile.selection, tile.messages.len(), &**cx)),
                        native,
                    ))
                    .when(main_chat, |reply| {
                        reply.child(self.reply_room(tile, palette, cx))
                    })
            }
            crate::workspace::ThreadItem::Outbox(index) => {
                match self.outbox_row(tile, index, palette, cx) {
                    Some(row) => row,
                    None => return div().into_any_element(),
                }
            }
            // Drawn in the room under the reply's words.
            crate::workspace::ThreadItem::Working
                if main_chat && !tile.interrupting && self.stream_has_words(tile) =>
            {
                return div().into_any_element();
            }
            crate::workspace::ThreadItem::Working if self.is_home(tile) && !tile.interrupting => {
                self.steps_row(tile, palette, cx)
            }
            crate::workspace::ThreadItem::Working => match self.working_label(tile, palette) {
                Some(label) => label,
                None => return div().into_any_element(),
            },
        };
        self.thread_row(entering_row(inner, entering))
    }

    /// The lines a finished reply ends with have their room from its first words, so finishing
    /// moves nothing. The steps still running use that room meanwhile.
    fn reply_room(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .w_full()
            .h(px(crate::ui::DURATION_ROW + crate::ui::ACTIONS_ROW))
            .when(tile.has_working_item() && !tile.interrupting, |room| {
                room.child(self.steps_row(tile, palette, cx))
            })
    }

    /// Whether the reply being written shows any words yet, rather than the working line.
    fn stream_has_words(&self, tile: &Tile) -> bool {
        let revealed = tile.revealed_stream();
        let visible = hermes_desktop_gpui::session_ref::settled_prefix(tile.shown_stream(revealed));
        tile.has_stream_item() && !crate::markdown::parse_live(visible, false).is_empty()
    }

    /// How this row of the main chat is drawn, while it arrives.
    fn entrance(
        &self,
        tile: &Tile,
        entry: &crate::workspace::ThreadItem,
        window: &Window,
    ) -> Option<hermes_desktop_gpui::main_chat::Entrance> {
        let entrance = tile.arrivals.entrance(
            tile.newest_role(entry)?,
            std::time::Instant::now(),
            crate::shell_widgets::reduced_motion(),
        )?;
        window.request_animation_frame();
        Some(entrance)
    }

    /// A message on its way to the gateway, or one that failed and can be retried or edited.
    fn pending_submission_row(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let key = tile.key;
        let text = tile
            .optimistic
            .as_ref()
            .map(|send| send.text.clone())
            .or_else(|| tile.submission.pending().map(|sent| sent.text.clone()));
        let Some(text) = text else {
            return None;
        };
        let mut message = Message::plain("user", text);
        if let Some(send) = &tile.optimistic {
            user_images::attach(&mut message, &send.attachments);
        }
        let failed = tile
            .optimistic
            .as_ref()
            .is_some_and(|send| send.needs_person());
        let status = if failed {
            "Send failed"
        } else if tile.optimistic.as_ref().is_some_and(|send| send.waiting()) {
            "Waiting to send"
        } else {
            "Sending…"
        };
        Some(
            column()
                .w_full()
                .items_end()
                .relative()
                .children(probe::region(
                    &self.probe,
                    if failed {
                        "composer-send-failed"
                    } else {
                        "composer-send-pending"
                    },
                    None,
                ))
                .child(
                    render_message(
                        &message,
                        None,
                        palette,
                        None,
                        None,
                        // Past the messages and the live reply, which take the keys before it.
                        Some((&tile.selection, tile.messages.len() + 1, &**cx)),
                        Default::default(),
                    )
                    .w_full(),
                )
                .child(
                    row()
                        .gap(px(6.))
                        .px(px(12.))
                        .text_size(crate::theme::scaled(11.))
                        .when(!failed, |cue| {
                            cue.absolute().right(px(12.)).bottom(px(-14.))
                        })
                        .child(muted(status, palette).text_size(crate::theme::scaled(11.)))
                        .when_some(
                            tile.optimistic
                                .as_ref()
                                .filter(|send| !send.attachment_names.is_empty()),
                            |cue, send| {
                                cue.child(
                                    muted(send.attachment_names.join(" · "), palette)
                                        .text_size(crate::theme::scaled(11.))
                                        .max_w(px(180.))
                                        .truncate(),
                                )
                            },
                        )
                        .when(failed, |actions| {
                            actions
                                .child(
                                    button("retry-send", "Retry", palette)
                                        .relative()
                                        .children(probe::region(
                                            &self.probe,
                                            "composer-send-retry",
                                            None,
                                        ))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.retry_optimistic_send(key, cx)
                                        })),
                                )
                                .child(
                                    button("edit-send", "Edit", palette)
                                        .relative()
                                        .children(probe::region(
                                            &self.probe,
                                            "composer-send-edit",
                                            None,
                                        ))
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.edit_optimistic_send(key, window, cx)
                                        })),
                                )
                        }),
                )
                .when(failed, |bubble| {
                    bubble.children(tile.notice.clone().map(|notice| {
                        muted(notice, palette)
                            .text_size(crate::theme::scaled(11.))
                            .max_w(px(420.))
                            .px(px(12.))
                    }))
                }),
        )
    }

    /// A message held in the outbox: its delivery status and what can be done about it.
    fn outbox_row(
        &self,
        tile: &Tile,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let key = tile.key;
        use hermes_desktop_gpui::drafts::OutboxDelivery;
        let Some(entry) = tile.outbox.get(index) else {
            return None;
        };
        // A steer or queued message already has its bubble above the reply. While its files
        // upload, only its status and actions show here.
        let bubble = entry.busy.is_some() && tile.shows_recent(&entry.text);
        if bubble && entry.files.is_empty() {
            return None;
        }
        let status = match entry.delivery {
            _ if let Some(why) = entry.kept => why.status(),
            OutboxDelivery::Queued | OutboxDelivery::Failed { .. } if tile.waits_for_usage() => {
                "Waiting for usage"
            }
            OutboxDelivery::Queued
                if tile
                    .images
                    .iter()
                    .any(|image| image.error.is_some() && entry.files.contains(&image.id)) =>
            {
                "Attachment upload failed"
            }
            OutboxDelivery::Queued => hermes_desktop_gpui::drafts::held_status(
                self.boot == Boot::Ready,
                !entry.files.is_empty(),
                tile.submission.recovery().is_some()
                    || tile
                        .optimistic
                        .as_ref()
                        .is_some_and(|send| send.needs_person()),
            ),
            OutboxDelivery::Sending => "Sending…",
            OutboxDelivery::Sent => "Sent",
            OutboxDelivery::Failed {
                retry_on_attach: true,
            } => "Waiting to send",
            OutboxDelivery::Failed { .. } => "Delivery unconfirmed",
        };
        Some(
            column()
                .items_end()
                .when(!bubble, |column| {
                    let mut message = Message::plain("user", entry.text.clone());
                    user_images::attach(&mut message, &entry.attachments);
                    column.child(render_message(
                        &message,
                        None,
                        palette,
                        None,
                        None,
                        Some((&tile.selection, tile.messages.len() + 2 + index, &**cx)),
                        Default::default(),
                    ))
                })
                .child(
                    row()
                        .gap(px(4.))
                        .child(muted(status, palette))
                        .when(
                            index == 0
                                && matches!(entry.delivery, OutboxDelivery::Failed { .. })
                                && self.boot == Boot::Ready,
                            |actions| {
                                actions.child(
                                    button(("outbox-retry", index), "Retry", palette)
                                        .relative()
                                        .children(probe::region(&self.probe, "outbox-retry", None))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.drain_outbox(key, true, cx)
                                        })),
                                )
                            },
                        )
                        .when(entry.kept.is_some(), |actions| {
                            actions.child(
                                button(("outbox-send", index), "Send", palette)
                                    .relative()
                                    .children(probe::region(
                                        &self.probe,
                                        format!("outbox-send/{index}"),
                                        None,
                                    ))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.send_kept(key, index, cx)
                                    })),
                            )
                        })
                        .when(entry.delivery != OutboxDelivery::Sending, |actions| {
                            actions
                                .child(
                                    button(("outbox-edit", index), "Edit", palette)
                                        .relative()
                                        .children(probe::region(
                                            &self.probe,
                                            format!("outbox-edit/{index}"),
                                            None,
                                        ))
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.edit_outbox(key, index, window, cx)
                                        })),
                                )
                                .child(
                                    button(("outbox-cancel", index), "Cancel", palette).on_click(
                                        cx.listener(move |app, _, _, cx| {
                                            app.cancel_outbox(key, index, cx)
                                        }),
                                    ),
                                )
                        }),
                ),
        )
    }

    /// The quiet "Working…" line. None once the turn's own rows say it, or the project view's
    /// activity pill does.
    fn working_label(&self, tile: &Tile, palette: Palette) -> Option<Div> {
        if !self.turn_shown(tile)
            || !tile.interrupting
                && (hermes_desktop_gpui::praxis::has_current(&tile.messages)
                    || self.in_project_view(tile.key))
        {
            return None;
        }
        let label = muted(
            if tile.interrupting {
                "Waiting for the turn to stop".into()
            } else {
                tile.tool
                    .as_ref()
                    .map(|tool| format!("Working on {tool}…"))
                    .unwrap_or_else(|| "Working…".into())
            },
            palette,
        )
        .text_color(if tile.interrupting {
            palette.muted
        } else {
            palette.brand_ink
        });
        // A pending turn has no new pixels until the next event.
        Some(div().child(label))
    }

    /// A step line's frame: the chat column, without the turn gap, so a run's
    /// lines stack as one quiet block.
    pub(super) fn thread_row_tight(&self, inner: AnyElement) -> AnyElement {
        row()
            .w_full()
            .justify_center()
            .items_start()
            .px(px(if self.classic { 4. } else { 16. }))
            .pb(px(2.))
            .child(
                column()
                    .min_w_0()
                    .flex_1()
                    .px(px(if self.classic { 19. } else { CONTENT_PAD }))
                    .child(inner),
            )
            .into_any_element()
    }

    /// A transcript row uses the pane width with its usual text gutters.
    pub(super) fn thread_row(&self, inner: AnyElement) -> AnyElement {
        row()
            .w_full()
            .justify_center()
            .items_start()
            .px(px(if self.classic { 4. } else { 16. }))
            .pb(px(if self.classic { 12. } else { landing::TURN_GAP }))
            .child(
                column()
                    .min_w_0()
                    .flex_1()
                    .px(px(if self.classic { 19. } else { CONTENT_PAD }))
                    .child(inner),
            )
            .into_any_element()
    }

    pub(super) fn thread_view(&self, tile: &Tile, cx: &mut Context<Self>) -> Entity<ThreadView> {
        tile.thread
            .get_or_init(|| {
                let workspace = cx.entity();
                let selection = tile.selection.clone();
                let list = tile.list.clone();
                cx.new(|cx| {
                    cx.observe(&selection, |_: &mut ThreadView, _, cx| cx.notify())
                        .detach();
                    let thread = cx.entity().downgrade();
                    list.set_scroll_handler(move |_, _, cx| {
                        let _ = thread.update(cx, |this, cx| {
                            this.return_started = None;
                            cx.notify();
                        });
                    });
                    cx.observe(&workspace, |_, _, cx| cx.notify()).detach();
                    ThreadView {
                        workspace,
                        key: tile.key,
                        return_started: None,
                        unseen: false,
                        last_content: (0, 0),
                    }
                })
            })
            .clone()
    }
}

/// A row of the main chat while it arrives. Moved in place: it has its full height from the first frame.
fn entering_row(
    inner: Div,
    entering: Option<hermes_desktop_gpui::main_chat::Entrance>,
) -> AnyElement {
    match entering {
        Some(entrance) => div()
            .w_full()
            .relative()
            .top(px(entrance.offset))
            .opacity(entrance.opacity)
            .child(inner)
            .into_any_element(),
        None => inner.into_any_element(),
    }
}

/// When a message came through, for the row its Copy button is in.
fn came_through(
    item: &hermes_desktop_gpui::wire::Message,
    msg_ix: usize,
    palette: Palette,
    probe: Option<&probe::Probe>,
) -> Option<Div> {
    let text = hermes_desktop_gpui::clock::came_through(item.timestamp?)?;
    let record = probe.cloned().map(|probe| {
        let shown = serde_json::json!({"text": text});
        canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                probe.record(format!("message-time/{msg_ix}"), bounds, None, Some(shown))
            },
        )
        .absolute()
        .inset_0()
    });
    Some(
        div()
            .relative()
            .flex_none()
            .px(px(6.))
            .text_size(crate::theme::scaled(12.))
            .text_color(palette.muted)
            .children(record)
            .child(text),
    )
}

/// Cached transcript view for one tile; see [`Workspace::thread_column`].
pub(crate) struct ThreadView {
    workspace: Entity<Workspace>,
    key: u64,
    return_started: Option<std::time::Instant>,
    unseen: bool,
    last_content: (usize, usize),
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::frame_stats::Frame::begin_named("thread");
        let key = self.key;
        let mut need_frame = false;
        let mut scroll_up = false;
        let mut palette = Palette::new(crate::workspace::Theme::Dark, window.appearance());
        let mut probe = None;
        let returning = self.return_started;
        let mut content = (0, 0);
        let mut quiet = false;
        let element = self.workspace.clone().update(cx, |app, cx| {
            let mut deferred_resume = false;
            let mut wants_older = false;
            let element = match app.tabs.iter_mut().find(|tile| tile.key == key) {
                Some(tile) => {
                    if let Some(start) = returning {
                        let remaining = tile.list.max_offset_for_scrollbar().height
                            + tile.list.scroll_px_offset_for_scrollbar().y;
                        if start.elapsed().as_millis() >= 180 || remaining < px(1.) {
                            tile.scroll_to_bottom();
                        } else {
                            tile.list.scroll_by(remaining * 0.38);
                        }
                    }
                    scroll_up = tile.is_scrolled_up();
                    quiet = tile.showing_conclave();
                    content = (
                        tile.messages.len().saturating_sub(tile.older.prepended),
                        if tile.has_stream_item() {
                            tile.stream.len()
                        } else {
                            0
                        },
                    );
                    need_frame = tile.advance_reveal(std::time::Instant::now());
                    deferred_resume = tile.take_deferred_resume();
                    wants_older = tile.wants_older();
                    tile.sync_list_tail();
                    let list_state = tile.list.clone();
                    let pane_focus = tile.pane_focus.clone();
                    palette = app.palette_for(window.appearance());
                    probe = app.probe.clone();
                    app.thread_column(key, list_state, pane_focus, window, cx)
                        .size_full()
                        .into_any_element()
                }
                None => div().into_any_element(),
            };
            if deferred_resume {
                app.resume(key, cx);
            }
            if wants_older {
                app.read_older(key, cx);
            }
            element
        });
        if !quiet && scroll_up && content != self.last_content && self.last_content != (0, 0) {
            self.unseen = true;
        }
        if !scroll_up {
            self.unseen = false;
            self.return_started = None;
        }
        self.last_content = content;
        if need_frame || self.return_started.is_some() {
            window.request_animation_frame();
        }
        div()
            .relative()
            .size_full()
            .child(element)
            .when(scroll_up, |thread| {
                thread.child(
                    div().absolute().bottom(px(12.)).left(relative(0.5)).child(
                        div()
                            .id("transcript-bottom")
                            .relative()
                            .size(px(32.))
                            .rounded_full()
                            .border_1()
                            .border_color(palette.line)
                            .bg(palette.elevated)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(crate::theme::scaled(18.))
                            .text_color(palette.ink)
                            .cursor_pointer()
                            .hover(|s| s.bg(palette.hover))
                            .tooltip(crate::shell_widgets::tooltip("Scroll to bottom", palette))
                            .children(probe.as_ref().map(|p| p.region("transcript-bottom", None)))
                            .child(crate::icons::icon("arrow-down", palette.ink, 16.))
                            .when(self.unseen, |button| {
                                button.child(
                                    div()
                                        .absolute()
                                        .right(px(2.))
                                        .top(px(2.))
                                        .size(px(5.))
                                        .rounded_full()
                                        .bg(palette.brand_ink),
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.return_started = Some(std::time::Instant::now());
                                cx.notify();
                            })),
                    ),
                )
            })
    }
}
