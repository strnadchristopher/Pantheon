//! Purpose-built GenUI components: KPI tiles, meters, list rows, streaks, heat
//! grids and the weather hero, plus the paint the charts share. Pure painting;
//! no behaviour (the touchable charts are `plugin_chart.rs`).
use super::design::{self, L, M, S, Type, XS};
use crate::{
    icons::icon,
    theme::Palette,
    ui::{column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Day, Kind, Mark, Node, Segment};

fn hue(palette: Palette, light: u32, dark: u32) -> Hsla {
    rgb(if palette.dark { dark } else { light }).into()
}
/// The one accent inside a board: the theme's (series 1, ticks, the active step).
pub(super) fn accent(palette: Palette) -> Hsla {
    design::accent(palette)
}
pub(super) fn good(palette: Palette) -> Hsla {
    hue(palette, 0x0f8a5f, 0x34d399)
}
fn warn(palette: Palette) -> Hsla {
    hue(palette, 0xb97500, 0xfbbf24)
}
pub(super) fn bad(palette: Palette) -> Hsla {
    hue(palette, 0xd03b3b, 0xfb7185)
}
fn ember(palette: Palette) -> Hsla {
    hue(palette, 0xe8590c, 0xff8a3d)
}
/// Categorical series colours in fixed order (ink, orange, aqua, yellow).
pub(super) fn series_color(index: usize, palette: Palette) -> Hsla {
    match index {
        // The first series is ink: one measure reads without colour.
        0 => design::data(palette),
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
pub(super) fn fade(angle: f32, from: Hsla, to: Hsla) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    )
}
pub(super) fn glow(color: Hsla, blur: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    }]
}
/// The block card (charts and the self-drawn widgets share it).
pub(super) fn card(palette: Palette) -> Div {
    design::card(palette)
}
/// A chip: neutral fill; a tone (good, warn, bad, accent) colours only its text.
pub(super) fn badge(text: &str, tone: &str, palette: Palette) -> Div {
    design::chip(text, tone_color(tone, palette), palette)
}
pub(super) fn check_box(on: bool, palette: Palette) -> Div {
    row()
        .flex_none()
        .size(px(18.))
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .when(on, |b| {
            b.bg(palette.ink).border_color(palette.ink).child(icon(
                "check",
                design::on_ink(palette),
                12.,
            ))
        })
        .when(!on, |b| b.border_color(palette.ink.opacity(0.3)))
}
/// A rounded track with a flat fill.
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
                    .bg(color),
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
        _ => div(),
    }
}

/// A headline number: its label, the number, its change as quiet coloured text,
/// and a muted sparkline. One card, no pills.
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
    card(palette)
        .gap(px(XS))
        .child(
            design::words(label.to_string(), Type::Caption, palette)
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            row()
                .items_baseline()
                .flex_wrap()
                .gap(px(XS))
                .when(!prefix.is_empty(), |r| {
                    r.child(
                        design::words(prefix.to_string(), Type::Title, palette)
                            .text_color(palette.muted),
                    )
                })
                .child(design::words(value.to_string(), Type::Number, palette))
                .when(!unit.is_empty(), |r| {
                    r.child(
                        design::words(unit.to_string(), Type::Body, palette)
                            .text_color(palette.muted),
                    )
                }),
        )
        .children(delta.map(|delta| {
            row()
                .gap(px(XS))
                .children((direction != 0).then(|| {
                    icon(
                        if direction > 0 {
                            "arrow-up"
                        } else {
                            "arrow-down"
                        },
                        color,
                        12.,
                    )
                }))
                .child(
                    design::type_(div(), Type::Caption)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color)
                        .child(delta.trim_start_matches(['+', '-']).to_string()),
                )
        }))
        .when(spark.len() >= 2, |c| {
            c.child(sparkline(
                spark.to_vec(),
                palette.ink.opacity(0.45),
                palette,
            ))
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
pub(super) fn dot(
    at: Point<Pixels>,
    radius: f32,
    color: Hsla,
    palette: Palette,
    window: &mut Window,
) {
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
pub(super) fn paint_series(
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

pub(super) fn compact(v: f64) -> String {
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
pub(super) fn nice(x: f64) -> f64 {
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
    let body = column()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(
            row()
                .items_start()
                .gap(px(S))
                .children(glyph.map(|name| div().pt(px(2.)).child(icon(name, palette.muted, 16.))))
                .child(
                    design::words(title.clone(), Type::Strong, palette)
                        .flex_1()
                        .min_w_0(),
                ),
        )
        .when(!note.is_empty(), |b| {
            b.child(design::words(note.clone(), Type::Body, palette).text_color(palette.muted))
        })
        .when(!meta.is_empty(), |b| {
            b.child(design::words(meta.clone(), Type::Caption, palette))
        });
    let tail = row()
        .flex_none()
        .gap(px(M))
        .when(!tag.is_empty(), |t| t.child(badge(tag, "", palette)))
        .when_some(*share, |t, share| {
            t.child(track(Some(share), 4., palette.ink.opacity(0.4), palette).w(px(64.)))
        })
        .when(!value.is_empty(), |t| {
            t.child(design::words(value.clone(), Type::Label, palette))
        });
    match style.as_str() {
        // A quiet rail: muted dots on a hairline, the time beside each.
        "time" => div()
            .flex()
            .w_full()
            .gap(px(M))
            .child(
                design::words(lead.clone(), Type::Caption, palette)
                    .flex_none()
                    .w(px(44.))
                    .pt(px(2.))
                    .text_right()
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(9.))
                    .child(
                        div()
                            .absolute()
                            .left(px(4.))
                            .w(px(1.))
                            .top(px(if *first { 10. } else { 0. }))
                            .when(!*last, |rail| rail.bottom(px(0.)))
                            .when(*last, |rail| rail.h(px(if *first { 0. } else { 10. })))
                            .bg(palette.ink.opacity(0.12)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .left(px(0.))
                            .size(px(9.))
                            .rounded_full()
                            .border_2()
                            .border_color(palette.ink.opacity(0.35))
                            .bg(design::card_fill(palette)),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .gap(px(M))
                    .pb(px(if *last { 0. } else { L }))
                    .child(body)
                    .child(tail),
            ),
        // A date tile: the month small over the day, no colour.
        "event" => row()
            .w_full()
            .items_start()
            .gap(px(M))
            .py(px(XS))
            .child(
                column()
                    .flex_none()
                    .w(px(44.))
                    .py(px(XS + 2.))
                    .rounded(px(design::INNER))
                    .bg(design::tile_fill(palette))
                    .items_center()
                    .when(!sub.is_empty(), |chip| {
                        chip.child(
                            design::words(sub.clone(), Type::Caption, palette)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                    })
                    .child(design::words(
                        lead.clone(),
                        if sub.is_empty() {
                            Type::Caption
                        } else {
                            Type::Title
                        },
                        palette,
                    )),
            )
            .child(body)
            .child(tail),
        _ => row()
            .w_full()
            .items_start()
            .gap(px(M))
            .py(px(S))
            .when(style == "rank", |r| {
                r.child(
                    design::type_(mono(div()), Type::Label)
                        .flex_none()
                        .w(px(20.))
                        .text_color(if lead == "1" {
                            palette.ink
                        } else {
                            palette.muted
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
    let color = design::data(palette);
    let segment_color = |i: usize, tone: &str| {
        tone_color(tone, palette).unwrap_or_else(|| series_color(i, palette))
    };
    let bar = div()
        .relative()
        .w_full()
        .h(px(8.))
        .rounded_full()
        .bg(palette.ink.opacity(0.08))
        .child(if segments.is_empty() {
            div().size_full().when_some(share, |fill, s| {
                fill.child(
                    div()
                        .h_full()
                        .min_w(px(8.))
                        .w(relative(s as f32))
                        .rounded_full()
                        .bg(color),
                )
            })
        } else {
            div()
                .flex()
                .size_full()
                .gap(px(2.))
                .children(segments.iter().enumerate().map(|(i, s)| {
                    div()
                        .h_full()
                        .w(relative(
                            (s.value / max.max(f64::EPSILON)).clamp(0., 1.) as f32
                        ))
                        .rounded(px(4.))
                        .bg(segment_color(i, &s.tone))
                }))
        })
        .children(marks.iter().filter(|m| m.at > 0. && m.at < max).map(|m| {
            div()
                .absolute()
                .left(relative((m.at / max) as f32))
                .top(px(-3.))
                .w(px(1.5))
                .h(px(14.))
                .rounded_full()
                .bg(palette.ink.opacity(0.5))
        }));
    card(palette)
        .child(
            column()
                .gap(px(XS))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .gap(px(M))
                        .child(
                            design::words(label.to_string(), Type::Caption, palette)
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .children(share.map(|s| {
                            design::words(format!("{:.0}%", s * 100.), Type::Caption, palette)
                        })),
                )
                .child(
                    row()
                        .items_baseline()
                        .gap(px(S))
                        .child(design::words(shown.to_string(), Type::Number, palette))
                        .child(
                            design::words(format!("of {goal}"), Type::Body, palette)
                                .text_color(palette.muted),
                        ),
                ),
        )
        .child(
            column()
                .gap(px(S - 2.))
                .child(bar)
                .when(!marks.is_empty(), |c| {
                    c.child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(16.))
                            .children(marks.iter().map(|m| {
                                let at = (m.at / max.max(f64::EPSILON)).clamp(0., 1.) as f32;
                                design::words(m.label.clone(), Type::Caption, palette)
                                    .absolute()
                                    .top(px(0.))
                                    .when(at >= 0.3, |l| l.right(relative(1. - at)).pr(px(XS)))
                                    .when(at < 0.3, |l| l.left(relative(at)).pl(px(XS)))
                                    .whitespace_nowrap()
                            })),
                    )
                }),
        )
        .when(!segments.is_empty(), |c| {
            c.child(row().flex_wrap().gap_x(px(L)).gap_y(px(XS)).children(
                segments.iter().enumerate().map(|(i, s)| {
                    design::type_(row(), Type::Caption)
                        .gap(px(S - 2.))
                        .child(
                            div()
                                .size(px(8.))
                                .rounded(px(2.))
                                .bg(segment_color(i, &s.tone)),
                        )
                        .child(div().text_color(palette.muted).child(s.label.clone()))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.ink)
                                .child(s.shown.clone()),
                        )
                }),
            ))
        })
}

/// The count big, the days as quiet dots: done filled in ink, today ringed.
fn streak(count: &str, unit: &str, days: &[Day], palette: Palette) -> Div {
    card(palette).child(
        row()
            .w_full()
            .justify_between()
            .flex_wrap()
            .gap(px(L))
            .child(
                row()
                    .items_center()
                    .gap(px(M))
                    .child(icon("flame", ember(palette), 20.))
                    .child(
                        column()
                            .child(design::words(count.to_string(), Type::Number, palette))
                            .child(design::words(unit.to_string(), Type::Caption, palette)),
                    ),
            )
            .child(row().gap(px(S)).children(days.iter().map(|day| {
                column()
                    .items_center()
                    .gap(px(XS + 2.))
                    .child(
                        row()
                            .size(px(28.))
                            .justify_center()
                            .rounded_full()
                            .when(day.done, |d| {
                                d.bg(palette.ink.opacity(0.85)).child(icon(
                                    "check",
                                    design::on_ink(palette),
                                    14.,
                                ))
                            })
                            .when(!day.done && day.today, |d| {
                                d.border_2().border_color(palette.ink.opacity(0.5))
                            })
                            .when(!day.done && !day.today, |d| d.bg(palette.ink.opacity(0.06))),
                    )
                    .child(
                        design::words(day.label.clone(), Type::Caption, palette)
                            .when(day.today, |l| {
                                l.font_weight(FontWeight::SEMIBOLD).text_color(palette.ink)
                            }),
                    )
            }))),
    )
}

/// A week strip: today on a lifted tile, dots for its events.
fn week(days: &[Day], palette: Palette) -> Div {
    row()
        .w_full()
        .gap(px(XS + 2.))
        .children(days.iter().map(|day| {
            column()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(2.))
                .py(px(S))
                .rounded(px(design::INNER))
                .bg(design::tile_fill(palette))
                .when(day.today, |d| {
                    d.bg(palette.ink.opacity(if palette.dark { 0.12 } else { 0.08 }))
                })
                .child(
                    design::words(day.label.clone(), Type::Caption, palette).when(day.today, |l| {
                        l.text_color(palette.ink).font_weight(FontWeight::SEMIBOLD)
                    }),
                )
                .child(design::words(day.sub.clone(), Type::Strong, palette))
                .child(
                    row()
                        .h(px(5.))
                        .gap(px(3.))
                        .children((0..day.count.min(3)).map(|_| {
                            div()
                                .size(px(4.))
                                .rounded_full()
                                .bg(palette.ink.opacity(0.5))
                        })),
                )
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
    // One measure rarely starts at zero (sleep scores run 64 to 91), so shade
    // across the values' own range; from zero they would all look alike.
    let low = all.clone().fold(f64::INFINITY, f64::min);
    let span = (peak - low).max(f64::EPSILON);
    let ranged = !diverging && low.is_finite() && peak - low > f64::EPSILON;
    let side = |text: String| {
        design::words(text, Type::Caption, palette)
            .flex_none()
            .w(px(64.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.ink)
    };
    column()
        .w_full()
        .gap(px(XS))
        .child(
            row()
                .gap(px(XS))
                .child(side(String::new()))
                .children(cols.iter().map(|c| {
                    design::words(c.clone(), Type::Caption, palette)
                        .flex_1()
                        .min_w_0()
                        .text_center()
                })),
        )
        .children(values.iter().enumerate().map(|(i, line)| {
            row()
                .gap(px(XS))
                .child(side(rows.get(i).cloned().unwrap_or_default()))
                .children(line.iter().map(|v| {
                    let color = match v {
                        Some(v) if diverging && *v < 0. => bad(palette),
                        Some(_) if diverging => good(palette),
                        // One hue for one measure: ink, stronger as the value grows.
                        _ => palette.ink,
                    };
                    let strength = v.map_or(0., |v| {
                        if ranged {
                            ((v - low) / span) as f32
                        } else {
                            (v.abs() / peak) as f32
                        }
                    });
                    design::type_(row(), Type::Caption)
                        .flex_1()
                        .min_w_0()
                        .h(px(36.))
                        .justify_center()
                        .rounded(px(design::CHIP))
                        .font_weight(FontWeight::MEDIUM)
                        .when(v.is_some(), |cell| {
                            cell.bg(color.opacity(if diverging {
                                0.08 + 0.42 * strength
                            } else {
                                0.05 + 0.30 * strength
                            }))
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

/// The weather as a calm card: place, the temperature large, the condition, and
/// today's range on a neutral track. No gradients or glows.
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
    // The bundled set has a cloud and no sun: a clear sky goes without a glyph.
    let glyph = (wet || !clear).then_some("cloud");
    card(palette)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_start()
                .child(
                    column()
                        .child(
                            design::words(place.to_string(), Type::Caption, palette)
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(design::words(format!("{temp}°"), Type::Number, palette))
                        .child(design::words(condition.to_string(), Type::Body, palette)),
                )
                .children(glyph.map(|g| icon(g, palette.muted, 24.))),
        )
        .when_some(low.zip(high), |c, (low, high)| {
            let at = now
                .filter(|_| high > low)
                .map(|n| ((n - low) / (high - low)).clamp(0., 1.) as f32);
            c.child(
                design::type_(row(), Type::Caption)
                    .w_full()
                    .gap(px(M))
                    .child(div().text_color(palette.muted).child(format!("{low}°")))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .h(px(4.))
                            .rounded_full()
                            .bg(palette.ink.opacity(0.10))
                            .children(at.map(|at| {
                                div()
                                    .absolute()
                                    .top(px(-3.))
                                    .left(relative(at * 0.97))
                                    .size(px(10.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(design::on_ink(palette))
                                    .bg(palette.ink.opacity(0.85))
                            })),
                    )
                    .child(div().text_color(palette.ink).child(format!("{high}°"))),
            )
        })
}

/// A callout: a neutral card (a tile inside another card) with a small tone icon.
/// The tone stays recognisable from the icon alone; the box never floods with colour.
pub(super) fn note(
    text: &str,
    title: Option<&str>,
    kind: &Kind,
    in_card: bool,
    palette: Palette,
) -> Div {
    let Kind::Note { tone } = kind else {
        return div();
    };
    let color = tone_color(tone, palette).unwrap_or_else(|| palette.muted);
    let glyph = match tone.as_str() {
        "good" | "success" | "done" => "circle-check",
        "bad" | "error" | "danger" | "critical" => "circle-cross",
        "warn" | "warning" => "zap",
        "info" | "note" => "sparkle",
        _ => "lightbulb",
    };
    let surface = if in_card {
        design::tile(palette).w_full()
    } else {
        card(palette)
    };
    surface.child(
        row()
            .items_start()
            .gap(px(M))
            .child(div().flex_none().pt(px(3.)).child(icon(glyph, color, 16.)))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(XS))
                    .when_some(title.filter(|t| !t.is_empty()), |c, t| {
                        c.child(design::words(t.to_string(), Type::Strong, palette))
                    })
                    .when(!text.is_empty(), |c| {
                        c.child(
                            design::type_(div(), Type::Body)
                                .text_color(design::body(palette))
                                .child(design::inline(text, palette)),
                        )
                    }),
            ),
    )
}
