//! Settings → Errors: everything the workspace reported, newest first, in a
//! short list that scrolls inside itself. Nothing here ever touches the stage.
use super::{button, column, muted, row};
use crate::{probe, shell_widgets::tooltip, theme::Palette, workspace::Workspace};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::error_log::{ErrorEntry, ago};
use std::time::Instant;

/// About six one-line rows; longer lists scroll inside the box.
const LIST_HEIGHT: f32 = 288.;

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
        column()
            .gap(px(10.))
            .child(
                row()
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
                        .text_size(px(12.)),
                    )
                    .child(
                        button("clear-errors", "Clear", p)
                            .relative()
                            .mr(px(-9.))
                            .h(px(28.))
                            .rounded(px(6.))
                            .text_size(px(13.))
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
                    .mx(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(p.line)
                    .overflow_hidden()
                    .children(probe::region(&self.probe, "error-list", None))
                    .child(
                        column()
                            .id("error-list")
                            .max_h(px(LIST_HEIGHT))
                            .overflow_y_scroll()
                            .children(
                                self.errors
                                    .newest_first()
                                    .enumerate()
                                    .map(|(index, entry)| error_row(index, entry, now, p, cx)),
                            ),
                    ),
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
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(p.ink)
                .child(entry.message.clone()),
        )
        .child(
            row()
                .flex_none()
                .h(px(20.))
                .gap(px(8.))
                .when(entry.count > 1, |meta| {
                    meta.child(
                        div()
                            .h(px(18.))
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(p.error.opacity(0.14))
                            .text_color(p.error)
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("×{}", entry.count)),
                    )
                })
                .child(
                    div()
                        .min_w(px(28.))
                        .flex()
                        .justify_end()
                        .text_size(px(12.))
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
