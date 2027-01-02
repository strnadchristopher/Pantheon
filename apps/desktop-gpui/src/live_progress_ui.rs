//! An In Progress line's progress, drawn: the bar or the segments when there is something to
//! count, then the figures or how lately it was active (`live_progress`).

use super::Workspace;
use super::board_ui::status_tone;
use crate::{
    probe,
    theme::{Palette, scaled},
    ui::{column, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    live_progress::{Gauge, LiveProgress},
    oracle_attention::Row,
    project_board::Status,
};

const TRACK: f32 = 4.;

impl Workspace {
    /// What is known of a working row; `None` when its line says something else, such as whom it waits for.
    pub(crate) fn live_progress<'a>(&'a self, row: &'a Row) -> Option<&'a LiveProgress> {
        if row.state != "running" {
            return None;
        }
        let stated = row.progress.as_ref();
        let works = matches!(row.line_kind.as_str(), "action" | "thinking")
            || stated.is_some_and(|stated| !stated.action.is_empty() && stated.action == row.line);
        let pushed =
            (row.session_id.as_deref()).and_then(|sid| self.home.attention.progress.get(sid));
        pushed.map_or(stated, Option::as_ref).filter(|_| works)
    }

    /// Under the line that names the action: how far along it is, and what shows it is alive.
    pub(crate) fn progress_body(
        &self,
        id: &str,
        progress: &LiveProgress,
        now: f64,
        palette: Palette,
    ) -> Div {
        let tone = if progress.quiet {
            status_tone(Status::NeedsYou, palette)
        } else {
            palette.brand_ink
        };
        column()
            .min_w_0()
            .gap(px(4.))
            .children(progress.gauge().map(|gauge| {
                track(gauge, tone, palette).children(probe::region(
                    &self.probe,
                    format!("progress-gauge:{id}"),
                    None,
                ))
            }))
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .line_clamp(1)
                    .text_ellipsis()
                    .text_size(scaled(12.))
                    .line_height(scaled(17.))
                    .text_color(if progress.quiet { tone } else { palette.muted })
                    .children(probe::region(
                        &self.probe,
                        format!("progress-detail:{id}"),
                        None,
                    ))
                    .child(progress.detail(now, self.home_name())),
            )
    }
}

/// The time at the end of the action's line.
pub(crate) fn progress_time(progress: &LiveProgress, now: f64, palette: Palette) -> Option<Div> {
    progress.time(now).map(|time| {
        div()
            .flex_none()
            .text_size(scaled(12.))
            .text_color(palette.muted)
            .child(time)
    })
}

fn track(gauge: Gauge, tone: Hsla, palette: Palette) -> Div {
    let rest = palette.ink.opacity(0.12);
    let line = row().relative().w_full().h(px(TRACK)).gap(px(3.));
    match gauge {
        Gauge::Bar(part) => line.child(
            div()
                .size_full()
                .rounded_full()
                .overflow_hidden()
                .bg(rest)
                .child(div().h_full().w(relative(part)).rounded_full().bg(tone)),
        ),
        Gauge::Segments {
            done,
            running,
            total,
        } => line.children((0..total).map(|piece| {
            div()
                .h_full()
                .flex_1()
                .min_w_0()
                .rounded_full()
                .bg(if piece < done {
                    tone
                } else if piece < done + running {
                    tone.opacity(0.45)
                } else {
                    rest
                })
        })),
    }
}
