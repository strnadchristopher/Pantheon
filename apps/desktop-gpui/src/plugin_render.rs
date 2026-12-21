//! GPUI painting for native contribution trees.
use super::Workspace;
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Kind, Node, ViewKey};
#[path = "plugin_app.rs"]
mod app;
#[path = "plugin_chart.rs"]
mod chart;
#[path = "plugin_widgets.rs"]
mod widgets;
use widgets::{accent, mono};
impl Workspace {
    pub(super) fn native_node(
        &self,
        key: &ViewKey,
        node: Node,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.native_node_in(key, node, palette, 0, cx)
    }
    /// `within`: 1 the node is a cell of a table row (controls draw compact), 2 of its header.
    fn native_node_in(
        &self,
        key: &ViewKey,
        node: Node,
        palette: Palette,
        within: u8,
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
        let mut root = native_base(&node.kind, palette)
            .text_color(palette.ink.opacity(0.86))
            .text_size(crate::theme::scaled(13.5))
            .line_height(crate::theme::scaled(20.))
            .when(within == 2, |head| {
                head.text_size(crate::theme::scaled(10.5))
                    .line_height(crate::theme::scaled(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.muted)
            });
        let tabular = within > 0;
        let cell_text = if within == 2 {
            node.text.to_uppercase()
        } else {
            node.text.clone()
        };
        match &node.kind {
            Kind::Json => root = self.native_json(root, &node, &key, palette, cx),
            Kind::Swatch { color, selected } => {
                root = self.native_swatch(
                    root,
                    &node,
                    &key,
                    palette,
                    &node_id,
                    &observed_name,
                    color,
                    selected,
                    cx,
                )
            }
            Kind::Input { .. } => {
                root = self.native_input(root, &node, &key, palette, &node_id, &observed_name, cx)
            }
            Kind::Button | Kind::Ghost | Kind::Check(_) if node.action.is_some() => {
                match self.native_control(
                    root,
                    &node,
                    &key,
                    palette,
                    &node_id,
                    &observed_name,
                    icon,
                    &child_nodes,
                    tabular,
                    cx,
                ) {
                    Ok(control) => root = control,
                    Err(finished) => return finished,
                }
            }
            Kind::Progress { value, max } => {
                root = self.native_progress(root, &node, palette, tabular, value, max)
            }
            Kind::Stat { .. }
            | Kind::Item { .. }
            | Kind::Meter { .. }
            | Kind::Streak { .. }
            | Kind::Week { .. }
            | Kind::Heat { .. }
            | Kind::Weather { .. }
            | Kind::Note { .. } => root = native_rich(root, &node, icon, palette),
            Kind::Badge { tone } => root = native_badge(root, &node, palette, tone),
            Kind::Title => root = native_title(root, &node, palette),
            Kind::Label => root = native_label(root, &node, palette),
            Kind::Num => root = native_num(root, cell_text),
            Kind::Chart {
                kind,
                labels,
                series,
                unit,
            } => {
                root = root.w_full().child(chart::Chart {
                    id: node_id.clone(),
                    key: node.key.clone(),
                    prefix: prefix.clone(),
                    title: node.text.clone(),
                    unit: unit.clone(),
                    kind: kind.clone(),
                    labels: labels.clone(),
                    series: series.clone(),
                    palette,
                    probe: self.probe.clone(),
                })
            }
            Kind::Control { .. } => {
                root = self.native_app_control(
                    root,
                    &node,
                    &key,
                    palette,
                    &node_id,
                    &observed_name,
                    cx,
                )
            }
            Kind::Readout { .. } => root = app::readout(root, &node, &node_id, palette),
            Kind::Image { url } => {
                root = self.native_image(root, &node, palette, &node_id, url, cx)
            }
            Kind::Divider => root = native_divider(root, palette),
            Kind::Heading => root = native_heading(root, &node, palette),
            Kind::Check(on) => root = native_check(root, &node, palette, icon, on),
            Kind::Metric => root = native_metric(root, &node, palette),
            Kind::Muted => root = native_muted(root, &node, palette),
            Kind::Error => root = native_error(root, &node, palette),
            Kind::Callout => root = native_callout(root, &node, palette),
            Kind::Cell => root = native_cell(root, cell_text),
            Kind::Row
            | Kind::Column
            | Kind::TableRow
            | Kind::TableHead
            | Kind::Group
            | Kind::Card => {}
            Kind::Text | Kind::Button | Kind::Ghost => root = root.child(node.text.clone()),
        }
        root = native_icon_frame(root, &node, icon, palette);
        root = self.native_children(root, &node, child_nodes, &owner, palette, cx);
        root.relative()
            .children(probe::region(
                &self.probe,
                observed_name(format!("plugin-node/{}", node.key)),
                None,
            ))
            .into_any_element()
    }

    /// The node's children, each in the slot its kind and its parent's kind call for.
    fn native_children(
        &self,
        mut root: Div,
        node: &Node,
        child_nodes: Vec<Node>,
        owner: &ViewKey,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let table = matches!(node.kind, Kind::TableRow | Kind::TableHead);
        let head = node.kind == Kind::TableHead;
        let parallel = table || node.kind == Kind::Row;
        let inset = matches!(node.kind, Kind::Item { .. });
        root = root.children(child_nodes.into_iter().map(|n| {
            // Tick boxes (and the blank over them) keep a narrow column.
            let narrow = table && matches!(n.kind, Kind::Check(_) | Kind::Muted);
            let loose =
                node.kind == Kind::Card && !matches!(n.kind, Kind::TableRow | Kind::TableHead);
            let fill = table
                || parallel
                    && matches!(
                        n.kind,
                        Kind::Column
                            | Kind::Callout
                            | Kind::Check(_)
                            | Kind::Metric
                            | Kind::Stat { .. }
                            | Kind::Chart { .. }
                            | Kind::Image { .. }
                            | Kind::Cell
                    );
            // A plain label beside buttons keeps its words: unwrapped, its
            // min_w_0 column shrinks to a sliver and wraps per character.
            let label = parallel && !table && matches!(n.kind, Kind::Text | Kind::Muted);
            let text = n.kind == Kind::Text;
            let element =
                self.native_node_in(&owner, n, palette, if head { 2 } else { table as u8 }, cx);
            if label {
                div()
                    .flex_shrink_0()
                    .max_w_full()
                    // Sit on the buttons' 30px centre line.
                    .when(text, |label| label.flex().items_center().min_h(px(30.)))
                    .child(element)
                    .into_any_element()
            } else if narrow {
                div()
                    .w(px(22.))
                    .flex_none()
                    .child(element)
                    .into_any_element()
            } else if fill {
                div()
                    .flex_1()
                    .min_w(if table { px(0.) } else { px(150.) })
                    .max_w_full()
                    .child(element)
                    .into_any_element()
            } else if loose {
                div()
                    .px(px(8.))
                    .pb(px(6.))
                    .child(element)
                    .into_any_element()
            } else if inset {
                div()
                    .pl(px(36.))
                    .pb(px(8.))
                    .child(element)
                    .into_any_element()
            } else {
                element
            }
        }));
        root
    }

    /// Structured JSON, in the transcript's bounded viewer.
    fn native_json(
        &self,
        mut root: Div,
        node: &Node,
        key: &ViewKey,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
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
                tile: None,
            },
            cx,
        ));
        root
    }

    /// A colour chip; a button when the node carries an action.
    fn native_swatch(
        &self,
        mut root: Div,
        node: &Node,
        key: &ViewKey,
        palette: Palette,
        node_id: &SharedString,
        observed_name: &dyn Fn(String) -> String,
        color: &u32,
        selected: &bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = key.clone();
        let action = node.action.clone();
        let ink =
            if ((*color >> 16) & 255) * 299 + ((*color >> 8) & 255) * 587 + (*color & 255) * 114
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
        root
    }

    /// A text field: its label over the editor.
    fn native_input(
        &self,
        mut root: Div,
        node: &Node,
        key: &ViewKey,
        palette: Palette,
        node_id: &SharedString,
        observed_name: &dyn Fn(String) -> String,
        cx: &mut Context<Self>,
    ) -> Div {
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
        root
    }

    /// A button, ghost button or checkbox row that carries an action. A checkbox row is finished here: `Err` is the finished element.
    fn native_control(
        &self,
        mut root: Div,
        node: &Node,
        key: &ViewKey,
        palette: Palette,
        node_id: &SharedString,
        observed_name: &dyn Fn(String) -> String,
        icon: Option<&'static str>,
        child_nodes: &[Node],
        tabular: bool,
        cx: &mut Context<Self>,
    ) -> Result<Div, AnyElement> {
        let key = key.clone();
        let check = match node.kind {
            Kind::Check(true) => Some("checkbox-checked"),
            Kind::Check(false) => Some("checkbox"),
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
            | Kind::Badge { .. }
            | Kind::Note { .. }
            | Kind::Stat { .. }
            | Kind::Item { .. }
            | Kind::Meter { .. }
            | Kind::Streak { .. }
            | Kind::Week { .. }
            | Kind::Heat { .. }
            | Kind::Weather { .. }
            | Kind::Readout { .. }
            | Kind::Control { .. } => None,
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
        let on = node.kind == Kind::Check(true);
        let ghost = node.kind == Kind::Ghost;
        let badges: Vec<_> = if check.is_some() {
            child_nodes
                .iter()
                .filter_map(|n| match &n.kind {
                    Kind::Badge { tone } => Some(widgets::badge(&n.text, tone, palette)),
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
                    | Kind::Note { .. }
                    | Kind::Stat { .. }
                    | Kind::Item { .. }
                    | Kind::Meter { .. }
                    | Kind::Streak { .. }
                    | Kind::Week { .. }
                    | Kind::Heat { .. }
                    | Kind::Weather { .. }
                    | Kind::Readout { .. }
                    | Kind::Control { .. } => None,
                })
                .collect()
        } else {
            vec![]
        };
        let mut target = button(node_id.clone(), "", palette)
            .gap(px(if check.is_some() { 11. } else { 7. }))
            .when(check.is_some(), |row| {
                row.child(widgets::check_box(on, palette))
            })
            .children(icon.map(|name| {
                crate::icons::icon(
                    name,
                    if ghost {
                        palette.muted
                    } else if name == "sparkle" {
                        accent(palette)
                    } else {
                        palette.ink
                    },
                    if ghost { 13. } else { 14. },
                )
            }))
            .when(!(tabular && check.is_some()), |row| {
                row.child(
                    div()
                        .when(check.is_some(), |label| label.flex_1().min_w_0())
                        .when(on, |label| {
                            label
                                .line_through()
                                .text_decoration_color(palette.ink.opacity(0.3))
                        })
                        .child(label),
                )
            })
            .children(badges)
            .relative()
            .h_auto()
            .min_h(px(32.))
            .py(px(6.))
            .px(px(13.))
            .rounded(px(10.))
            .text_size(crate::theme::scaled(13.))
            .line_height(crate::theme::scaled(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.ink)
            // Secondary actions hug their label on a faint raised fill.
            .when(check.is_none() && !ghost, |button| {
                button
                    .flex_none()
                    .bg(palette.ink.opacity(0.05))
                    .border_color(palette.ink.opacity(0.12))
            })
            .when(ghost, |button| {
                button
                    .flex_none()
                    .min_h(px(24.))
                    .py(px(3.))
                    .px(px(7.))
                    .rounded(px(7.))
                    .text_size(crate::theme::scaled(12.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(palette.muted)
            })
            .when(check.is_some(), |row| {
                row.w_full()
                    .min_h(px(36.))
                    .px(px(0.))
                    .font_weight(FontWeight::NORMAL)
                    .text_size(crate::theme::scaled(13.5))
                    .when(on, |row| row.text_color(palette.muted))
                    .when(tabular, |row| row.min_h(px(22.)).py(px(0.)))
            })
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
            target = target.children(probe::region(&self.probe, "plugin-control/activate", None));
        }
        if node.text.is_empty() {
            target = target.tooltip(crate::shell_widgets::tooltip(
                node.action.as_ref().unwrap().name.clone(),
                palette,
            ));
        }
        // A secondary action hugs its label instead of stretching across the column.
        root = root
            .when(check.is_none(), |r| r.items_start())
            .child(target);
        if check.is_some() {
            // A check's children are its trailing badges, drawn inside the row.
            return Err(root
                .relative()
                .children(probe::region(
                    &self.probe,
                    observed_name(format!("plugin-node/{}", node.key)),
                    None,
                ))
                .into_any_element());
        }
        Ok(root)
    }

    /// A progress bar, with its label and percentage (or a bare bar in a table cell).
    fn native_progress(
        &self,
        mut root: Div,
        node: &Node,
        palette: Palette,
        tabular: bool,
        value: &Option<f64>,
        max: &f64,
    ) -> Div {
        let share = value
            .filter(|_| *max > 0.)
            .map(|v| (v / *max).clamp(0., 1.));
        root = if tabular {
            root.w_full().child(
                row()
                    .gap(px(10.))
                    .child(widgets::track(share, 6., accent(palette), palette).flex_1())
                    .child(
                        div()
                            .w(px(30.))
                            .text_right()
                            .text_size(crate::theme::scaled(12.5))
                            .text_color(palette.ink.opacity(0.86))
                            .child(node.text.clone()),
                    ),
            )
        } else {
            root.w_full()
                .gap(px(7.))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(
                            div()
                                .text_size(crate::theme::scaled(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.ink)
                                .child(node.text.clone()),
                        )
                        .children(share.map(|s| {
                            mono(div())
                                .text_size(crate::theme::scaled(12.))
                                .text_color(palette.muted)
                                .child(format!("{:.0}%", s * 100.))
                        })),
                )
                .child(widgets::track(
                    share,
                    6.,
                    if share.is_some_and(|s| s >= 1.) {
                        palette.online
                    } else {
                        accent(palette)
                    },
                    palette,
                ))
        };
        root
    }

    /// An image that opens the viewer on click, with its caption.
    fn native_image(
        &self,
        mut root: Div,
        node: &Node,
        palette: Palette,
        node_id: &SharedString,
        url: &String,
        cx: &mut Context<Self>,
    ) -> Div {
        root = root
            .child(
                div()
                    .id(node_id.clone())
                    .w_full()
                    .cursor_pointer()
                    .on_click(cx.listener({
                        let url = url.clone();
                        move |app, _, window, cx| {
                            if let Some(crate::transcript_selection::ViewImage(
                                name,
                                image,
                                frames,
                            )) = crate::plugin_images::loaded(&url, window, cx)
                            {
                                app.open_image_viewer(name, image, Some(frames), cx);
                                cx.stop_propagation();
                            }
                        }
                    }))
                    .child(
                        img(crate::plugin_images::source(url.clone().into()))
                            .w_full()
                            .max_h(px(240.))
                            .rounded(px(10.))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(muted(node.text.clone(), palette));
        root
    }
}

/// The container a node starts from: its layout, before its own content.
fn native_base(kind: &Kind, palette: Palette) -> Div {
    match kind {
        Kind::Row => row().flex_wrap().items_start().gap(px(16.)).w_full(),
        // Table rows are flat, split by a hairline (Gimme's download rows).
        Kind::TableRow => row()
            .gap(px(12.))
            .w_full()
            .min_h(px(42.))
            .px(px(14.))
            .py(px(9.))
            .text_size(crate::theme::scaled(13.))
            .line_height(crate::theme::scaled(18.))
            .border_t_1()
            .border_color(palette.ink.opacity(0.07)),
        Kind::TableHead => row()
            .gap(px(12.))
            .w_full()
            .h(px(34.))
            .px(px(14.))
            .bg(palette.ink.opacity(0.035)),
        Kind::Column => column().gap(px(14.)).w_full(),
        Kind::Group => column().w_full(),
        Kind::Card => widgets::card(palette).overflow_hidden(),
        Kind::Heading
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
        | Kind::Cell
        | Kind::Error
        | Kind::Title
        | Kind::Label
        | Kind::Num
        | Kind::Ghost
        | Kind::Badge { .. }
        | Kind::Note { .. }
        | Kind::Stat { .. }
        | Kind::Item { .. }
        | Kind::Meter { .. }
        | Kind::Streak { .. }
        | Kind::Week { .. }
        | Kind::Heat { .. }
        | Kind::Weather { .. }
        | Kind::Readout { .. }
        | Kind::Control { .. } => column().gap(px(4.)).min_w_0(),
    }
}

/// A node with an icon draws it left of the node's own content.
fn native_icon_frame(
    mut root: Div,
    node: &Node,
    icon: Option<&'static str>,
    palette: Palette,
) -> Div {
    if !matches!(
        node.kind,
        Kind::Button
            | Kind::Ghost
            | Kind::Check(_)
            | Kind::Swatch { .. }
            | Kind::Item { .. }
            | Kind::Note { .. }
    ) {
        if let Some(icon) = icon {
            let flow = node.kind == Kind::Callout;
            root = column()
                .when(flow, |c| c.w_full())
                .gap(px(4.))
                .min_w_0()
                .child(
                    row()
                        .gap(px(8.))
                        .child(crate::icons::icon(icon, palette.muted, 15.))
                        .child(root.when(flow, |label| label.flex_1())),
                );
        }
    }
    root
}

/// The tiles that draw themselves: stat, item, meter, streak, week, heat, weather and note.
fn native_rich(mut root: Div, node: &Node, icon: Option<&'static str>, palette: Palette) -> Div {
    root = root.w_full().child(widgets::rich(&node, icon, palette));
    root
}

/// A small status pill.
fn native_badge(mut root: Div, node: &Node, palette: Palette, tone: &String) -> Div {
    root = root
        .items_start()
        .child(widgets::badge(&node.text, tone, palette));
    root
}

/// A board's own title.
fn native_title(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(crate::theme::scaled(20.))
        .line_height(crate::theme::scaled(26.))
        .text_color(palette.ink)
        .child(node.text.clone());
    root
}

/// The small uppercase eyebrow over a group of rows.
fn native_label(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .pt(px(4.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(crate::theme::scaled(11.))
        .line_height(crate::theme::scaled(14.))
        .text_color(palette.muted)
        .child(node.text.to_uppercase());
    root
}

/// A right-aligned, tabular numeric table cell.
fn native_num(mut root: Div, cell_text: String) -> Div {
    root = root.flex_1().min_w(px(60.)).items_end().child(cell_text);
    root
}

/// A hairline rule.
fn native_divider(mut root: Div, palette: Palette) -> Div {
    root = root
        .w_full()
        .my(px(0.))
        .h(px(1.))
        .bg(palette.ink.opacity(0.09));
    root
}

/// A block heading.
fn native_heading(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(crate::theme::scaled(14.))
        .line_height(crate::theme::scaled(20.))
        .text_color(palette.ink)
        .child(node.text.clone());
    root
}

/// A done/not-done line with no action.
fn native_check(
    mut root: Div,
    node: &Node,
    palette: Palette,
    icon: Option<&'static str>,
    on: &bool,
) -> Div {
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
        .child(node.text.clone());
    root
}

/// One large reading.
fn native_metric(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .text_size(crate::theme::scaled(26.))
        .line_height(crate::theme::scaled(28.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.ink)
        .child(node.text.clone());
    root
}

/// Quiet small text.
fn native_muted(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .text_color(palette.muted)
        .text_size(crate::theme::scaled(12.))
        .line_height(crate::theme::scaled(16.))
        .child(node.text.clone());
    root
}

/// An error line with its dot.
fn native_error(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .flex_row()
        .items_center()
        .gap(px(8.))
        .text_size(crate::theme::scaled(13.))
        .text_color(palette.error)
        .child(div().size(px(6.)).rounded(px(3.)).bg(palette.error))
        .child(node.text.clone());
    root
}

/// A paragraph set off by an accent rule.
fn native_callout(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .pl(px(12.))
        .py(px(2.))
        .border_l_2()
        .border_color(palette.brand)
        .child(node.text.clone());
    root
}

/// A table cell.
fn native_cell(mut root: Div, cell_text: String) -> Div {
    root = root.flex_1().min_w(px(60.)).child(cell_text);
    root
}
