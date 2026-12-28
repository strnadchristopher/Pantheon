use crate::{
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{column, muted, row},
    workspace::{Tile, Workspace},
};
use gpui::{prelude::*, *};

/// Height of the subagents roster's floating controls, including their gap.
const SUBAGENT_CONTROLS: f32 = 39.;
/// How far a subagent card travels as it slides in from the session's edge.
const SUBAGENT_SLIDE_PX: f32 = 400.;
const SUBAGENT_SLIDE_MS: f32 = 240.;
const SUBAGENT_STAGGER_MS: f32 = 25.;

/// Height of the subagents list: the controls row, then 56 px cards with 7 px
/// gaps; no panel padding.
pub(crate) fn subagent_list_height(children: usize) -> f32 {
    (SUBAGENT_CONTROLS - 7. + 63. * children.max(1) as f32).min(384.)
}

impl Workspace {
    /// The subagents list that hangs below the activity pill: the controls row,
    /// one slide-in card per subagent, and the empty state.
    pub(crate) fn subagent_list(
        &self,
        tile: &Tile,
        palette: Palette,
        height: f32,
        has_children: bool,
        reduced_motion: bool,
        switch: Option<Stateful<Div>>,
        close: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = tile.key;
        // Subagents float over the transcript with no panel behind them,
        // stacked down from just below the activity pill. Each card slides
        // in from the session's right edge, a beat after the one above.
        let rows = self.subagent_rows(tile, palette, cx);
        // Only the cards in view stagger: the one nearest the pill leads.
        let visible =
            (((height - SUBAGENT_CONTROLS + 7.) / 63.).ceil() as usize).clamp(1, rows.len().max(1));
        let rows = rows
            .into_iter()
            .enumerate()
            .map(move |(index, (id, card))| {
                let card = div()
                    .relative()
                    .w_full()
                    .flex_none()
                    // Clicks stay on the card; the wheel still scrolls the roster.
                    .block_mouse_except_scroll()
                    .child(card);
                if reduced_motion {
                    return card.into_any_element();
                }
                let delay = SUBAGENT_STAGGER_MS * index.min(visible - 1) as f32;
                let total = delay + SUBAGENT_SLIDE_MS;
                card.with_animation(
                    SharedString::from(format!("subagent-enter-{key}-{id}")),
                    Animation::new(std::time::Duration::from_millis(total as u64)),
                    move |card, t| {
                        let local = ((t * total - delay) / SUBAGENT_SLIDE_MS).clamp(0., 1.);
                        let eased = ease_out_quint()(local);
                        card.left(px(SUBAGENT_SLIDE_PX * (1. - eased)))
                            .opacity(eased)
                    },
                )
                .into_any_element()
            });
        column()
            .id(("activity-panel", key))
            .relative()
            .w_full()
            .max_w(px(380.))
            .h_full()
            .flex_shrink_0()
            .children(probe::region(
                &self.probe,
                "composer-activity-popover",
                None,
            ))
            .child(
                row()
                    .flex_none()
                    .h(px(SUBAGENT_CONTROLS - 7.))
                    .justify_end()
                    .gap(px(4.))
                    .child(
                        row()
                            .occlude()
                            .gap(px(2.))
                            .p(px(2.))
                            .rounded_full()
                            .bg(palette.elevated)
                            .border_1()
                            .border_color(palette.line)
                            .children(switch.map(|switch| switch.rounded_full()))
                            .child(close.rounded_full()),
                    ),
            )
            .child(
                column()
                    .id(("activity-scroll", 0usize))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .mt(px(7.))
                    .overflow_y_scroll()
                    .gap(px(7.))
                    .children(probe::region(&self.probe, "activity-scroll", None))
                    .children(rows)
                    .when(!has_children, |body| {
                        body.child(
                            muted(
                                "No active subagents. Finished work is in the transcript.",
                                palette,
                            )
                            .relative()
                            .block_mouse_except_scroll()
                            .px(px(12.))
                            .py(px(8.))
                            .rounded_full()
                            .bg(palette.elevated)
                            .children(probe::region(
                                &self.probe,
                                "activity-subagents-empty",
                                None,
                            )),
                        )
                    })
                    .scrollbar(palette),
            )
            .into_any_element()
    }
}
