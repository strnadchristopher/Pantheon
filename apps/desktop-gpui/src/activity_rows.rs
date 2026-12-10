#[path = "transcript_tool_ui.rs"]
mod tool_ui;

// Compact, expandable transcript activity. Machine-authored notices never become user bubbles.
use crate::{
    theme::Palette,
    ui::{column, muted, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    activity_state::{ToolCall, group_tools, metadata, tool_call, tool_group_indices},
    wire::Message,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
};

#[derive(Clone, Default)]
pub(crate) struct Presentation {
    pub probe: Option<crate::probe::Probe>,
    pub highlighting: Option<Entity<crate::highlighting::Highlighting>>,
}

#[derive(Default)]
struct ExpandedRows(BTreeSet<String>, BTreeMap<String, std::time::Instant>);
impl Global for ExpandedRows {}

pub(crate) fn toggle(id: &str, cx: &mut App) {
    cx.default_global::<ExpandedRows>();
    cx.update_global::<ExpandedRows, _>(|state, _| {
        if !state.0.remove(id) {
            state.0.insert(id.into());
        }
        state.1.insert(id.into(), std::time::Instant::now());
    });
}

fn expanded(id: &str, cx: &App) -> bool {
    cx.try_global::<ExpandedRows>()
        .is_some_and(|state| state.0.contains(id))
}

pub(super) fn reduced_motion() -> bool {
    static REDUCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REDUCED.get_or_init(|| {
        ["PANTHEON_REDUCED_MOTION", "HERMES_GPUI_REDUCED_MOTION"]
            .iter()
            .any(|name| {
                std::env::var(name).is_ok_and(|value| matches!(value.as_str(), "1" | "true"))
            })
    })
}

fn transition(id: &str, cx: &App) -> Option<bool> {
    let open = expanded(id, cx);
    let closing = cx
        .try_global::<ExpandedRows>()
        .and_then(|s| s.1.get(id))
        .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(180));
    (open || (closing && !reduced_motion())).then_some(open)
}

fn message_key(message: &Message, cx: &Context<Workspace>) -> String {
    let mut hasher = DefaultHasher::new();
    message.row_id.hash(&mut hasher);
    message.text().hash(&mut hasher);
    format!("activity-result-{:?}-{}", cx.entity_id(), hasher.finish())
}

/// Stable integration contract for the transcript lane.
pub fn render_background_result(
    msg: &Message,
    palette: &Palette,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let palette = *palette;
    let metadata = metadata(msg);
    let kind = msg.display_kind.as_deref().unwrap_or("");
    let failed = metadata["failed_count"]
        .as_u64()
        .is_some_and(|count| count > 0)
        || matches!(
            metadata["status"].as_str(),
            Some("failed" | "error" | "interrupted")
        )
        || kind == "failed_turn";
    let label = match kind {
        "async_delegation_complete" if failed => "Subagent failed",
        "async_delegation_complete" => "Subagent finished",
        "process_complete" => "Background process finished",
        "model_switch" => "Model changed",
        "auto_continue" => "Turn resumed",
        "personality_switch" => "Personality changed",
        "failed_turn" => "Turn failed",
        "content_refused" => "Message declined",
        "plugin_card" => "Plugin update",
        _ => "Activity",
    };
    let title = metadata["title"]
        .as_str()
        .or_else(|| metadata["goal"].as_str())
        .or_else(|| metadata["display_text"].as_str())
        .unwrap_or("");
    let title = if title.is_empty() {
        label.to_owned()
    } else {
        format!("{label} · {title}")
    };
    let seconds = metadata["duration_seconds"]
        .as_f64()
        .or_else(|| metadata["duration_s"].as_f64());
    let meta = seconds
        .map(|seconds| format!("{} · Report", duration(seconds)))
        .unwrap_or_else(|| "Report".into());
    let id = message_key(msg, cx);
    let open = expanded(&id, cx);
    let click_id = id.clone();
    column()
        .w_full()
        .py(px(2.))
        .child(
            row()
                .id(SharedString::from(id.clone()))
                .w_full()
                .gap(px(8.))
                .py(px(8.))
                .px(px(4.))
                .cursor_pointer()
                .hover(move |style| style.bg(palette.hover))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(if failed { palette.error } else { palette.muted })
                        .child(crate::icons::icon(
                            if failed { "cross" } else { "check" },
                            if failed { palette.error } else { palette.muted },
                            13.,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .text_color(palette.muted)
                        .child(title),
                )
                .child(muted(meta, palette).text_size(px(12.)))
                .child(disclosure(open, palette))
                .on_click(
                    cx.listener(move |app, _, _, cx| app.toggle_activity_row(click_id.clone(), cx)),
                ),
        )
        .when(open, |view| {
            view.child(
                column()
                    .id(SharedString::from(format!("{id}-report")))
                    .w_full()
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .px(px(24.))
                    .py(px(10.))
                    .gap(px(8.))
                    .children(
                        hermes_desktop_gpui::markdown::parse(&msg.text())
                            .iter()
                            .map(|block| {
                                crate::ui::render_md_block(block, palette, None, None, false, None)
                            }),
                    ),
            )
        })
        .into_any_element()
}

/// The disclosure chevron every expandable activity row ends with. A bundled
/// icon, not a "⌄" glyph, so it keeps one size and weight in every font.
pub(crate) fn disclosure(open: bool, palette: Palette) -> Div {
    let turn = if open { std::f32::consts::PI } else { 0. };
    div().w(px(16.)).flex_none().flex().justify_center().child(
        crate::icons::icon("chevron-down", palette.muted, 12.)
            .with_transformation(Transformation::rotate(radians(turn))),
    )
}

pub(crate) fn duration(seconds: f64) -> String {
    if seconds < 1. {
        format!("{:.0}ms", seconds.max(0.) * 1000.)
    } else {
        hermes_desktop_gpui::transcript::elapsed_label(seconds.round() as u64)
    }
}

fn tool_row(
    scope: u64,
    call: ToolCall,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let id = format!("tool-{scope}-{:?}-{}", cx.entity_id(), call.id);
    let open = expanded(&id, cx);
    let click_id = id.clone();
    let running = call.status == "running";
    let failed = matches!(call.status.as_str(), "failed" | "error");
    let stopped = match call.status.as_str() {
        "cancelled" | "canceled" => Some("Cancelled"),
        "interrupted" => Some("Interrupted"),
        _ => None,
    };
    let status = if running {
        "pending"
    } else if failed {
        "cross"
    } else {
        "check"
    };
    let status_ink = if failed { palette.error } else { palette.muted };
    let probe = presentation.probe.clone();
    let tool_id = call.id.clone();
    column()
        .w_full()
        .min_w_0()
        .child(
            row()
                .id(SharedString::from(id.clone()))
                .relative()
                .children(
                    probe
                        .as_ref()
                        .map(|p| p.region(format!("transcript-tool/{tool_id}"), None)),
                )
                .gap(px(8.))
                .w_full()
                .min_h(px(32.))
                .px(px(4.))
                .cursor_pointer()
                .hover(move |style| style.bg(palette.hover))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(palette.muted)
                        .child(crate::icons::icon("tool", palette.muted, 13.)),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(palette.ink)
                        .child(call.name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(palette.muted)
                        .child(hermes_desktop_gpui::transcript::tool::summary(
                            &call.args,
                            &call.result,
                        )),
                )
                .child(if running && !reduced_motion() {
                    div()
                        .text_size(px(13.))
                        .text_color(status_ink)
                        .child(crate::icons::icon(status, status_ink, 13.))
                        .with_animation(
                            SharedString::from(format!("{id}-running")),
                            Animation::new(std::time::Duration::from_millis(900)).repeat(),
                            |view, t| view.opacity(0.5 + 0.5 * (1. - (2. * t - 1.).abs())),
                        )
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(13.))
                        .text_color(status_ink)
                        .child(crate::icons::icon(status, status_ink, 13.))
                        .into_any_element()
                })
                .when_some(stopped, |view, label| {
                    view.child(muted(label, palette).text_size(px(11.)))
                })
                .when_some(call.duration_s, |view, seconds| {
                    view.child(muted(duration(seconds), palette).text_size(px(12.)))
                })
                .child(disclosure(open, palette))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.toggle_transcript_row(click_id.clone(), cx)
                })),
        )
        .when(failed && !open, |view| {
            view.child(
                div()
                    .pl(px(24.))
                    .pb(px(6.))
                    .text_size(px(12.))
                    .text_color(palette.error)
                    .child(hermes_desktop_gpui::transcript::tool::error(&call.result)),
            )
        })
        .when_some(transition(&id, cx), |view, opening| {
            let details = tool_ui::details(
                &id,
                &call.args,
                &call.result,
                running,
                palette,
                presentation,
                cx,
            );
            if reduced_motion() {
                return view.child(details);
            }
            view.child(
                div()
                    .w_full()
                    .min_h_0()
                    .overflow_hidden()
                    .child(details)
                    .with_animation(
                        SharedString::from(format!("{id}-expand-{opening}")),
                        Animation::new(std::time::Duration::from_millis(180))
                            .with_easing(ease_out_quint()),
                        move |v, t| v.max_h(px(600. * if opening { t } else { 1. - t })),
                    ),
            )
        })
        .into_any_element()
}

pub(crate) fn mono_tail(text: &str, palette: Palette) -> Div {
    // Bound huge tool payloads before layout. Keep Unicode boundaries intact.
    let end = text
        .char_indices()
        .nth(32_768)
        .map_or(text.len(), |(index, _)| index);
    div()
        .w_full()
        .text_size(px(12.))
        .line_height(px(18.))
        .font_family("JetBrains Mono")
        .text_color(palette.muted)
        .child(text[..end].to_owned())
        .when(end < text.len(), |view| view.child("\n… output truncated"))
}

pub(crate) fn render_tool_rows(
    scope: u64,
    messages: &[Message],
    index: usize,
    running: bool,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let indices = if !group_tools(messages, index, running) {
        vec![index]
    } else {
        tool_group_indices(messages, index)
    };
    if indices.len() == 1 {
        return tool_row(scope, tool_call(messages, index), palette, presentation, cx);
    }
    let id = format!(
        "tool-group-{scope}-{:?}-{}",
        cx.entity_id(),
        messages[index]
            .tool_call_id
            .clone()
            .unwrap_or_else(|| index.to_string())
    );
    let open = expanded(&id, cx);
    let click_id = id.clone();
    let failed = indices.iter().any(|&index| {
        matches!(
            tool_call(messages, index).status.as_str(),
            "failed" | "interrupted"
        )
    });
    column()
        .w_full()
        .child(
            row()
                .id(SharedString::from(id))
                .gap(px(8.))
                .w_full()
                .min_h(px(32.))
                .px(px(4.))
                .cursor_pointer()
                .hover(move |style| style.bg(palette.hover))
                .child(crate::icons::icon(
                    if failed { "cross" } else { "check" },
                    palette.muted,
                    13.,
                ))
                .child(muted(format!("{} tool calls", indices.len()), palette).flex_1())
                .child(disclosure(open, palette))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.toggle_transcript_row(click_id.clone(), cx)
                })),
        )
        .when(open, |view| {
            view.children(indices.into_iter().map(|index| {
                tool_row(scope, tool_call(messages, index), palette, presentation, cx)
            }))
        })
        .into_any_element()
}

pub(crate) fn render_thinking(
    message: &Message,
    id: &str,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    tool_ui::thinking(message, id, palette, presentation, cx)
}
