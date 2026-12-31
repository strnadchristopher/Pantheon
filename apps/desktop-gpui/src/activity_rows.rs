#[path = "transcript_tool_ui.rs"]
pub(crate) mod tool_ui;

// Compact, expandable transcript activity. Machine-authored notices never become user bubbles.
use crate::{
    scrollbar::Scrolls,
    theme::Palette,
    ui::{column, muted, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    activity_state::{ToolCall, metadata, tool_call},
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
    /// The chat tile the rows belong to: a file path in them opens that chat's file.
    pub tile: Option<u64>,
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

/// The stored reason of a failed turn: the first non-empty line of its row text
/// ("Claude 5-hour limit reached. Resets 4:10 AM."), which the row shows next to "Turn failed".
fn failed_turn_reason(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod failed_turn_tests {
    use super::failed_turn_reason;

    #[test]
    fn the_stored_reason_is_the_first_line() {
        assert_eq!(
            failed_turn_reason("\nClaude 5-hour limit reached. Resets 4:10 AM.\nmore").as_deref(),
            Some("Claude 5-hour limit reached. Resets 4:10 AM.")
        );
        assert_eq!(failed_turn_reason("  \n"), None);
    }
}

/// Whether the reader opened (or, for thinking, flipped) this row.
pub(crate) fn expanded(id: &str, cx: &App) -> bool {
    cx.try_global::<ExpandedRows>()
        .is_some_and(|state| state.0.contains(id))
}

const ARRIVAL: std::time::Duration = std::time::Duration::from_millis(150);

/// Whether the reader opened this row just now, not on an earlier visit to it.
fn arriving(id: &str, cx: &App) -> bool {
    cx.try_global::<ExpandedRows>()
        .and_then(|state| state.1.get(id))
        .is_some_and(|at| at.elapsed() < ARRIVAL)
}

fn message_key(message: &Message, cx: &Context<Workspace>) -> String {
    let mut hasher = DefaultHasher::new();
    message.row_id.hash(&mut hasher);
    message.text().hash(&mut hasher);
    format!("activity-result-{:?}-{}", cx.entity_id(), hasher.finish())
}

pub fn render_background_result(
    msg: &Message,
    palette: &Palette,
    probe: Option<&crate::probe::Probe>,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let palette = *palette;
    let metadata = metadata(msg);
    let kind = msg.display_kind.as_deref().unwrap_or("");
    if kind == "failed_turn"
        && let Some(sentence) = metadata["error_surface"]["sentence"].as_str()
        && !sentence.trim().is_empty()
    {
        return row()
            .relative()
            .w_full()
            .items_start()
            .gap(px(8.))
            .py(px(8.))
            .children(probe.map(|probe| probe.region("turn-failure-sentence", None)))
            .child(crate::icons::icon("cross", palette.error, 13.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(palette.error)
                    .text_size(crate::theme::scaled(13.))
                    .child(sentence.to_owned()),
            )
            .into_any_element();
    }

    // The gateway already supplies a status followed by the raw command.
    // Keep that command inside the report, not in a second copy of the title.
    let process_status = (kind == "process_complete")
        .then(|| metadata["display_text"].as_str())
        .flatten()
        .map(|text| text.split(": ").next().unwrap_or_default())
        .filter(|text| {
            text.starts_with("Background Process ")
                || text.ends_with(" Background Processes Finished")
        });
    let failed = process_status.is_some_and(|status| {
        status.starts_with("Background Process Failed")
            || matches!(
                status,
                "Background Process Lost" | "Background Process Terminated"
            )
    }) || metadata["failed_count"]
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
    let reason = (kind == "failed_turn")
        .then(|| failed_turn_reason(&msg.text()))
        .flatten();
    let title = if let Some(reason) = reason {
        format!("{label} · {reason}")
    } else if let Some(status) = process_status {
        status.to_owned()
    } else if title.is_empty() {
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
                        .text_size(crate::theme::scaled(13.))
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
                        .text_size(crate::theme::scaled(13.))
                        .text_color(palette.muted)
                        .child(title),
                )
                .child(muted(meta, palette).text_size(crate::theme::scaled(12.)))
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
                                crate::ui::render_md_block(block, palette, None, None, &[], None)
                            }),
                    )
                    .scrollbar(palette),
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

/// The expansion key of a tool line's inline details.
pub(crate) fn tool_details_id(scope: u64, messages: &[Message], index: usize) -> String {
    let call = messages[index]
        .tool_call_id
        .clone()
        .unwrap_or_else(|| format!("row-{index}"));
    format!("tool-{scope}-{call}")
}

/// A tool line's details, inline under it while open: what it was asked and
/// what came back. They take their full height at once and fade in, so the
/// list lays them out a single time and nothing above them moves.
pub(crate) fn tool_details(
    scope: u64,
    messages: &[Message],
    index: usize,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    let id = tool_details_id(scope, messages, index);
    if !expanded(&id, cx) {
        return None;
    }
    let call: ToolCall = tool_call(messages, index);
    let details = tool_ui::details(
        &id,
        &call.args,
        &call.result,
        call.status == "running",
        palette,
        presentation,
        cx,
    );
    let frame = div()
        .w_full()
        .min_w_0()
        .pt(px(8.))
        .pb(px(12.))
        .pl(px(22.))
        .child(details);
    if crate::shell_widgets::reduced_motion() || !arriving(&id, cx) {
        return Some(frame.into_any_element());
    }
    Some(
        frame
            .with_animation(
                SharedString::from(format!("{id}-arrive")),
                Animation::new(ARRIVAL).with_easing(ease_out_quint()),
                |v, t| v.opacity(t),
            )
            .into_any_element(),
    )
}

/// Forgets which thinking rows the reader flipped: a new setting applies to
/// every row.
pub(crate) fn clear_thinking_flips(cx: &mut App) {
    cx.default_global::<ExpandedRows>();
    cx.update_global::<ExpandedRows, _>(|state, _| {
        state.0.retain(|id| !id.starts_with(THINKING_PREFIX));
    });
}

/// The id of a chat's thinking row, by its place in the transcript.
pub(crate) fn thinking_id(tile: u64, index: usize) -> String {
    format!("{THINKING_PREFIX}{tile}-{index}")
}

/// `count` older rows joined above: the thinking rows the reader flipped moved down with theirs.
pub(crate) fn shift_thinking(tile: u64, count: usize, cx: &mut App) {
    let prefix = format!("{THINKING_PREFIX}{tile}-");
    cx.default_global::<ExpandedRows>();
    cx.update_global::<ExpandedRows, _>(|state, _| {
        state.0 = std::mem::take(&mut state.0)
            .into_iter()
            .map(|id| {
                match id
                    .strip_prefix(&prefix)
                    .and_then(|n| n.parse::<usize>().ok())
                {
                    Some(index) => thinking_id(tile, index + count),
                    None => id,
                }
            })
            .collect();
    });
}

/// Every thinking row's id starts with this.
pub(crate) const THINKING_PREFIX: &str = "thinking-";
