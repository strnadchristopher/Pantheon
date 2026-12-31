//! A tool call's details: each value under its name, long ones folded, with uncapped copy and raw.
use super::{Presentation, disclosure, expanded};
use crate::{
    theme::Palette,
    ui::{column, muted, row, transcript_edge},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    transcript::{
        HighlightRequest,
        card::{self, Body, Card, Field, Look, Text},
        tool,
    },
    wire::Message,
};
use std::{
    cell::{Cell, OnceCell},
    collections::BTreeMap,
    rc::Rc,
};

const HEADER: f32 = 20.;
/// Below the transcript's scroll fade, so a held control stays solid.
const HOLD: f32 = 44.;
/// Fields one call draws; Copy all has the rest.
const BUDGET: usize = 600;

/// One call, parsed once however often its row is drawn.
struct Call {
    args: String,
    result: String,
    running: bool,
    /// A plugin's JSON, shown as written.
    written: bool,
    card: Card,
    raw: OnceCell<(String, Text)>,
}

impl Call {
    fn raw(&self) -> &(String, Text) {
        self.raw.get_or_init(|| {
            let source = if self.written {
                serde_json::to_string_pretty(&tool::parse(&self.result)).unwrap_or_default()
            } else {
                tool::raw(&self.args, &self.result)
            };
            let text = Text::raw(&source);
            (source, text)
        })
    }
}

#[derive(Default)]
struct Calls(BTreeMap<String, Rc<Call>>);
impl Global for Calls {}

fn call(
    id: &str,
    args: &str,
    result: &str,
    running: bool,
    written: bool,
    cx: &mut App,
) -> Rc<Call> {
    let held = cx.try_global::<Calls>().and_then(|calls| calls.0.get(id));
    if let Some(call) =
        held.filter(|call| call.running == running && call.args == args && call.result == result)
    {
        return call.clone();
    }
    let call = Rc::new(Call {
        args: args.to_owned(),
        result: result.to_owned(),
        running,
        written,
        card: if written {
            Card::json(result)
        } else {
            Card::call(args, result, running)
        },
        raw: OnceCell::new(),
    });
    let calls = &mut cx.default_global::<Calls>().0;
    // Only open rows are drawn, so this is never many.
    if calls.len() >= 32 {
        calls.clear();
    }
    calls.insert(id.to_owned(), call.clone());
    call
}

struct CopyFeedback {
    id: String,
    at: std::time::Instant,
}
impl Global for CopyFeedback {}

/// Copies what `source` gives; without a label it is the copy icon.
fn copy_control(
    id: String,
    label: Option<&'static str>,
    source: impl Fn() -> String + 'static,
    palette: Palette,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let copied = cx
        .try_global::<CopyFeedback>()
        .is_some_and(|state| state.id == id && state.at.elapsed().as_millis() < 1500);
    let base = quiet_control(id.clone(), palette);
    let base = match label {
        Some(label) => base.child(if copied { "Copied" } else { label }),
        None => base
            .w(px(HEADER))
            .px_0()
            .child(crate::icons::icon(
                if copied { "check" } else { "copy" },
                palette.muted,
                13.,
            ))
            .tooltip(crate::shell_widgets::tooltip("Copy", palette)),
    };
    base.on_click(cx.listener(move |_, _, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(source()));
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

fn quiet_control(id: String, palette: Palette) -> Stateful<Div> {
    row()
        .id(SharedString::from(id))
        .relative()
        .flex_none()
        .justify_center()
        .h(px(HEADER))
        .px(px(4.))
        .rounded(px(4.))
        .text_size(crate::theme::scaled(11.5))
        .text_color(palette.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.hover).text_color(palette.ink))
}

/// Prose in the transcript's shaped ink, so it dissolves at the same scroll edge.
fn ink(text: &str, color: Hsla) -> Div {
    div()
        .w_full()
        .min_w_0()
        .text_color(color)
        .child(crate::transcript_text::TranscriptText {
            value: text.to_owned(),
            selection: None,
            links: Vec::new(),
            code: false,
            highlighting: None,
            paint: None,
            observe: None,
            spans: Vec::new(),
            size: Some(13.),
            accent: None,
            fade_tail: 0,
            fade_alphas: Vec::new(),
        })
}

struct View<'a> {
    id: &'a str,
    call: Rc<Call>,
    palette: Palette,
    presentation: &'a Presentation,
    budget: usize,
}

impl View<'_> {
    fn region(&self, key: String) -> Option<Canvas<()>> {
        self.presentation
            .probe
            .as_ref()
            .map(|probe| probe.region(key, None))
    }

    /// Monospace text on a quiet panel, highlighted when its language is known.
    fn code(&self, text: &str, language: Option<&str>, color: Hsla, cx: &App) -> Div {
        let request = language
            .filter(|language| *language != "text")
            .and_then(|language| {
                let model = self.presentation.highlighting.clone()?;
                let key = HighlightRequest::bounded(text, language, self.palette.dark)?;
                Some((model, key))
            });
        let paint = request
            .as_ref()
            .and_then(|(model, key)| model.read(cx).paint(key));
        div()
            .relative()
            .w_full()
            .min_w_0()
            .px(px(12.))
            .py(px(8.))
            .text_color(color)
            .child(transcript_edge::surface(
                self.palette
                    .ink
                    .opacity(if self.palette.glass { 0.07 } else { 0.04 }),
                gpui::transparent_black(),
                6.,
            ))
            .child(crate::transcript_text::TranscriptText {
                value: text.to_owned(),
                selection: None,
                links: Vec::new(),
                code: true,
                highlighting: request,
                paint,
                observe: None,
                spans: Vec::new(),
                size: None,
                accent: None,
                fade_tail: 0,
                fade_alphas: Vec::new(),
            })
    }

    fn text(&self, field: &Field, text: &Text, shown: &str, cx: &mut Context<Workspace>) -> Div {
        let palette = self.palette;
        let color = if field.failed {
            palette.error
        } else {
            palette.ink.opacity(0.9)
        };
        let whole = shown.len() == text.source.len();
        match text.look {
            Look::Terminal => self.code(shown, None, color, cx),
            Look::Code(language) => self.code(shown, Some(language), color, cx),
            Look::Link if whole => {
                let url = text.source.clone();
                div().w_full().child(
                    div()
                        .id(SharedString::from(format!("{}/{}/open", self.id, field.id)))
                        .cursor_pointer()
                        .child(ink(shown, palette.brand_ink).hover(|s| s.underline()))
                        .on_click(move |_, _, cx| {
                            cx.open_url(&url);
                            cx.stop_propagation();
                        }),
                )
            }
            Look::Path if whole && let Some(tile) = self.presentation.tile => {
                // A file the tool wrote or read: a click opens it in the viewer, a right click
                // lists the rest (`file_actions_ui`).
                let path = text.source.clone();
                let menu_path = path.clone();
                div().w_full().child(
                    div()
                        .id(SharedString::from(format!("{}/{}/open", self.id, field.id)))
                        .relative()
                        .cursor_pointer()
                        .children(self.region(format!("tool-file/{}", field.id)))
                        .tooltip(crate::shell_widgets::tooltip("View", palette))
                        .child(ink(shown, palette.brand_ink).hover(|s| s.underline()))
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
                                let verb =
                                    crate::transcript_selection::FileVerb::Menu(event.position);
                                app.file_verb(tile, menu_path.clone(), verb, cx);
                                cx.stop_propagation();
                            }),
                        ),
                )
            }
            _ => ink(shown, color),
        }
    }

    /// The control that folds or unfolds a value, and its copy. `above` is how far the value's
    /// top is above the held control when it is clicked.
    fn controls(
        &self,
        field: &Field,
        toggle: Option<String>,
        above: Rc<Cell<Pixels>>,
        cx: &mut Context<Workspace>,
    ) -> Div {
        let key = format!("{}/{}", self.id, field.id);
        let palette = self.palette;
        let tile = self.presentation.tile;
        let block = toggle.is_some()
            || matches!(&field.body, Body::Text(text)
                if matches!(text.look, Look::Terminal | Look::Code(_)));
        let call = self.call.clone();
        let id = field.id.clone();
        let click = key.clone();
        let copy = copy_control(
            format!("{key}-copy"),
            None,
            move || call.card.copy(&id),
            palette,
            cx,
        )
        .children(self.region(format!("tool-copy/{}", field.id)));
        row()
            .flex_none()
            .gap(px(4.))
            .children(toggle.map(|label| {
                quiet_control(format!("{key}-toggle"), palette)
                    .text_color(palette.brand_ink)
                    .children(self.region(format!("tool-toggle/{}", field.id)))
                    .child(label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.toggle_row_in_place(tile, click.clone(), above.get(), cx);
                        cx.stop_propagation();
                    }))
            }))
            .child(if block {
                copy
            } else {
                copy.opacity(0.)
                    .group_hover("tool-field", |s| s.opacity(1.))
            })
    }

    fn field(&mut self, field: &Field, cx: &mut Context<Workspace>) -> AnyElement {
        let palette = self.palette;
        if self.budget == 0 {
            return div().into_any_element();
        }
        self.budget -= 1;
        let open = expanded(&format!("{}/{}", self.id, field.id), cx);
        let (content, part, all) = match &field.body {
            Body::Text(text) => {
                let preview = text.preview(open);
                let content = self.text(field, text, preview.text, cx);
                (content, preview.part, preview.all)
            }
            Body::Fields(fields) => {
                let (count, all) = card::listed(fields.len(), open);
                let named = !field.name.is_empty();
                let content = self.fields(&fields[..count], cx).when(named, |v| {
                    v.pl(px(12.)).border_l_1().border_color(palette.line)
                });
                (content, card::listed_part(fields.len(), count), all)
            }
            Body::Items(items) => {
                let (count, all) = card::listed(items.len(), open);
                let compact = items
                    .iter()
                    .all(|item| matches!(item.body, Body::Text(_)) && item.name.is_empty());
                let mut list = column()
                    .w_full()
                    .min_w_0()
                    .gap(px(if compact { 0. } else { 12. }));
                // Items with named values of their own need more than a gap to tell them apart.
                let ruled = items.iter().any(|item| {
                    matches!(&item.body, Body::Fields(parts)
                        if parts.iter().any(|part| !part.name.is_empty()))
                });
                for (at, item) in items[..count].iter().enumerate() {
                    if ruled && at > 0 {
                        list = list.child(div().relative().w_full().h(px(1.)).child(
                            transcript_edge::surface(gpui::transparent_black(), palette.line, 0.),
                        ));
                    }
                    list = list.child(self.field(item, cx));
                }
                (list, card::listed_part(items.len(), count), all)
            }
        };
        let foldable = all.is_some();
        let toggle = all.map(|all| if open { "Show less".into() } else { all });
        let held = open && foldable;
        let above = Rc::new(Cell::new(px(0.)));
        let mut controls = Some(self.controls(field, toggle, above.clone(), cx));
        let header = (!field.name.is_empty() || foldable).then(|| {
            row()
                .relative()
                .w_full()
                .min_w_0()
                .h(px(HEADER))
                .gap(px(8.))
                .text_size(crate::theme::scaled(11.5))
                .text_color(palette.muted)
                .children(self.region(format!("tool-name/{}", field.id)))
                .when(!field.name.is_empty(), |v| {
                    v.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(field.name.clone()),
                    )
                })
                .children(part.clone().map(|part| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(palette.muted.opacity(0.8))
                        .child(part)
                }))
                .child(div().flex_1())
                .when(!held, |v| v.children(controls.take()))
        });
        let observed = self.presentation.probe.clone().map(|probe| {
            let key = format!("tool-value/{}", field.id);
            let value = match &field.body {
                Body::Text(text) => text.preview(open).text.to_owned(),
                _ => String::new(),
            };
            let part = part.clone();
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    let said = serde_json::json!({"value": value, "part": part});
                    probe.record(key, bounds, None, Some(said));
                },
            )
            .absolute()
            .inset_0()
        });
        let note = field.note.clone();
        column()
            .group("tool-field")
            .relative()
            .w_full()
            .min_w_0()
            .gap(px(4.))
            .children(header.map(transcript_edge::Row))
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .child(content)
                    .children(observed),
            )
            .children(note.map(|note| {
                transcript_edge::Row(muted(note, palette).text_size(crate::theme::scaled(11.5)))
            }))
            // Text that is still cut says so where it ends, too.
            .children(part.filter(|_| held).map(|part| {
                transcript_edge::Row(muted(part, palette).text_size(crate::theme::scaled(11.5)))
            }))
            .children(
                controls
                    .filter(|_| held)
                    .map(|controls| hold(controls, above, palette)),
            )
            .into_any_element()
    }

    fn fields(&mut self, fields: &[Field], cx: &mut Context<Workspace>) -> Div {
        let mut list = column().w_full().min_w_0();
        for (index, field) in fields.iter().enumerate() {
            // A name sits closer to its value than to the value before it.
            let gap = match (index, field.name.is_empty()) {
                (0, _) => 0.,
                (_, true) => 4.,
                _ => 12.,
            };
            let child = self.field(field, cx);
            list = list.child(div().w_full().min_w_0().pt(px(gap)).child(child));
        }
        list
    }
}

/// The controls of an unfolded value: in its header, and held in view while the value is scrolled
/// past, so folding it never needs a trip back to its top.
fn hold(controls: Div, above: Rc<Cell<Pixels>>, palette: Palette) -> impl IntoElement {
    let painted = above.clone();
    canvas(
        move |bounds, window, cx| {
            let edge = window.content_mask().bounds.top() + px(HOLD);
            let top = edge.min(bounds.bottom() - px(HEADER)).max(bounds.top());
            above.set(top - bounds.top());
            let controls = controls.when(top > bounds.top(), |v| {
                v.occlude()
                    .rounded(px(6.))
                    .bg(Hsla {
                        a: 1.,
                        ..palette.elevated
                    })
                    .shadow_sm()
            });
            let mut bar = row()
                .w(bounds.size.width)
                .h(px(HEADER))
                .justify_end()
                .child(transcript_edge::Row(controls))
                .into_any_element();
            bar.prepaint_as_root(
                point(bounds.left(), top),
                size(
                    AvailableSpace::Definite(bounds.size.width),
                    AvailableSpace::Definite(px(HEADER)),
                ),
                window,
                cx,
            );
            bar
        },
        move |_, mut bar: AnyElement, window, cx| {
            // Only the transcript's own list is moved when a value folds.
            if !transcript_edge::in_transcript(cx) {
                painted.set(px(0.));
            }
            bar.paint(window, cx);
        },
    )
    .absolute()
    .inset_0()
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
    let call = call(id, args, result, running, false, cx);
    inspect(id, call, palette, presentation, cx)
}

/// Native Python contributions share the transcript's JSON bounds and copy.
pub(crate) fn json(
    id: &str,
    source: &str,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let call = call(id, "", source, false, true, cx);
    inspect(id, call, palette, presentation, cx)
}

fn inspect(
    id: &str,
    call: Rc<Call>,
    palette: Palette,
    presentation: &Presentation,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let raw_id = format!("{id}-raw");
    let raw = expanded(&raw_id, cx);
    let tile = presentation.tile;
    let name = id.rsplit('-').next().unwrap_or("tool");
    let mut view = View {
        id,
        call: call.clone(),
        palette,
        presentation,
        budget: BUDGET,
    };
    let body = if raw {
        let (_, text) = call.raw();
        let open = expanded(&format!("{id}/raw"), cx);
        let preview = text.preview(open);
        let color = palette.ink.opacity(0.9);
        let above = Rc::new(Cell::new(px(0.)));
        let toggle = preview.all.map(|all| {
            let click = format!("{id}/raw");
            let above = above.clone();
            row().child(
                quiet_control(format!("{id}/raw-toggle"), palette)
                    .text_color(palette.brand_ink)
                    .children(view.region("tool-toggle/raw".into()))
                    .child(if open { "Show less".into() } else { all })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.toggle_row_in_place(tile, click.clone(), above.get(), cx);
                        cx.stop_propagation();
                    })),
            )
        });
        let mut toggle = toggle;
        column()
            .relative()
            .w_full()
            .min_w_0()
            .gap(px(4.))
            .children(toggle.is_some().then(|| {
                transcript_edge::Row(
                    row()
                        .w_full()
                        .h(px(HEADER))
                        .child(
                            muted(preview.part.unwrap_or_default(), palette)
                                .text_size(crate::theme::scaled(11.5))
                                .flex_1(),
                        )
                        .when(!open, |v| v.children(toggle.take())),
                )
            }))
            .child(view.code(preview.text, Some("json"), color, cx))
            .children(toggle.map(|controls| hold(controls, above, palette)))
    } else {
        view.fields(&call.card.fields, cx)
    };
    let left_out = view.budget == 0 && !raw;
    let waiting = call.running && call.result.is_empty();
    let copied = call.clone();
    let quiet = |text: &'static str| {
        transcript_edge::Row(muted(text, palette).text_size(crate::theme::scaled(12.)))
    };
    column()
        .relative()
        .w_full()
        .min_w_0()
        .gap(px(12.))
        .children(view.region(format!("transcript-tool-body/{name}")))
        .child(body)
        .when(!raw && waiting, |v| v.child(quiet("Waiting for output…")))
        .when(!raw && call.card.silent, |v| v.child(quiet("No output")))
        .when(left_out, |v| v.child(quiet("Not everything is shown")))
        .child(transcript_edge::Row(
            row()
                .w_full()
                .ml(px(-4.))
                .gap(px(8.))
                .child(
                    quiet_control(raw_id.clone(), palette)
                        .children(view.region(format!("transcript-tool-raw/{name}")))
                        .child(if raw { "Formatted" } else { "Raw" })
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.toggle_row_in_place(tile, raw_id.clone(), px(0.), cx);
                            cx.stop_propagation();
                        })),
                )
                .child(
                    copy_control(
                        format!("{id}-copy"),
                        Some("Copy all"),
                        move || copied.raw().0.clone(),
                        palette,
                        cx,
                    )
                    .children(view.region(format!("transcript-tool-copy/{name}"))),
                ),
        ))
        .into_any_element()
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
    let has_text = message.has_reasoning();
    let unread = text.trim().is_empty();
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
                    .when(unread, |v| {
                        v.child(muted("Loading…", palette).text_size(crate::theme::scaled(12.)))
                    })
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
                                    &[],
                                    None,
                                )
                            }),
                    ),
            )
        })
        .into_any_element()
}
