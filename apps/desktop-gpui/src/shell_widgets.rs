//! Small shared shell widgets: the tooltip every icon-only button carries and
//! the on/off switch every boolean setting uses.
use crate::theme::Palette;
use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

/// Motion for small state changes: an ease-out close to
/// `cubic-bezier(.2,.7,.3,1)`, never overshooting.
pub(crate) const SWITCH_MOTION: Duration = Duration::from_millis(150);

pub(crate) use hermes_desktop_gpui::sidebar_motion::ease_out;

/// The person asked for less motion: `PANTHEON_REDUCE_MOTION=1`, or (Linux)
/// GTK's `gtk-enable-animations=false`. Read once per process.
pub(crate) fn reduced_motion() -> bool {
    static REDUCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REDUCED.get_or_init(|| {
        if [
            "PANTHEON_REDUCE_MOTION",
            "PANTHEON_REDUCED_MOTION",
            "HERMES_GPUI_REDUCED_MOTION",
        ]
        .iter()
        .any(|name| std::env::var(name).is_ok_and(|v| !matches!(v.as_str(), "" | "0" | "false")))
        {
            return true;
        }
        gtk_animations_disabled()
    })
}

fn gtk_animations_disabled() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        });
    let Some(config) = config else {
        return false;
    };
    ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"]
        .iter()
        .filter_map(|file| std::fs::read_to_string(config.join(file)).ok())
        .any(|text| {
            text.lines().any(|line| {
                let line: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                line == "gtk-enable-animations=false" || line == "gtk-enable-animations=0"
            })
        })
}

/// Redraws a second for an endless loop. Any change redraws the whole window, so a loop that asked
/// for every frame kept a 144 Hz screen's worth of work going for as long as an agent ran.
pub(crate) const BREATH: Duration = Duration::from_millis(100);
pub(crate) const FLOW: Duration = Duration::from_millis(33);

/// The views an endless loop will redraw at its next step: one timer each, however many loops it shows.
#[derive(Default)]
struct Stepping(std::collections::HashSet<EntityId>);
impl Global for Stepping {}

/// Motion that never ends (a dot that breathes while an agent works): `draw` gets the place in the
/// `cycle`, 0 to 1, and is asked again once per `step`. A window nobody sees stops asking.
#[derive(IntoElement)]
pub(crate) struct Endless {
    cycle: Duration,
    step: Duration,
    draw: Box<dyn FnOnce(f32) -> AnyElement>,
}

pub(crate) fn endless(
    cycle: Duration,
    step: Duration,
    draw: impl FnOnce(f32) -> AnyElement + 'static,
) -> Endless {
    Endless {
        cycle,
        step,
        draw: Box::new(draw),
    }
}

fn cycle_place(elapsed: Duration, cycle: Duration) -> f32 {
    (elapsed.as_secs_f64() / cycle.as_secs_f64()).fract() as f32
}

impl RenderOnce for Endless {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        let view = window.current_view();
        if cx.default_global::<Stepping>().0.insert(view) {
            let step = self.step;
            cx.spawn(async move |cx| {
                cx.background_executor().timer(step).await;
                let _ = cx.update(|cx| {
                    cx.default_global::<Stepping>().0.remove(&view);
                    cx.notify(view);
                });
            })
            .detach();
        }
        (self.draw)(cycle_place(START.elapsed(), self.cycle))
    }
}

/// One quiet line of text next to the pointer. `detail` is an optional
/// muted suffix such as a keyboard shortcut.
pub(crate) struct Tooltip {
    text: SharedString,
    detail: Option<SharedString>,
    palette: Palette,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .py(px(4.))
            // Clear of the pointer, and always on an opaque surface so it reads
            // over glass.
            .ml(px(10.))
            .mt(px(14.))
            .rounded(px(6.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .font_family("Geist")
            .text_size(crate::theme::scaled(12.))
            .text_color(palette.ink)
            .child(self.text.clone())
            .when_some(self.detail.clone(), |tip, detail| {
                tip.child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::scaled(11.))
                        .text_color(palette.muted)
                        .child(detail),
                )
            })
    }
}

/// Builds the shared tooltip for helpers that already receive an App context.
pub(crate) fn tooltip_view(
    text: impl Into<SharedString>,
    palette: Palette,
    cx: &mut App,
) -> AnyView {
    cx.new(|_| Tooltip {
        text: text.into(),
        detail: None,
        palette,
    })
    .into()
}

/// `.tooltip(tooltip("Grid", palette))`
pub(crate) fn tooltip(
    text: impl Into<SharedString>,
    palette: Palette,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    tooltip_with(text, None::<SharedString>, palette)
}

/// A tooltip with a muted detail, e.g. `tooltip_with("New chat", Some("Ctrl N"), palette)`.
pub(crate) fn tooltip_with(
    text: impl Into<SharedString>,
    detail: Option<impl Into<SharedString>>,
    palette: Palette,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let detail = detail.map(Into::into);
    move |_, cx| {
        cx.new(|_| Tooltip {
            text: text.clone(),
            detail: detail.clone(),
            palette,
        })
        .into()
    }
}

const TRACK_W: f32 = 30.;
const TRACK_H: f32 = 18.;
const KNOB: f32 = 14.;
const KNOB_INSET: f32 = 2.;

struct SwitchMotion {
    on: bool,
    changed: Option<Instant>,
}

type Toggle = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// A setting row: label (and optional one-line description) on the left, a
/// pill switch on the right. The whole row is the hit target, so the label
/// is clickable; it is keyboard focusable and toggles with Enter/Space.
#[derive(IntoElement)]
pub(crate) struct Switch {
    id: ElementId,
    label: SharedString,
    description: Option<SharedString>,
    on: bool,
    disabled: bool,
    palette: Palette,
    on_toggle: Option<Toggle>,
    probe: Option<AnyElement>,
}

pub(crate) fn switch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    palette: Palette,
) -> Switch {
    Switch {
        id: id.into(),
        label: label.into(),
        description: None,
        on,
        disabled: false,
        palette,
        on_toggle: None,
        probe: None,
    }
}

impl Switch {
    pub(crate) fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(text.into());
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with the requested new value's opposite already applied by the
    /// caller; the switch itself only renders `on`.
    pub(crate) fn on_toggle(mut self, toggle: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(toggle));
        self
    }

    /// Fixture observation region (see `probe::region`).
    pub(crate) fn probe(mut self, region: Option<impl IntoElement>) -> Self {
        self.probe = region.map(IntoElement::into_any_element);
        self
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.palette;
        let on = self.on;
        let motion = window.use_keyed_state(self.id.clone(), cx, |_, _| SwitchMotion {
            on,
            changed: None,
        });
        let progress = motion.update(cx, |motion, _| {
            if motion.on != on {
                motion.on = on;
                motion.changed = Some(Instant::now());
            }
            let elapsed = motion.changed.map_or(1., |at| {
                at.elapsed().as_secs_f32() / SWITCH_MOTION.as_secs_f32()
            });
            if elapsed >= 1. {
                motion.changed = None;
            }
            ease_out(elapsed)
        });
        if progress < 1. {
            window.request_animation_frame();
        }
        // 0 = off, 1 = on, eased between the two while it moves.
        let position = if on { progress } else { 1. - progress };
        // Monochrome, like the rest of the shell: an ink pill when on.
        // Interpolate alpha directly: `Hsla::blend` keeps the base alpha, so an
        // ink-on-faint-ink blend would leave the "on" track as faint as "off".
        let off_alpha = if palette.dark { 0.20 } else { 0.16 };
        let track = palette
            .ink
            .opacity(off_alpha + (0.92 - off_alpha) * position);
        let knob_x = KNOB_INSET + (TRACK_W - KNOB - 2. * KNOB_INSET) * position;
        let knob = match (palette.dark, position > 0.5) {
            (true, true) => palette.elevated.opacity(1.),
            (true, false) => palette.ink.opacity(0.92),
            (false, _) => gpui::white(),
        };
        let disabled = self.disabled;
        let toggle = self.on_toggle;
        let pill = div()
            .relative()
            .flex_none()
            .w(px(TRACK_W))
            .h(px(TRACK_H))
            .rounded_full()
            .bg(track)
            .child(
                div()
                    .absolute()
                    .top(px(KNOB_INSET))
                    .left(px(knob_x))
                    .size(px(KNOB))
                    .rounded_full()
                    .bg(knob)
                    .border_1()
                    .border_color(gpui::black().opacity(0.08)),
            );
        div()
            .id(self.id)
            .relative()
            .flex()
            .items_center()
            .gap(px(16.))
            .w_full()
            .min_h(px(44.))
            .px(px(10.))
            .py(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(gpui::transparent_black())
            .children(self.probe)
            .when(!disabled, |row| {
                row.tab_index(0)
                    .cursor_pointer()
                    .hover(move |row| row.bg(palette.hover))
                    .when(crate::ui::keyboard_focus(), |row| {
                        row.focus(move |row| row.border_color(palette.ink.opacity(0.28)))
                    })
            })
            .when(disabled, |row| row.opacity(0.45))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(14.))
                            .text_color(palette.ink)
                            .child(self.label),
                    )
                    .when_some(self.description, |text, description| {
                        text.child(
                            div()
                                .text_size(crate::theme::scaled(12.))
                                .line_height(crate::theme::scaled(17.))
                                .text_color(palette.muted)
                                .child(description),
                        )
                    }),
            )
            .child(pill)
            .when_some(toggle.filter(|_| !disabled), |row, toggle| {
                let toggle = std::rc::Rc::new(toggle);
                let key_toggle = toggle.clone();
                row.on_click(move |_, window, cx| toggle(window, cx))
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                            cx.stop_propagation();
                            key_toggle(window, cx);
                        }
                    })
            })
    }
}

/// A section heading for settings pages: small, muted, generous space above.
pub(crate) fn section(label: impl Into<SharedString>, palette: Palette) -> Div {
    div()
        .pt(px(18.))
        .pb(px(6.))
        .px(px(10.))
        .text_size(crate::theme::scaled(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.muted)
        .child(label.into())
}

/// A segmented choice (Light / Dark / Walglass). One rounded track, the
/// chosen segment raised.
pub(crate) fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    choices: &[(T, &'static str)],
    selected: T,
    palette: Palette,
    probe_region: impl Fn(&'static str) -> Option<AnyElement>,
    choose: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(palette.ink.opacity(if palette.dark { 0.06 } else { 0.05 }))
        .children(choices.iter().enumerate().map(|(index, &(value, label))| {
            let chosen = value == selected;
            let choose = choose.clone();
            div()
                .id((id, index))
                .relative()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h(px(28.))
                .px(px(12.))
                .rounded(px(6.))
                .tab_index(0)
                .cursor_pointer()
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(crate::theme::scaled(13.))
                .text_color(if chosen { palette.ink } else { palette.muted })
                .when(chosen, |segment| {
                    // A raised segment is invisible on white glass; a quiet
                    // ink fill reads on every surface.
                    segment
                        .bg(palette.ink.opacity(if palette.dark { 0.14 } else { 0.10 }))
                        .font_weight(FontWeight::MEDIUM)
                        .border_color(palette.line)
                })
                .when(!chosen, |segment| {
                    segment.hover(move |segment| segment.bg(palette.hover))
                })
                .focus(move |segment| segment.border_color(palette.ink.opacity(0.28)))
                .children(probe_region(label))
                .child(label)
                .on_click(move |_, window, cx| choose(value, window, cx))
        }))
}

/// Fixture-only stand-in for a desktop wallpaper behind a transparent window.
/// Headless compositors show nothing behind the client, so the synthetic
/// fixture paints a deliberately bright, busy scene to prove glass surfaces
/// stay legible. Never painted for a real gateway.
pub(crate) fn fixture_wallpaper() -> Div {
    let blob = |left: f32, top: f32, size: f32, color: u32| {
        div()
            .absolute()
            .left(relative(left))
            .top(relative(top))
            .size(px(size))
            .rounded_full()
            .bg(rgb(color))
    };
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(linear_gradient(
            160.,
            linear_color_stop(rgb(0xfdf6e3), 0.),
            linear_color_stop(rgb(0x9ad0ff), 1.),
        ))
        .child(blob(-0.05, 0.08, 420., 0xffd166))
        .child(blob(0.55, -0.12, 520., 0xffffff))
        .child(blob(0.30, 0.55, 460., 0xff9fb2))
        .child(blob(0.78, 0.60, 380., 0x8be9b0))
}

#[cfg(test)]
mod tests {
    use super::ease_out;

    #[test]
    fn easing_is_monotonic_and_does_not_overshoot() {
        let samples: Vec<f32> = (0..=20).map(|i| ease_out(i as f32 / 20.)).collect();
        assert_eq!(samples[0], 0.);
        assert_eq!(samples[20], 1.);
        assert!(samples.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(samples.iter().all(|value| (0. ..=1.).contains(value)));
        // Ease-out: most of the travel happens early.
        assert!(ease_out(0.3) > 0.6);
    }
}
