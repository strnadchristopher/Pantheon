//! The `app` block's tactile controls and live results. Steppers, segmented
//! choices, toggles, sliders and number fields write the tool's state through the
//! plugin; readouts tick to each new value. Every control row takes keyboard
//! focus: ←/→ (and ↑/↓, +/−) step it, Space or Enter flips a toggle.
use super::super::Workspace;
use super::widgets::{accent, mono};
use crate::{
    icons::icon,
    probe,
    shell_widgets::{SWITCH_MOTION, ease_out, reduced_motion},
    theme::Palette,
    ui::{column, keyboard_focus, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{self as plugins, Choice, Kind, Node, ViewKey};
use serde_json::json;
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// How long a result takes to tick to its new value.
const TICK: Duration = Duration::from_millis(320);

fn lift(palette: Palette) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: black().opacity(if palette.dark { 0.35 } else { 0.12 }),
        offset: point(px(0.), px(1.)),
        blur_radius: px(2.),
        spread_radius: px(0.),
    }]
}

/// At exactly `decimals` places, grouped: (1234.5, 2) → "1,234.50".
fn fixed(n: f64, decimals: u8) -> String {
    let plain = format!("{n:.*}", usize::from(decimals.min(6)));
    let plain = if plain
        .trim_start_matches('-')
        .chars()
        .all(|c| c == '0' || c == '.')
    {
        plain.trim_start_matches('-').to_string()
    } else {
        plain
    };
    let (whole, fraction) = plain.split_once('.').unwrap_or((&plain, ""));
    let (sign, digits) = whole.strip_prefix('-').map_or(("", whole), |d| ("-", d));
    let mut out = String::from(sign);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    out
}
/// The places a step shows: 1 → 0, 0.5 → 1, 0.25 → 2.
fn step_places(step: f64) -> u8 {
    (0..4)
        .find(|d| {
            let scaled = step * 10f64.powi(*d);
            (scaled - scaled.round()).abs() < 1e-9
        })
        .unwrap_or(4) as u8
}

/// Where a key moves a control, or None when the key isn't one it takes.
fn keyed(
    style: &str,
    value: f64,
    range: (Option<f64>, Option<f64>),
    step: f64,
    options: &[Choice],
    key: &str,
) -> Option<f64> {
    let clamp = |n: f64| {
        n.max(range.0.unwrap_or(f64::NEG_INFINITY))
            .min(range.1.unwrap_or(f64::INFINITY))
    };
    let next = match (style, key) {
        ("toggle", "space" | "enter") => Some(if value != 0. { 0. } else { 1. }),
        ("choice", "left" | "up" | "right" | "down") => {
            let at = options
                .iter()
                .position(|o| (o.value - value).abs() < 1e-9)
                .unwrap_or(0);
            let to = if matches!(key, "left" | "up") {
                at.saturating_sub(1)
            } else {
                (at + 1).min(options.len().saturating_sub(1))
            };
            options.get(to).map(|o| o.value)
        }
        ("stepper" | "slider", "left" | "down" | "-") => Some(clamp(value - step)),
        ("stepper" | "slider", "right" | "up" | "+" | "=") => Some(clamp(value + step)),
        ("slider", "pagedown") => Some(clamp(value - step * 10.)),
        ("slider", "pageup") => Some(clamp(value + step * 10.)),
        ("stepper" | "slider", "home") => range.0,
        ("stepper" | "slider", "end") => range.1,
        _ => None,
    };
    next.filter(|n| (n - value).abs() > 1e-12)
}

impl Workspace {
    /// The listener that sets a control to `n`: its action, with the number merged in.
    fn app_set<E: 'static>(
        &self,
        key: &ViewKey,
        action: &plugins::Action,
        n: f64,
        cx: &mut Context<Self>,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let key = key.clone();
        let mut action = action.clone();
        action.value["value"] = json!(n);
        cx.listener(move |app, _: &E, window, cx| {
            app.native_action(&key, &action, window, cx);
            cx.stop_propagation();
        })
    }

    /// One control row of an `app` block: its label, then the control.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn native_app_control(
        &self,
        root: Div,
        node: &Node,
        key: &ViewKey,
        palette: Palette,
        node_id: &SharedString,
        observed_name: &dyn Fn(String) -> String,
        cx: &mut Context<Self>,
    ) -> Div {
        let Kind::Control {
            style,
            value,
            min,
            max,
            step,
            shown,
            unit,
            options,
        } = &node.kind
        else {
            return root;
        };
        let Some(action) = node.action.clone() else {
            return root;
        };
        let focus = self
            .native
            .controls
            .get(&(key.clone(), node.key.clone()))
            .cloned();
        let anchor = |part: &str| observed_name(format!("plugin-control/{}{part}", node.key));
        let control = match style.as_str() {
            "stepper" => self.app_stepper(
                node_id,
                key,
                &action,
                *value,
                (*min, *max),
                *step,
                unit,
                palette,
                &anchor,
                cx,
            ),
            "choice" => {
                self.app_choice(node_id, key, &action, *value, options, palette, &anchor, cx)
            }
            "toggle" => toggle_pill(node_id, *value != 0., palette).into_any_element(),
            "slider" => self.app_slider(
                node_id,
                key,
                &action,
                *value,
                (*min, *max),
                shown,
                palette,
                &anchor,
                cx,
            ),
            _ => self.app_number(node, key, unit, palette, &anchor, cx),
        };
        let keys = {
            let (key, action, style, options) =
                (key.clone(), action.clone(), style.clone(), options.clone());
            let (value, range, step) = (*value, (*min, *max), *step);
            cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                let pressed = event.keystroke.key.as_str();
                if let Some(n) = keyed(&style, value, range, step, &options, pressed) {
                    let mut action = action.clone();
                    action.value["value"] = json!(n);
                    app.native_action(&key, &action, window, cx);
                    cx.stop_propagation();
                }
            })
        };
        let toggle = (style == "toggle").then(|| {
            self.app_set::<ClickEvent>(key, &action, if *value != 0. { 0. } else { 1. }, cx)
        });
        let role = match style.as_str() {
            "toggle" => "switch",
            "slider" => "slider",
            "choice" => "radiogroup",
            _ => "spinbutton",
        };
        let observed = focus.clone().map(|focus| probe::Control {
            role,
            name: format!("{} {}", node.text, shown),
            focus,
            disabled: false,
        });
        root.w_full().child(
            div()
                .id(node_id.clone())
                .relative()
                .flex()
                .items_center()
                .w_full()
                .min_h(px(48.))
                .px(px(8.))
                .py(px(6.))
                .gap(px(16.))
                .rounded(px(10.))
                .when_some(focus.clone(), |r, f| {
                    let grab = f.clone();
                    // The row keeps the focus a click gives it: the transcript
                    // under it would otherwise hand it back to the composer.
                    r.track_focus(&f)
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            grab.focus(window);
                            cx.stop_propagation();
                        })
                })
                .when(keyboard_focus(), |r| {
                    r.focus(move |s| s.bg(palette.ink.opacity(0.05)))
                })
                .when_some(toggle, |r, toggle| {
                    r.cursor_pointer()
                        .hover(move |s| s.bg(palette.ink.opacity(0.03)))
                        .on_click(toggle)
                })
                .on_key_down(keys)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::theme::scaled(13.5))
                        .line_height(crate::theme::scaled(20.))
                        .text_color(palette.ink)
                        .child(node.text.clone()),
                )
                .child(control)
                .children(probe::region(&self.probe, anchor(""), observed)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn app_stepper(
        &self,
        node_id: &SharedString,
        key: &ViewKey,
        action: &plugins::Action,
        value: f64,
        range: (Option<f64>, Option<f64>),
        step: f64,
        unit: &str,
        palette: Palette,
        anchor: &dyn Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let down = value - step >= range.0.unwrap_or(f64::NEG_INFINITY) - 1e-9;
        let up = value + step <= range.1.unwrap_or(f64::INFINITY) + 1e-9;
        let button =
            |name: &'static str, part: &str, enabled: bool, to: f64, cx: &mut Context<Self>| {
                let press = enabled.then(|| self.app_set::<ClickEvent>(key, action, to, cx));
                div()
                    .id(SharedString::from(format!("{node_id}/{part}")))
                    .relative()
                    .flex()
                    .flex_none()
                    .size(px(30.))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when_some(press, |b, press| {
                        b.cursor_pointer()
                            .bg(palette.elevated)
                            .shadow(lift(palette))
                            .hover(move |s| s.bg(palette.hover))
                            .active(move |s| s.bg(palette.ink.opacity(0.14)))
                            .on_click(press)
                    })
                    .when(!enabled, |b| b.opacity(0.32))
                    .child(icon(name, palette.ink, 14.))
                    .children(probe::region(
                        &self.probe,
                        anchor(&format!("/{part}")),
                        None,
                    ))
            };
        let (prefix, suffix) = split_unit(unit);
        row()
            .flex_none()
            .gap(px(4.))
            .p(px(3.))
            .rounded_full()
            .bg(palette.ink.opacity(0.05))
            .border_1()
            .border_color(palette.ink.opacity(0.08))
            .child(button("minus", "down", down, value - step, cx))
            .child(div().min_w(px(46.)).flex().justify_center().child(Ticker {
                id: SharedString::from(format!("{node_id}/value")),
                label: String::new(),
                value: Some(value),
                decimals: step_places(step),
                prefix,
                unit: suffix,
                look: Look::Inline,
                palette,
            }))
            .child(button("plus", "up", up, value + step, cx))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn app_choice(
        &self,
        node_id: &SharedString,
        key: &ViewKey,
        action: &plugins::Action,
        value: f64,
        options: &[Choice],
        palette: Palette,
        anchor: &dyn Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        row()
            .flex_none()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(11.))
            .bg(palette.ink.opacity(0.05))
            .border_1()
            .border_color(palette.ink.opacity(0.08))
            .children(options.iter().enumerate().map(|(i, o)| {
                let chosen = (o.value - value).abs() < 1e-9;
                let press = (!chosen).then(|| self.app_set::<ClickEvent>(key, action, o.value, cx));
                div()
                    .id(SharedString::from(format!("{node_id}/option/{i}")))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(28.))
                    .min_w(px(44.))
                    .px(px(11.))
                    .rounded(px(8.))
                    .text_size(crate::theme::scaled(13.))
                    .font_weight(if chosen {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if chosen { palette.ink } else { palette.muted })
                    .when(chosen, |s| s.bg(palette.elevated).shadow(lift(palette)))
                    .when_some(press, |s, press| {
                        s.cursor_pointer()
                            .hover(move |s| s.text_color(palette.ink).bg(palette.ink.opacity(0.04)))
                            .active(move |s| s.bg(palette.ink.opacity(0.1)))
                            .on_click(press)
                    })
                    .child(o.label.clone())
                    .children(probe::region(
                        &self.probe,
                        anchor(&format!("/option/{i}")),
                        None,
                    ))
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn app_slider(
        &self,
        node_id: &SharedString,
        key: &ViewKey,
        action: &plugins::Action,
        value: f64,
        range: (Option<f64>, Option<f64>),
        shown: &str,
        palette: Palette,
        anchor: &dyn Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (lo, hi) = (
            range.0.unwrap_or(0.),
            range.1.unwrap_or(100.).max(range.0.unwrap_or(0.) + 1e-9),
        );
        let share = ((value - lo) / (hi - lo)).clamp(0., 1.) as f32;
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let at = move |bounds: &Rc<Cell<Option<Bounds<Pixels>>>>, x: Pixels| {
            bounds.get().map(|b| {
                let f = (f32::from(x - b.left()) / f32::from(b.size.width).max(1.)).clamp(0., 1.);
                lo + f64::from(f) * (hi - lo)
            })
        };
        let set = |n: f64,
                   app: &mut Workspace,
                   window: &mut Window,
                   cx: &mut Context<Workspace>,
                   key: &ViewKey,
                   action: &plugins::Action| {
            let mut action = action.clone();
            action.value["value"] = json!(n);
            app.native_action(key, &action, window, cx);
        };
        let (pressed, dragged, painted) = (bounds.clone(), bounds.clone(), bounds.clone());
        let (down_key, down_action, move_key, move_action) =
            (key.clone(), action.clone(), key.clone(), action.clone());
        let color = accent(palette);
        row()
            .flex_none()
            .gap(px(12.))
            .child(
                div()
                    .id(SharedString::from(format!("{node_id}/track")))
                    .relative()
                    .w(px(190.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        canvas(move |b, _, _| painted.set(Some(b)), |_, (), _, _| ())
                            .absolute()
                            .inset_0(),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .bg(palette.ink.opacity(0.09))
                            .child(div().h_full().w(relative(share)).rounded_full().bg(color))
                            .child(
                                div().absolute().top(px(-6.)).left(relative(share)).child(
                                    div()
                                        .absolute()
                                        .left(px(-9.))
                                        .size(px(18.))
                                        .rounded_full()
                                        .bg(palette.elevated)
                                        .border_1()
                                        .border_color(palette.ink.opacity(0.14))
                                        .shadow(lift(palette)),
                                ),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, event: &MouseDownEvent, window, cx| {
                            if let Some(n) = at(&pressed, event.position.x) {
                                set(n, app, window, cx, &down_key, &down_action);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |app, event: &MouseMoveEvent, window, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            if let Some(n) = at(&dragged, event.position.x) {
                                set(n, app, window, cx, &move_key, &move_action);
                            }
                        }
                    }))
                    .children(probe::region(&self.probe, anchor("/track"), None)),
            )
            .child(
                mono(div())
                    .min_w(px(60.))
                    .text_right()
                    .text_size(crate::theme::scaled(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.ink)
                    .child(shown.to_string()),
            )
            .into_any_element()
    }

    fn app_number(
        &self,
        node: &Node,
        key: &ViewKey,
        unit: &str,
        palette: Palette,
        anchor: &dyn Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (prefix, suffix) = split_unit(unit);
        let Some(editor) = self.native.editors.get(&(key.clone(), node.key.clone())) else {
            return div().into_any_element();
        };
        let focus = editor.read(cx).focus.clone();
        let grab = focus.clone();
        let quiet = |text: String| {
            div()
                .flex_none()
                .text_size(crate::theme::scaled(13.5))
                .text_color(palette.muted)
                .child(text)
        };
        div()
            .id(SharedString::from(format!(
                "native-app-number/{}/{}",
                key.resource, node.key
            )))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .w(px(150.))
            .h(px(36.))
            .px(px(11.))
            .rounded(px(10.))
            .border_1()
            .border_color(palette.ink.opacity(0.1))
            .bg(palette.ink.opacity(0.04))
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                grab.focus(window);
                cx.stop_propagation();
            })
            .when(!prefix.is_empty(), |b| b.child(quiet(prefix)))
            .child(
                mono(div())
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::theme::scaled(14.))
                    .child(editor.clone()),
            )
            .when(!suffix.is_empty(), |b| b.child(quiet(suffix)))
            .children(probe::region(
                &self.probe,
                anchor("/input"),
                Some(probe::Control {
                    role: "textbox",
                    name: node.text.clone(),
                    focus,
                    disabled: false,
                }),
            ))
            .into_any_element()
    }
}

/// A leading currency sign goes before the number; the rest trails it.
fn split_unit(unit: &str) -> (String, String) {
    match unit.chars().next() {
        Some(c) if "₹$€£¥".contains(c) => {
            (c.to_string(), unit[c.len_utf8()..].trim().to_string())
        }
        _ => (String::new(), unit.to_string()),
    }
}

struct PillMotion {
    on: bool,
    changed: Option<Instant>,
}
/// The on/off pill, its knob sliding over 150 ms as the shell's switches do.
fn toggle_pill(id: &SharedString, on: bool, palette: Palette) -> Pill {
    Pill {
        id: SharedString::from(format!("{id}/pill")),
        on,
        palette,
    }
}
#[derive(IntoElement)]
struct Pill {
    id: SharedString,
    on: bool,
    palette: Palette,
}
impl RenderOnce for Pill {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (on, palette) = (self.on, self.palette);
        let motion = window.use_keyed_state(self.id, cx, |_, _| PillMotion { on, changed: None });
        let progress = motion.update(cx, |m, _| {
            if m.on != on {
                m.on = on;
                m.changed = Some(Instant::now());
            }
            let t = m.changed.filter(|_| !reduced_motion()).map_or(1., |at| {
                at.elapsed().as_secs_f32() / SWITCH_MOTION.as_secs_f32()
            });
            if t >= 1. {
                m.changed = None;
            }
            ease_out(t)
        });
        if progress < 1. {
            window.request_animation_frame();
        }
        let position = if on { progress } else { 1. - progress };
        let color = accent(palette);
        let off = palette.ink.opacity(if palette.dark { 0.2 } else { 0.16 });
        let track = Hsla {
            a: off.a + (color.a - off.a) * position,
            ..if position > 0.5 { color } else { off }
        };
        div()
            .relative()
            .flex_none()
            .w(px(38.))
            .h(px(22.))
            .rounded_full()
            .bg(track)
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(2. + 16. * position))
                    .size(px(18.))
                    .rounded_full()
                    .bg(white())
                    .shadow(lift(palette)),
            )
    }
}

/// How a result reads: the tool's main one, a small one beside it, or the
/// number inside a stepper.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Hero,
    Small,
    Inline,
}
struct Tick {
    from: f64,
    to: f64,
    at: Option<Instant>,
}
impl Tick {
    fn now(&mut self) -> f64 {
        let Some(at) = self.at.filter(|_| !reduced_motion()) else {
            self.at = None;
            return self.to;
        };
        let t = at.elapsed().as_secs_f32() / TICK.as_secs_f32();
        if t >= 1. {
            self.at = None;
            return self.to;
        }
        self.from + (self.to - self.from) * f64::from(ease_out(t))
    }
}

/// A number that ticks to each new value instead of jumping.
#[derive(IntoElement)]
struct Ticker {
    id: SharedString,
    label: String,
    value: Option<f64>,
    decimals: u8,
    prefix: String,
    unit: String,
    look: Look,
    palette: Palette,
}
impl RenderOnce for Ticker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.palette;
        let start = self.value.unwrap_or(0.);
        let motion = window.use_keyed_state(self.id.clone(), cx, |_, _| Tick {
            from: start,
            to: start,
            at: None,
        });
        let (shown, moving) = motion.update(cx, |m, _| {
            if let Some(v) = self.value.filter(|v| (*v - m.to).abs() > f64::EPSILON) {
                m.from = m.now();
                m.to = v;
                m.at = Some(Instant::now());
            }
            (m.now(), m.at.is_some())
        });
        if moving {
            window.request_animation_frame();
        }
        let number = self
            .value
            .map_or_else(|| "–".to_string(), |_| fixed(shown, self.decimals));
        let (size, side, weight) = match self.look {
            Look::Hero => (44., 24., FontWeight::SEMIBOLD),
            Look::Small => (17., 13., FontWeight::SEMIBOLD),
            Look::Inline => (15., 12., FontWeight::SEMIBOLD),
        };
        let quiet = |text: String| {
            div()
                .text_size(crate::theme::scaled(side))
                .text_color(palette.muted)
                .child(text)
        };
        let figure = row()
            .items_baseline()
            .gap(px(if self.look == Look::Hero { 3. } else { 2. }))
            .when(!self.prefix.is_empty() && self.value.is_some(), |r| {
                r.child(quiet(self.prefix.clone()))
            })
            .child(
                // A stepper's small number keeps its width; results read in the UI's own figures.
                (if self.look == Look::Inline {
                    mono(div())
                } else {
                    div()
                })
                .whitespace_nowrap()
                .text_size(crate::theme::scaled(size))
                .line_height(crate::theme::scaled(size * 1.15))
                .font_weight(weight)
                .text_color(palette.ink)
                .child(number),
            )
            .when(!self.unit.is_empty() && self.value.is_some(), |r| {
                r.child(quiet(self.unit.clone()))
            });
        if self.look == Look::Inline {
            return figure;
        }
        let label = div()
            .text_size(crate::theme::scaled(if self.look == Look::Hero {
                11.
            } else {
                11.5
            }))
            .line_height(crate::theme::scaled(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.muted)
            .child(if self.look == Look::Hero {
                self.label.to_uppercase()
            } else {
                self.label.clone()
            });
        column()
            .gap(px(if self.look == Look::Hero { 2. } else { 1. }))
            .child(label)
            .child(figure)
    }
}

/// A result of an `app` block: the main one large across the panel, the rest
/// small beside each other under it.
pub(super) fn readout(root: Div, node: &Node, node_id: &SharedString, palette: Palette) -> Div {
    let Kind::Readout {
        label,
        value,
        prefix,
        unit,
        decimals,
        big,
    } = &node.kind
    else {
        return root;
    };
    root.when(*big, |r| r.w_full())
        .when(!*big, |r| r.min_w(px(96.)))
        .px(px(8.))
        .pt(px(if *big { 14. } else { 0. }))
        .pb(px(if *big { 0. } else { 10. }))
        .child(Ticker {
            id: SharedString::from(format!("{node_id}/tick")),
            label: label.clone(),
            value: *value,
            decimals: *decimals,
            prefix: prefix.clone(),
            unit: unit.clone(),
            look: if *big { Look::Hero } else { Look::Small },
            palette,
        })
}
