//! Purpose-built GenUI components: KPI tiles, charts, meters, list rows,
//! streaks, heat grids and the weather hero. Pure painting; no behaviour.
use crate::{
    icons::icon,
    theme::Palette,
    ui::{column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Day, Kind, Mark, Node, Segment, Series};

fn hue(palette: Palette, light: u32, dark: u32) -> Hsla {
    rgb(if palette.dark { dark } else { light }).into()
}
/// The one accent inside a board: series 1, rank 1, ticks, today.
pub(super) fn accent(palette: Palette) -> Hsla {
    hue(palette, 0x2a78d6, 0x4c93f0)
}
fn good(palette: Palette) -> Hsla {
    hue(palette, 0x0f8a5f, 0x34d399)
}
fn warn(palette: Palette) -> Hsla {
    hue(palette, 0xb97500, 0xfbbf24)
}
fn bad(palette: Palette) -> Hsla {
    hue(palette, 0xd03b3b, 0xfb7185)
}
fn ember(palette: Palette) -> Hsla {
    hue(palette, 0xe8590c, 0xff8a3d)
}
/// Categorical series colours in fixed order (blue, orange, aqua, yellow).
fn series_color(index: usize, palette: Palette) -> Hsla {
    match index {
        0 => accent(palette),
        1 => hue(palette, 0xeb6834, 0xf0733f),
        2 => hue(palette, 0x1baf7a, 0x22b583),
        3 => hue(palette, 0xeda100, 0xd9980f),
        _ => palette.ink.opacity(0.4),
    }
}
fn tone_color(tone: &str, palette: Palette) -> Option<Hsla> {
    Some(match tone {
        "good" | "success" | "done" => good(palette),
        "warn" | "warning" | "tip" => warn(palette),
        "bad" | "error" | "danger" | "critical" => bad(palette),
        "accent" | "info" | "note" => accent(palette),
        _ => return None,
    })
}
pub(super) fn mono<T: Styled>(element: T) -> T {
    element.font_family("Geist Mono")
}
fn fade(angle: f32, from: Hsla, to: Hsla) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    )
}
fn glow(color: Hsla, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    }]
}
/// An inset tile on the sheet: a faint raised fill and a hairline edge.
pub(super) fn card(palette: Palette) -> Div {
    column()
        .w_full()
        .rounded(px(14.))
        .border_1()
        .border_color(palette.ink.opacity(0.08))
        .bg(palette
            .ink
            .opacity(if palette.dark { 0.035 } else { 0.022 }))
}
pub(super) fn badge(text: &str, tone: &str, palette: Palette) -> Div {
    let color = tone_color(tone, palette);
    row()
        .flex_none()
        .h(px(20.))
        .px(px(8.))
        .rounded_full()
        .bg(color
            .unwrap_or(palette.ink)
            .opacity(if color.is_some() { 0.14 } else { 0.07 }))
        .text_size(crate::theme::scaled(11.))
        .line_height(crate::theme::scaled(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color.unwrap_or(palette.muted))
        .child(text.to_string())
}
pub(super) fn check_box(on: bool, palette: Palette) -> Div {
    let color = accent(palette);
    row()
        .flex_none()
        .size(px(18.))
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .when(on, |b| {
            b.bg(color)
                .border_color(color)
                .child(icon("check", white(), 12.))
        })
        .when(!on, |b| b.border_color(palette.ink.opacity(0.3)))
}
/// A rounded track with a gradient fill.
pub(super) fn track(share: Option<f64>, height: f32, color: Hsla, palette: Palette) -> Div {
    div()
        .h(px(height))
        .w_full()
        .rounded_full()
        .bg(palette.ink.opacity(0.08))
        .when_some(share, |bar, s| {
            bar.child(
                div()
                    .h_full()
                    .min_w(px(height))
                    .w(relative(s as f32))
                    .rounded_full()
                    .bg(fade(90., color.opacity(0.7), color)),
            )
        })
}

pub(super) fn rich(node: &Node, glyph: Option<&'static str>, palette: Palette) -> Div {
    match &node.kind {
        Kind::Stat {
            label,
            value,
            prefix,
            unit,
            delta,
            tone,
            direction,
            spark,
        } => stat(
            label,
            value,
            prefix,
            unit,
            delta.as_deref(),
            *tone,
            *direction,
            spark,
            palette,
        ),
        Kind::Item { .. } => item(node, glyph, palette),
        Kind::Meter {
            label,
            value,
            max,
            shown,
            goal,
            marks,
            segments,
        } => meter(label, *value, *max, shown, goal, marks, segments, palette),
        Kind::Streak { count, unit, days } => streak(count, unit, days, palette),
        Kind::Week { days } => week(days, palette),
        Kind::Heat {
            rows,
            cols,
            values,
            unit,
        } => heat(rows, cols, values, unit, palette),
        Kind::Weather {
            place,
            condition,
            temp,
            high,
            low,
            now,
        } => weather(place, condition, temp, *high, *low, *now, palette),
        Kind::Note { tone } => note(&node.text, tone, palette),
        Kind::Column
        | Kind::Row
        | Kind::Heading
        | Kind::Text
        | Kind::Json
        | Kind::Muted
        | Kind::Callout
        | Kind::Divider
        | Kind::Metric
        | Kind::Button
        | Kind::Check(_)
        | Kind::Swatch { .. }
        | Kind::Input { .. }
        | Kind::Image { .. }
        | Kind::Progress { .. }
        | Kind::Chart { .. }
        | Kind::TableRow
        | Kind::Cell
        | Kind::Error
        | Kind::Title
        | Kind::Label
        | Kind::Group
        | Kind::Card
        | Kind::TableHead
        | Kind::Num
        | Kind::Ghost
        | Kind::Badge { .. } => div(),
    }
}

#[allow(clippy::too_many_arguments)]
fn stat(
    label: &str,
    value: &str,
    prefix: &str,
    unit: &str,
    delta: Option<&str>,
    tone: i8,
    direction: i8,
    spark: &[f64],
    palette: Palette,
) -> Div {
    let color = match tone {
        1 => good(palette),
        -1 => bad(palette),
        _ => palette.muted,
    };
    let line = if tone == 0 { accent(palette) } else { color };
    let small = |text: &str| {
        div()
            .text_size(crate::theme::scaled(15.))
            .line_height(crate::theme::scaled(22.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.muted)
            .child(text.to_string())
    };
    card(palette)
        .relative()
        .overflow_hidden()
        .pt(px(14.))
        .gap(px(6.))
        .child(
            row()
                .px(px(16.))
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(crate::theme::scaled(12.))
                        .line_height(crate::theme::scaled(16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.muted)
                        .child(label.to_string()),
                )
                .children(delta.map(|delta| {
                    row()
                        .flex_none()
                        .h(px(20.))
                        .gap(px(3.))
                        .pl(px(5.))
                        .pr(px(7.))
                        .rounded_full()
                        .bg(color.opacity(0.14))
                        .children((direction != 0).then(|| {
                            icon(
                                if direction > 0 {
                                    "arrow-up"
                                } else {
                                    "arrow-down"
                                },
                                color,
                                11.,
                            )
                        }))
                        .child(
                            div()
                                .text_size(crate::theme::scaled(11.))
                                .line_height(crate::theme::scaled(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color)
                                .child(delta.trim_start_matches(['+', '-']).to_string()),
                        )
                })),
        )
        .child(
            row()
                .px(px(16.))
                .items_baseline()
                .gap(px(2.))
                .when(!prefix.is_empty(), |r| {
                    r.child(
                        div()
                            .text_size(crate::theme::scaled(30.))
                            .line_height(crate::theme::scaled(34.))
                            .text_color(palette.ink.opacity(0.45))
                            .child(prefix.to_string()),
                    )
                })
                .child(
                    div()
                        .text_size(crate::theme::scaled(30.))
                        .line_height(crate::theme::scaled(34.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child(value.to_string()),
                )
                .when(!unit.is_empty(), |r| r.child(small(unit).pl(px(2.)))),
        )
        .child(if spark.len() >= 2 {
            sparkline(spark.to_vec(), line, palette)
        } else {
            div().h(px(10.))
        })
}

fn sparkline(values: Vec<f64>, color: Hsla, palette: Palette) -> Div {
    div().w_full().h(px(46.)).child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let min = values.iter().copied().fold(f64::INFINITY, f64::min);
                let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let range = (max - min).max(f64::EPSILON);
                let top = bounds.top() + px(8.);
                let height = bounds.size.height - px(18.);
                let right = bounds.size.width - px(10.);
                let points: Vec<_> = values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        point(
                            bounds.left() + right * (i as f32 / (values.len() - 1) as f32),
                            top + height * (1. - ((v - min) / range) as f32),
                        )
                    })
                    .collect();
                paint_series(&points, bounds.bottom(), color, 1.75, true, window);
                if let Some(last) = points.last() {
                    dot(*last, 3., color, palette, window);
                }
            },
        )
        .size_full(),
    )
}
fn dot(at: Point<Pixels>, radius: f32, color: Hsla, palette: Palette, window: &mut Window) {
    for (r, c) in [
        (radius + 5., color.opacity(0.18)),
        (radius + 1.5, palette.elevated),
        (radius, color),
    ] {
        window.paint_quad(
            fill(
                Bounds::from_corners(
                    point(at.x - px(r), at.y - px(r)),
                    point(at.x + px(r), at.y + px(r)),
                ),
                c,
            )
            .corner_radii(Corners::all(px(r))),
        );
    }
}
/// One connected run: a soft area under a line.
fn paint_series(
    points: &[Point<Pixels>],
    base: Pixels,
    color: Hsla,
    width: f32,
    area: bool,
    window: &mut Window,
) {
    if points.len() < 2 {
        return;
    }
    // Catmull-Rom through the points, as cubic segments.
    let curve = |path: &mut PathBuilder| {
        for i in 1..points.len() {
            let before = points[i.saturating_sub(2)];
            let (from, to) = (points[i - 1], points[i]);
            let after = points[(i + 1).min(points.len() - 1)];
            let low = from.y.min(to.y);
            let high = from.y.max(to.y);
            let a = point(
                from.x + (to.x - before.x) / 6.,
                (from.y + (to.y - before.y) / 6.).clamp(low, high),
            );
            let b = point(
                to.x - (after.x - from.x) / 6.,
                (to.y - (after.y - from.y) / 6.).clamp(low, high),
            );
            path.cubic_bezier_to(to, a, b);
        }
    };
    if area {
        let mut shape = PathBuilder::fill();
        shape.move_to(point(points[0].x, base));
        shape.line_to(points[0]);
        curve(&mut shape);
        shape.line_to(point(points[points.len() - 1].x, base));
        shape.close();
        if let Ok(shape) = shape.build() {
            window.paint_path(shape, fade(180., color.opacity(0.30), color.opacity(0.)));
        }
    }
    let mut line = PathBuilder::stroke(px(width));
    line.move_to(points[0]);
    curve(&mut line);
    if let Ok(line) = line.build() {
        window.paint_path(line, color);
    }
}

fn compact(v: f64) -> String {
    let a = v.abs();
    let (n, suffix) = if a >= 1e9 {
        (v / 1e9, "B")
    } else if a >= 1e6 {
        (v / 1e6, "M")
    } else if a >= 1e3 {
        (v / 1e3, "K")
    } else {
        (v, "")
    };
    let text = if n.abs() >= 100. || n.fract().abs() < 0.05 {
        format!("{n:.0}")
    } else {
        format!("{n:.1}")
    };
    format!("{text}{suffix}")
}
/// The smallest of 1, 2, 2.5, 5 × 10ⁿ that covers `x`.
fn nice(x: f64) -> f64 {
    if x <= 0. || !x.is_finite() {
        return 1.;
    }
    let base = 10f64.powf(x.log10().floor());
    [1., 2., 2.5, 5., 10.]
        .iter()
        .map(|m| m * base)
        .find(|v| *v >= x * 0.999)
        .unwrap_or(base * 10.)
}

const PLOT: f32 = 156.;

pub(super) fn chart(
    title: &str,
    unit: &str,
    kind: &str,
    labels: &[String],
    series: &[Series],
    palette: Palette,
) -> Div {
    let values: Vec<f64> = series
        .iter()
        .flat_map(|s| s.values.iter().flatten())
        .copied()
        .collect();
    let max = values.iter().copied().fold(0., f64::max);
    let min = values.iter().copied().fold(0., f64::min);
    let step = nice((max - min).max(f64::EPSILON) * 1.08 / 4.);
    let lo = (min / step).floor() * step;
    let ticks = (((max - lo) * 1.04 / step).ceil() as usize).clamp(1, 8);
    let hi = lo + step * ticks as f64;
    let count = series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0)
        .max(1);
    let bars = matches!(kind, "bar" | "hbar" | "histogram" | "stacked");
    let header = row()
        .w_full()
        .justify_between()
        .items_start()
        .gap(px(12.))
        .child(
            row()
                .items_baseline()
                .gap(px(7.))
                .child(
                    div()
                        .text_size(crate::theme::scaled(14.))
                        .line_height(crate::theme::scaled(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child(title.to_string()),
                )
                .when(!unit.is_empty(), |r| {
                    r.child(
                        div()
                            .text_size(crate::theme::scaled(11.5))
                            .text_color(palette.muted)
                            .child(unit.to_string()),
                    )
                }),
        )
        .when(series.len() > 1, |r| {
            r.child(row().flex_wrap().justify_end().gap_x(px(12.)).children(
                series.iter().enumerate().map(|(i, s)| {
                    // The unit already sits beside the title.
                    let name = s
                        .name
                        .strip_suffix(&format!(" ({unit})"))
                        .unwrap_or(&s.name)
                        .to_string();
                    row()
                        .gap(px(6.))
                        .child(
                            div()
                                .size(px(8.))
                                .rounded(px(2.5))
                                .bg(series_color(i, palette)),
                        )
                        .child(
                            div()
                                .text_size(crate::theme::scaled(11.5))
                                .line_height(crate::theme::scaled(20.))
                                .text_color(palette.muted)
                                .child(name),
                        )
                }),
            ))
        });
    if values.is_empty() {
        return card(palette).p(px(16.)).gap(px(8.)).child(header).child(
            div()
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.muted)
                .child("No chart data"),
        );
    }
    let axis = div()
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
        }));
    let grid = (0..=ticks).map(|i| {
        let zero = (hi - step * i as f64).abs() < step * 1e-6;
        div()
            .absolute()
            .left(px(0.))
            .right(px(0.))
            .top(px(PLOT * i as f32 / ticks as f32))
            .h(px(1.))
            .bg(palette.ink.opacity(if zero { 0.16 } else { 0.06 }))
    });
    let plot = if bars && min >= 0. {
        let labelled = count * series.len() <= 8;
        div().relative().w_full().h(px(PLOT)).children(grid).child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .children((0..count).map(|i| {
                    div()
                        .flex()
                        .flex_1()
                        .h_full()
                        .items_end()
                        .justify_center()
                        .gap(px(4.))
                        .px(px(6.))
                        .children(series.iter().enumerate().filter_map(|(si, s)| {
                            let v = s.values.get(i).copied().flatten()?;
                            let color = series_color(si, palette);
                            Some(
                                column()
                                    .flex_1()
                                    .max_w(px(40.))
                                    .h_full()
                                    .justify_end()
                                    .items_center()
                                    .gap(px(4.))
                                    .when(labelled, |bar| {
                                        bar.child(
                                            div()
                                                .whitespace_nowrap()
                                                .text_size(crate::theme::scaled(10.))
                                                .line_height(crate::theme::scaled(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(palette.ink.opacity(0.72))
                                                .child(compact(v)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px((PLOT * (v / hi) as f32).max(2.)))
                                            .rounded_t(px(5.))
                                            .bg(fade(180., color, color.opacity(0.62))),
                                    ),
                            )
                        }))
                })),
        )
    } else {
        let lines = series.to_vec();
        div().relative().w_full().h(px(PLOT)).children(grid).child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let y =
                        |v: f64| bounds.top() + bounds.size.height * ((hi - v) / (hi - lo)) as f32;
                    let slot = bounds.size.width / count as f32;
                    for (si, s) in lines.iter().enumerate().rev() {
                        let color = series_color(si, palette);
                        if bars {
                            let width = (slot * 0.7 / lines.len() as f32).min(px(34.));
                            for (i, v) in s.values.iter().enumerate() {
                                let Some(v) = v else { continue };
                                let left = bounds.left() + slot * (i as f32 + 0.5)
                                    - width * (lines.len() as f32 * 0.5 - si as f32);
                                let (a, b) = (y(*v), y(0.));
                                window.paint_quad(
                                    fill(
                                        Bounds::from_corners(
                                            point(left + px(1.5), a.min(b)),
                                            point(left + width - px(1.5), a.max(b)),
                                        ),
                                        color,
                                    )
                                    .corner_radii(Corners::all(px(3.))),
                                );
                            }
                            continue;
                        }
                        let mut run = vec![];
                        let mut last = None;
                        let whole = s.values.iter().all(Option::is_some);
                        for (i, v) in s.values.iter().chain([&None]).enumerate() {
                            match v {
                                Some(v) => {
                                    run.push(point(bounds.left() + slot * (i as f32 + 0.5), y(*v)))
                                }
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
                        if let Some(last) = last {
                            dot(last, 3.5, color, palette, window);
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    };
    // Few labels sit under their slots; many thin out to five across the span.
    let names = if labels.len() <= 8 {
        row().w_full().children(labels.iter().map(|label| {
            div()
                .flex_1()
                .min_w_0()
                .text_center()
                .truncate()
                .child(label.clone())
        }))
    } else {
        row()
            .w_full()
            .justify_between()
            .children((0..5).map(|i| div().child(labels[i * (labels.len() - 1) / 4].clone())))
    }
    .pt(px(8.))
    .text_size(crate::theme::scaled(11.))
    .line_height(crate::theme::scaled(14.))
    .text_color(palette.muted);
    card(palette).p(px(16.)).gap(px(18.)).child(header).child(
        div()
            .flex()
            .items_start()
            .gap(px(10.))
            .child(axis)
            .child(column().flex_1().min_w_0().child(plot).child(names)),
    )
}

fn item(node: &Node, glyph: Option<&'static str>, palette: Palette) -> Div {
    let Kind::Item {
        style,
        lead,
        sub,
        title,
        note,
        meta,
        value,
        share,
        badge: tag,
        first,
        last,
    } = &node.kind
    else {
        return div();
    };
    let quiet = |text: &str| {
        div()
            .text_size(crate::theme::scaled(12.))
            .line_height(crate::theme::scaled(17.))
            .text_color(palette.muted)
            .child(text.to_string())
    };
    let body = column()
        .flex_1()
        .min_w_0()
        .child(
            row()
                .gap(px(7.))
                .children(glyph.map(|name| icon(name, palette.muted, 14.)))
                .child(
                    div()
                        .text_size(crate::theme::scaled(13.5))
                        .line_height(crate::theme::scaled(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.ink)
                        .child(title.clone()),
                ),
        )
        .when(!note.is_empty(), |b| b.child(quiet(note)))
        .when(!meta.is_empty(), |b| b.child(quiet(meta)));
    let tail = row()
        .flex_none()
        .gap(px(10.))
        .when(!tag.is_empty(), |t| t.child(badge(tag, "accent", palette)))
        .when_some(*share, |t, share| {
            t.child(track(Some(share), 4., accent(palette), palette).w(px(64.)))
        })
        .when(!value.is_empty(), |t| {
            t.child(
                div()
                    .text_size(crate::theme::scaled(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .child(value.clone()),
            )
        });
    let color = accent(palette);
    match style.as_str() {
        "time" => div()
            .flex()
            .w_full()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .w(px(40.))
                    .text_right()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(crate::theme::scaled(12.))
                    .line_height(crate::theme::scaled(20.))
                    .text_color(palette.muted)
                    .child(lead.clone()),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(11.))
                    .child(
                        div()
                            .absolute()
                            .left(px(5.))
                            .w(px(1.))
                            .top(px(if *first { 10. } else { 0. }))
                            .when(!*last, |rail| rail.bottom(px(0.)))
                            .when(*last, |rail| rail.h(px(if *first { 0. } else { 10. })))
                            .bg(palette.ink.opacity(0.14)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(5.))
                            .left(px(0.))
                            .size(px(11.))
                            .rounded_full()
                            .bg(color.opacity(0.22))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .size(px(5.))
                                    .rounded_full()
                                    .bg(color)
                                    .shadow(glow(color.opacity(0.7), 6.)),
                            ),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(10.))
                    .pb(px(if *last { 2. } else { 16. }))
                    .child(body)
                    .child(tail),
            ),
        "event" => row()
            .w_full()
            .gap(px(12.))
            .py(px(7.))
            .child(
                column()
                    .flex_none()
                    .w(px(44.))
                    .rounded(px(11.))
                    .border_1()
                    .border_color(palette.ink.opacity(0.1))
                    .bg(palette.ink.opacity(0.03))
                    .overflow_hidden()
                    .items_center()
                    .when(!sub.is_empty(), |chip| {
                        chip.child(
                            div()
                                .w_full()
                                .py(px(2.))
                                .bg(bad(palette).opacity(0.16))
                                .text_center()
                                .text_size(crate::theme::scaled(9.5))
                                .line_height(crate::theme::scaled(13.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(bad(palette))
                                .child(sub.clone()),
                        )
                    })
                    .child(
                        div()
                            .py(px(if sub.is_empty() { 10. } else { 3. }))
                            .text_size(crate::theme::scaled(if sub.is_empty() { 12. } else { 17. }))
                            .line_height(crate::theme::scaled(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.ink)
                            .child(lead.clone()),
                    ),
            )
            .child(body)
            .child(tail),
        _ => row()
            .w_full()
            .gap(px(12.))
            .py(px(10.))
            .when(!*last, |r| {
                r.border_b_1().border_color(palette.ink.opacity(0.07))
            })
            .when(style == "rank", |r| {
                let top = lead == "1";
                r.child(
                    mono(row())
                        .flex_none()
                        .size(px(24.))
                        .justify_center()
                        .rounded(px(8.))
                        .text_size(crate::theme::scaled(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(top, |b| {
                            b.bg(fade(160., color, color.opacity(0.75)))
                                .text_color(white())
                                .shadow(glow(color.opacity(0.35), 10.))
                        })
                        .when(!top, |b| {
                            b.bg(palette.ink.opacity(0.07)).text_color(palette.muted)
                        })
                        .child(lead.clone()),
                )
            })
            .child(body)
            .child(tail),
    }
}

#[allow(clippy::too_many_arguments)]
fn meter(
    label: &str,
    value: Option<f64>,
    max: f64,
    shown: &str,
    goal: &str,
    marks: &[Mark],
    segments: &[Segment],
    palette: Palette,
) -> Div {
    let share = value.filter(|_| max > 0.).map(|v| (v / max).clamp(0., 1.));
    let done = share.is_some_and(|s| s >= 1.);
    let color = if done { good(palette) } else { accent(palette) };
    let segment_color = |i: usize, tone: &str| {
        tone_color(tone, palette).unwrap_or_else(|| series_color(i, palette))
    };
    let bar = div()
        .relative()
        .w_full()
        .h(px(10.))
        .rounded_full()
        .bg(palette.ink.opacity(0.08))
        .child(if segments.is_empty() {
            div().size_full().when_some(share, |fill, s| {
                fill.child(
                    div()
                        .h_full()
                        .min_w(px(10.))
                        .w(relative(s as f32))
                        .rounded_full()
                        .bg(fade(90., color.opacity(0.65), color))
                        .shadow(glow(color.opacity(0.45), 10.)),
                )
            })
        } else {
            div()
                .flex()
                .size_full()
                .gap(px(2.))
                .children(segments.iter().enumerate().map(|(i, s)| {
                    let c = segment_color(i, &s.tone);
                    div()
                        .h_full()
                        .w(relative(
                            (s.value / max.max(f64::EPSILON)).clamp(0., 1.) as f32
                        ))
                        .rounded(px(5.))
                        .bg(fade(90., c.opacity(0.7), c))
                }))
        })
        .children(marks.iter().filter(|m| m.at > 0. && m.at < max).map(|m| {
            div()
                .absolute()
                .left(relative((m.at / max) as f32))
                .top(px(-3.))
                .w(px(1.5))
                .h(px(16.))
                .rounded_full()
                .bg(palette.ink.opacity(0.5))
        }));
    card(palette)
        .p(px(16.))
        .gap(px(12.))
        .child(
            column()
                .gap(px(4.))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(crate::theme::scaled(12.))
                                .line_height(crate::theme::scaled(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.muted)
                                .child(label.to_string()),
                        )
                        .children(share.map(|s| {
                            row()
                                .flex_none()
                                .h(px(20.))
                                .px(px(8.))
                                .rounded_full()
                                .bg(color.opacity(0.14))
                                .text_size(crate::theme::scaled(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color)
                                .child(format!("{:.0}%", s * 100.))
                        })),
                )
                .child(
                    row()
                        .items_end()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(crate::theme::scaled(24.))
                                .line_height(crate::theme::scaled(28.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.ink)
                                .child(shown.to_string()),
                        )
                        .child(
                            div()
                                .pb(px(3.))
                                .text_size(crate::theme::scaled(12.5))
                                .line_height(crate::theme::scaled(16.))
                                .text_color(palette.muted)
                                .child(format!("of {goal}")),
                        ),
                ),
        )
        .child(
            column()
                .gap(px(6.))
                .child(bar)
                .when(!marks.is_empty(), |c| {
                    c.child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(14.))
                            .children(marks.iter().map(|m| {
                                let at = (m.at / max.max(f64::EPSILON)).clamp(0., 1.) as f32;
                                div()
                                    .absolute()
                                    .top(px(0.))
                                    .when(at >= 0.3, |l| l.right(relative(1. - at)).pr(px(3.)))
                                    .when(at < 0.3, |l| l.left(relative(at)).pl(px(5.)))
                                    .whitespace_nowrap()
                                    .text_size(crate::theme::scaled(10.5))
                                    .line_height(crate::theme::scaled(14.))
                                    .text_color(palette.muted)
                                    .child(m.label.clone())
                            })),
                    )
                }),
        )
        .when(!segments.is_empty(), |c| {
            c.child(row().flex_wrap().gap_x(px(16.)).gap_y(px(4.)).children(
                segments.iter().enumerate().map(|(i, s)| {
                    row()
                        .gap(px(6.))
                        .text_size(crate::theme::scaled(12.))
                        .line_height(crate::theme::scaled(16.))
                        .child(
                            div()
                                .size(px(8.))
                                .rounded(px(2.5))
                                .bg(segment_color(i, &s.tone)),
                        )
                        .child(div().text_color(palette.muted).child(s.label.clone()))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.ink.opacity(0.9))
                                .child(s.shown.clone()),
                        )
                }),
            ))
        })
}

fn streak(count: &str, unit: &str, days: &[Day], palette: Palette) -> Div {
    let fire = ember(palette);
    card(palette).p(px(16.)).child(
        row()
            .w_full()
            .justify_between()
            .flex_wrap()
            .gap(px(14.))
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        row()
                            .flex_none()
                            .size(px(42.))
                            .justify_center()
                            .rounded_full()
                            .bg(fire.opacity(0.16))
                            .shadow(glow(fire.opacity(0.28), 18.))
                            .child(icon("flame", fire, 20.)),
                    )
                    .child(
                        column()
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(26.))
                                    .line_height(crate::theme::scaled(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.ink)
                                    .child(count.to_string()),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(12.))
                                    .line_height(crate::theme::scaled(16.))
                                    .text_color(palette.muted)
                                    .child(unit.to_string()),
                            ),
                    ),
            )
            .child(row().gap(px(8.)).children(days.iter().map(|day| {
                column()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        row()
                            .size(px(30.))
                            .justify_center()
                            .rounded_full()
                            .when(day.done, |d| {
                                d.bg(fade(160., fire, fire.opacity(0.72)))
                                    .shadow(glow(fire.opacity(0.4), 10.))
                                    .child(icon("check", white(), 14.))
                            })
                            .when(!day.done && day.today, |d| {
                                d.border_2()
                                    .border_color(fire.opacity(0.75))
                                    .child(div().size(px(6.)).rounded_full().bg(fire))
                            })
                            .when(!day.done && !day.today, |d| d.bg(palette.ink.opacity(0.06))),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::scaled(10.5))
                            .line_height(crate::theme::scaled(14.))
                            .when(day.today, |l| {
                                l.font_weight(FontWeight::SEMIBOLD).text_color(palette.ink)
                            })
                            .when(!day.today, |l| l.text_color(palette.muted))
                            .child(day.label.clone()),
                    )
            }))),
    )
}

fn week(days: &[Day], palette: Palette) -> Div {
    let color = accent(palette);
    row().w_full().gap(px(6.)).children(days.iter().map(|day| {
        column()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .py(px(8.))
            .rounded(px(11.))
            .border_1()
            .when(day.today, |d| {
                d.bg(color.opacity(0.14)).border_color(color.opacity(0.4))
            })
            .when(!day.today, |d| {
                d.bg(palette.ink.opacity(0.03))
                    .border_color(palette.ink.opacity(0.06))
            })
            .child(
                div()
                    .text_size(crate::theme::scaled(10.))
                    .line_height(crate::theme::scaled(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if day.today { color } else { palette.muted })
                    .child(day.label.to_uppercase()),
            )
            .child(
                div()
                    .text_size(crate::theme::scaled(15.))
                    .line_height(crate::theme::scaled(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.ink)
                    .child(day.sub.clone()),
            )
            .child(row().h(px(5.)).gap(px(3.)).children(
                (0..day.count.min(3)).map(|_| div().size(px(4.)).rounded_full().bg(color)),
            ))
    }))
}

fn heat(
    rows: &[String],
    cols: &[String],
    values: &[Vec<Option<f64>>],
    unit: &str,
    palette: Palette,
) -> Div {
    let all = values.iter().flatten().flatten().copied();
    let peak = all
        .clone()
        .fold(0., |a: f64, v| a.max(v.abs()))
        .max(f64::EPSILON);
    let diverging = all.clone().any(|v| v < 0.);
    let side = |text: String| {
        div()
            .flex_none()
            .w(px(52.))
            .text_size(crate::theme::scaled(12.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.ink)
            .child(text)
    };
    card(palette)
        .p(px(14.))
        .gap(px(5.))
        .child(
            row()
                .gap(px(5.))
                .child(side(String::new()))
                .children(cols.iter().map(|c| {
                    div()
                        .flex_1()
                        .text_center()
                        .text_size(crate::theme::scaled(10.5))
                        .line_height(crate::theme::scaled(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.muted)
                        .child(c.to_uppercase())
                })),
        )
        .children(values.iter().enumerate().map(|(i, line)| {
            row()
                .gap(px(5.))
                .child(side(rows.get(i).cloned().unwrap_or_default()))
                .children(line.iter().map(|v| {
                    let color = match v {
                        Some(v) if diverging && *v < 0. => bad(palette),
                        Some(_) if diverging => good(palette),
                        _ => accent(palette),
                    };
                    let strength = v.map_or(0., |v| (v.abs() / peak) as f32);
                    row()
                        .flex_1()
                        .h(px(38.))
                        .justify_center()
                        .rounded(px(9.))
                        .text_size(crate::theme::scaled(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(v.is_some(), |cell| {
                            cell.bg(color.opacity(0.10 + 0.5 * strength))
                                .border_1()
                                .border_color(color.opacity(0.18 + 0.3 * strength))
                                .text_color(palette.ink)
                        })
                        .when(v.is_none(), |cell| {
                            cell.bg(palette.ink.opacity(0.04)).text_color(palette.muted)
                        })
                        .child(match v {
                            Some(v) if diverging => format!("{v:+}{unit}"),
                            Some(v) => format!("{v}{unit}"),
                            None => "–".into(),
                        })
                }))
        }))
}

#[allow(clippy::too_many_arguments)]
fn weather(
    place: &str,
    condition: &str,
    temp: &str,
    high: Option<f64>,
    low: Option<f64>,
    now: Option<f64>,
    palette: Palette,
) -> Div {
    let sky = condition.to_lowercase();
    let wet = ["rain", "storm", "drizzle", "shower", "thunder"]
        .iter()
        .any(|w| sky.contains(w));
    let clear = ["sun", "clear", "fair"].iter().any(|w| sky.contains(w)) && !sky.contains("cloud");
    let sun: Hsla = rgb(0xfbbf24).into();
    let (from, to): (Hsla, Hsla) = if clear {
        (rgb(0xf59e0b).into(), rgb(0xf97316).into())
    } else if wet {
        (rgb(0x3b82f6).into(), rgb(0x6366f1).into())
    } else {
        (rgb(0x4c93f0).into(), rgb(0x8b7cf6).into())
    };
    let strength = if palette.dark { 1. } else { 0.7 };
    let glyph = div()
        .relative()
        .flex_none()
        .w(px(64.))
        .h(px(52.))
        .when(!wet, |g| {
            g.child(
                div()
                    .absolute()
                    .top(px(0.))
                    .right(px(if clear { 14. } else { 2. }))
                    .size(px(if clear { 36. } else { 28. }))
                    .rounded_full()
                    .bg(fade(160., rgb(0xfde68a).into(), sun))
                    .shadow(glow(sun.opacity(0.55), 22.)),
            )
        })
        .when(!clear, |g| {
            g.child(div().absolute().left(px(0.)).bottom(px(-4.)).child(icon(
                "cloud",
                palette.ink.opacity(0.92),
                46.,
            )))
        });
    div()
        .relative()
        .w_full()
        .rounded(px(16.))
        .border_1()
        .border_color(from.opacity(0.28 * strength))
        .bg(fade(
            135.,
            from.opacity(0.34 * strength),
            to.opacity(0.07 * strength),
        ))
        .overflow_hidden()
        .child(
            column()
                .p(px(18.))
                .gap(px(14.))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .items_start()
                        .child(
                            column()
                                .child(
                                    div()
                                        .text_size(crate::theme::scaled(12.))
                                        .line_height(crate::theme::scaled(16.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette.ink.opacity(0.7))
                                        .child(place.to_string()),
                                )
                                .child(
                                    div()
                                        .text_size(crate::theme::scaled(52.))
                                        .line_height(crate::theme::scaled(58.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.ink)
                                        .child(format!("{temp}°")),
                                )
                                .child(
                                    div()
                                        .text_size(crate::theme::scaled(13.5))
                                        .line_height(crate::theme::scaled(18.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette.ink.opacity(0.86))
                                        .child(condition.to_string()),
                                ),
                        )
                        .child(glyph),
                )
                .when_some(low.zip(high), |c, (low, high)| {
                    let at = now
                        .filter(|_| high > low)
                        .map(|n| ((n - low) / (high - low)).clamp(0., 1.) as f32);
                    let end = |label: &str, v: f64| {
                        row()
                            .flex_none()
                            .gap(px(4.))
                            .text_size(crate::theme::scaled(12.))
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.muted)
                                    .child(label.to_string()),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.ink)
                                    .child(format!("{v}°")),
                            )
                    };
                    c.child(
                        row()
                            .w_full()
                            .gap(px(10.))
                            .child(end("L", low))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .h(px(5.))
                                    .rounded_full()
                                    .bg(fade(90., rgb(0x60a5fa).into(), rgb(0xfb923c).into()))
                                    .children(at.map(|at| {
                                        div()
                                            .absolute()
                                            .top(px(-4.))
                                            .left(relative(at * 0.97))
                                            .size(px(13.))
                                            .rounded_full()
                                            .border_2()
                                            .border_color(white())
                                            .bg(rgb(0x60a5fa))
                                            .shadow(glow(black().opacity(0.35), 6.))
                                    })),
                            )
                            .child(end("H", high)),
                    )
                }),
        )
}

fn note(text: &str, tone: &str, palette: Palette) -> Div {
    let color = tone_color(tone, palette).unwrap_or_else(|| accent(palette));
    let glyph = match tone {
        "good" | "success" | "done" => "circle-check",
        "bad" | "error" | "danger" | "critical" => "circle-cross",
        "warn" | "warning" => "zap",
        "info" | "note" => "sparkle",
        _ => "lightbulb",
    };
    div()
        .flex()
        .items_start()
        .w_full()
        .gap(px(11.))
        .p(px(12.))
        .rounded(px(13.))
        .border_1()
        .border_color(color.opacity(0.24))
        .bg(fade(100., color.opacity(0.13), color.opacity(0.04)))
        .child(
            row()
                .flex_none()
                .size(px(26.))
                .justify_center()
                .rounded(px(8.))
                .bg(color.opacity(0.18))
                .child(icon(glyph, color, 15.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pt(px(3.))
                .text_size(crate::theme::scaled(13.5))
                .line_height(crate::theme::scaled(20.))
                .text_color(palette.ink.opacity(0.92))
                .child(text.to_string()),
        )
}
