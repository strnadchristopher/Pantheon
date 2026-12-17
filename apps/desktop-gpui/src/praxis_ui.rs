//! A turn's activity in the shell: the composer's top-border activity edge
//! and the transcript's one quiet line per tool call, whose click unfolds the
//! call's details right under it.
use crate::{
    probe,
    shell_widgets::tooltip,
    theme::Palette,
    ui::{column, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::praxis::{self, State};
use std::time::Instant;

fn step_arrival<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> AnyElement {
    if crate::shell_widgets::reduced_motion() {
        element.opacity(0.7).into_any_element()
    } else {
        element
            .with_animation(
                id,
                Animation::new(std::time::Duration::from_millis(240)),
                |el, t| el.opacity(0.45 + 0.55 * t),
            )
            .into_any_element()
    }
}

/// Color stops in one turn of the activity edge's rainbow. Enough that the
/// glow under each slice matches the line above it.
const EDGE_STOPS: usize = 24;
/// One full pass of the rainbow across the edge.
const EDGE_CYCLE: std::time::Duration = std::time::Duration::from_millis(2800);
/// The soft glow's reach above and below the 2px line.
const EDGE_GLOW: f32 = 8.;

/// The rainbow's stops: one full turn of the color wheel starting at the
/// theme's accent, at a lightness and saturation that sit well on the
/// theme's ground. The turn closes on itself, so the strip tiles seamlessly.
fn edge_hues(palette: Palette) -> [Hsla; EDGE_STOPS] {
    let (saturation, lightness) = if palette.dark {
        (0.82, 0.66)
    } else {
        (0.74, 0.54)
    };
    let base = palette.brand_ink.h;
    std::array::from_fn(|i| {
        hsla(
            (base + i as f32 / EDGE_STOPS as f32).fract(),
            saturation,
            lightness,
            1.,
        )
    })
}

#[derive(IntoElement)]
struct FlowingEdge {
    key: u64,
    strip: Div,
}

struct EdgeClock {
    start: Instant,
    last_render: Instant,
}

impl RenderOnce for FlowingEdge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = Instant::now();
        let clock =
            window.use_keyed_state(("turn-edge", self.key as usize), cx, |_, _| EdgeClock {
                start: now,
                last_render: now,
            });
        let start = clock.update(cx, |clock, _| {
            clock.last_render = now;
            clock.start
        });
        let cycle = EDGE_CYCLE.as_secs_f64();
        let phase = (now.duration_since(start).as_secs_f64() % cycle) / cycle;
        window.request_animation_frame();
        // The view notification should render the edge on the next frame. If
        // it doesn't, refresh the window directly without bypassing the cached
        // transcript on ordinary frames. The clock is owned by the element.
        let clock = clock.downgrade();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                if clock
                    .upgrade()
                    .is_some_and(|clock| clock.read(cx).last_render == now)
                {
                    window.refresh();
                }
            });
        });
        self.strip.left(relative(phase as f32 - 1.))
    }
}

/// The live turn's activity edge, drawn over the composer's top border: a
/// slim rainbow with a soft glow that flows left to right in a seamless loop
/// for as long as the turn runs. It says "working", never how far along, and
/// leaves the layout alone (it is absolutely positioned over the border).
/// With reduced motion it holds still.
pub(crate) fn activity_edge(
    key: u64,
    palette: Palette,
    probe: &Option<probe::Probe>,
) -> AnyElement {
    let hues = edge_hues(palette);
    let glow = if palette.dark { 0.5 } else { 0.32 };
    let still = crate::shell_widgets::reduced_motion();
    // Two copies of one turn: sliding by one copy's width lands on an
    // identical picture, so the loop has no seam.
    let slices = (0..EDGE_STOPS * 2).map(move |i| {
        let from = hues[i % EDGE_STOPS];
        let to = hues[(i + 1) % EDGE_STOPS];
        // Slices land on fractional pixels; painting each one a pixel past
        // its box on both sides keeps those edges from showing as dark seams.
        div()
            .relative()
            .h_full()
            .w(relative(1. / (EDGE_STOPS * 2) as f32))
            .flex_none()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-1.))
                    .right(px(-1.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(from, 0.),
                        linear_color_stop(to, 1.),
                    ))
                    .shadow(vec![BoxShadow {
                        color: from.opacity(glow),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(EDGE_GLOW),
                        spread_radius: px(0.),
                    }]),
            )
    });
    let strip = row()
        .absolute()
        .top(px(EDGE_GLOW))
        .h(px(2.))
        .w(relative(2.))
        .children(slices)
        .children(probe::region(probe, "turn-progress-flow", None));
    let strip = if still {
        strip.left(relative(0.)).into_any_element()
    } else {
        FlowingEdge { key, strip }.into_any_element()
    };
    div()
        .absolute()
        .top(px(-1.))
        .left_0()
        .right_0()
        .h(px(2.))
        .children(probe::region(probe, "turn-progress", None))
        .child(
            // The glow reaches past the line; the clip only trims the strip's
            // second copy at the sides.
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(-EDGE_GLOW))
                .h(px(2. + EDGE_GLOW * 2.))
                .overflow_hidden()
                .child(strip),
        )
        .into_any_element()
}

impl Workspace {
    /// A message's thinking row, open per the Expand thinking setting unless
    /// the reader flipped it.
    pub(crate) fn thinking_row(
        &self,
        key: u64,
        msg_ix: usize,
        message: &hermes_desktop_gpui::wire::Message,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let presentation = crate::activity_rows::Presentation {
            probe: self.probe.clone().filter(|_| key == self.active),
            highlighting: self.highlighting.clone(),
            tile: Some(key),
        };
        crate::activity_rows::tool_ui::thinking(
            message,
            &crate::activity_rows::thinking_id(key, msg_ix),
            self.ui_settings.expand_thinking,
            palette,
            &presentation,
            cx,
        )
    }

    /// Turns "Expand thinking" on or off: every thinking row follows at once.
    pub(crate) fn set_expand_thinking(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ui_settings.expand_thinking = on;
        crate::activity_rows::clear_thinking_flips(cx);
        for tile in &mut self.tabs {
            tile.reset_activity_list();
        }
        self.read_open_thinking(cx);
        self.save_ui_settings(cx);
        cx.notify();
    }

    /// One tool call in the transcript: a quiet, readable line in public
    /// words ("Read the Home directory"), never the raw command. A click
    /// unfolds the call's details (its arguments and output) under the line;
    /// a second click folds them.
    pub(crate) fn tool_line(
        &self,
        key: u64,
        step: &praxis::Step,
        messages: &[hermes_desktop_gpui::wire::Message],
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let message = step.message;
        let active = step.state == State::Active;
        let failed = step.state == State::Failed;
        let details_id = crate::activity_rows::tool_details_id(key, messages, message);
        let sent_id = details_id.clone();
        let open = crate::activity_rows::expanded(&details_id, cx);
        let glyph = div().size(px(5.)).rounded_full().bg(if failed {
            palette.error
        } else if active {
            palette.brand_ink
        } else {
            palette.muted.opacity(0.7)
        });
        let glyph = if active {
            step_arrival(("tool-line-dot", message), glyph)
        } else {
            glyph.into_any_element()
        };
        let seconds = step
            .seconds
            .filter(|s| *s >= 1. && !active)
            .map(|s| hermes_desktop_gpui::transcript::elapsed_label(s.round() as u64));
        let text = if active {
            format!("{}…", step.line())
        } else {
            step.line()
        };
        let observed = self.probe.clone().map(|probe| {
            let body = text.clone();
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(
                        format!("tool-line/{message}"),
                        bounds,
                        None,
                        Some(serde_json::json!({"summary": body, "open": open})),
                    )
                },
            )
            .absolute()
            .inset_0()
        });
        let presentation = crate::activity_rows::Presentation {
            probe: self.probe.clone(),
            highlighting: self.highlighting.clone(),
            tile: Some(key),
        };
        let details =
            crate::activity_rows::tool_details(key, messages, message, palette, &presentation, cx);
        let ink = if failed { palette.error } else { palette.muted };
        let hint = if open { "Hide details" } else { "Show details" };
        let hint = messages[message]
            .timestamp
            .and_then(hermes_desktop_gpui::clock::came_through)
            .map_or_else(|| hint.to_owned(), |at| format!("{at} · {hint}"));
        let line = row()
            .id(SharedString::from(format!("tool-line-{key}-{message}")))
            .group("tool-line")
            .relative()
            .w_full()
            .min_h(px(24.))
            .gap(px(8.))
            .px(px(2.))
            .rounded(px(6.))
            .cursor_pointer()
            .children(observed)
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(glyph),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::scaled(13.))
                    .line_height(crate::theme::scaled(20.))
                    .text_color(ink)
                    .when(!failed, |text| {
                        text.group_hover("tool-line", |s| s.text_color(palette.ink.opacity(0.82)))
                    })
                    .child(text),
            )
            .children(seconds.map(|label| {
                div()
                    .flex_none()
                    .font_family("JetBrains Mono")
                    .text_size(crate::theme::scaled(11.))
                    .text_color(palette.muted.opacity(0.8))
                    .child(label)
            }))
            .child(
                div()
                    .flex_none()
                    .when(!open, |chevron| {
                        chevron
                            .opacity(0.)
                            .group_hover("tool-line", |s| s.opacity(1.))
                    })
                    .child(crate::activity_rows::disclosure(open, palette)),
            )
            .tooltip(tooltip(hint, palette))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.toggle_row_in_place(Some(key), details_id.clone(), px(0.), cx);
            }));
        let sent: Vec<_> = hermes_desktop_gpui::agent_messages::sent(messages, message)
            .into_iter()
            .enumerate()
            .map(|(at, sent)| {
                let id = format!("{sent_id}-sent-{at}");
                self.sent_message_card(key, id, sent, palette, cx)
            })
            .collect();
        column()
            .w_full()
            .min_w_0()
            .child(line)
            .children(details)
            .children(sent)
            .into_any_element()
    }

    /// Whether the composer's top edge shows the live turn's activity:
    /// from send until the turn ends, cancels or its send fails.
    pub(crate) fn turn_active(&self, tile: &crate::workspace::Tile) -> bool {
        let failed_send = tile
            .optimistic
            .as_ref()
            .is_some_and(|send| send.needs_person());
        praxis::activity_lit(
            self.turn_shown(tile),
            tile.has_pending_submission(),
            failed_send,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{EDGE_STOPS, Palette, edge_hues};
    use crate::workspace::Theme;
    use gpui::WindowAppearance;

    #[test]
    fn edge_rainbow_starts_at_the_accent_and_closes_on_itself() {
        for (theme, appearance) in [
            (Theme::Light, WindowAppearance::Light),
            (Theme::Dark, WindowAppearance::Dark),
        ] {
            let palette = Palette::new(theme, appearance);
            let hues = edge_hues(palette);
            assert!((hues[0].h - palette.brand_ink.h).abs() < 1e-5);
            // Even steps around the wheel: the last stop leads back to the first.
            let step = 1. / EDGE_STOPS as f32;
            for (a, b) in hues.iter().zip(hues.iter().cycle().skip(1)) {
                let gap = (b.h - a.h).rem_euclid(1.);
                assert!((gap - step).abs() < 1e-4, "uneven hue step {gap}");
                assert_eq!((a.s, a.l), (b.s, b.l));
            }
        }
        // Dark grounds get a lighter rainbow than light ones.
        let dark = edge_hues(Palette::new(Theme::Dark, WindowAppearance::Dark))[0];
        let light = edge_hues(Palette::new(Theme::Light, WindowAppearance::Light))[0];
        assert!(dark.l > light.l);
    }
}
