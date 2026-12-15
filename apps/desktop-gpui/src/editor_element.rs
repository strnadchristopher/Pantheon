//! Paint and platform input dispatch for one editor viewport.
use super::*;

pub(super) struct EditorElement(pub(super) Entity<Editor>);

impl IntoElement for EditorElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = (Layout, Hitbox);
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let editor = self.0.clone();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        (
            window.request_measured_layout(style, move |known, available, _window, cx| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    _ => px(320.),
                });
                let editor = editor.read(cx);
                // Taffy can measure one element at several speculative widths in a
                // frame. Measurement must be pure: only prepaint's resolved width
                // is allowed to retarget the animation.
                let height = if editor.single_line {
                    editor.line_height()
                } else {
                    editor.height.get().measured
                };
                size(width, height.max(editor.min_height))
            }),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let editor = self.0.read(cx);
        let mut layout = Layout::shape(editor, bounds.size.width, window);
        let viewport = window.viewport_size();
        let limit = if viewport.width < px(640.) || viewport.height <= px(480.) {
            px(150.).min(viewport.height * 0.25)
        } else {
            px(288.).min(viewport.height * 0.40)
        };
        let target = if editor.single_line || editor.text.is_empty() {
            editor.line_height()
        } else {
            layout.height.min(limit.max(editor.line_height()))
        };
        let now = Instant::now();
        let mut tween = editor.height.get();
        let sampled = tween.retarget(target, now);
        let reduced = reduced_motion();
        let sampled = if reduced {
            target
        } else if editor
            .observation
            .as_ref()
            .is_some_and(|(probe, _, _)| probe.hold_composer_height())
        {
            tween.value(tween.started + std::time::Duration::from_millis(80))
        } else {
            sampled
        };
        let changed = sampled != tween.measured;
        tween.measured = sampled;
        editor.height.set(tween);
        if changed || (!reduced && tween.value(now) != tween.to) {
            let entity = self.0.clone();
            window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
            window.request_animation_frame();
        }
        let drag_delta =
            editor
                .drag_pointer
                .filter(|_| editor.dragging)
                .map_or(px(0.), |pointer| {
                    if pointer.y < bounds.top() {
                        -layout.line_height * 0.5
                    } else if pointer.y > bounds.bottom() {
                        layout.line_height * 0.5
                    } else {
                        px(0.)
                    }
                });
        // Reveal the caret's whole row, at its own height (a heading's row is
        // taller than the base line), so Up to the first row scrolls it fully in.
        let caret_row = layout.caret_rect(editor.caret, window.scale_factor());
        let scroll = viewport_scroll(
            editor.scroll + drag_delta,
            layout.height,
            bounds.size.height,
            editor
                .reveal_caret
                .then(|| layout.position(editor.caret).y),
            caret_row.size.height.max(layout.line_height),
        );
        // Use one physical-pixel origin for glyphs, IME, selection and hit
        // testing. Keep the fractional scroll offset independent of snapping.
        let scale = window.scale_factor();
        let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
        layout.origin = point(snap(bounds.left()), snap(bounds.top() - scroll));
        if editor.list_navigation {
            let x = layout.position(editor.caret).x;
            let offset = (x - bounds.size.width + px(3.)).max(px(0.));
            layout.origin.x -= snap(offset);
        }
        layout.scroll = scroll;
        layout.viewport = bounds;
        if drag_delta != px(0.) {
            let entity = self.0.clone();
            window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
            window.request_animation_frame();
        }
        (layout, window.insert_hitbox(bounds, HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        (layout, hitbox): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let editor = self.0.read(cx);
        let focus = editor.focus.clone();
        let caret = editor.caret;
        let caret_rect = layout.caret_rect(caret, window.scale_factor());
        let accent = editor.accent;
        let muted = editor.muted;
        // A suggestion shows only to the focused editor; live words show regardless, and so
        // does a predicted next prompt, which stands where the placeholder would.
        let ghost = editor
            .showable_ghost()
            .filter(|ghost| !ghost.takeable || ghost.base.is_empty() || focus.is_focused(window))
            .cloned();
        let ghost_size = layout
            .lines
            .iter()
            .rev()
            .find(|line| line.start <= caret)
            .map_or(editor.font_size(), |line| line.font_size);
        let ghost_probe = editor.observation.as_ref().map(|(probe, _, _)| probe.clone());
        let mut ghost_painted = None;
        let observing = editor.observation.is_some();
        let shows_caret = (!observing || caret::observed_caret())
            && focus.is_focused(window)
            && window.is_window_active();
        let (painted_caret, gliding) =
            editor.painted_caret(caret_rect, layout, shows_caret, window.scale_factor());
        if gliding {
            // Frames only while the caret travels; a settled caret costs nothing.
            let entity = self.0.clone();
            window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
            window.request_animation_frame();
        }
        if let Some((probe, key, name)) = &editor.observation {
            let frame = editor.probe_frame.get().wrapping_add(1);
            editor.probe_frame.set(frame);
            let text = if editor.text.is_empty() {
                None
            } else {
                crate::probe::shaped_text(
                    &editor.text,
                    layout.lines.iter().map(|line| {
                        (
                            layout.origin + point(line.inset, line.top),
                            line.shaped.clone(),
                        )
                    }),
                    layout.line_height,
                    editor.font_size(),
                    cx,
                )
            };
            let ax = crate::probe::Control {
                role: "textbox",
                name: (*name).into(),
                focus: focus.clone(),
                disabled: false,
            };
            probe.record(key.clone(), bounds, Some(ax.report(window)), text);
            probe.record(format!("editor-state/{key}"), bounds, None, Some(serde_json::json!({
                "frame": frame, "scale": window.scale_factor(), "family": editor.text_family(),
                "caretXY": crate::probe::rect(caret_rect),
                "caretPainted": crate::probe::rect(painted_caret), "caretGliding": gliding,
                "scroll": crate::probe::units(layout.scroll),
                "contentHeight": crate::probe::units(layout.height), "caret": caret,
                "shapedLines": layout.shaped_count, "shapeMicros": layout.shape_micros,
                "lineSizes": layout.lines.iter().map(|line| crate::probe::units(line.font_size)).collect::<Vec<_>>()
            })));
        }
        if layout.height > bounds.size.height && crate::ui::transcript_edge::in_transcript(cx) {
            // GPUI's list registers after its rows, so its bubble handler runs first.
            let wheel_editor = self.0.clone();
            let wheel_hitbox = hitbox.id;
            window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && wheel_hitbox.should_handle_scroll(window) {
                    wheel_editor.update(cx, |editor, cx| editor.scroll_wheel(event, cx));
                }
            });
        }
        let entity = self.0.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            entity.update(cx, |this, cx| {
                if !this.dragging {
                    return;
                }
                this.drag_pointer = Some(event.position);
                if let Some(start) = this.focus_pointer.take() {
                    if start == event.position {
                        this.focus_pointer = Some(start);
                        return;
                    }
                    this.move_to(this.hit(start), false, cx);
                }
                this.move_to(this.hit(event.position), true, cx);
                this.reveal_caret = false;
            });
        });
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for line in &layout.lines {
                let origin = layout.origin + point(line.inset, line.top);
                let height = line
                    .shaped
                    .size(line.line_height)
                    .height
                    .max(line.line_height);
                if origin.y + height >= bounds.top() && origin.y < bounds.bottom() {
                    let surface = Bounds::new(
                        point(bounds.left(), origin.y),
                        size(bounds.size.width, height),
                    );
                    if matches!(
                        line.block,
                        markdown::Block::Code(_) | markdown::Block::Fence
                    ) {
                        window.paint_quad(fill(surface, muted.opacity(0.055)));
                    }
                    if matches!(line.block, markdown::Block::Quote) {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.left() + px(2.), origin.y + px(3.)),
                                size(px(2.), height - px(6.)),
                            ),
                            accent.opacity(0.5),
                        ));
                    }
                    let hidden_prefix = line.inset == px(22.);
                    if hidden_prefix && matches!(line.block, markdown::Block::List) {
                        let bullet = Bounds::new(
                            point(
                                bounds.left() + line.indentation() + px(5.),
                                origin.y + line.line_height / 2. - px(2.),
                            ),
                            size(px(4.), px(4.)),
                        );
                        window.paint_quad(quad(
                            bullet,
                            px(2.),
                            muted,
                            px(0.),
                            transparent_black(),
                            BorderStyle::Solid,
                        ));
                    }
                    if hidden_prefix && let markdown::Block::Task { checked, .. } = line.block {
                        let box_bounds = Bounds::new(
                            point(
                                bounds.left() + line.indentation() + px(2.),
                                origin.y + (line.line_height - px(14.)) / 2.,
                            ),
                            size(px(14.), px(14.)),
                        );
                        window.paint_quad(quad(
                            box_bounds,
                            px(3.),
                            if checked {
                                accent.opacity(0.2)
                            } else {
                                transparent_black()
                            },
                            px(1.),
                            muted.opacity(0.65),
                            BorderStyle::Solid,
                        ));
                        if checked {
                            let mut path = PathBuilder::stroke(px(1.5));
                            path.move_to(box_bounds.origin + point(px(3.), px(7.)));
                            path.line_to(box_bounds.origin + point(px(6.), px(10.)));
                            path.line_to(box_bounds.origin + point(px(11.), px(4.)));
                            if let Ok(path) = path.build() {
                                window.paint_path(path, accent);
                            }
                        }
                    }
                    if matches!(line.block, markdown::Block::Rule)
                        && line.projection.text.is_empty()
                    {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.left(), origin.y + line.line_height / 2.),
                                size(bounds.size.width, px(1.)),
                            ),
                            muted.opacity(0.25),
                        ));
                    }
                    let _ = line.shaped.paint_background(
                        origin,
                        line.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    let _ = line.shaped.paint(
                        origin,
                        line.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
            if let Some(ghost) = &ghost {
                ghost_painted = paint_ghost(ghost, caret_rect, ghost_size, muted, bounds, window, cx)
                    .map(|painted| {
                        if let Some(probe) = &ghost_probe {
                            probe.record(
                                "composer-ghost".into(),
                                painted,
                                None,
                                Some(serde_json::json!({
                                    "text": ghost.text.as_ref(), "takeable": ghost.takeable,
                                })),
                            );
                        }
                        ghost.takeable
                    });
            }
            if layout.height > bounds.size.height {
                let thumb_height = (bounds.size.height
                    * (f32::from(bounds.size.height) / f32::from(layout.height)))
                .max(px(18.));
                let max_scroll = layout.height - bounds.size.height;
                let fraction = f32::from(layout.scroll) / f32::from(max_scroll);
                let thumb_top = bounds.top() + (bounds.size.height - thumb_height) * fraction;
                window.paint_quad(quad(
                    Bounds::new(
                        point(bounds.right() - px(3.), thumb_top),
                        size(px(2.), thumb_height),
                    ),
                    px(1.),
                    muted.opacity(0.35),
                    px(0.),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            }
        });
        if shows_caret {
            window.paint_quad(fill(painted_caret, accent));
        }
        self.0.update(cx, |editor, _| {
            editor.ghost_painted.set(ghost_painted == Some(true));
            editor.scroll = layout.scroll;
            editor.reveal_caret = false;
            if editor.dragging
                && editor.focus_pointer.is_none()
                && let Some(pointer) = editor.drag_pointer
            {
                let index = layout.index(pointer - layout.origin).min(editor.text.len());
                editor.caret = editor
                    .text
                    .grapheme_indices(true)
                    .map(|(i, _)| i)
                    .chain([editor.text.len()])
                    .min_by_key(|i| i.abs_diff(index))
                    .unwrap_or(0);
            }
            editor.layout = Some(std::mem::replace(
                layout,
                Layout {
                    origin: bounds.origin,
                    scroll: px(0.),
                    lines: Vec::new(),
                    height: px(0.),
                    line_height: LINE,
                    empty: true,
                    viewport: bounds,
                    shaped_count: 0,
                    shape_micros: 0,
                },
            ));
        });
    }
}

/// Paint the ghost's first line at the caret, on the caret's row. A suggestion
/// is clipped at the edge as in a terminal; live words keep their newest end
/// behind an ellipsis. Returns the painted bounds, or `None` when the row has
/// no room to start it (then it is not shown and cannot be taken).
fn paint_ghost(
    ghost: &Ghost,
    caret: Bounds<Pixels>,
    font_size: Pixels,
    color: Hsla,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Bounds<Pixels>> {
    let line_height = caret.size.height;
    let origin = point(caret.left() + px(1.), caret.top());
    let room = bounds.right() - origin.x - px(4.);
    let first = ghost.text.split('\n').next().unwrap_or_default();
    if room < font_size || first.trim().is_empty() {
        return None;
    }
    let font = window.text_style().font();
    let shape = |text: &str, window: &Window| {
        window
            .text_system()
            .shape_text(
                text.to_owned().into(),
                font_size,
                &[TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
                None,
            )
            .ok()
            .and_then(|lines| lines.into_iter().next())
    };
    let mut shaped = shape(first, window)?;
    let width = shaped.size(line_height).width;
    if !ghost.takeable && width > room {
        // Drop the oldest words until the rest fits after a one-glyph ellipsis.
        let excess = width - room + font_size;
        let start = first
            .char_indices()
            .map(|(index, _)| index)
            .find(|&index| {
                shaped
                    .position_for_index(index, line_height)
                    .is_some_and(|at| at.x >= excess)
            })
            .unwrap_or(first.len());
        shaped = shape(&format!("…{}", first[start..].trim_start()), window)?;
    }
    let painted = shaped.size(line_height).width.min(room);
    let _ = shaped.paint(origin, line_height, TextAlign::Left, None, window, cx);
    Some(Bounds::new(origin, size(painted, line_height)))
}
