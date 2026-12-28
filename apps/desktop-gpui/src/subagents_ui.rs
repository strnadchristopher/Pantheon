//! A chat's running subagents: one bar on the top edge of its text box, and the
//! list that grows up from that bar over the messages.
use crate::{
    activity_ui::{ActivityPanel, TRACKER_ROW},
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{column, keyboard_focus, row},
    workspace::{Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::activity_state::subagent_count_label;

const BAR_HEIGHT: f32 = 36.;
/// How far the bar and its list sit in from the text box's sides.
const BAR_INSET: f32 = 8.;
/// With the inset and the 1 px border, this puts the dot in line with the draft's text.
const BAR_PAD: f32 = 11.;
const RADIUS: f32 = 10.;
pub(crate) const SUBAGENT_ROW: f32 = 48.;
const LIST_PAD: f32 = 4.;
/// A longer list stops halfway through a row, so it reads as one that scrolls.
const LIST_ROWS: f32 = 7.5;

fn list_height(subagents: usize) -> f32 {
    SUBAGENT_ROW * (subagents as f32).min(LIST_ROWS) + 2. * LIST_PAD
}

impl Workspace {
    /// The text box with what is attached to its top edge: the subagent bar, the live voice bar,
    /// then the backend update bar. `input` is whatever stands in the text box's place.
    pub(crate) fn composer_dock(
        &self,
        tile: &Tile,
        update: Option<AnyElement>,
        input: impl IntoElement,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let top = tile.composer_top.clone();
        column()
            .relative()
            .w_full()
            .child(
                canvas(move |bounds, _, _| top.set(bounds.top()), |_, _, _, _| ())
                    .absolute()
                    .inset_0(),
            )
            .children(self.subagent_bar(tile, palette, cx))
            .children(self.voice_panel(tile, palette, cx))
            .children(update)
            .child(input)
    }

    fn subagent_list_open(&self, key: u64) -> bool {
        self.activity_open
            .is_some_and(|panel| panel.tile == key && panel.is_subagents())
    }

    fn subagent_bar(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let count = self.subagent_count(tile);
        if count == 0 {
            return None;
        }
        let key = tile.key;
        let open = self.subagent_list_open(key);
        let label = subagent_count_label(count);
        let mark = self.probe.clone().map(|probe| {
            let label = label.clone();
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(
                        format!("subagent-bar/{key}"),
                        bounds,
                        None,
                        Some(serde_json::json!({"label": label, "open": open})),
                    )
                },
            )
            .absolute()
            .inset_0()
        });
        let place = tile.subagent_bar.clone();
        let ring = keyboard_focus();
        let bar = row()
            .id(("subagent-bar", key))
            .tab_index(0)
            .w_full()
            .h(px(BAR_HEIGHT))
            .px(px(BAR_PAD))
            .gap(px(8.))
            .cursor_pointer()
            // The text box's own top border closes the bottom.
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(palette.line)
            .bg(palette.elevated)
            // Open, the list above carries the rounded corners.
            .when(!open, |bar| bar.rounded_t(px(RADIUS)))
            .hover(move |bar| bar.bg(palette.elevated.blend(palette.hover)))
            .when(ring, |bar| {
                bar.focus(move |bar| bar.border_color(palette.ink.opacity(0.28)))
            })
            .child(
                div()
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(palette.online),
            )
            .child(crate::icons::icon("agent", palette.muted, 12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::scaled(12.5))
                    .text_color(palette.ink.opacity(0.86))
                    .child(label),
            )
            .child(crate::icons::icon(
                if open { "chevron-down" } else { "chevron-up" },
                palette.muted,
                12.,
            ))
            .on_click(cx.listener(move |app, _, window, cx| {
                if app.subagent_list_open(key) {
                    app.close_activity_panel(key, window, cx);
                    return;
                }
                app.subagents_focus.focus(window);
                app.activity_open = Some(ActivityPanel::subagents(key));
                app.refresh_status_stack(key, cx);
                cx.notify();
            }));
        Some(
            div().w_full().flex_none().px(px(BAR_INSET)).child(
                div()
                    .relative()
                    .child(
                        canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| ())
                            .absolute()
                            .inset_0(),
                    )
                    .children(mark)
                    .child(bar),
            ),
        )
    }

    /// The open list. It lies over the messages, so opening it moves nothing.
    pub(crate) fn subagent_popover(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = tile.key;
        let wanted = px(list_height(self.subagent_count(tile)));
        let place = tile.subagent_bar.clone();
        let still = crate::shell_widgets::reduced_motion();
        let list = column()
            .id(("subagent-list", key))
            .relative()
            .occlude()
            .size_full()
            .track_focus(&self.subagents_focus)
            .rounded_t(px(RADIUS))
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(palette.line)
            .bg(palette.elevated)
            .children(probe::region(&self.probe, "subagent-list", None))
            // The layer below takes the rest of the press, so pressing the bar only closes.
            .on_mouse_down_out(cx.listener(move |app, _, window, cx| {
                app.close_activity_panel(key, window, cx);
            }))
            .child(
                column()
                    .id(("subagent-scroll", key))
                    .flex_1()
                    .min_h_0()
                    .p(px(LIST_PAD))
                    .overflow_y_scroll()
                    .children(self.subagent_rows(tile, palette, cx))
                    .scrollbar(palette),
            );
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().occlude())
            .child(
                canvas(
                    move |pane, window, cx| {
                        // The bar is prepainted first, so this follows it in any pane
                        // and while the draft grows.
                        let bar = place.get();
                        let height = wanted.min(bar.top() - pane.top() - px(TRACKER_ROW));
                        if height <= px(0.) {
                            return None;
                        }
                        let content = if still {
                            list.into_any_element()
                        } else {
                            let travel = f32::from(height);
                            div()
                                .size_full()
                                .child(list)
                                .with_animation(
                                    ("subagent-list-enter", key),
                                    Animation::new(std::time::Duration::from_millis(180))
                                        .with_easing(ease_out_quint()),
                                    move |list, t| list.relative().top(px(travel * (1. - t))),
                                )
                                .into_any_element()
                        };
                        let mut frame = div()
                            .w(bar.size.width)
                            .h(height)
                            .overflow_hidden()
                            .child(content)
                            .into_any_element();
                        frame.prepaint_as_root(
                            point(bar.left(), bar.top() - height),
                            size(
                                AvailableSpace::Definite(bar.size.width),
                                AvailableSpace::Definite(height),
                            ),
                            window,
                            cx,
                        );
                        Some(frame)
                    },
                    |_, frame, window, cx| {
                        if let Some(mut frame) = frame {
                            frame.paint(window, cx);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    /// The last subagent finished: its list goes with the bar, and the keys go back to the draft.
    pub(crate) fn settle_subagent_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.activity_open.filter(|panel| panel.is_subagents()) else {
            return;
        };
        let tile = self.tile_ref(panel.tile);
        if tile.is_some_and(|tile| self.subagent_count(tile) > 0) {
            return;
        }
        if self.subagents_focus.contains_focused(window, cx)
            && let Some(tile) = tile
        {
            tile.draft.read(cx).focus.focus(window);
        }
        self.activity_open = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{LIST_PAD, SUBAGENT_ROW, list_height};

    #[test]
    fn the_list_fits_its_rows_then_stops_partway_through_one() {
        assert_eq!(list_height(1), SUBAGENT_ROW + 2. * LIST_PAD);
        assert_eq!(list_height(7), 7. * SUBAGENT_ROW + 2. * LIST_PAD);
        assert_eq!(list_height(18), list_height(8));
        assert!(list_height(8) < 8. * SUBAGENT_ROW);
    }
}
