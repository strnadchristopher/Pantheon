//! Keyboard and pointer interactions; all edits return to the editor model.
use super::*;
use crate::scrollbar::{Colors, Metrics, Scrollbar};

impl Editor {
    pub(super) fn scroll_wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else {
            return;
        };
        let maximum = (layout.height - layout.viewport.size.height).max(px(0.));
        let next =
            (self.scroll - event.delta.pixel_delta(layout.line_height).y).clamp(px(0.), maximum);
        // At an edge the enclosing scroller handles the tick.
        if next != self.scroll {
            self.scroll = next;
            self.reveal_caret = false;
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_listener.is_none() && !self.single_line {
            let entity = cx.entity().downgrade();
            self.focus_listener = Some(window.on_focus_in(&self.focus, cx, move |_, cx| {
                let _ = entity.update(cx, |editor, cx| editor.finish_focus(cx));
            }));
        }
        div()
            .id("editor")
            .w_full()
            .overflow_hidden()
            .when(!self.single_line || self.list_navigation, |view| {
                view.font_family(self.text_family())
                    .font_weight(FontWeight::NORMAL)
            })
            .key_context("Editor")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                this.scroll_wheel(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let checkbox = this.layout.as_ref().and_then(|layout| {
                        layout.lines.iter().find_map(|line| {
                            let origin = layout.origin + point(px(0.), line.top);
                            if line.inset == px(22.)
                                && event.position.x >= layout.viewport.left() + line.indentation()
                                && event.position.x
                                    <= layout.viewport.left() + line.indentation() + px(20.)
                                && origin.y <= event.position.y
                                && event.position.y < origin.y + line.line_height
                                && let markdown::Block::Task { checked, byte } = line.block
                            {
                                Some((line.start + byte, checked))
                            } else {
                                None
                            }
                        })
                    });
                    if let Some((byte, checked)) = checkbox {
                        let selection = this.selection();
                        this.apply(
                            smart::Edit {
                                range: byte..byte + 1,
                                text: if checked { " " } else { "x" }.into(),
                                selection,
                            },
                            cx,
                        );
                        cx.stop_propagation();
                        return;
                    }
                    let first = !this.focus.is_focused(window) && !this.single_line;
                    this.focus.focus(window);
                    this.dragging = event.click_count == 1;
                    this.focus_pointer = first.then_some(event.position);
                    let target = if first && !event.modifiers.shift {
                        this.text.len()
                    } else {
                        this.hit(event.position)
                    };
                    if event.click_count >= 2 {
                        let range = if event.click_count >= 3 || this.masked {
                            smart::line_range(&this.text, this.hit(event.position))
                        } else {
                            smart::word(&this.text, this.hit(event.position))
                        };
                        this.anchor = range.start;
                        this.move_to(range.end, true, cx);
                    } else {
                        this.move_to(target, event.modifiers.shift, cx);
                    }
                    this.drag_pointer = Some(event.position);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dragging = false;
                    this.drag_pointer = None;
                    this.focus_pointer = None;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dragging = false;
                    this.drag_pointer = None;
                    this.focus_pointer = None;
                }),
            )
            .on_action(cx.listener(|this, _: &Left, _, cx| {
                let selected = this.selection();
                this.move_to(
                    if selected.is_empty() {
                        this.before()
                    } else {
                        selected.start
                    },
                    false,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &Right, _, cx| {
                if this.accept_ghost(cx) {
                    return;
                }
                let selected = this.selection();
                this.move_to(
                    if selected.is_empty() {
                        this.after()
                    } else {
                        selected.end
                    },
                    false,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &Up, _, cx| {
                if this.list_navigation {
                    if !this.is_composing() {
                        cx.propagate();
                    }
                } else if this.text.is_empty() && !this.single_line && !this.last_sent.is_empty() {
                    // Recall the last message as one undoable edit: Undo
                    // returns to the empty draft instead of losing history.
                    let recalled = this.last_sent.clone();
                    this.history.break_burst();
                    if this.replace(0..0, &recalled, cx).is_ok() {
                        this.typed_only = false;
                    }
                    this.history.break_burst();
                } else {
                    this.vertical(false, false, false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Down, _, cx| {
                if this.list_navigation {
                    if !this.is_composing() {
                        cx.propagate();
                    }
                } else {
                    this.vertical(true, false, false, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &SelectLeft, _, cx| this.move_to(this.before(), true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectRight, _, cx| this.move_to(this.after(), true, cx)),
            )
            .on_action(cx.listener(|this, _: &Home, _, cx| {
                let start = this.text[..this.caret].rfind('\n').map_or(0, |i| i + 1);
                this.move_to(start, false, cx);
            }))
            .on_action(cx.listener(|this, _: &End, _, cx| {
                if this.accept_ghost(cx) {
                    return;
                }
                let end = this.text[this.caret..]
                    .find('\n')
                    .map_or(this.text.len(), |i| this.caret + i);
                this.move_to(end, false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.anchor = 0;
                this.move_to(this.text.len(), true, cx);
            }))
            .on_action(cx.listener(|this, _: &Backspace, _, cx| {
                let selected = this.selection();
                let range = if selected.is_empty() {
                    this.before()..this.caret
                } else {
                    selected
                };
                let _ = this.replace(range, "", cx);
            }))
            .on_action(cx.listener(|this, _: &Delete, _, cx| {
                let selected = this.selection();
                let range = if selected.is_empty() {
                    this.caret..this.after()
                } else {
                    selected
                };
                let _ = this.replace(range, "", cx);
            }))
            .on_action(cx.listener(|this, _: &Newline, _, cx| {
                this.smart_newline(cx);
            }))
            .on_action(cx.listener(|this, _: &WordLeft, _, cx| {
                this.move_to(this.word_boundary(false), false, cx)
            }))
            .on_action(cx.listener(|this, _: &WordRight, _, cx| {
                this.move_to(this.word_boundary(true), false, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| {
                this.move_to(this.word_boundary(false), true, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| {
                this.move_to(this.word_boundary(true), true, cx)
            }))
            .on_action(cx.listener(|this, _: &DocumentStart, _, cx| this.move_to(0, false, cx)))
            .on_action(
                cx.listener(|this, _: &DocumentEnd, _, cx| {
                    this.move_to(this.text.len(), false, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SelectDocumentStart, _, cx| this.move_to(0, true, cx)),
            )
            .on_action(cx.listener(|this, _: &SelectDocumentEnd, _, cx| {
                this.move_to(this.text.len(), true, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| {
                this.move_to(smart::line_range(&this.text, this.caret).start, true, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| {
                this.move_to(smart::line_range(&this.text, this.caret).end, true, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SelectUp, _, cx| this.vertical(false, true, false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectDown, _, cx| this.vertical(true, true, false, cx)),
            )
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.vertical(false, false, true, cx)))
            .on_action(
                cx.listener(|this, _: &PageDown, _, cx| this.vertical(true, false, true, cx)),
            )
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                if let Some(state) = this.history.undo(this.snapshot()) {
                    this.restore(state, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Redo, _, cx| {
                if let Some(state) = this.history.redo(this.snapshot()) {
                    this.restore(state, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Bold, _, cx| {
                if this.single_line || this.text.is_empty() {
                    cx.propagate();
                } else {
                    this.apply(smart::format(&this.text, this.selection(), "**"), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Italic, _, cx| {
                if this.single_line {
                    cx.propagate();
                } else {
                    this.apply(smart::format(&this.text, this.selection(), "*"), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Code, _, cx| {
                if this.single_line {
                    cx.propagate();
                } else {
                    this.apply(smart::format(&this.text, this.selection(), "`"), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Link, _, cx| {
                let selection = this.selection();
                if this.single_line
                    || (selection.is_empty() && smart::word(&this.text, this.caret).is_empty())
                {
                    cx.propagate();
                } else {
                    this.apply(smart::link(&this.text, this.selection(), None), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Indent, _, cx| {
                // Tab in an empty draft takes the predicted next prompt, as other chat apps do.
                if this.text.is_empty() && this.accept_ghost(cx) {
                    return;
                }
                if !this.single_line
                    && let Some(edit) = smart::indent(&this.text, this.selection(), false)
                {
                    this.apply(edit, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Outdent, _, cx| {
                if !this.single_line
                    && let Some(edit) = smart::indent(&this.text, this.selection(), true)
                {
                    this.apply(edit, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteWordLeft, _, cx| {
                let r = if this.selection().is_empty() {
                    this.word_boundary(false)..this.caret
                } else {
                    this.selection()
                };
                let _ = this.replace(r, "", cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteWordRight, _, cx| {
                let r = if this.selection().is_empty() {
                    this.caret..this.word_boundary(true)
                } else {
                    this.selection()
                };
                let _ = this.replace(r, "", cx);
            }))
            .on_action(cx.listener(|this, _: &crate::ui::Send, _, cx| {
                let line = smart::line_range(&this.text, this.caret);
                let p = smart::prefix(&this.text[line]);
                if !this.single_line
                    && (smart::fence_at(&this.text, this.caret).is_some()
                        || !p.marker.is_empty()
                        || !p.quote.is_empty())
                {
                    this.smart_newline(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                if let Some(text) = copied(&this.text, this.selection(), this.masked) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                // Copy is non-mutating; an observed redraw also lets the fixture
                // verify subsequent idle frames without moving the caret.
                if this.observation.is_some() {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                let selected = this.selection();
                if let Some(text) = copied(&this.text, selected.clone(), this.masked) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    let _ = this.replace(selected, "", cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                let Some(item) = cx.read_from_clipboard() else {
                    if !this.single_line {
                        this.paste_file_list = true;
                        cx.notify();
                    }
                    return;
                };
                if let Some(text) = item.text().filter(|text| !text.is_empty()) {
                    let paths = if this.single_line {
                        Vec::new()
                    } else {
                        clipboard_paths(&text)
                    };
                    if !paths.is_empty() {
                        this.pasted_paths.extend(paths);
                        cx.notify();
                    } else if !this.single_line
                        && !this.selection().is_empty()
                        && (text.starts_with("https://") || text.starts_with("http://"))
                        && !text.chars().any(char::is_whitespace)
                    {
                        this.apply(smart::link(&this.text, this.selection(), Some(&text)), cx);
                        this.typed_only = false;
                    } else if this.replace(this.selection(), &text, cx).is_ok() {
                        this.typed_only = false;
                    }
                } else if !this.single_line {
                    this.pasted.extend(clipboard_images(&item));
                    this.paste_file_list = this.pasted.is_empty();
                    cx.notify();
                }
            }))
            .child(Scrollbar::around(
                "editor-scroll",
                std::rc::Rc::new(cx.entity()),
                Colors {
                    ink: self.muted,
                    held: self.accent,
                },
                EditorElement(cx.entity()),
            ))
    }
}

impl crate::scrollbar::Scroller for Entity<Editor> {
    fn metrics(&self, cx: &App) -> Metrics {
        let editor = self.read(cx);
        editor
            .layout
            .as_ref()
            .map_or_else(Metrics::default, |layout| Metrics {
                viewport: layout.viewport.size.height.into(),
                content: layout.height.into(),
                offset: editor.scroll.into(),
                rows: 0,
            })
    }
    fn scroll_to(&self, offset: f32, cx: &mut App) {
        self.update(cx, |editor, cx| {
            editor.scroll = px(offset);
            cx.notify();
        });
    }
}

/// What Copy and Cut put on the clipboard: the selection, and nothing out of a masked field.
fn copied(text: &str, selection: Range<usize>, masked: bool) -> Option<String> {
    (!masked && !selection.is_empty()).then(|| text[selection].to_owned())
}

#[cfg(test)]
mod tests {
    use super::copied;

    #[test]
    fn a_masked_field_copies_nothing() {
        assert_eq!(copied("fake-pass", 0..4, false), Some("fake".into()));
        assert_eq!(copied("fake-pass", 0..9, true), None);
        assert_eq!(copied("fake-pass", 2..2, false), None);
    }
}
