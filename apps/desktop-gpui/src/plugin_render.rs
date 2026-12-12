//! GPUI painting for native contribution trees.
use super::Workspace;
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Kind, Node, Series, ViewKey};
impl Workspace {
    pub(super) fn native_node(
        &self,
        key: &ViewKey,
        node: Node,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let node_id = SharedString::from(format!(
            "native/{}/{}/{}/{}/{}",
            key.plugin,
            key.surface,
            key.resource,
            key.session.as_deref().unwrap_or(""),
            node.key
        ));
        let active_probe = self.current_overlay() != Some(super::Overlay::NativePlugin)
            || self.native.selected.as_ref() == Some(key);
        let prefix = if active_probe {
            String::new()
        } else {
            format!("inactive/{}/{}/{}/", key.plugin, key.surface, key.resource)
        };
        let observed_name = |name: String| format!("{prefix}{name}");
        let child_nodes = node.children.clone();
        let owner = key.clone();
        let key = key.clone();
        let icon = node.icon.as_deref().and_then(crate::icons::canonical);
        let mut root = match &node.kind {
            Kind::Row => row().flex_wrap().items_start().gap(px(16.)).w_full(),
            // Table rows are flat, split by a hairline (Gimme's download rows).
            Kind::TableRow => row()
                .items_start()
                .gap(px(12.))
                .w_full()
                .min_h(px(34.))
                .py(px(8.))
                .text_size(px(13.))
                .line_height(px(18.))
                .border_b_1()
                .border_color(palette.ink.opacity(0.09)),
            Kind::Column => column().gap(px(12.)).w_full(),
            _ => column().gap(px(4.)).min_w_0(),
        }
        .text_color(palette.ink.opacity(0.86))
        .text_size(px(13.5))
        .line_height(px(20.));
        match &node.kind {
            Kind::Json => {
                root = root.w_full().child(crate::activity_rows::tool_ui::json(
                    &format!(
                        "native-json/{}/{}/{}/{}/{}",
                        key.plugin,
                        key.surface,
                        key.resource,
                        key.session.as_deref().unwrap_or(""),
                        node.key
                    ),
                    &node.text,
                    palette,
                    &crate::activity_rows::Presentation {
                        probe: self.probe.clone(),
                        highlighting: self.highlighting.clone(),
                    },
                    cx,
                ));
            }
            Kind::Swatch { color, selected } => {
                let action = node.action.clone();
                let ink = if ((*color >> 16) & 255) * 299
                    + ((*color >> 8) & 255) * 587
                    + (*color & 255) * 114
                    > 150000
                {
                    black()
                } else {
                    white()
                };
                let mut swatch = button(node_id.clone(), "", palette)
                    .when(*selected, |swatch| {
                        swatch.child(crate::icons::icon("check", ink, 14.))
                    })
                    .size(px(28.))
                    .px(px(6.))
                    .bg(rgb(*color))
                    .text_color(ink);
                if let Some(action) = action {
                    let focus = self
                        .native
                        .controls
                        .get(&(key.clone(), node.key.clone()))
                        .cloned();
                    let control = focus.as_ref().map(|f| probe::Control {
                        role: "button",
                        name: format!("Color {}", node.text),
                        focus: f.clone(),
                        disabled: false,
                    });
                    swatch = swatch
                        .relative()
                        .when_some(focus.clone(), |s, f| s.track_focus(&f))
                        .children(probe::region(
                            &self.probe,
                            observed_name(format!("plugin-control/{}", node.key)),
                            control,
                        ))
                        .on_click(cx.listener(move |app, _, w, cx| {
                            if let Some(f) = &focus {
                                f.focus(w);
                            }
                            app.native_action(&key, &action, w, cx);
                            cx.stop_propagation();
                        }));
                }
                root = root.child(swatch);
            }
            Kind::Input { .. } => {
                root = root.w_full().child(muted(node.text.clone(), palette));
                if let Some(e) = self.native.editors.get(&(key.clone(), node.key.clone())) {
                    let focus = e.read(cx).focus.clone();
                    root = root.child(
                        div()
                            .id(node_id.clone())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, _, w, cx| {
                                    focus.focus(w);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .w_full()
                            .min_h(px(32.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(palette.ink.opacity(0.09))
                            .bg(palette.ink.opacity(0.04))
                            .relative()
                            .children(probe::region(
                                &self.probe,
                                observed_name(format!("plugin-input/{}", node.key)),
                                Some(probe::Control {
                                    role: "textbox",
                                    name: node.text.clone(),
                                    focus: e.read(cx).focus.clone(),
                                    disabled: false,
                                }),
                            ))
                            .child(e.clone()),
                    );
                }
            }
            Kind::Button | Kind::Check(_) if node.action.is_some() => {
                let check = match node.kind {
                    Kind::Check(true) => Some("checkbox-checked"),
                    Kind::Check(false) => Some("checkbox"),
                    _ => None,
                };
                let label = node.text.clone();
                let action = node.action.clone().unwrap();
                let focus = self
                    .native
                    .controls
                    .get(&(key.clone(), node.key.clone()))
                    .cloned();
                let control = focus.as_ref().map(|focus| probe::Control {
                    role: "button",
                    name: node.text.clone(),
                    focus: focus.clone(),
                    disabled: false,
                });
                let parity = key.plugin == "parity-block" && node.key == "activate";
                let mut target = button(node_id.clone(), "", palette)
                    .gap(px(8.))
                    .children(check.map(|name| {
                        crate::icons::icon(name, palette.ink.opacity(0.5), 16.)
                    }))
                    .children(icon.map(|name| crate::icons::icon(name, palette.ink, 15.)))
                    .child(label)
                    .relative()
                    .h_auto()
                    .min_h(px(30.))
                    .py(px(6.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    // Secondary actions hug their label: a 1px quiet outline, no fill.
                    .when(check.is_none(), |button| {
                        button.flex_none().border_color(palette.ink.opacity(0.14))
                    })
                    .when(check.is_some(), |row| row.w_full().min_h(px(32.)).px(px(0.)))
                    .when_some(focus.clone(), |button, focus| button.track_focus(&focus))
                    .children(probe::region(
                        &self.probe,
                        observed_name(if parity {
                            "blockAction".into()
                        } else {
                            format!("plugin-control/{}", node.key)
                        }),
                        control,
                    ))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if let Some(f) = &focus {
                            f.focus(w);
                        }
                        app.native_action(&key, &action, w, cx);
                        cx.stop_propagation();
                    }));
                if parity {
                    target = target.children(probe::region(
                        &self.probe,
                        "plugin-control/activate",
                        None,
                    ));
                }
                if node.text.is_empty() {
                    target = target.tooltip(crate::shell_widgets::tooltip(
                        node.action.as_ref().unwrap().name.clone(),
                        palette,
                    ));
                }
                // A secondary action hugs its label instead of stretching across the column.
                root = root.when(check.is_none(), |r| r.items_start()).child(target);
            }
            Kind::Progress { value, max } => {
                let share = value.filter(|_| *max > 0.).map(|v| (v / *max).clamp(0., 1.));
                root = root
                    .w_full()
                    .gap(px(7.))
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.ink)
                                    .child(node.text.clone()),
                            )
                            .children(share.map(|s| {
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.muted)
                                    .child(format!("{:.0}%", s * 100.))
                            })),
                    )
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded(px(999.))
                            .bg(palette.ink.opacity(0.09))
                            .when_some(share, |bar, s| {
                                bar.child(
                                    div()
                                        .h_full()
                                        .min_w(px(4.))
                                        .w(relative(s as f32))
                                        .rounded(px(999.))
                                        .bg(if s >= 1. { palette.online } else { palette.ink }),
                                )
                            }),
                    );
            }
            Kind::Chart {
                kind,
                labels,
                series,
            } => {
                root = root
                    .w_full()
                    .child(native_chart(kind, labels, series, palette))
            }
            Kind::Image { url } => {
                root = root
                    .child(
                        img(SharedString::from(url.clone()))
                            .w_full()
                            .max_h(px(240.))
                            .rounded(px(10.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(muted(node.text.clone(), palette))
            }
            Kind::Divider => {
                root = root
                    .w_full()
                    .my(px(0.))
                    .h(px(1.))
                    .bg(palette.ink.opacity(0.09))
            }
            Kind::Heading => {
                root = root
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .text_color(palette.ink)
                    .child(node.text.clone())
            }
            Kind::Check(on) => {
                root = root
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(32.))
                    .child(crate::icons::icon(
                        if *on { "circle-check" } else { "circle" },
                        palette.ink.opacity(if *on { 0.86 } else { 0.3 }),
                        16.,
                    ))
                    .children(icon.map(|name| crate::icons::icon(name, palette.muted, 15.)))
                    .when(*on, |row| row.text_color(palette.muted))
                    .child(node.text.clone())
            }
            Kind::Metric => {
                root = root
                    .text_size(px(26.))
                    .line_height(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.ink)
                    .child(node.text.clone())
            }
            Kind::Muted => {
                root = root
                    .text_color(palette.muted)
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .child(node.text.clone())
            }
            Kind::Error => {
                root = root
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .text_color(palette.error)
                    .child(div().size(px(6.)).rounded(px(3.)).bg(palette.error))
                    .child(node.text.clone())
            }
            Kind::Callout => {
                root = root
                    .pl(px(12.))
                    .py(px(2.))
                    .border_l_2()
                    .border_color(palette.brand)
                    .child(node.text.clone())
            }
            Kind::Cell => root = root.flex_1().min_w(px(90.)).child(node.text.clone()),
            Kind::Row | Kind::Column | Kind::TableRow => {}
            _ => root = root.child(node.text.clone()),
        }
        if !matches!(
            node.kind,
            Kind::Button | Kind::Check(_) | Kind::Swatch { .. }
        ) {
            if let Some(icon) = icon {
                root = column().gap(px(4.)).min_w_0().child(
                    row()
                        .gap(px(8.))
                        .child(crate::icons::icon(icon, palette.muted, 15.))
                        .child(root),
                );
            }
        }
        let parallel = matches!(node.kind, Kind::Row | Kind::TableRow);
        root = root.children(child_nodes.into_iter().map(|n| {
            let table = node.kind == Kind::TableRow;
            let fill = table
                || parallel
                    && matches!(
                        n.kind,
                        Kind::Column
                            | Kind::Metric
                            | Kind::Chart { .. }
                            | Kind::Image { .. }
                            | Kind::Cell
                    );
            let element = self.native_node(&owner, n, palette, cx);
            if fill {
                div()
                    .flex_1()
                    .min_w(if table { px(0.) } else { px(140.) })
                    .max_w_full()
                    .child(element)
                    .into_any_element()
            } else {
                element
            }
        }));
        root.relative()
            .children(probe::region(
                &self.probe,
                observed_name(format!("plugin-node/{}", node.key)),
                None,
            ))
            .into_any_element()
    }
}
fn native_chart(kind: &str, labels: &[String], series: &[Series], palette: Palette) -> Div {
    let kind = kind.to_owned();
    let legend = series.to_vec();
    let series = series.to_vec();
    let values: Vec<_> = series
        .iter()
        .flat_map(|s| s.values.iter().flatten())
        .copied()
        .collect();
    let extent = if values.is_empty() {
        "No chart data".into()
    } else {
        format!(
            "Scale: {:.2} to {:.2}",
            values.iter().copied().fold(0., f64::min),
            values.iter().copied().fold(0., f64::max)
        )
    };
    column()
        .w_full()
        .gap(px(6.))
        .child(muted(extent, palette))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let values: Vec<_> = series
                        .iter()
                        .flat_map(|s| s.values.iter().flatten())
                        .copied()
                        .collect();
                    let min = values.iter().copied().fold(0., f64::min);
                    let max = values.iter().copied().fold(0., f64::max);
                    let range = (max - min).max(1.);
                    let count = series
                        .iter()
                        .map(|s| s.values.len())
                        .max()
                        .unwrap_or(1)
                        .max(1);
                    for (si, s) in series.iter().enumerate() {
                        let color = match si {
                            0 => palette.ink.opacity(0.85),
                            1 => palette.brand,
                            _ => palette.ink.opacity(0.35),
                        };
                        let mut path = PathBuilder::stroke(px(1.5));
                        let mut connected = false;
                        for (i, v) in s.values.iter().enumerate() {
                            let Some(v) = v else {
                                connected = false;
                                continue;
                            };
                            let x =
                                bounds.left() + bounds.size.width * (i as f32 + 0.5) / count as f32;
                            let y =
                                bounds.bottom() - bounds.size.height * ((v - min) / range) as f32;
                            if matches!(kind.as_str(), "bar" | "hbar" | "histogram" | "stacked") {
                                let width = (f32::from(bounds.size.width)
                                    / count as f32
                                    / series.len().max(1) as f32
                                    * 0.7)
                                    .max(1.);
                                let base = bounds.bottom()
                                    - bounds.size.height * ((0. - min) / range) as f32;
                                window.paint_quad(fill(
                                    Bounds::from_corners(
                                        point(
                                            x - px(series.len() as f32 * width * 0.5)
                                                + px(si as f32 * width),
                                            y.min(base),
                                        ),
                                        point(
                                            x - px(series.len() as f32 * width * 0.5)
                                                + px((si + 1) as f32 * width),
                                            y.max(base),
                                        ),
                                    ),
                                    color,
                                ));
                            } else {
                                if connected {
                                    path.line_to(point(x, y));
                                } else {
                                    path.move_to(point(x, y));
                                }
                                connected = true;
                            }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color);
                        }
                    }
                },
            )
            .w_full()
            .h(px(120.)),
        )
        .child(
            row()
                .justify_between()
                .children(labels.iter().map(|s| muted(s.clone(), palette))),
        )
        .child(
            row()
                .gap(px(12.))
                .flex_wrap()
                .children(legend.iter().map(|s| {
                    muted(
                        format!(
                            "{} · {}",
                            s.name,
                            s.values
                                .last()
                                .and_then(|v| *v)
                                .map(|n| format!("{n:.2}"))
                                .unwrap_or_else(|| "No data".into())
                        ),
                        palette,
                    )
                })),
        )
}
