//! Bounded, inspectable JSON, with uncapped copy and a raw representation.
use super::{Presentation, disclosure, expanded};
use crate::{
    scrollbar::Scrolls,
    theme::Palette,
    ui::{column, muted, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{markdown::MdBlock, transcript::tool, wire::Message};
use serde_json::Value;

// JSON labels and values use the transcript's shaped ink so they dissolve at
// the same scroll edge as prose, including multiline string values.
fn ink(text: impl Into<String>, size: f32, color: Hsla) -> Div {
    div()
        .text_color(color)
        .line_height(crate::theme::scaled(19.))
        .child(crate::transcript_text::TranscriptText {
            value: text.into(),
            selection: None,
            links: Vec::new(),
            code: false,
            highlighting: None,
            paint: None,
            observe: None,
            spans: Vec::new(),
            size: Some(size),
            accent: None,
            fade_tail: 0,
            fade_alphas: Vec::new(),
        })
}

struct CopyFeedback {
    id: String,
    at: std::time::Instant,
}
impl Global for CopyFeedback {}

fn copy_control(
    id: String,
    source: String,
    name: &str,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let copied = cx
        .try_global::<CopyFeedback>()
        .is_some_and(|state| state.id == id && state.at.elapsed().as_millis() < 1500);
    div()
        .id(SharedString::from(id.clone()))
        .relative()
        .px(px(8.))
        .py(px(4.))
        .text_size(crate::theme::scaled(11.))
        .text_color(palette.muted)
        .cursor_pointer()
        .hover(move |v| v.bg(palette.hover))
        .children(
            presentation
                .probe
                .as_ref()
                .map(|p| p.region(format!("transcript-tool-copy/{name}"), None)),
        )
        .child(if copied { "Copied" } else { "Copy" })
        .tooltip(crate::shell_widgets::tooltip(
            "Copy complete arguments and result",
            palette,
        ))
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
            cx.set_global(CopyFeedback {
                id: id.clone(),
                at: std::time::Instant::now(),
            });
            cx.stop_propagation();
            cx.notify();
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(1500));
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }))
}

fn control(
    id: String,
    label: &'static str,
    palette: Palette,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let click = id.clone();
    div()
        .id(SharedString::from(id))
        .relative()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(4.))
        .text_size(crate::theme::scaled(11.))
        .text_color(palette.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.hover).text_color(palette.ink))
        .child(label)
        .on_click(cx.listener(move |app, _, _, cx| {
            app.toggle_transcript_row(click.clone(), cx);
            cx.stop_propagation();
        }))
}

fn node(
    value: &Value,
    key: &str,
    id: String,
    depth: usize,
    path: Option<&str>,
    all: bool,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
    budget: &mut usize,
) -> AnyElement {
    if *budget == 0 {
        return muted("More fields available in Raw or Copy", palette).into_any_element();
    }
    *budget -= 1;
    let compound = value.is_object() || value.is_array();
    if compound {
        let open = depth == 0 || expanded(&id, cx);
        let count = value
            .as_object()
            .map(|v| v.len())
            .or_else(|| value.as_array().map(|v| v.len()))
            .unwrap_or(0);
        let click_id = id.clone();
        let probe = presentation.probe.clone();
        let header = row()
            .id(SharedString::from(id.clone()))
            .relative()
            .children(
                probe
                    .as_ref()
                    .map(|p| p.region(format!("transcript-field/{key}"), None)),
            )
            .w_full()
            .gap(px(6.))
            .py(px(5.))
            .cursor_pointer()
            .child(disclosure(open, palette))
            .child(muted(key.to_owned(), palette))
            .child(
                muted(
                    format!(
                        "{count} {}",
                        if value.is_array() { "items" } else { "fields" }
                    ),
                    palette,
                )
                .text_size(crate::theme::scaled(11.)),
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                app.toggle_transcript_row(click_id.clone(), cx);
                cx.stop_propagation();
            }));
        let mut children = column()
            .w_full()
            .min_w_0()
            .pl(px(if depth > 0 { 14. } else { 0. }));
        if depth > 0 {
            children = children.child(crate::ui::transcript_edge::Row(header));
        }
        if open && depth < 16 {
            let fields: Vec<(String, &Value)> = match value {
                Value::Object(v) => v.iter().map(|(k, v)| (k.clone(), v)).collect(),
                Value::Array(v) => v
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (i.to_string(), v))
                    .collect(),
                _ => Vec::new(),
            };
            let path = value["path"]
                .as_str()
                .or_else(|| value["file_path"].as_str())
                .or(path);
            for (key, value) in fields.iter().take(if all { 2048 } else { 128 }) {
                let child_id = format!("{id}/{}", key.replace('~', "~0").replace('/', "~1"));
                children = children.child(node(
                    value,
                    key,
                    child_id,
                    depth + 1,
                    path,
                    all,
                    palette,
                    presentation,
                    cx,
                    budget,
                ));
                if *budget == 0 {
                    break;
                }
            }
        }
        return children.into_any_element();
    }
    let text = value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string());
    let (text, clipped) = tool::bounded(&text, all);
    let color = if key == "exit_code" && value.as_i64().is_some_and(|n| n != 0) {
        palette.error
    } else if value.is_boolean() || value.is_number() {
        palette.brand_ink
    } else if value.is_null() {
        palette.muted
    } else {
        palette.ink
    };
    let content = if let Some(language) = tool::language(key, path).filter(|_| value.is_string()) {
        let model = presentation.highlighting.clone();
        crate::ui::render_md_block(
            &MdBlock::Code {
                lang: language.into(),
                text,
            },
            palette,
            None,
            model.as_ref().map(|m| (m, &**cx)),
            false,
            None,
        )
        .into_any_element()
    } else if let Some(tile) = presentation
        .tile
        .filter(|_| matches!(key, "path" | "file_path") && value.is_string() && !clipped)
    {
        // A file the tool wrote or read: a click opens it in the viewer, a right click
        // lists the rest (`file_actions_ui`).
        let path = text.clone();
        let menu_path = text.clone();
        div()
            .id(SharedString::from(format!("{id}/open")))
            .relative()
            .w_full()
            .min_w_0()
            .cursor_pointer()
            .children(
                presentation
                    .probe
                    .as_ref()
                    .map(|p| p.region(format!("tool-file/{key}"), None)),
            )
            .tooltip(crate::shell_widgets::tooltip("View", palette))
            .child(
                ink(text, 12., palette.brand_ink)
                    .font_family("JetBrains Mono")
                    .hover(|s| s.underline()),
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                app.file_verb(
                    tile,
                    path.clone(),
                    crate::transcript_selection::FileVerb::Read,
                    cx,
                );
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                    let verb = crate::transcript_selection::FileVerb::Menu(event.position);
                    app.file_verb(tile, menu_path.clone(), verb, cx);
                    cx.stop_propagation();
                }),
            )
            .into_any_element()
    } else {
        ink(text, 12., color)
            .w_full()
            .min_w_0()
            .when(matches!(key, "path" | "file_path"), |v| {
                v.font_family("JetBrains Mono")
            })
            .into_any_element()
    };
    row()
        .id(SharedString::from(id))
        .w_full()
        .items_start()
        .gap(px(10.))
        .py(px(5.))
        .child(
            div()
                .w(px(88.))
                .flex_none()
                .text_size(crate::theme::scaled(11.))
                .line_height(crate::theme::scaled(19.))
                .text_color(palette.muted)
                .child(ink(key, 11., palette.muted)),
        )
        .child(
            column()
                .flex_1()
                .min_w_0()
                .child(content)
                .when(clipped, |v| {
                    v.child(
                        muted("Preview shortened · Show all or Copy for more", palette)
                            .text_size(crate::theme::scaled(11.)),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn details(
    id: &str,
    args: &str,
    result: &str,
    running: bool,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    inspect(
        id,
        args,
        result,
        running,
        "Tool details",
        palette,
        presentation,
        cx,
    )
}

/// Native Python contributions share the transcript's JSON bounds, copy and scroll behavior.
pub(crate) fn json(
    id: &str,
    source: &str,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    inspect(id, "", source, false, "JSON", palette, presentation, cx)
}

fn inspect(
    id: &str,
    args: &str,
    result: &str,
    running: bool,
    title: &'static str,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let raw_id = format!("{id}-raw");
    let all_id = format!("{id}-all");
    let raw = expanded(&raw_id, cx);
    let all = expanded(&all_id, cx);
    let copy = tool::raw(args, result);
    let probe = presentation.probe.clone();
    let name = id.rsplit('-').next().unwrap_or("tool");
    let mut body = column()
        .id(SharedString::from(format!("{id}-body")))
        .relative()
        .w_full()
        .min_w_0()
        .max_h(px(if all { 520. } else { 280. }))
        .overflow_y_scroll()
        .p(px(12.))
        .gap(px(8.))
        .children(
            probe
                .as_ref()
                .map(|p| p.region(format!("transcript-tool-body/{name}"), None)),
        )
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
    if raw {
        let (text, _) = tool::bounded(&copy, all);
        body = body.child(fixed(crate::ui::render_md_block(
            &MdBlock::Code {
                lang: "json".into(),
                text,
            },
            palette,
            None,
            None,
            false,
            None,
        )));
    } else {
        let mut budget = if all { 2048 } else { 256 };
        for (label, source) in [("Arguments", args), ("Result", result)] {
            if source.is_empty() {
                continue;
            }
            body = body
                .child(fixed(ink(label, 11., palette.muted)))
                .child(fixed(node(
                    &tool::parse(source),
                    label,
                    format!("{id}/{label}"),
                    0,
                    None,
                    all,
                    palette,
                    presentation,
                    cx,
                    &mut budget,
                )));
        }
        if result.is_empty() && running {
            body = body.child(fixed(muted("Waiting for output…", palette)));
        }
    }
    column()
        .relative()
        .w_full()
        .min_w_0()
        .rounded(px(6.))
        .child(crate::ui::transcript_edge::surface(
            if palette.glass {
                palette.elevated.opacity(0.88)
            } else {
                palette.ink.opacity(0.025)
            },
            palette.line,
            6.,
        ))
        .child(crate::ui::transcript_edge::Row(
            row()
                .relative()
                .w_full()
                .px(px(6.))
                .py(px(4.))
                .border_b_1()
                .border_color(palette.line)
                .child(
                    muted(if running { "Live output" } else { title }, palette)
                        .text_size(crate::theme::scaled(11.))
                        .flex_1(),
                )
                .child(
                    control(raw_id, if raw { "Structured" } else { "Raw" }, palette, cx).children(
                        probe
                            .as_ref()
                            .map(|p| p.region(format!("transcript-tool-raw/{name}"), None)),
                    ),
                )
                .child(copy_control(
                    format!("{id}-copy"),
                    copy,
                    name,
                    palette,
                    presentation,
                    cx,
                )),
        ))
        .child(body.scrollbar(palette))
        .child(crate::ui::transcript_edge::Row(
            row()
                .w_full()
                .px(px(6.))
                .py(px(3.))
                .border_t_1()
                .border_color(palette.line)
                .child(control(
                    all_id,
                    if all { "Compact view" } else { "Show all" },
                    palette,
                    cx,
                )),
        ))
        .into_any_element()
}

/// A child of the capped, scrolling tool body keeps its natural height: the
/// body scrolls instead of squeezing a tall code panel, whose text would
/// otherwise spill over the rows below it.
fn fixed(child: impl IntoElement) -> Div {
    div().flex_none().w_full().min_w_0().child(child)
}

/// A message's thinking: one line ("Thinking · 4s" live, "Thought for 12s"
/// after) and, when open, the full reasoning inline in the muted ink. Open is
/// the "Expand thinking" setting (`expand`), flipped by a click on the row.
/// Without reasoning text the line stands alone and is not clickable.
pub(crate) fn thinking(
    message: &Message,
    id: &str,
    expand: bool,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let text = message.reasoning_text();
    let has_text = !text.trim().is_empty();
    let live = message.thinking_started_at.is_some();
    let seconds = message
        .thinking_started_at
        .map(|at| at.elapsed().as_secs())
        .or(message.thinking_duration_s);
    let label = match (live, seconds) {
        (true, Some(s)) => format!(
            "Thinking · {}",
            hermes_desktop_gpui::transcript::elapsed_label(s)
        ),
        (true, None) => "Thinking".into(),
        (false, Some(s)) => format!(
            "Thought for {}",
            hermes_desktop_gpui::transcript::elapsed_label(s)
        ),
        (false, None) => "Thought process".into(),
    };
    let open = has_text && hermes_desktop_gpui::praxis::thinking_open(expand, expanded(id, cx));
    let click = id.to_owned();
    let probe = presentation.probe.clone();
    let line = row()
        .id(SharedString::from(id.to_owned()))
        .relative()
        .w_full()
        .min_h(px(28.))
        .gap(px(8.))
        .children(probe.as_ref().map(|p| {
            p.region(
                if live {
                    "transcript-thinking-live"
                } else {
                    "transcript-thinking"
                },
                None,
            )
        }))
        .child(crate::icons::icon("sparkle", palette.muted, 13.))
        .child(
            muted(label, palette)
                .text_size(crate::theme::scaled(12.))
                .flex_1(),
        );
    let line = if has_text {
        line.cursor_pointer()
            .child(disclosure(open, palette))
            .tooltip(crate::shell_widgets::tooltip(
                if open {
                    "Fold the thinking"
                } else {
                    "Show the thinking"
                },
                palette,
            ))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.toggle_transcript_row(click.clone(), cx)
            }))
    } else {
        line
    };
    column()
        .w_full()
        .min_w_0()
        .mb(px(if open { 8. } else { 2. }))
        .child(line)
        .when(open, |v| {
            v.child(
                column()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .pl(px(12.))
                    .ml(px(6.))
                    .border_l_1()
                    .border_color(palette.line)
                    .gap(px(8.))
                    // Transcript text inherits its ink: the thinking reads muted.
                    .text_color(palette.muted)
                    .children(
                        probe
                            .as_ref()
                            .map(|p| p.region(format!("transcript-thinking-text/{id}"), None)),
                    )
                    .children(
                        hermes_desktop_gpui::markdown::parse(&text)
                            .iter()
                            .map(|block| {
                                crate::ui::render_md_block(
                                    block,
                                    Palette {
                                        ink: palette.muted,
                                        ..palette
                                    },
                                    None,
                                    None,
                                    false,
                                    None,
                                )
                            }),
                    ),
            )
        })
        .into_any_element()
}
