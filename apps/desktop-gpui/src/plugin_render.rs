//! GPUI painting for native contribution trees. GenUI blocks follow the design
//! system in `plugin_design.rs` (plugins/hermes-genui/DESIGN.md).
use super::Workspace;
use crate::{
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{button, column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::native_plugins::{Kind, Node, ViewKey};
use std::rc::Rc;
#[path = "plugin_app.rs"]
mod app;
#[path = "plugin_chart.rs"]
mod chart;
#[path = "plugin_design.rs"]
mod design;
#[path = "plugin_mock.rs"]
mod mock;
#[path = "plugin_scene.rs"]
mod scene;
#[path = "plugin_widgets.rs"]
mod widgets;
use design::{L, M, S, Type, XL, XS, accent};
use widgets::mono;

/// Where a node sits, for the few kinds that draw differently by context.
#[derive(Clone, Default)]
struct Ctx {
    /// 1: a cell of a table row (controls draw compact); 2: of its header.
    cell: u8,
    /// Inside a block card: a nested card or note draws as a borderless tile.
    in_card: bool,
    /// The tree's root (a whole board): its blocks sit a wider step apart.
    top: bool,
    /// The enclosing table's columns: (share weight, floor in characters).
    widths: Option<Rc<[(u16, u16)]>>,
}

impl Workspace {
    pub(super) fn native_node(
        &self,
        key: &ViewKey,
        node: Node,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ctx = Ctx {
            top: true,
            ..Ctx::default()
        };
        self.native_node_in(key, node, palette, &ctx, cx)
    }
    fn native_node_in(
        &self,
        key: &ViewKey,
        node: Node,
        palette: Palette,
        ctx: &Ctx,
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
        let mut child_nodes = node.children.clone();
        let owner = key.clone();
        let key = key.clone();
        let icon = node.icon.as_deref().and_then(crate::icons::canonical);
        let mut root = native_base(&node, palette, ctx)
            .text_color(design::body(palette))
            .text_size(crate::theme::scaled(14.))
            .line_height(crate::theme::scaled(22.))
            .when(ctx.cell == 2, |head| {
                design::type_(head, Type::Caption)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.muted)
            })
            .when(ctx.cell == 1, |cell| {
                cell.line_height(crate::theme::scaled(20.))
            });
        let tabular = ctx.cell > 0;
        let cell_text = node.text.clone();
        let mut inner = ctx.clone();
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
            Kind::Button
            | Kind::Ghost
            | Kind::Primary
            | Kind::Check(_)
            | Kind::Tab(_)
            | Kind::Tile { .. }
            | Kind::Heading
                if node.action.is_some() =>
            {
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
                    ctx,
                    cx,
                ) {
                    Ok(control) => {
                        root = control;
                        // A clickable tile draws its own children inside the press target.
                        if matches!(node.kind, Kind::Tile { .. }) {
                            child_nodes.clear();
                        }
                    }
                    Err(finished) => return finished,
                }
            }
            Kind::Progress { value, max } => {
                root = self.native_progress(root, &node, palette, tabular, value, max)
            }
            Kind::Note { .. } => {
                // A callout's title is its first child; the note draws it inside.
                let title = child_nodes
                    .iter()
                    .find(|n| n.kind == Kind::Heading)
                    .map(|n| n.text.clone());
                child_nodes.retain(|n| n.kind != Kind::Heading);
                root = root.w_full().child(widgets::note(
                    &node.text,
                    title.as_deref(),
                    &node.kind,
                    ctx.in_card,
                    palette,
                ))
            }
            Kind::Stat { .. }
            | Kind::Item { .. }
            | Kind::Meter { .. }
            | Kind::Streak { .. }
            | Kind::Week { .. }
            | Kind::Heat { .. }
            | Kind::Weather { .. } => root = native_rich(root, &node, icon, palette),
            Kind::Badge { tone } => root = native_badge(root, &node, palette, tone),
            Kind::Title | Kind::Metric => root = native_title(root, &node, palette, Type::Display),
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
                    inset: ctx.in_card,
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
            Kind::Scene(scene) => {
                root = root.w_full().child(scene::Drawing {
                    id: node_id.clone(),
                    scene: scene.clone(),
                    palette,
                })
            }
            Kind::Mock(body) => {
                root =
                    root.w_full()
                        .child(mock::Mockup::new(node_id.clone(), body.clone(), palette))
            }
            Kind::Readout { .. } => root = app::readout(root, &node, &node_id, palette),
            Kind::Image { url } => {
                root = self.native_image(root, &node, palette, &node_id, url, cx)
            }
            Kind::Divider => root = native_divider(root, palette),
            Kind::Heading => root = native_title(root, &node, palette, Type::Title),
            Kind::Check(on) => root = native_check(root, &node, palette, icon, on),
            Kind::Muted => root = native_muted(root, &node, palette),
            Kind::Error => root = native_error(root, &node, palette),
            Kind::Callout => root = native_callout(root, &node, palette),
            Kind::Cell => root = native_cell(root, cell_text, palette),
            Kind::Tile { marker, active } => {
                root = root.child(tile_head(&node.text, marker, *active, icon, palette))
            }
            Kind::Table { widths, floors } => {
                // The rows go in a column at least as wide as the columns need;
                // a narrower card scrolls it sideways instead of crushing it.
                let columns: Vec<(u16, u16)> = widths
                    .iter()
                    .zip(floors.iter().chain(std::iter::repeat(&4)))
                    .map(|(w, f)| (*w, *f))
                    .collect();
                let least = table_width(&columns, &child_nodes);
                inner.widths = Some(columns.into());
                let body = self.native_children(
                    column().w_full().min_w(px(least)),
                    &node,
                    std::mem::take(&mut child_nodes),
                    &owner,
                    palette,
                    &inner,
                    cx,
                );
                let mut scroller = div()
                    .id(SharedString::from(format!("{node_id}/scroll")))
                    .w_full()
                    .overflow_x_scroll();
                // A vertical wheel over the table scrolls the page, never the table.
                scroller.style().restrict_scroll_to_axis = Some(true);
                root = root.child(scroller.child(body).scrollbar(palette));
            }
            Kind::Card => inner.in_card = true,
            Kind::Row
            | Kind::Column
            | Kind::TableRow
            | Kind::TableHead
            | Kind::Group
            | Kind::Chips => {}
            Kind::Text => root = root.child(design::inline(&node.text, palette)),
            Kind::Button | Kind::Ghost | Kind::Primary | Kind::Tab(_) => {
                root = root.child(node.text.clone())
            }
        }
        root = native_icon_frame(root, &node, icon, palette);
        root = self.native_children(root, &node, child_nodes, &owner, palette, &inner, cx);
        root.relative()
            .children(probe::region(
                &self.probe,
                observed_name(format!("plugin-node/{}", node.key)),
                None,
            ))
            .into_any_element()
    }

    /// The node's children, each in the slot its kind and its parent's kind call for.
    #[allow(clippy::too_many_arguments)]
    fn native_children(
        &self,
        mut root: Div,
        node: &Node,
        child_nodes: Vec<Node>,
        owner: &ViewKey,
        palette: Palette,
        ctx: &Ctx,
        cx: &mut Context<Self>,
    ) -> Div {
        let table = matches!(node.kind, Kind::TableRow | Kind::TableHead);
        let head = node.kind == Kind::TableHead;
        let parallel = table || node.kind == Kind::Row;
        let inset = matches!(node.kind, Kind::Item { .. });
        let tiles = node
            .children
            .iter()
            .filter(|n| matches!(n.kind, Kind::Tile { .. }))
            .count();
        let tile_row = node.kind == Kind::Row && tiles > 0;
        let weights = ctx.widths.clone().filter(|_| table);
        let mut column_at = 0usize;
        let count = child_nodes.len();
        let child_ctx = Ctx {
            // A header's number column wraps its sort control to right-align it.
            cell: if head || (ctx.cell == 2 && node.kind == Kind::Num) {
                2
            } else {
                table as u8
            },
            in_card: ctx.in_card,
            top: false,
            widths: if table { None } else { ctx.widths.clone() },
        };
        root = root.children(
            child_nodes
                .into_iter()
                .filter(|n| !blank(n))
                .enumerate()
                .map(|(i, n)| {
                    // Tick boxes (and the blank over them) keep a narrow column.
                    let narrow = table && matches!(n.kind, Kind::Check(_) | Kind::Muted);
                    let hug = hugs(&n);
                    let fill = !table
                        && parallel
                        && !hug
                        && matches!(
                            n.kind,
                            Kind::Column
                                | Kind::Card
                                | Kind::Tile { .. }
                                | Kind::Callout
                                | Kind::Note { .. }
                                | Kind::Metric
                                | Kind::Stat { .. }
                                | Kind::Meter { .. }
                                | Kind::Chart { .. }
                                | Kind::Image { .. }
                                | Kind::Readout { .. }
                        );
                    // A plain label beside buttons keeps its words: unwrapped, its
                    // min_w_0 column shrinks to a sliver and wraps per character.
                    let label = parallel && !table && matches!(n.kind, Kind::Text | Kind::Muted);
                    let text = n.kind == Kind::Text;
                    // Four tiles sit two by two in a narrow chat and in one row when wide;
                    // other counts pack tighter.
                    let min = match n.kind {
                        Kind::Tile { .. } if tile_row && tiles % 2 == 0 && tiles >= 4 => 220.,
                        Kind::Tile { .. } if tile_row => 170.,
                        Kind::Readout { .. } => 120.,
                        Kind::Stat { .. } => 160.,
                        Kind::Meter { .. } => 200.,
                        _ => 240.,
                    };
                    let element = self.native_node_in(owner, n, palette, &child_ctx, cx);
                    if hug && !table {
                        // Chips, buttons and tab bars keep their own width.
                        row().max_w_full().child(element).into_any_element()
                    } else if narrow {
                        div()
                            .w(px(22. + L))
                            .flex_none()
                            .child(element)
                            .into_any_element()
                    } else if table {
                        // A column starts at its longest word and grows by its typical length.
                        let (share, floor) = weights
                            .as_ref()
                            .and_then(|w| w.get(column_at))
                            .copied()
                            .unwrap_or((8, 4));
                        column_at += 1;
                        let gutter = if i + 1 < count { L } else { 0. };
                        let mut cell = div().min_w_0();
                        let style = cell.style();
                        style.flex_grow = Some(f32::from(share.max(1)));
                        style.flex_shrink = Some(0.);
                        style.flex_basis = Some(px(column_floor(floor) + gutter).into());
                        cell.when(gutter > 0., |c| c.pr(px(gutter)))
                            .child(element)
                            .into_any_element()
                    } else if label {
                        div()
                            .flex_shrink_0()
                            .max_w_full()
                            // Sit on the buttons' 32px centre line.
                            .when(text, |label| label.flex().items_center().min_h(px(32.)))
                            .child(element)
                            .into_any_element()
                    } else if fill {
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(min))
                            .max_w_full()
                            .child(element)
                            .into_any_element()
                    } else if inset {
                        div()
                            .pl(px(36.))
                            .pb(px(S))
                            .child(element)
                            .into_any_element()
                    } else {
                        element
                    }
                }),
        );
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
        root = root
            .w_full()
            .gap(px(S - 2.))
            .when(!node.text.is_empty(), |r| {
                r.child(
                    design::words(node.text.clone(), Type::Caption, palette)
                        .font_weight(FontWeight::MEDIUM),
                )
            });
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
                    .min_h(px(36.))
                    .px(px(M))
                    .py(px(S - 1.))
                    .rounded(px(design::INNER))
                    .border_1()
                    .border_color(design::edge(palette))
                    .bg(design::tile_fill(palette))
                    .hover(move |s| s.border_color(palette.ink.opacity(0.18)))
                    .relative()
                    .children(probe::region(
                        &self.probe,
                        observed_name(format!("plugin-input/{}", node.key)),
                        Some(probe::Control {
                            role: "textbox",
                            name: if node.text.is_empty() {
                                "Text to edit".into()
                            } else {
                                node.text.clone()
                            },
                            focus: e.read(cx).focus.clone(),
                            disabled: false,
                        }),
                    ))
                    .child(e.clone()),
            );
        }
        root
    }

    /// A clickable node: a button (primary, secondary, ghost), a tab, a tile, a
    /// disclosure heading or a checkbox row. Every one has hover and press fills
    /// and the keyboard focus ring; none changes size on hover. A checkbox row is
    /// finished here: `Err` is the finished element.
    #[allow(clippy::too_many_arguments)]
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
        ctx: &Ctx,
        cx: &mut Context<Self>,
    ) -> Result<Div, AnyElement> {
        let key = key.clone();
        let check = match node.kind {
            Kind::Check(true) => Some(true),
            Kind::Check(false) => Some(false),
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
        let ghost = node.kind == Kind::Ghost;
        // An icon-only ghost (Refresh board) keeps its words for the tooltip and the probe.
        let bare = ghost && icon.is_some() && node.tooltip.is_some();
        let badges: Vec<_> = if check.is_some() {
            child_nodes
                .iter()
                .filter_map(|n| match &n.kind {
                    Kind::Badge { tone } => Some(widgets::badge(&n.text, tone, palette)),
                    _ => None,
                })
                .collect()
        } else {
            vec![]
        };
        // A table header's sort control is quiet type until hovered.
        let sorter = ctx.cell == 2;
        let (rest, press) = match node.kind {
            Kind::Primary => (palette.ink, palette.ink.opacity(0.78)),
            Kind::Button if sorter => (transparent_black(), design::press_fill(palette)),
            Kind::Button => (design::chip_fill(palette), design::press_fill(palette)),
            Kind::Tab(true) => (selected_tab(palette), selected_tab(palette)),
            Kind::Tile { .. } => (design::tile_fill(palette), design::press_fill(palette)),
            _ => (transparent_black(), design::press_fill(palette)),
        };
        let hover = match node.kind {
            Kind::Primary => palette.ink.opacity(0.88),
            Kind::Button if !sorter => palette.ink.opacity(0.10),
            Kind::Tab(true) => selected_tab(palette),
            Kind::Tile { .. } => palette.ink.opacity(if palette.dark { 0.08 } else { 0.06 }),
            _ => design::hover_fill(palette),
        };
        let mut target = button(node_id.clone(), "", palette)
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
            .bg(rest)
            .relative()
            .h_auto();
        target = match &node.kind {
            Kind::Tile { marker, active } => target
                .flex_col()
                .items_start()
                .justify_start()
                .w_full()
                .flex_1()
                .gap(px(S))
                .p(px(M))
                .rounded(px(design::INNER))
                .when(*active, |t| t.border_color(design::edge(palette)))
                .child(tile_head(&label, marker, *active, icon, palette))
                .children(child_nodes.iter().filter(|n| !blank(n)).map(|n| {
                    design::words(n.text.clone(), Type::Caption, palette).into_any_element()
                })),
            Kind::Heading => design::type_(target, Type::Title)
                .gap(px(S))
                .min_h(px(32.))
                .ml(px(-S))
                .px(px(S))
                .rounded(px(design::INNER))
                .text_color(palette.ink)
                .children(icon.map(|name| crate::icons::icon(name, palette.muted, 16.)))
                .child(label),
            Kind::Tab(on) => design::type_(target, Type::Label)
                .flex_none()
                .min_h(px(28.))
                .px(px(M))
                .rounded(px(design::CHIP))
                .text_color(if *on { palette.ink } else { palette.muted })
                .when(*on && !palette.dark, |t| t.shadow(lift(palette)))
                .child(label),
            _ if check.is_some() => {
                let on = check == Some(true);
                target
                    .gap(px(M))
                    .w_full()
                    .min_h(px(if tabular { 22. } else { 36. }))
                    .px(px(if tabular { 0. } else { S }))
                    .rounded(px(design::INNER))
                    .text_color(if on { palette.muted } else { palette.ink })
                    .child(widgets::check_box(on, palette))
                    .when(!tabular, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(on, |label| {
                                    label
                                        .line_through()
                                        .text_decoration_color(palette.ink.opacity(0.3))
                                })
                                .child(label),
                        )
                    })
                    .children(badges)
            }
            // A table header's sort control: the header's own quiet type.
            _ if ctx.cell == 2 => design::type_(target, Type::Caption)
                .flex_none()
                .gap(px(XS))
                .min_h(px(24.))
                .px(px(XS))
                .ml(px(-XS))
                .rounded(px(design::CHIP))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.muted)
                .children(icon.map(|name| crate::icons::icon(name, palette.muted, 12.)))
                .child(label),
            _ if bare => target
                .flex_none()
                .justify_center()
                .size(px(28.))
                .rounded(px(design::INNER))
                .child(crate::icons::icon(icon.unwrap(), palette.muted, 14.)),
            _ => design::type_(target, Type::Label)
                .flex_none()
                .gap(px(S))
                .min_h(px(32.))
                .py(px(XS + 2.))
                .px(px(if ghost { S } else { M + 2. }))
                .when(ghost && icon == Some("globe"), |g| g.ml(px(-S)))
                .rounded(px(design::INNER))
                .text_color(match node.kind {
                    Kind::Primary => design::on_ink(palette),
                    Kind::Ghost if icon == Some("globe") => accent(palette),
                    _ => palette.ink,
                })
                .when(ghost && icon != Some("globe"), |g| {
                    g.text_color(palette.muted)
                })
                .children(icon.map(|name| {
                    crate::icons::icon(
                        name,
                        match node.kind {
                            Kind::Primary => design::on_ink(palette),
                            Kind::Ghost if name == "globe" => accent(palette),
                            _ => palette.muted,
                        },
                        14.,
                    )
                }))
                .when(!label.is_empty(), |b| b.child(label)),
        };
        target = target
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
        if let Some(tip) = node.tooltip.clone() {
            target = target.tooltip(crate::shell_widgets::tooltip(tip, palette));
        } else if node.text.is_empty() {
            target = target.tooltip(crate::shell_widgets::tooltip(
                node.action.as_ref().unwrap().name.clone(),
                palette,
            ));
        }
        // A secondary action hugs its label instead of stretching across the column;
        // the board's own refresh sits at the far end, out of the reading line.
        root = root
            .when(
                check.is_none() && !matches!(node.kind, Kind::Tile { .. }),
                |r| r.items_start(),
            )
            .when(bare, |r| r.w_full().items_end())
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
                    .child(widgets::track(share, 6., design::data(palette), palette).flex_1())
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
                        widgets::good(palette)
                    } else {
                        design::data(palette)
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
                            .rounded(px(design::INNER))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .when(!node.text.is_empty(), |r| {
                r.child(design::words(node.text.clone(), Type::Caption, palette))
            });
        root
    }
}

/// The container a node starts from: its layout, before its own content.
fn native_base(node: &Node, palette: Palette, ctx: &Ctx) -> Div {
    match &node.kind {
        Kind::Row if is_tab_bar(node) => row()
            .flex_wrap()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(design::INNER))
            .bg(design::tile_fill(palette))
            .max_w_full(),
        // Tiles and number cards side by side share one height, whatever each holds.
        Kind::Row
            if node.children.iter().any(|n| {
                matches!(
                    n.kind,
                    Kind::Tile { .. } | Kind::Stat { .. } | Kind::Meter { .. }
                )
            }) =>
        {
            div().flex().flex_row().flex_wrap().gap(px(M)).w_full()
        }
        Kind::Row => row().flex_wrap().items_start().gap(px(M)).w_full(),
        Kind::Chips => row().flex_wrap().gap(px(XS + 2.)).w_full(),
        // Table rows are flat, split by a hairline; the header is only quieter type.
        Kind::TableRow => row()
            .items_start()
            .w_full()
            .min_h(px(44.))
            .py(px(M))
            .text_size(crate::theme::scaled(14.))
            .line_height(crate::theme::scaled(20.))
            .border_t_1()
            .border_color(design::hairline(palette)),
        Kind::TableHead => row().items_end().w_full().pb(px(S)),
        Kind::Table { .. } => column().w_full().min_w_0(),
        Kind::Column if ctx.top => column().gap(px(XL)).w_full().min_w_0(),
        Kind::Column => column().gap(px(L)).w_full().min_w_0(),
        Kind::Group
            if node
                .children
                .iter()
                .any(|n| matches!(n.kind, Kind::Tile { .. })) =>
        {
            column().gap(px(S)).w_full().min_w_0()
        }
        Kind::Group => column().gap(px(XS)).w_full().min_w_0(),
        // A card inside a card is a tile: no boxes inside boxes.
        Kind::Card if ctx.in_card => design::tile(palette).w_full(),
        Kind::Card => design::card(palette),
        // A clickable tile is drawn whole by its press target.
        Kind::Tile { .. } if node.action.is_some() => column().w_full().flex_1().min_w_0(),
        Kind::Tile { .. } => design::tile(palette).w_full().flex_1(),
        _ => column().gap(px(XS)).min_w_0(),
    }
}

/// Content that keeps its own width in a row or column: a chip, a button, a tab
/// bar, or a block wrapper holding only those.
fn hugs(node: &Node) -> bool {
    let inline = |n: &Node| {
        matches!(
            n.kind,
            Kind::Badge { .. } | Kind::Button | Kind::Ghost | Kind::Primary
        ) || is_tab_bar(n)
    };
    inline(node)
        || (node.kind == Kind::Column
            && !node.children.is_empty()
            && node.children.iter().all(inline))
}

/// Tabs and steps: a `Row` whose children are all `Tab`s draws as one segmented bar.
fn is_tab_bar(node: &Node) -> bool {
    !node.children.is_empty() && node.children.iter().all(|n| matches!(n.kind, Kind::Tab(_)))
}

/// Text-only leaves with nothing to say take no slot (and no gap).
fn blank(node: &Node) -> bool {
    // An empty container (kpis with no items) takes no gap in the stack.
    if matches!(node.kind, Kind::Row | Kind::Column | Kind::Group)
        && node.children.iter().all(blank)
        && node.text.trim().is_empty()
        && node.action.is_none()
    {
        return true;
    }
    matches!(
        node.kind,
        Kind::Heading | Kind::Text | Kind::Muted | Kind::Label | Kind::Chips
    ) && node.text.trim().is_empty()
        && node.action.is_none()
        && node.children.is_empty()
}

/// A selected tab: lifted off the bar.
fn selected_tab(palette: Palette) -> Hsla {
    if palette.dark {
        palette.ink.opacity(0.12)
    } else {
        palette.elevated
    }
}

fn lift(palette: Palette) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: black().opacity(if palette.dark { 0.3 } else { 0.08 }),
        offset: point(px(0.), px(1.)),
        blur_radius: px(2.),
        spread_radius: px(0.),
    }]
}

/// The narrowest a table's columns can sit before it scrolls: each column's weight
/// in characters, at a floor and a ceiling.
fn table_width(columns: &[(u16, u16)], rows: &[Node]) -> f32 {
    let ticks = rows
        .iter()
        .any(|r| r.children.iter().any(|c| matches!(c.kind, Kind::Check(_))));
    columns
        .iter()
        .map(|(_, floor)| column_floor(*floor) + L)
        .sum::<f32>()
        + if ticks { 22. + L } else { 0. }
}

/// A column's narrowest: its longest word at body size (about 7.5 px a character).
fn column_floor(chars: u16) -> f32 {
    (f32::from(chars) * 7.5).clamp(40., 200.)
}

/// A tile's first line: its step marker or icon, then its title.
fn tile_head(
    title: &str,
    marker: &str,
    active: bool,
    icon: Option<&'static str>,
    palette: Palette,
) -> Div {
    row()
        .items_start()
        .gap(px(S + 2.))
        .min_w_0()
        .when(!marker.is_empty(), |r| {
            r.child(design::marker(marker, active, palette))
        })
        .when(marker.is_empty(), |r| {
            r.children(icon.map(|name| {
                div()
                    .pt(px(3.))
                    .child(crate::icons::icon(name, palette.muted, 16.))
            }))
        })
        .child(
            design::type_(div(), Type::Strong)
                .flex_1()
                .min_w_0()
                .pt(px(if marker.is_empty() { 0. } else { 1. }))
                .text_color(palette.ink)
                .child(title.to_string()),
        )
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
            | Kind::Primary
            | Kind::Tab(_)
            | Kind::Tile { .. }
            | Kind::Check(_)
            | Kind::Swatch { .. }
            | Kind::Item { .. }
            | Kind::Note { .. }
    ) && !(node.kind == Kind::Heading && node.action.is_some())
    {
        if let Some(icon) = icon {
            let flow = node.kind == Kind::Callout;
            root = column()
                .when(flow, |c| c.w_full())
                .gap(px(XS))
                .min_w_0()
                .child(
                    row()
                        .gap(px(S))
                        .child(crate::icons::icon(icon, palette.muted, 16.))
                        .child(root.when(flow, |label| label.flex_1())),
                );
        }
    }
    root
}

/// The tiles that draw themselves: stat, item, meter, streak, week, heat and weather.
fn native_rich(mut root: Div, node: &Node, icon: Option<&'static str>, palette: Palette) -> Div {
    // Number cards side by side stretch to their row's height.
    let stretch = matches!(node.kind, Kind::Stat { .. } | Kind::Meter { .. });
    root = root
        .w_full()
        .when(stretch, |r| r.flex_1())
        .child(widgets::rich(node, icon, palette).when(stretch, |card| card.flex_1()));
    root
}

/// A small chip: neutral, its tone only in the text.
fn native_badge(mut root: Div, node: &Node, palette: Palette, tone: &String) -> Div {
    root = root
        .items_start()
        .child(widgets::badge(&node.text, tone, palette));
    root
}

/// A title, a heading between blocks, or the one reading that leads its block.
fn native_title(mut root: Div, node: &Node, palette: Palette, step: Type) -> Div {
    root = design::type_(root, step)
        .text_color(palette.ink)
        .child(node.text.clone());
    root
}

/// A small label over a group of rows (a day, a section of a list).
fn native_label(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = design::type_(root, Type::Caption)
        .pt(px(S))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.muted)
        .child(node.text.clone());
    root
}

/// A right-aligned numeric table cell.
fn native_num(mut root: Div, cell_text: String) -> Div {
    root = root
        .w_full()
        .items_end()
        .text_right()
        .when(!cell_text.is_empty(), |r| r.child(cell_text));
    root
}

/// A hairline rule.
fn native_divider(mut root: Div, palette: Palette) -> Div {
    root = root
        .w_full()
        .my(px(XS))
        .h(px(1.))
        .bg(design::hairline(palette));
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
        .gap(px(M))
        .min_h(px(32.))
        .child(widgets::check_box(*on, palette))
        .children(icon.map(|name| crate::icons::icon(name, palette.muted, 16.)))
        .when(*on, |row| row.text_color(palette.muted))
        .child(node.text.clone());
    root
}

/// Quiet small text.
fn native_muted(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = design::type_(root, Type::Caption)
        .text_color(palette.muted)
        .child(node.text.clone());
    root
}

/// An error line with its dot.
fn native_error(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .flex_row()
        .items_center()
        .gap(px(S))
        .text_color(palette.error)
        .child(div().size(px(6.)).rounded(px(3.)).bg(palette.error))
        .child(node.text.clone());
    root
}

/// A paragraph set off by a quiet rule.
fn native_callout(mut root: Div, node: &Node, palette: Palette) -> Div {
    root = root
        .pl(px(M))
        .border_l_2()
        .border_color(design::edge(palette))
        .child(node.text.clone());
    root
}

/// A table cell.
fn native_cell(mut root: Div, cell_text: String, palette: Palette) -> Div {
    root = root.w_full().child(design::inline(&cell_text, palette));
    root
}
