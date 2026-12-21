//! Charts the reader can touch. Hovering a point, bar or slice previews its value
//! in the chart's header; a click pins it, and a second click on it, a click on
//! empty plot space or Esc lets it go. The chosen mark stays lit while the rest
//! dim, easing over 150 ms (at once when motion is reduced). With the chart
//! focused, the arrow keys walk the marks.
use super::widgets::{card, compact, dot, fade, glow, mono, nice, paint_series, series_color};
use crate::{
    probe::Probe,
    shell_widgets::{SWITCH_MOTION, ease_out, reduced_motion},
    theme::Palette,
    ui::{column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::Series;
use std::{cell::Cell, f32::consts::TAU, rc::Rc, time::Instant};

const PLOT: f32 = 156.;
/// How strongly an unlit mark draws while another one is lit.
const DIM: f32 = 0.36;
const PIE: f32 = 168.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    series: usize,
    index: usize,
}

/// The chart's own state, kept across frames by element id.
struct Pick {
    hover: Option<Mark>,
    pinned: Option<Mark>,
    /// What was lit before the last change, and when it changed.
    was: Option<Mark>,
    changed: Option<Instant>,
    focus: FocusHandle,
}
impl Pick {
    fn lit(&self) -> Option<Mark> {
        self.hover.or(self.pinned)
    }
    fn set(&mut self, hover: Option<Mark>, pinned: Option<Mark>) {
        let before = self.lit();
        self.hover = hover;
        self.pinned = pinned;
        if self.lit() != before {
            self.was = before;
            self.changed = Some(Instant::now());
        }
    }
}

fn hover(state: &Entity<Pick>, mark: Option<Mark>, cx: &mut App) {
    state.update(cx, |p, cx| {
        if p.hover != mark {
            let pinned = p.pinned;
            p.set(mark, pinned);
            cx.notify();
        }
    });
}
fn leave(state: &Entity<Pick>, mark: Mark, cx: &mut App) {
    if state.read(cx).hover == Some(mark) {
        hover(state, None, cx);
    }
}
/// A click: on a mark pins it (or lets it go when it is the pinned one), on
/// empty plot space lets go of everything.
fn press(state: &Entity<Pick>, mark: Option<Mark>, window: &mut Window, cx: &mut App) {
    state.update(cx, |p, cx| {
        let pinned = match mark {
            Some(m) if p.pinned == Some(m) => None,
            m => m,
        };
        let hover = if pinned.is_some() { p.hover } else { None };
        p.set(hover, pinned);
        p.focus.focus(window);
        cx.notify();
    });
}

/// How each mark draws this frame, eased between what was lit and what is.
#[derive(Clone, Copy)]
struct Emphasis {
    lit: Option<Mark>,
    was: Option<Mark>,
    t: f32,
}
impl Emphasis {
    fn ease(&self, weight: impl Fn(Option<Mark>) -> f32) -> f32 {
        weight(self.was) + (weight(self.lit) - weight(self.was)) * self.t
    }
    /// 1 when this mark is lit or nothing is; DIM while another mark is.
    fn alpha(&self, m: Mark) -> f32 {
        self.ease(|pick| match pick {
            Some(p) if p != m => DIM,
            _ => 1.,
        })
    }
    /// A line's strength: its series is lit, or nothing is.
    fn series(&self, s: usize) -> f32 {
        self.ease(|pick| match pick {
            Some(p) if p.series != s => DIM,
            _ => 1.,
        })
    }
    /// 0..1: how lit this very mark is.
    fn glow(&self, m: Mark) -> f32 {
        self.ease(|pick| if pick == Some(m) { 1. } else { 0. })
    }
}

/// What every plot builder shares.
#[derive(Clone)]
struct Ctx {
    state: Entity<Pick>,
    fx: Emphasis,
    palette: Palette,
    probe: Option<Probe>,
    /// The probe anchor every mark extends: "<prefix>chart-mark/<node key>".
    anchor: String,
    /// The chart node's element id, which every mark's id extends.
    id: SharedString,
}
impl Ctx {
    /// A mark's hit target: hover previews it; a click pins it or lets it go.
    fn target(&self, m: Mark) -> Stateful<Div> {
        let name = format!("{}/{}/{}", self.anchor, m.series, m.index);
        let (on_hover, on_press) = (self.state.clone(), self.state.clone());
        div()
            .id(SharedString::from(format!(
                "{}/mark/{}/{}",
                self.id, m.series, m.index
            )))
            .cursor_pointer()
            .on_hover(move |inside: &bool, _, cx| {
                if *inside {
                    hover(&on_hover, Some(m), cx);
                } else {
                    leave(&on_hover, m, cx);
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                press(&on_press, Some(m), window, cx);
            })
            .children(self.probe.as_ref().map(|p| p.region(name, None)))
    }
}

#[derive(IntoElement)]
pub(super) struct Chart {
    pub id: SharedString,
    /// The node's key, for the probe's anchors.
    pub key: String,
    /// The probe's prefix for a view behind another overlay.
    pub prefix: String,
    pub title: String,
    pub unit: String,
    pub kind: String,
    pub labels: Vec<String>,
    pub series: Vec<Series>,
    /// Inside a block card (a calculator's curve): no second card around it.
    pub inset: bool,
    pub palette: Palette,
    pub probe: Option<Probe>,
}

impl RenderOnce for Chart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.palette;
        let values: Vec<f64> = self
            .series
            .iter()
            .flat_map(|s| s.values.iter().flatten())
            .copied()
            .collect();
        if values.is_empty() {
            return frame(self.inset, palette)
                .gap(px(8.))
                .child(header(&self, None, palette))
                .child(
                    div()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.muted)
                        .child("No chart data"),
                );
        }
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| Pick {
            hover: None,
            pinned: None,
            was: None,
            changed: None,
            focus: cx.focus_handle().tab_stop(true),
        });
        let (lit, was, changed, focus) = {
            let p = state.read(cx);
            (p.lit(), p.was, p.changed, p.focus.clone())
        };
        let t = match changed {
            Some(at) if !reduced_motion() => {
                ease_out(at.elapsed().as_secs_f32() / SWITCH_MOTION.as_secs_f32())
            }
            _ => 1.,
        };
        if t < 1. {
            window.request_animation_frame();
        }
        let ctx = Ctx {
            state: state.clone(),
            fx: Emphasis { lit, was, t },
            palette,
            probe: self.probe.clone(),
            anchor: format!("{}chart-mark/{}", self.prefix, self.key),
            id: self.id.clone(),
        };
        let plot = match self.kind.as_str() {
            "pie" | "donut" => pie(&ctx, &self),
            "hbar" => hbar(&ctx, &self),
            "scatter" => scatter(&ctx, &self),
            "bar" | "histogram" | "stacked" => cartesian(&ctx, &self, true),
            _ => cartesian(&ctx, &self, false),
        };
        let walkable = marks(&self);
        let keys = state.clone();
        let clear = state.clone();
        let escape = state.clone();
        frame(self.inset, palette)
            .track_focus(&focus)
            .when(crate::ui::keyboard_focus(), |c| {
                c.focus(move |s| s.border_color(palette.ink.opacity(0.28)))
            })
            .gap(px(16.))
            .child(header(
                &self,
                lit.map(|m| (m, if was.is_none() { t } else { 1. })),
                palette,
            ))
            .child(
                div()
                    .w_full()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        // Keep the focus the press gives the chart (for Esc and the
                        // arrows); the transcript under it would take it back.
                        cx.stop_propagation();
                        press(&clear, None, window, cx)
                    })
                    .child(plot),
            )
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if walk(&keys, event.keystroke.key.as_str(), &walkable, window, cx) {
                    cx.stop_propagation();
                }
            })
            // Esc is the workspace's Cancel binding, which runs before raw keys: a
            // lit chart takes it, and an unlit one passes it on (closing overlays).
            .on_action(move |_: &crate::ui::Cancel, window, cx| {
                if !walk(&escape, "escape", &[], window, cx) {
                    cx.propagate();
                }
            })
    }
}

/// The chart's own card, or a plain column when it already sits in one.
fn frame(inset: bool, palette: Palette) -> Div {
    if inset {
        div()
            .flex()
            .flex_col()
            .w_full()
            .border_1()
            .border_color(transparent_black())
    } else {
        card(palette)
    }
}

/// Every mark the chart draws, series by series, for the arrow keys.
fn marks(chart: &Chart) -> Vec<Mark> {
    let pie = matches!(chart.kind.as_str(), "pie" | "donut");
    chart
        .series
        .iter()
        .enumerate()
        .take(if pie { 1 } else { usize::MAX })
        .flat_map(|(series, s)| {
            s.values
                .iter()
                .enumerate()
                .filter(move |(_, v)| v.is_some_and(|v| !pie || v > 0.))
                .map(move |(index, _)| Mark { series, index })
        })
        .collect()
}

/// Esc lets go; ←/→ step along the lit series, ↑/↓ change series. True when the
/// key was the chart's.
fn walk(
    state: &Entity<Pick>,
    key: &str,
    marks: &[Mark],
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let current = state.read(cx).pinned.or(state.read(cx).lit());
    if key == "escape" {
        if state.read(cx).lit().is_none() && state.read(cx).pinned.is_none() {
            return false;
        }
        state.update(cx, |p, cx| {
            p.set(None, None);
            cx.notify();
        });
        return true;
    }
    let next = match (key, current) {
        ("left" | "right" | "up" | "down", None) => marks.first().copied(),
        ("left" | "right", Some(m)) => {
            let row: Vec<_> = marks.iter().filter(|k| k.series == m.series).collect();
            let at = row.iter().position(|k| **k == m).unwrap_or(0);
            let to = if key == "left" {
                at.checked_sub(1)
            } else {
                Some(at + 1)
            };
            to.and_then(|i| row.get(i)).map(|k| **k).or(Some(m))
        }
        ("up" | "down", Some(m)) => {
            let series = if key == "up" {
                m.series.checked_sub(1)
            } else {
                Some(m.series + 1)
            };
            series
                .and_then(|s| marks.iter().find(|k| k.series == s && k.index == m.index))
                .copied()
                .or(Some(m))
        }
        _ => return false,
    };
    state.update(cx, |p, cx| {
        p.set(None, next);
        p.focus.focus(window);
        cx.notify();
    });
    true
}

fn strip_unit(name: &str, unit: &str) -> String {
    name.strip_suffix(&format!(" ({unit})"))
        .unwrap_or(name)
        .to_string()
}
/// A value as the readout says it: grouped, at most two places, with its unit.
fn reading(v: f64, unit: &str) -> String {
    let n = if v.abs() >= 1e6 {
        compact(v)
    } else {
        let fixed = format!("{v:.2}");
        let fixed = fixed.trim_end_matches('0').trim_end_matches('.');
        let (whole, fraction) = fixed.split_once('.').unwrap_or((fixed, ""));
        let (sign, digits) = whole.strip_prefix('-').map_or(("", whole), |d| ("-", d));
        let mut grouped = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(c);
        }
        if fraction.is_empty() {
            format!("{sign}{grouped}")
        } else {
            format!("{sign}{grouped}.{fraction}")
        }
    };
    match unit.chars().next() {
        Some(c) if "₹$€£¥".contains(c) => {
            // A magnitude sits tight ($6.3M, ₹4Cr); a word keeps its space.
            let rest = unit[c.len_utf8()..].trim();
            let tight = rest.chars().count() <= 2;
            format!("{c}{n}{}{rest}", if tight { "" } else { " " })
        }
        _ if unit.is_empty() => n,
        _ if unit == "%" => format!("{n}%"),
        _ => format!("{n} {unit}"),
    }
}
/// A slice's colour: the four series hues, then quieter inks.
fn slice_color(i: usize, palette: Palette) -> Hsla {
    if i < 4 {
        series_color(i, palette)
    } else {
        palette.ink.opacity([0.5, 0.34, 0.22][(i - 4) % 3])
    }
}

/// The title and unit; on the right, the lit mark's readout, else the legend.
fn header(chart: &Chart, lit: Option<(Mark, f32)>, palette: Palette) -> Div {
    let series = &chart.series;
    let unit = &chart.unit;
    let right = match lit {
        Some((m, alpha)) => Some(readout(chart, m, alpha, palette).into_any_element()),
        None if series.len() > 1 => Some(
            row()
                .flex_wrap()
                .justify_end()
                .gap_x(px(12.))
                .children(series.iter().enumerate().map(|(i, s)| {
                    row()
                        .gap(px(6.))
                        .child(
                            div()
                                .size(px(8.))
                                .rounded(px(2.5))
                                .bg(series_color(i, palette)),
                        )
                        .child(super::design::words(
                            strip_unit(&s.name, unit),
                            super::design::Type::Caption,
                            palette,
                        ))
                }))
                .into_any_element(),
        ),
        None => None,
    };
    row()
        .w_full()
        .min_h(px(26.))
        .justify_between()
        .items_center()
        .gap(px(12.))
        .child(
            row()
                .min_w_0()
                .items_baseline()
                .gap(px(7.))
                .child(super::design::words(
                    chart.title.clone(),
                    super::design::Type::Title,
                    palette,
                ))
                .when(!unit.is_empty(), |r| {
                    r.child(super::design::words(
                        unit.clone(),
                        super::design::Type::Caption,
                        palette,
                    ))
                }),
        )
        .children(right)
}

/// The lit mark, said plainly: its colour, its series, where it sits and its value.
fn readout(chart: &Chart, m: Mark, alpha: f32, palette: Palette) -> Div {
    let pie = matches!(chart.kind.as_str(), "pie" | "donut");
    let Some(s) = chart.series.get(m.series) else {
        return div();
    };
    let value = s.values.get(m.index).copied().flatten();
    let color = if pie {
        slice_color(m.index, palette)
    } else {
        series_color(m.series, palette)
    };
    let label = chart.labels.get(m.index).cloned().unwrap_or_default();
    let (name, place) = if pie {
        let total: f64 = s.values.iter().flatten().filter(|v| **v > 0.).sum();
        let share = value
            .filter(|_| total > 0.)
            .map(|v| format!("{:.0}%", v / total * 100.))
            .unwrap_or_default();
        (label, share)
    } else if let Some(x) = s.x.get(m.index) {
        let place = if label.is_empty() {
            format!("x {}", reading(*x, ""))
        } else {
            format!("{label} · x {}", reading(*x, ""))
        };
        (strip_unit(&s.name, &chart.unit), place)
    } else {
        let name = if chart.series.len() > 1 {
            strip_unit(&s.name, &chart.unit)
        } else {
            String::new()
        };
        (name, label)
    };
    let quiet = |text: String| {
        div()
            .whitespace_nowrap()
            .text_size(crate::theme::scaled(12.))
            .text_color(palette.muted)
            .child(text)
    };
    row()
        .relative()
        .flex_none()
        .h(px(26.))
        .gap(px(8.))
        .pl(px(9.))
        .pr(px(11.))
        .rounded_full()
        .bg(palette.ink.opacity(0.06))
        .border_1()
        .border_color(palette.ink.opacity(0.08))
        .opacity(alpha)
        .child(
            div()
                .size(px(8.))
                .rounded_full()
                .bg(color)
                .shadow(glow(color.opacity(0.5), 6.)),
        )
        .when(!name.is_empty(), |r| r.child(quiet(name)))
        .when(!place.is_empty(), |r| r.child(quiet(place)))
        .child(
            div()
                .whitespace_nowrap()
                .text_size(crate::theme::scaled(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.ink)
                .child(value.map_or_else(|| "–".to_string(), |v| reading(v, &chart.unit))),
        )
        .children(
            chart
                .probe
                .as_ref()
                .map(|p| p.region(format!("{}chart-readout/{}", chart.prefix, chart.key), None)),
        )
}

/// A value axis from `min` to `max`: (low, high, step, ticks), on round steps.
fn scale(min: f64, max: f64) -> (f64, f64, f64, usize) {
    let step = nice((max - min).max(f64::EPSILON) * 1.08 / 4.);
    let lo = (min / step).floor() * step;
    let ticks = (((max - lo) * 1.04 / step).ceil() as usize).clamp(1, 8);
    (lo, lo + step * ticks as f64, step, ticks)
}
fn axis(lo: f64, hi: f64, ticks: usize, palette: Palette) -> Div {
    let step = (hi - lo) / ticks as f64;
    div()
        .relative()
        .flex_none()
        .w(px(34.))
        .h(px(PLOT))
        .children((0..=ticks).map(|i| {
            mono(div())
                .absolute()
                .left(px(0.))
                .right(px(0.))
                .top(px(PLOT * i as f32 / ticks as f32 - 7.))
                .text_right()
                .text_size(crate::theme::scaled(10.))
                .line_height(crate::theme::scaled(14.))
                .text_color(palette.muted.opacity(0.85))
                .child(compact(hi - step * i as f64))
        }))
}
fn grid(lo: f64, hi: f64, ticks: usize, palette: Palette) -> impl Iterator<Item = Div> {
    let step = (hi - lo) / ticks as f64;
    (0..=ticks).map(move |i| {
        let zero = (hi - step * i as f64).abs() < step * 1e-6;
        div()
            .absolute()
            .left(px(0.))
            .right(px(0.))
            .top(px(PLOT * i as f32 / ticks as f32))
            .h(px(1.))
            .bg(palette.ink.opacity(if zero { 0.16 } else { 0.06 }))
    })
}
/// The x labels under a plot: under their slots when few, five across when many.
fn names(labels: &[String], lit: Option<usize>, palette: Palette) -> Div {
    let name = |i: usize| {
        div()
            .min_w_0()
            .truncate()
            .when(lit == Some(i), |d| {
                d.text_color(palette.ink).font_weight(FontWeight::MEDIUM)
            })
            .child(labels[i].clone())
    };
    if labels.len() <= 8 {
        row()
            .w_full()
            .children((0..labels.len()).map(|i| name(i).flex_1().text_center()))
    } else {
        row()
            .w_full()
            .justify_between()
            .children((0..5).map(|k| name(k * (labels.len() - 1) / 4)))
    }
    .pt(px(8.))
    .text_size(crate::theme::scaled(11.))
    .line_height(crate::theme::scaled(14.))
    .text_color(palette.muted)
}
fn framed(lo: f64, hi: f64, ticks: usize, plot: Div, labels: Div, palette: Palette) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .child(axis(lo, hi, ticks, palette))
        .child(column().flex_1().min_w_0().child(plot).child(labels))
        .into_any_element()
}

/// Lines and areas on a canvas, or upright bars (stacked when asked), each with
/// its hit targets over it.
fn cartesian(c: &Ctx, chart: &Chart, bars: bool) -> AnyElement {
    let stacked = chart.kind == "stacked";
    let count = chart
        .series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0)
        .max(1);
    let (min, max) = if stacked {
        (0..count).fold((0f64, 0f64), |(lo, hi), i| {
            let (down, up) = chart
                .series
                .iter()
                .filter_map(|s| s.values.get(i).copied().flatten())
                .fold(
                    (0., 0.),
                    |(d, u), v| if v < 0. { (d + v, u) } else { (d, u + v) },
                );
            (lo.min(down), hi.max(up))
        })
    } else {
        chart
            .series
            .iter()
            .flat_map(|s| s.values.iter().flatten())
            .fold((0f64, 0f64), |(lo, hi), v| (lo.min(*v), hi.max(*v)))
    };
    let (lo, hi, _, ticks) = scale(min, max);
    let plot = div()
        .relative()
        .w_full()
        .h(px(PLOT))
        .children(grid(lo, hi, ticks, c.palette));
    let plot = if bars {
        plot.child(bar_slots(c, chart, count, lo, hi, stacked))
    } else {
        plot.child(line_canvas(c, chart, count, lo, hi))
            .child(points(c, chart, count, lo, hi))
    };
    framed(
        lo,
        hi,
        ticks,
        plot,
        names(&chart.labels, c.fx.lit.map(|m| m.index), c.palette),
        c.palette,
    )
}

fn bar_slots(c: &Ctx, chart: &Chart, count: usize, lo: f64, hi: f64, stacked: bool) -> Div {
    let span = (hi - lo).max(f64::EPSILON);
    let frac = |v: f64| ((hi - v) / span) as f32;
    let labelled = if stacked {
        count <= 8
    } else {
        count * chart.series.len() <= 8
    };
    let palette = c.palette;
    let label = |v: f64, at: f32, below: bool, strong: bool| {
        div()
            .absolute()
            .left(px(-14.))
            .right(px(-14.))
            .when(!below, |d| d.bottom(relative(1. - at)).pb(px(4.)))
            .when(below, |d| d.top(relative(at)).pt(px(4.)))
            .text_center()
            .whitespace_nowrap()
            .text_size(crate::theme::scaled(10.))
            .line_height(crate::theme::scaled(12.))
            .font_weight(if strong {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(palette.ink.opacity(if strong { 0.95 } else { 0.72 }))
            .child(compact(v))
    };
    div()
        .absolute()
        .inset_0()
        .flex()
        .children((0..count).map(|i| {
            let slot = div()
                .flex()
                .flex_1()
                .h_full()
                .justify_center()
                .gap(px(4.))
                .px(px(6.));
            if stacked {
                let mut base_up = 0.;
                let mut base_down = 0.;
                let mut lane = div().relative().flex_1().max_w(px(40.)).h_full();
                let top_series = chart
                    .series
                    .iter()
                    .rposition(|s| s.values.get(i).copied().flatten().is_some_and(|v| v > 0.));
                for (si, s) in chart.series.iter().enumerate() {
                    let Some(v) = s.values.get(i).copied().flatten() else {
                        continue;
                    };
                    let (from, to) = if v >= 0. {
                        base_up += v;
                        (base_up - v, base_up)
                    } else {
                        base_down += v;
                        (base_down, base_down - v)
                    };
                    lane = lane.child(segment(
                        c,
                        Mark {
                            series: si,
                            index: i,
                        },
                        frac(to),
                        frac(from),
                        top_series == Some(si),
                    ));
                }
                if labelled && base_up > 0. {
                    let strong = c.fx.lit.is_some_and(|m| m.index == i);
                    lane = lane.child(label(base_up, frac(base_up), false, strong));
                }
                slot.child(lane)
            } else {
                slot.children(chart.series.iter().enumerate().filter_map(|(si, s)| {
                    let v = s.values.get(i).copied().flatten()?;
                    let m = Mark {
                        series: si,
                        index: i,
                    };
                    let (top, bottom) = (frac(v.max(0.)), frac(v.min(0.)));
                    Some(
                        c.target(m)
                            .relative()
                            .flex_1()
                            .max_w(px(40.))
                            .h_full()
                            .child(bar(c, m, top, bottom, v >= 0.))
                            .when(labelled, |lane| {
                                lane.child(label(
                                    v,
                                    if v >= 0. { top } else { bottom },
                                    v < 0.,
                                    c.fx.glow(m) > 0.5,
                                ))
                            }),
                    )
                }))
            }
        }))
}

/// One bar from `top` to `bottom` (fractions of the plot, from its top).
fn bar(c: &Ctx, m: Mark, top: f32, bottom: f32, up: bool) -> Div {
    let color = series_color(m.series, c.palette);
    let (a, g) = (c.fx.alpha(m), c.fx.glow(m));
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(relative(top))
        .h(relative((bottom - top).max(0.)))
        .min_h(px(2.))
        .when(up, |b| b.rounded_t(px(5.)))
        .when(!up, |b| b.rounded_b(px(5.)))
        .bg(fade(180., color.opacity(a), color.opacity(0.62 * a)))
        .when(g > 0., |b| b.shadow(glow(color.opacity(0.45 * g), 14.)))
}
/// One piece of a stack, itself a hit target.
fn segment(c: &Ctx, m: Mark, top: f32, bottom: f32, cap: bool) -> Stateful<Div> {
    let color = series_color(m.series, c.palette);
    let (a, g) = (c.fx.alpha(m), c.fx.glow(m));
    c.target(m)
        .absolute()
        .left_0()
        .right_0()
        .top(relative(top))
        .h(relative((bottom - top).max(0.)))
        .min_h(px(2.))
        .when(cap, |b| b.rounded_t(px(5.)))
        .border_b_1()
        .border_color(c.palette.elevated.opacity(0.9))
        .bg(color.opacity(0.92 * a))
        .when(g > 0., |b| b.shadow(glow(color.opacity(0.45 * g), 14.)))
}

fn line_canvas(c: &Ctx, chart: &Chart, count: usize, lo: f64, hi: f64) -> impl IntoElement {
    let lines = chart.series.clone();
    let (fx, palette) = (c.fx, c.palette);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let y = |v: f64| bounds.top() + bounds.size.height * ((hi - v) / (hi - lo)) as f32;
            let x = |i: usize| bounds.left() + bounds.size.width / count as f32 * (i as f32 + 0.5);
            if let Some(m) = fx.lit {
                // A quiet guide down through the lit point.
                let g = fx.glow(m);
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(x(m.index) - px(0.5), bounds.top()),
                        point(x(m.index) + px(0.5), bounds.bottom()),
                    ),
                    palette.ink.opacity(0.16 * g),
                ));
            }
            for (si, s) in lines.iter().enumerate().rev() {
                let color = series_color(si, palette).opacity(fx.series(si));
                let whole = s.values.iter().all(Option::is_some);
                let mut run = vec![];
                let mut last = None;
                for (i, v) in s.values.iter().chain([&None]).enumerate() {
                    match v {
                        Some(v) => run.push(point(x(i), y(*v))),
                        None => {
                            paint_series(
                                &run,
                                y(lo.max(0.).min(hi)),
                                color,
                                2.,
                                whole && si == 0,
                                window,
                            );
                            last = run.last().copied().or(last);
                            run.clear();
                        }
                    }
                }
                if let Some(last) = last.filter(|_| fx.lit.is_none_or(|m| m.series != si)) {
                    dot(last, 3.5, color, palette, window);
                }
            }
            if let Some(m) = fx.lit {
                if let Some(v) = lines
                    .get(m.series)
                    .and_then(|s| s.values.get(m.index).copied().flatten())
                {
                    let color = series_color(m.series, palette);
                    dot(
                        point(x(m.index), y(v)),
                        3.5 + 1.5 * fx.glow(m),
                        color,
                        palette,
                        window,
                    );
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Invisible hit targets over each point of a line, centred on it.
fn points(c: &Ctx, chart: &Chart, count: usize, lo: f64, hi: f64) -> Div {
    let span = (hi - lo).max(f64::EPSILON);
    let size = if count > 40 { 12. } else { 22. };
    div()
        .absolute()
        .inset_0()
        .children(chart.series.iter().enumerate().flat_map(|(si, s)| {
            let c = c.clone();
            s.values.iter().enumerate().filter_map(move |(i, v)| {
                let v = (*v)?;
                let m = Mark {
                    series: si,
                    index: i,
                };
                Some(
                    div()
                        .absolute()
                        .left(relative((i as f32 + 0.5) / count as f32))
                        .top(relative(((hi - v) / span) as f32))
                        .child(
                            c.target(m)
                                .absolute()
                                .left(px(-size / 2.))
                                .top(px(-size / 2.))
                                .size(px(size))
                                .rounded_full(),
                        ),
                )
            })
        }))
}

/// Ranked rows: a label, a track with its bar, and the value.
fn hbar(c: &Ctx, chart: &Chart) -> AnyElement {
    let palette = c.palette;
    let max = chart
        .series
        .iter()
        .flat_map(|s| s.values.iter().flatten())
        .fold(0f64, |a, v| a.max(*v))
        .max(f64::EPSILON);
    let multi = chart.series.len() > 1;
    let count = chart.labels.len().max(
        chart
            .series
            .iter()
            .map(|s| s.values.len())
            .max()
            .unwrap_or(0),
    );
    column()
        .w_full()
        .gap(px(10.))
        .children((0..count).map(|i| {
            let lit = c.fx.lit.is_some_and(|m| m.index == i);
            row()
                .w_full()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .w(px(104.))
                        .truncate()
                        .text_size(crate::theme::scaled(12.5))
                        .text_color(if lit { palette.ink } else { palette.muted })
                        .child(chart.labels.get(i).cloned().unwrap_or_default()),
                )
                .child(column().flex_1().min_w_0().gap(px(4.)).children(
                    chart.series.iter().enumerate().filter_map(|(si, s)| {
                        let v = s.values.get(i).copied().flatten()?;
                        let m = Mark {
                            series: si,
                            index: i,
                        };
                        let color = series_color(si, palette);
                        let (a, g) = (c.fx.alpha(m), c.fx.glow(m));
                        Some(
                            c.target(m).relative().w_full().py(px(3.)).child(
                                div()
                                    .w_full()
                                    .h(px(if multi { 8. } else { 12. }))
                                    .rounded_full()
                                    .bg(palette.ink.opacity(0.06))
                                    .child(
                                        div()
                                            .h_full()
                                            .min_w(px(6.))
                                            .w(relative((v.max(0.) / max) as f32))
                                            .rounded_full()
                                            .bg(fade(90., color.opacity(0.7 * a), color.opacity(a)))
                                            .when(g > 0., |b| {
                                                b.shadow(glow(color.opacity(0.45 * g), 12.))
                                            }),
                                    ),
                            ),
                        )
                    }),
                ))
                .child(
                    mono(div())
                        .flex_none()
                        .w(px(60.))
                        .text_right()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.ink.opacity(if lit { 1. } else { 0.8 }))
                        .when(lit, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(
                            chart
                                .series
                                .first()
                                .and_then(|s| s.values.get(i).copied().flatten())
                                .map(compact)
                                .unwrap_or_default(),
                        ),
                )
        }))
        .into_any_element()
}

/// Which slice sits at `at`, from the pie's bounds: by angle (12 o'clock,
/// clockwise) and by radius (the ring only, for a donut).
fn slice_at(
    at: Point<Pixels>,
    bounds: Bounds<Pixels>,
    wedges: &[(usize, f32, f32)],
    donut: bool,
) -> Option<Mark> {
    let center = bounds.center();
    let (dx, dy) = (f32::from(at.x - center.x), f32::from(at.y - center.y));
    let r = (dx * dx + dy * dy).sqrt();
    let outer = f32::from(bounds.size.width.min(bounds.size.height)) / 2.;
    if r > outer || (donut && r < outer * 0.58) {
        return None;
    }
    let angle = dx.atan2(-dy).rem_euclid(TAU);
    wedges
        .iter()
        .find(|(_, a0, a1)| angle >= *a0 && angle < *a1)
        .map(|(index, _, _)| Mark {
            series: 0,
            index: *index,
        })
}

fn pie(c: &Ctx, chart: &Chart) -> AnyElement {
    let palette = c.palette;
    let donut = chart.kind == "donut";
    let values: Vec<f64> = chart
        .series
        .first()
        .map(|s| s.values.iter().map(|v| v.unwrap_or(0.).max(0.)).collect())
        .unwrap_or_default();
    let total: f64 = values.iter().sum();
    let mut start = 0.;
    let wedges: Vec<(usize, f32, f32)> = values
        .iter()
        .enumerate()
        .filter(|(_, v)| **v > 0.)
        .map(|(i, v)| {
            let sweep = (*v / total) as f32 * TAU;
            start += sweep;
            (i, start - sweep, start)
        })
        .collect();
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let (painted, moved, pressed) = (bounds.clone(), bounds.clone(), bounds.clone());
    let (fx, paint_wedges) = (c.fx, wedges.clone());
    let (hit_move, hit_press) = (wedges.clone(), wedges.clone());
    let (on_move, on_leave, on_press) = (c.state.clone(), c.state.clone(), c.state.clone());
    let lit_value = c.fx.lit.and_then(|m| values.get(m.index).copied());
    let center_text =
        lit_value.map_or_else(|| reading(total, &chart.unit), |v| reading(v, &chart.unit));
    let center_caption =
        c.fx.lit
            .and_then(|m| chart.labels.get(m.index).cloned())
            .unwrap_or_else(|| "Total".into());
    let disc = div()
        .id(SharedString::from(format!("{}/disc", c.id)))
        .relative()
        .flex_none()
        .size(px(PIE))
        .cursor_pointer()
        .child(
            canvas(
                move |b, _, _| painted.set(Some(b)),
                move |b, (), window, _| {
                    let center = b.center();
                    let outer = f32::from(b.size.width.min(b.size.height)) / 2. - 6.;
                    let inner = if donut { outer * 0.62 } else { 0. };
                    let gap = if paint_wedges.len() > 1 {
                        1.2 / outer
                    } else {
                        0.
                    };
                    for (i, a0, a1) in &paint_wedges {
                        let m = Mark {
                            series: 0,
                            index: *i,
                        };
                        let (a, g) = (fx.alpha(m), fx.glow(m));
                        let mid = (a0 + a1) / 2.;
                        let push = 5. * g;
                        let (ox, oy) = (push * mid.sin(), -push * mid.cos());
                        let at = |angle: f32, r: f32| {
                            point(
                                center.x + px(ox + r * angle.sin()),
                                center.y + px(oy - r * angle.cos()),
                            )
                        };
                        let (from, to) = (a0 + gap, (a1 - gap).max(a0 + gap));
                        let steps = (((to - from) / TAU) * 96.).ceil().max(2.) as usize;
                        let mut path = PathBuilder::fill();
                        path.move_to(at(from, outer));
                        for k in 1..=steps {
                            path.line_to(at(from + (to - from) * k as f32 / steps as f32, outer));
                        }
                        if inner > 0. {
                            for k in (0..=steps).rev() {
                                path.line_to(at(
                                    from + (to - from) * k as f32 / steps as f32,
                                    inner,
                                ));
                            }
                        } else {
                            path.line_to(at(mid, 0.));
                        }
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, slice_color(*i, palette).opacity(a));
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .when(donut, |d| {
            d.child(
                column()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(crate::theme::scaled(18.))
                            .line_height(crate::theme::scaled(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.ink)
                            .child(center_text),
                    )
                    .child(
                        div()
                            .max_w(px(PIE * 0.5))
                            .truncate()
                            .text_size(crate::theme::scaled(11.))
                            .text_color(palette.muted)
                            .child(center_caption),
                    ),
            )
        })
        .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
            if let Some(b) = moved.get() {
                hover(&on_move, slice_at(event.position, b, &hit_move, donut), cx);
            }
        })
        .on_hover(move |inside: &bool, _, cx| {
            if !*inside {
                hover(&on_leave, None, cx);
            }
        })
        .on_mouse_down(
            MouseButton::Left,
            move |event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let mark = pressed
                    .get()
                    .and_then(|b| slice_at(event.position, b, &hit_press, donut));
                press(&on_press, mark, window, cx);
            },
        )
        .children(
            c.probe
                .as_ref()
                .map(|p| p.region(format!("{}/disc", c.anchor), None)),
        );
    let legend = column()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .children(wedges.iter().map(|(i, _, _)| {
            let m = Mark {
                series: 0,
                index: *i,
            };
            let v = values[*i];
            let lit = c.fx.glow(m);
            c.target(m)
                .relative()
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(8.))
                .gap(px(9.))
                .rounded(px(8.))
                .bg(palette.ink.opacity(0.05 * lit))
                .opacity(0.55 + 0.45 * c.fx.alpha(m))
                .child(
                    div()
                        .flex_none()
                        .size(px(8.))
                        .rounded(px(2.5))
                        .bg(slice_color(*i, palette)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::scaled(12.5))
                        .text_color(palette.ink)
                        .child(chart.labels.get(*i).cloned().unwrap_or_default()),
                )
                .child(
                    mono(div())
                        .flex_none()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.ink.opacity(0.86))
                        .child(reading(v, &chart.unit)),
                )
                .child(
                    mono(div())
                        .flex_none()
                        .w(px(38.))
                        .text_right()
                        .text_size(crate::theme::scaled(11.))
                        .text_color(palette.muted)
                        .child(format!("{:.0}%", v / total.max(f64::EPSILON) * 100.)),
                )
        }));
    row()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(px(22.))
        .child(disc)
        .child(legend.min_w(px(180.)))
        .into_any_element()
}

/// Two measures: each point placed by its x and y, on round scales.
fn scatter(c: &Ctx, chart: &Chart) -> AnyElement {
    let palette = c.palette;
    let pairs = || {
        chart.series.iter().flat_map(|s| {
            s.x.iter()
                .zip(&s.values)
                .filter_map(|(x, y)| y.map(|y| (*x, y)))
        })
    };
    let (xmin, xmax) = pairs().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (x, _)| {
        (lo.min(x), hi.max(x))
    });
    let (ymin, ymax) = pairs().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (_, y)| {
        (lo.min(y), hi.max(y))
    });
    if !(xmin.is_finite() && ymin.is_finite()) {
        return div()
            .text_size(crate::theme::scaled(12.))
            .text_color(palette.muted)
            .child("No points to place")
            .into_any_element();
    }
    let (lo, hi, _, ticks) = scale(ymin.min(0.), ymax);
    let xstep = nice((xmax - xmin).max(f64::EPSILON) / 4.);
    let (xlo, xhi) = (
        (xmin / xstep).floor() * xstep,
        (xmax / xstep).ceil() * xstep,
    );
    let xspan = (xhi - xlo).max(f64::EPSILON);
    let span = (hi - lo).max(f64::EPSILON);
    let dots = chart.series.iter().enumerate().flat_map(|(si, s)| {
        let c = c.clone();
        s.x.iter()
            .zip(&s.values)
            .enumerate()
            .filter_map(move |(i, (x, y))| {
                let y = (*y)?;
                let m = Mark {
                    series: si,
                    index: i,
                };
                let color = series_color(si, palette);
                let (a, g) = (c.fx.alpha(m), c.fx.glow(m));
                let size = 8. + 4. * g;
                Some(
                    div()
                        .absolute()
                        .left(relative(((x - xlo) / xspan) as f32))
                        .top(relative(((hi - y) / span) as f32))
                        .child(
                            c.target(m)
                                .absolute()
                                .left(px(-9.))
                                .top(px(-9.))
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .size(px(size))
                                        .rounded_full()
                                        .bg(color.opacity(0.85 * a))
                                        .when(g > 0., |d| {
                                            d.border_2()
                                                .border_color(palette.elevated)
                                                .shadow(glow(color.opacity(0.55 * g), 10.))
                                        }),
                                ),
                        ),
                )
            })
    });
    let plot = div()
        .relative()
        .w_full()
        .h(px(PLOT))
        .children(grid(lo, hi, ticks, palette))
        .children(dots);
    let xs = row()
        .w_full()
        .justify_between()
        .children((0..5).map(|k| div().child(compact(xlo + xspan * k as f64 / 4.))))
        .pt(px(8.))
        .text_size(crate::theme::scaled(11.))
        .line_height(crate::theme::scaled(14.))
        .text_color(palette.muted);
    framed(lo, hi, ticks, plot, xs, palette)
}
