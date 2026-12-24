//! Settings → Errors: everything the workspace reported, newest first, in a
//! list that fills the pane and scrolls inside itself. Nothing here ever
//! touches the stage.
use super::{button, column, muted, row};
use crate::scrollbar::Scrolls;
use crate::{probe, shell_widgets::tooltip, theme::Palette, workspace::Workspace};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::error_log::{ErrorEntry, ago};
use std::time::Instant;

/// The list never shrinks below about six one-line rows.
const LIST_MIN_HEIGHT: f32 = 240.;
/// The trailing metadata: a ×N slot and an age, fixed so rows line up.
const REPEAT_SLOT: f32 = 40.;
const AGE_SLOT: f32 = 30.;

impl Workspace {
    pub(super) fn error_rows(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if self.errors.is_empty() {
            return muted("No errors", p)
                .px(px(10.))
                .py(px(8.))
                .into_any_element();
        }
        let now = Instant::now();
        let count = self.errors.len();
        let scroll = &self.error_scroll;
        let overflow = scroll.max_offset().height;
        // "More below": the overlay's soft fade, only while rows are hidden under it.
        let more = overflow > px(0.) && scroll.offset().y > -overflow + px(1.);
        column()
            .w_full()
            .flex_1()
            .min_h_0()
            .gap(px(10.))
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .px(px(10.))
                    .child(
                        muted(
                            if count == 1 {
                                "1 error".to_string()
                            } else {
                                format!("{count} errors")
                            },
                            p,
                        )
                        .text_size(crate::theme::scaled(12.)),
                    )
                    .child(
                        button("clear-errors", "Clear", p)
                            .relative()
                            .mr(px(-9.))
                            .h(px(28.))
                            .rounded(px(6.))
                            .text_size(crate::theme::scaled(13.))
                            .children(probe::region(&self.probe, "clear-errors", None))
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.errors.clear();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(LIST_MIN_HEIGHT))
                    .mx(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(p.line)
                    .overflow_hidden()
                    .children(probe::region(&self.probe, "error-list", None))
                    .child(
                        column()
                            .id("error-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(self.errors.newest_first().enumerate().map(
                                |(index, entry)| {
                                    error_row(index, entry, now, p, cx).children(probe::region(
                                        &self.probe,
                                        format!("error-row-{index}"),
                                        None,
                                    ))
                                },
                            ))
                            .scrollbar_on(scroll, p),
                    )
                    .when(more, |list| {
                        list.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .h(px(28.))
                                .children(probe::region(&self.probe, "error-list-more", None))
                                .bg(linear_gradient(
                                    180.,
                                    linear_color_stop(p.elevated.opacity(0.), 0.),
                                    linear_color_stop(p.elevated, 1.),
                                )),
                        )
                    }),
            )
            .into_any_element()
    }
}

fn error_row(
    index: usize,
    entry: &ErrorEntry,
    now: Instant,
    p: Palette,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let group = SharedString::from(format!("error-row-{index}"));
    let text = entry.message.clone();
    div()
        .id(("error-row", index))
        .relative()
        .group(group.clone())
        .flex()
        .items_start()
        .gap(px(10.))
        .pl(px(14.))
        .pr(px(8.))
        .py(px(9.))
        .when(index > 0, |row| row.border_t_1().border_color(p.hairline))
        .hover(|style| style.bg(p.hover))
        .child(
            div()
                .flex_none()
                .mt(px(7.))
                .size(px(6.))
                .rounded_full()
                .bg(p.error),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(crate::theme::scaled(13.))
                .line_height(crate::theme::scaled(20.))
                .text_color(p.ink)
                .child(entry.message.clone()),
        )
        .child(
            row()
                .flex_none()
                .ml(px(6.))
                .h(px(20.))
                .gap(px(12.))
                .child(div().w(px(REPEAT_SLOT)).flex().justify_end().when(
                    entry.count > 1,
                    |slot| {
                        slot.child(
                            div()
                                .h(px(18.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .rounded_full()
                                .bg(p.error.opacity(0.14))
                                .text_color(p.error)
                                .text_size(crate::theme::scaled(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("×{}", entry.count)),
                        )
                    },
                ))
                .child(
                    div()
                        .w(px(AGE_SLOT))
                        .flex()
                        .justify_end()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(p.muted)
                        .child(ago(now.saturating_duration_since(entry.last_seen))),
                )
                .child(
                    button(("copy-error", index), "", p)
                        .size(px(24.))
                        .px(px(0.))
                        .rounded(px(5.))
                        .justify_center()
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .focus(|style| style.opacity(1.))
                        .child(crate::icons::icon("copy", p.muted, 13.))
                        .tooltip(tooltip("Copy", p))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        })),
                ),
        )
}
