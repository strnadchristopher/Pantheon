use super::{Input, Palette, ScreenOp, Workspace, probe, rfb};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub(super) fn screen_point(
    bounds: Bounds<Pixels>,
    source: (u16, u16),
    pos: Point<Pixels>,
) -> Option<(u16, u16)> {
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) || !bounds.contains(&pos) {
        return None;
    }
    let axis = |offset: Pixels, extent: Pixels, full: u16| {
        ((offset / extent * f32::from(full)) as u16).min(full - 1)
    };
    Some((
        axis(pos.x - bounds.origin.x, bounds.size.width, source.0),
        axis(pos.y - bounds.origin.y, bounds.size.height, source.1),
    ))
}

/// Shortcuts mean the same on both ends: a Mac's Command is the Linux screen's Control.
pub(super) fn remote_modifiers(mut modifiers: Modifiers) -> Modifiers {
    if cfg!(target_os = "macos") {
        modifiers.control |= std::mem::take(&mut modifiers.platform);
    }
    modifiers
}

const CORNER: f32 = 10.;

impl Workspace {
    pub(super) fn screen_surface(
        &self,
        image: Arc<RenderImage>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let dimensions = image.size(0);
        let source = (self.screen.painted.width, self.screen.painted.height);
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let placement = bounds.clone();
        let probe = self.probe.clone();
        let driving = self.screen.can_drive();
        let ring = if driving { palette.brand } else { palette.line };
        let mut surface = div()
            .id("screen-input")
            .size_full()
            .child(
                canvas(
                    move |box_bounds, _, _| {
                        placement.set(ObjectFit::Contain.get_bounds(box_bounds, dimensions))
                    },
                    {
                        let bounds = bounds.clone();
                        move |_, (), window, _| {
                            let fitted = bounds.get();
                            window.paint_shadows(
                                fitted,
                                Corners::all(px(CORNER)),
                                &[BoxShadow {
                                    color: gpui::black().opacity(if palette.dark {
                                        0.45
                                    } else {
                                        0.18
                                    }),
                                    offset: point(px(0.), px(8.)),
                                    blur_radius: px(24.),
                                    spread_radius: px(0.),
                                }],
                            );
                            // The edge says who has control: a hairline, or the brand ring.
                            let edge = if driving { px(2.) } else { px(1.) };
                            window.paint_quad(
                                fill(fitted.dilate(edge), ring).corner_radii(px(CORNER) + edge),
                            );
                            if let Some(probe) = probe {
                                probe.record("screen-image".into(), fitted, None, None);
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                img(ImageSource::Render(image))
                    .size_full()
                    .rounded(px(CORNER))
                    .object_fit(ObjectFit::Contain),
            );
        let Some(focus) = &self.screen.focus else {
            return surface;
        };
        surface = surface.track_focus(focus);
        if !driving {
            // A click on the screen is the plainest way to ask for it. That click is not sent on.
            return surface.when(self.screen.can_take(), |surface| {
                surface
                    .cursor_pointer()
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.screen_button_act(ScreenOp::TakeOver, window, cx)
                    }))
            });
        }
        let view = self.screen.view;
        let epoch = self.screen.status.as_ref().map(|status| status.lease.epoch);
        let active = move |app: &Self, window: &Window| {
            window.is_window_active()
                && app.screen.can_drive()
                && app.screen.view == view
                && app.screen.status.as_ref().map(|status| status.lease.epoch) == epoch
                && app.current_overlay().is_none()
        };
        surface = surface
            .on_key_up(cx.listener(move |app, event: &KeyUpEvent, window, cx| {
                if active(app, window) {
                    app.screen_key(&event.keystroke, false, cx);
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(cx.listener(
                move |app, event: &ModifiersChangedEvent, window, cx| {
                    if active(app, window) {
                        let inputs = app.screen.sync_modifiers(event.modifiers);
                        app.send_screen_input(inputs, cx);
                    }
                },
            ))
            .on_mouse_move(cx.listener({
                let bounds = bounds.clone();
                move |app, event: &MouseMoveEvent, window, cx| {
                    if active(app, window)
                        && let Some(pos) = screen_point(bounds.get(), source, event.position)
                    {
                        app.screen.pointer = pos;
                        app.send_screen_input(
                            vec![app.screen.pointer_event(app.screen.buttons)],
                            cx,
                        );
                    }
                }
            }))
            .on_scroll_wheel(cx.listener({
                let bounds = bounds.clone();
                move |app, event: &ScrollWheelEvent, window, cx| {
                    if active(app, window)
                        && let Some(pos) = screen_point(bounds.get(), source, event.position)
                    {
                        app.screen.pointer = pos;
                        app.screen_scroll(event, cx);
                        cx.stop_propagation();
                    }
                }
            }));
        for (button, mask) in [
            (MouseButton::Left, 1),
            (MouseButton::Middle, 2),
            (MouseButton::Right, 4),
        ] {
            let down_bounds = bounds.clone();
            let up_bounds = bounds.clone();
            surface = surface
                .on_mouse_down(
                    button,
                    cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                        if active(app, window)
                            && let Some(pos) =
                                screen_point(down_bounds.get(), source, event.position)
                        {
                            app.focus_screen_input(window, cx);
                            app.screen.pointer = pos;
                            app.screen.buttons |= mask;
                            let mut inputs = app.screen.sync_modifiers(event.modifiers);
                            inputs.push(app.screen.pointer_event(app.screen.buttons));
                            app.send_screen_input(inputs, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_mouse_up(
                    button,
                    cx.listener(move |app, event: &MouseUpEvent, window, cx| {
                        if active(app, window) {
                            if let Some(pos) = screen_point(up_bounds.get(), source, event.position)
                            {
                                app.screen.pointer = pos;
                            }
                            app.screen_button_up(mask, cx);
                        }
                    }),
                )
                .on_mouse_up_out(
                    button,
                    cx.listener(move |app, _, window, cx| {
                        if active(app, window) {
                            app.screen_button_up(mask, cx);
                        }
                    }),
                );
        }
        surface
    }

    /// One wheel event at the current pointer, as the button presses RFB scrolls with.
    fn screen_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(20.));
        let mut inputs = self.screen.sync_modifiers(event.modifiers);
        for (axis, positive, negative) in [(delta.y, 8, 16), (delta.x, 32, 64)] {
            let wheel = if axis > px(0.) { positive } else { negative };
            if axis != px(0.) {
                inputs.push(self.screen.pointer_event(self.screen.buttons | wheel));
                inputs.push(self.screen.pointer_event(self.screen.buttons));
            }
        }
        self.send_screen_input(inputs, cx);
    }

    pub(super) fn focus_screen_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = self.screen.focus.clone() else {
            return;
        };
        if self.screen.focus_observer.is_none() {
            self.screen.focus_observer =
                Some(cx.on_blur(&focus, window, |app, _, cx| app.release_screen_input(cx)));
            let handle = focus.clone();
            let app = cx.weak_entity();
            self.screen.keys_interceptor =
                Some(cx.intercept_keystrokes(move |event, window, cx| {
                    if !handle.is_focused(window)
                        || !window.is_window_active()
                        || event.keystroke.key == "escape"
                    {
                        return;
                    }
                    let _ = app.update(cx, |app, cx| {
                        if app.screen.can_drive() && app.current_overlay().is_none() {
                            // Consuming the shortcut also suppresses its normal key-down handler.
                            app.screen_key(&event.keystroke, true, cx);
                            cx.stop_propagation();
                            window.prevent_default();
                        }
                    });
                }));
        }
        focus.focus(window);
    }

    fn screen_key(&mut self, key: &Keystroke, down: bool, cx: &mut Context<Self>) {
        let mut inputs = self.screen.sync_modifiers(key.modifiers);
        let held = self.screen.modifiers;
        if down
            && held.control
            && key.key == "v"
            && !self.screen.keys.contains_key("v")
            && let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
        {
            let Some(text) = Input::cut_text(&text) else {
                // Pasting whatever the screen's clipboard held before would be worse than nothing.
                self.screen.error =
                    Some("The clipboard has characters this screen can't receive.".into());
                self.send_screen_input(inputs, cx);
                cx.notify();
                return;
            };
            inputs.push(text);
        }
        let keysym = if down {
            self.screen.keys.get(&key.key).copied().or_else(|| {
                let keysym =
                    rfb::keysym(&key.key, key.key_char.as_deref(), held.control || held.alt)?;
                self.screen.keys.insert(key.key.clone(), keysym);
                Some(keysym)
            })
        } else {
            self.screen.keys.remove(&key.key)
        };
        if let Some(keysym) = keysym {
            inputs.push(Input::Key { keysym, down });
        }
        self.send_screen_input(inputs, cx);
    }

    fn screen_button_up(&mut self, mask: u8, cx: &mut Context<Self>) {
        if self.screen.buttons & mask != 0 {
            self.screen.buttons &= !mask;
            self.send_screen_input(vec![self.screen.pointer_event(self.screen.buttons)], cx);
        }
    }

    pub(crate) fn release_screen_input(&mut self, cx: &mut Context<Self>) {
        let inputs = self.screen.releases();
        if self.screen.mine() {
            self.send_screen_input(inputs, cx);
        }
    }

    pub(super) fn send_screen_input(&mut self, inputs: Vec<Input>, cx: &mut Context<Self>) {
        if let Some(stream) = &self.screen.stream
            && !stream.send(inputs)
        {
            // A stalled writer must never silently drop a key-up/button-up and
            // keep the old connection usable.
            self.screen.stop_stream(cx);
            self.screen_retry("Screen input connection lost. Reconnecting…");
            cx.notify();
        }
    }
}
