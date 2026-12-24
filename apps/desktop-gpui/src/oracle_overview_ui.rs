//! Oracle's overview, drawn (`home-overview-v1`): the Oracle conversation as the stage and the
//! project view's pane on its right, showing what needs the person across every project and
//! Oracle's own threads, what is working, and every project with its counts. A card opens its
//! thread in the pane in the overview's place; a project row opens the project view. Also the
//! two rows the conversations gain: Oracle's note about a project, and the label on a message
//! Oracle sent a Project Manager.
use super::approval_ui::wait_label;
use super::board_ui::{card_fill, icon_button, secondary, status_tone};
use super::manager::Pane;
use super::manager_ui::working_mark;
use super::{Tile, Workspace};
use crate::{
    icons, probe,
    scrollbar::Scrolls,
    shell_widgets::{tooltip, tooltip_with},
    theme::Palette,
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    approvals::WaitKind,
    oracle_overview::{self as model, Chip, NeedCard, NeedItem, NoteKind, Origin, ProjectNote},
    project_board::Status,
};

const PANE_PAD: f32 = 12.;
const SECTION_GAP: f32 = 22.;
/// The most room a project's name claims before its chips may take their labels: a longer
/// name truncates rather than costing the chips their words.
const PROJECT_NAME_MIN: f32 = 120.;

fn chip_status(chip: Chip) -> Status {
    match chip {
        Chip::NeedsYou => Status::NeedsYou,
        Chip::Running => Status::Running,
        Chip::PrOpen => Status::PrOpen,
        Chip::Todo => Status::Todo,
    }
}

/// A waiting thread's chip: what it waits on, when the gateway says.
fn needs_label(kind: Option<WaitKind>) -> SharedString {
    kind.and_then(WaitKind::label).unwrap_or("Needs you").into()
}

impl Workspace {
    // --- the split ---------------------------------------------------------------------------

    /// Oracle's conversation with its overview pane beside it (or over it, when narrow).
    pub(crate) fn oracle_body(
        &self,
        tile: &Tile,
        palette: Palette,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = self.split_layout(Pane::Oracle, width);
        let stage = (!layout.covered).then(|| {
            column()
                .id("oracle-stage")
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .children(probe::region(&self.probe, "oracle-stage", None))
                .child(self.chat_surface(tile, palette, None, false, cx))
        });
        let content = (layout.shown > 0.).then(|| self.oracle_pane(palette, layout.full, cx));
        self.split_view(Pane::Oracle, &layout, stage, content, palette, cx)
            // The divider is dragged over the whole view, as in the project view.
            .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    app.drag_divider(f32::from(event.position.x), cx);
                } else {
                    app.end_divider(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    app.end_divider(cx);
                }),
            )
    }

    fn oracle_pane(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> Div {
        let overview = &self.home.overview;
        let thread = (overview.thread.is_some() || overview.closing.is_some())
            && overview.thread_progress > 0.;
        // Surfaces are translucent over the window's backdrop: once a thread fully covers the
        // overview, the overview is not drawn under it. Its scroll handle keeps its place.
        let covered = overview.thread.is_some() && overview.thread_progress >= 1.;
        let beside = hermes_desktop_gpui::project_manager::side_by_side(overview.split.width.get());
        column()
            .relative()
            .size_full()
            .bg(palette.stage)
            .when(!beside, |pane| {
                pane.border_l_1().border_color(palette.hairline)
            })
            .children(probe::region(&self.probe, "oracle-pane", None))
            .when(!covered, |pane| {
                pane.child(if self.attention_supported() {
                    self.attention_body(palette, cx)
                } else {
                    self.overview_body(palette, width, cx)
                })
            })
            .when(thread, |pane| {
                pane.child(self.oracle_thread_layer(palette, width, cx))
            })
    }

    // --- the overview ------------------------------------------------------------------------

    fn overview_body(&self, palette: Palette, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let overview = &self.home.overview;
        let Some(read) = &overview.read else {
            return match &overview.error {
                Some(why) => self.overview_failed(why.clone(), palette, cx),
                None => self.overview_loading(palette),
            };
        };
        let needs = model::needs_you(read);
        let working = model::working(read);
        div()
            .id("oracle-overview")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                column()
                    .p(px(PANE_PAD))
                    .pb(px(PANE_PAD + 8.))
                    .gap(px(SECTION_GAP))
                    // A failed refresh keeps the last answer, and says so quietly.
                    .children(overview.error.clone().map(|why| {
                        row()
                            .id("oracle-refresh-failed")
                            .relative()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(8.))
                            .bg(palette.error.opacity(0.08))
                            .children(probe::region(&self.probe, "oracle-refresh-failed", None))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(palette.error)
                                    .child(format!("Not up to date · {why}")),
                            )
                            .child(
                                div()
                                    .id("oracle-refresh-retry")
                                    .relative()
                                    .children(probe::region(
                                        &self.probe,
                                        "oracle-refresh-retry",
                                        None,
                                    ))
                                    .flex_none()
                                    .cursor_pointer()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(palette.ink)
                                    .hover(|style| style.underline())
                                    .child("Try again")
                                    .on_click(cx.listener(|app, _, _, cx| app.retry_overview(cx))),
                            )
                    }))
                    .child(self.needs_section(&needs, palette, cx))
                    .when(!working.is_empty(), |body| {
                        body.child(self.working_section(&working, palette, cx))
                    })
                    .child(self.projects_section(read, palette, width, cx)),
            )
            .scrollbar_on(&overview.scroll, palette)
            .into_any_element()
    }

    /// Shaped like the overview on its way: a label and a card or two per section.
    fn overview_loading(&self, palette: Palette) -> AnyElement {
        let shape = palette.ink.opacity(if palette.dark { 0.06 } else { 0.05 });
        column()
            .flex_1()
            .min_h_0()
            .p(px(PANE_PAD))
            .gap(px(SECTION_GAP))
            .children(probe::region(&self.probe, "oracle-loading", None))
            .children([2usize, 1, 3].map(|cards| {
                column()
                    .gap(px(6.))
                    .child(
                        div()
                            .ml(px(4.))
                            .h(px(10.))
                            .w(px(84.))
                            .rounded(px(5.))
                            .bg(shape),
                    )
                    .children((0..cards).map(|_| {
                        div()
                            .h(px(52.))
                            .rounded(px(8.))
                            .bg(card_fill(palette).opacity(0.6))
                    }))
            }))
            .into_any_element()
    }

    fn overview_failed(&self, why: String, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .px(px(32.))
            .gap(px(8.))
            .child(
                div()
                    .relative()
                    .text_size(crate::theme::scaled(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .children(probe::region(&self.probe, "oracle-error", None))
                    .child("The overview couldn't load"),
            )
            .child(muted(why, palette).text_size(crate::theme::scaled(13.)))
            .child(
                secondary("oracle-retry", "Try again", palette)
                    .mt(px(4.))
                    .children(probe::region(&self.probe, "oracle-retry", None))
                    .on_click(cx.listener(|app, _, _, cx| app.retry_overview(cx))),
            )
            .into_any_element()
    }

    /// A section's label: its tone, its name and how many.
    fn section_label(
        &self,
        name: &'static str,
        label: &'static str,
        count: Option<usize>,
        tone: Hsla,
        palette: Palette,
    ) -> Div {
        row()
            .relative()
            .h(px(24.))
            .px(px(4.))
            .gap(px(8.))
            .children(probe::region(&self.probe, name, None))
            .child(div().flex_none().size(px(6.)).rounded_full().bg(tone))
            .child(
                div()
                    .text_size(crate::theme::scaled(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .child(label),
            )
            .children(count.filter(|count| *count > 0).map(|count| {
                div()
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.muted)
                    .child(count.to_string())
            }))
    }

    /// One calm line where a section has nothing to show.
    fn calm_line(&self, name: &'static str, text: &'static str, palette: Palette) -> Div {
        div()
            .relative()
            .px(px(4.))
            .py(px(4.))
            .text_size(crate::theme::scaled(13.))
            .line_height(crate::theme::scaled(19.))
            .text_color(palette.muted)
            .children(probe::region(&self.probe, name, None))
            .child(text)
    }

    fn needs_section(&self, items: &[NeedItem], palette: Palette, cx: &mut Context<Self>) -> Div {
        let cards = items
            .iter()
            .filter(|item| matches!(item, NeedItem::Card(_)))
            .count();
        let waiting: usize = items
            .iter()
            .map(|item| match item {
                NeedItem::Card(_) => 1,
                NeedItem::More { count, .. } => *count as usize,
            })
            .sum();
        column()
            .gap(px(6.))
            .child(self.section_label(
                "oracle-section:needs",
                "Needs you",
                Some(waiting),
                status_tone(Status::NeedsYou, palette),
                palette,
            ))
            .when(cards == 0, |section| {
                section.child(self.calm_line(
                    "oracle-needs-calm",
                    "Nothing needs you right now.",
                    palette,
                ))
            })
            .children(items.iter().map(|item| match item {
                NeedItem::Card(card) => self.need_card(card, palette, cx),
                NeedItem::More {
                    project,
                    name,
                    count,
                } => self.more_row(project, name, *count, palette, cx),
            }))
    }

    /// Where a card comes from, quietly: the project's dot and name, or Oracle's eye.
    fn origin_label(&self, origin: &Origin, palette: Palette) -> Div {
        let (mark, name) = match origin {
            Origin::Project { id, name } => (
                self.project_mark(id, palette).into_any_element(),
                name.clone(),
            ),
            Origin::Oracle => (
                crate::brand::eye(palette.muted, 12.).into_any_element(),
                self.home_name().to_owned(),
            ),
        };
        row().gap(px(6.)).min_w_0().child(mark).child(
            div()
                .min_w_0()
                .truncate()
                .text_size(crate::theme::scaled(11.5))
                .text_color(palette.muted)
                .child(name),
        )
    }

    fn project_mark(&self, id: &str, palette: Palette) -> Div {
        match self.pantheon.project(id) {
            Some(project) => {
                crate::ui::pantheon_ui::project_dot(&project.color, palette).size(px(6.))
            }
            None => div()
                .flex_none()
                .size(px(6.))
                .rounded_full()
                .bg(palette.muted),
        }
    }

    /// A card that waits on the person: where it comes from, its title, and what it needs.
    fn need_card(&self, card: &NeedCard, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let tone = status_tone(Status::NeedsYou, palette);
        let open_thread = self.home.overview.thread.as_ref();
        let selected = card
            .session
            .as_deref()
            .is_some_and(|sid| open_thread.is_some_and(|thread| thread.session == sid));
        let open = card.clone();
        let wait = card.waiting_on.and_then(|kind| wait_label(kind, palette));
        let labelled = wait.is_some();
        let context = match &card.origin {
            Origin::Project { name, .. } => name.clone(),
            Origin::Oracle => self.home_name().to_owned(),
        };
        div()
            .id(SharedString::from(format!("oracle-need:{}", card.key)))
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(3.))
            .pl(px(13.))
            .pr(px(11.))
            .pt(px(8.))
            .pb(px(9.))
            .rounded(px(8.))
            .bg(card_fill(palette))
            .border_1()
            .border_color(if selected {
                palette.brand_ink.opacity(0.7)
            } else {
                transparent_black()
            })
            .cursor_pointer()
            .when(!selected, |card| {
                card.hover(move |style| style.border_color(palette.ink.opacity(0.16)))
            })
            .children(probe::region(
                &self.probe,
                format!("oracle-need:{}", card.title),
                None,
            ))
            .child(
                div()
                    .absolute()
                    .left(px(3.))
                    .top(px(9.))
                    .bottom(px(9.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(tone.opacity(0.75)),
            )
            .child(self.origin_label(&card.origin, palette))
            .child(
                div()
                    .min_w_0()
                    .text_size(crate::theme::scaled(13.5))
                    .line_height(crate::theme::scaled(19.))
                    .line_clamp(2)
                    .text_color(palette.ink)
                    .child(card.title.clone()),
            )
            .children(wait)
            .child(
                row()
                    .items_start()
                    .gap(px(6.))
                    .when(!labelled, |line| {
                        line.child(
                            icons::icon(if card.stalled { "pending" } else { "bell" }, tone, 12.)
                                .flex_none()
                                .mt(px(2.5)),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::theme::scaled(12.))
                            .line_height(crate::theme::scaled(17.))
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_color(palette.ink.opacity(0.86))
                            .children(probe::region(
                                &self.probe,
                                format!("oracle-need-detail:{}", card.title),
                                None,
                            ))
                            .child(card.detail.clone()),
                    ),
            )
            .on_click(cx.listener(
                move |app, _, window, cx| match (&open.session, &open.origin) {
                    (Some(session), _) => app.open_oracle_thread(
                        session.clone(),
                        open.title.clone(),
                        context.clone(),
                        window,
                        cx,
                    ),
                    (None, Origin::Project { id, .. }) => {
                        app.open_oracle_project(id.clone(), window, cx)
                    }
                    (None, Origin::Oracle) => {}
                },
            ))
            .into_any_element()
    }

    /// A project waiting on more than the overview lists: its view has the rest.
    fn more_row(
        &self,
        project: &str,
        name: &str,
        count: u32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = project.to_owned();
        row()
            .id(SharedString::from(format!("oracle-more:{project}")))
            .relative()
            .h(px(28.))
            .px(px(8.))
            .gap(px(4.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(crate::theme::scaled(12.))
            .text_color(palette.muted)
            .hover(move |style| style.bg(palette.hover).text_color(palette.ink))
            .children(probe::region(
                &self.probe,
                format!("oracle-more:{project}"),
                None,
            ))
            .child(format!("{count} more in {name}"))
            .child(icons::icon("chevron-right", palette.muted, 12.))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_oracle_project(id.clone(), window, cx)
            }))
            .into_any_element()
    }

    fn working_section(
        &self,
        items: &[model::WorkItem],
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        column()
            .gap(px(6.))
            .child(self.section_label(
                "oracle-section:working",
                "Working",
                None,
                status_tone(Status::Running, palette),
                palette,
            ))
            .children(items.iter().map(|item| match item {
                model::WorkItem::Thread {
                    session,
                    title,
                    step,
                } => self.working_thread(session, title, step, palette, cx),
                model::WorkItem::Project { id, name, counts } => {
                    self.working_project(id, name, counts.running, palette, cx)
                }
            }))
    }

    /// One of Oracle's own threads at work: its title and latest step.
    fn working_thread(
        &self,
        session: &str,
        title: &str,
        step: &str,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tone = status_tone(Status::Running, palette);
        let (sid, name) = (session.to_owned(), title.to_owned());
        let oracle = self.home_name().to_owned();
        let selected = self
            .home
            .overview
            .thread
            .as_ref()
            .is_some_and(|thread| thread.session == session);
        div()
            .id(SharedString::from(format!("oracle-working:{session}")))
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(3.))
            .pl(px(13.))
            .pr(px(11.))
            .pt(px(8.))
            .pb(px(9.))
            .rounded(px(8.))
            .bg(card_fill(palette))
            .border_1()
            .border_color(if selected {
                palette.brand_ink.opacity(0.7)
            } else {
                transparent_black()
            })
            .cursor_pointer()
            .when(!selected, |card| {
                card.hover(move |style| style.border_color(palette.ink.opacity(0.16)))
            })
            .children(probe::region(
                &self.probe,
                format!("oracle-working:{title}"),
                None,
            ))
            .child(
                div()
                    .absolute()
                    .left(px(3.))
                    .top(px(9.))
                    .bottom(px(9.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(tone.opacity(0.75)),
            )
            .child(self.origin_label(&Origin::Oracle, palette))
            .child(
                div()
                    .min_w_0()
                    .text_size(crate::theme::scaled(13.5))
                    .line_height(crate::theme::scaled(19.))
                    .line_clamp(2)
                    .text_color(palette.ink)
                    .child(title.to_owned()),
            )
            .child(
                row()
                    .items_start()
                    .gap(px(6.))
                    .child(working_mark(session, palette))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::scaled(11.5))
                            .line_height(crate::theme::scaled(17.))
                            .text_color(palette.ink.opacity(0.66))
                            .children(probe::region(
                                &self.probe,
                                format!("oracle-working-step:{title}"),
                                None,
                            ))
                            .child(step.to_owned()),
                    ),
            )
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_oracle_thread(sid.clone(), name.clone(), oracle.clone(), window, cx)
            }))
            .into_any_element()
    }

    /// A project with threads running: one compact row that opens it.
    fn working_project(
        &self,
        id: &str,
        name: &str,
        running: u32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let project = id.to_owned();
        row()
            .id(SharedString::from(format!("oracle-working-project:{id}")))
            .group("oracle-working-project")
            .relative()
            .h(px(36.))
            .pl(px(12.))
            .pr(px(8.))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(card_fill(palette))
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(move |style| style.border_color(palette.ink.opacity(0.16)))
            .children(probe::region(
                &self.probe,
                format!("oracle-working-project:{name}"),
                None,
            ))
            .child(self.project_mark(id, palette))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(palette.ink)
                    .child(name.to_owned()),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .child(working_mark(&format!("project-{id}"), palette))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .child(format!("{running} running")),
                    ),
            )
            .child(icons::icon("chevron-right", palette.muted, 12.))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_oracle_project(project.clone(), window, cx)
            }))
            .into_any_element()
    }

    fn projects_section(
        &self,
        read: &model::Overview,
        palette: Palette,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        // What a row leaves its chips: the pane less its padding, the row's own padding, the
        // project's mark, the chevron and their gaps, and its name (up to a readable minimum).
        let row_room = width - 2. * PANE_PAD - 10. - 6. - 6. - 8. - 12.;
        let char_width = f32::from(crate::theme::scaled(11.5)) * 0.6;
        let name_char = f32::from(crate::theme::scaled(13.)) * 0.56;
        column()
            .gap(px(2.))
            .child(
                self.section_label(
                    "oracle-section:projects",
                    "Projects",
                    Some(read.projects.len()),
                    palette.muted,
                    palette,
                )
                .mb(px(4.)),
            )
            .when(read.projects.is_empty(), |section| {
                section.child(self.calm_line(
                    "oracle-projects-calm",
                    "No projects yet. Oracle keeps your work here until you start one.",
                    palette,
                ))
            })
            .children(read.projects.iter().map(|project| {
                let chips = project.counts.chips();
                let name =
                    (project.name.chars().count() as f32 * name_char + 4.).min(PROJECT_NAME_MIN);
                let labelled = model::chips_labelled(&chips, row_room - name, char_width);
                self.project_row(project, chips, labelled, palette, cx)
            }))
    }

    /// Every project: its name and small count chips, labelled when the row has room for every
    /// label (the tooltip names a bare count); the row opens the project view.
    fn project_row(
        &self,
        project: &model::Project,
        chips: Vec<(Chip, u32)>,
        labelled: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = project.id.clone();
        row()
            .id(SharedString::from(format!("oracle-project:{}", project.id)))
            .group("oracle-project")
            .relative()
            .h(px(36.))
            .pl(px(10.))
            .pr(px(6.))
            .gap(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(move |style| style.bg(palette.hover))
            .children(probe::region(
                &self.probe,
                format!("oracle-project:{}", project.name),
                None,
            ))
            .child(self.project_mark(&project.id, palette))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::scaled(13.))
                    .text_color(palette.ink)
                    .child(project.name.clone()),
            )
            .when(chips.is_empty(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.muted)
                        .child("Quiet"),
                )
            })
            .children(chips.into_iter().map(|(chip, count)| {
                let tone = status_tone(chip_status(chip), palette);
                row()
                    .id(SharedString::from(format!(
                        "oracle-chip:{}:{}",
                        project.id,
                        chip.id()
                    )))
                    .relative()
                    .flex_none()
                    .h(px(20.))
                    .px(px(7.))
                    .gap(px(4.))
                    .rounded_full()
                    .bg(tone.opacity(if palette.dark { 0.16 } else { 0.12 }))
                    .children(probe::region(
                        &self.probe,
                        format!("oracle-chip:{}:{}", project.name, chip.id()),
                        None,
                    ))
                    // A bare count keeps its dot; a labelled chip's words say what it counts.
                    .when(!labelled, |chip_row| {
                        chip_row.child(div().flex_none().size(px(5.)).rounded_full().bg(tone))
                    })
                    .child(
                        div()
                            .relative()
                            .whitespace_nowrap()
                            .when(labelled, |text| {
                                text.children(probe::region(
                                    &self.probe,
                                    format!("oracle-chip-label:{}:{}", project.name, chip.id()),
                                    None,
                                ))
                            })
                            .text_size(crate::theme::scaled(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tone)
                            .child(if labelled {
                                format!("{count} {}", chip.label())
                            } else {
                                count.to_string()
                            }),
                    )
                    .when(!labelled, |chip_row| {
                        chip_row.tooltip(tooltip(format!("{count} {}", chip.label()), palette))
                    })
            }))
            .child(
                div()
                    .flex_none()
                    .opacity(0.)
                    .group_hover("oracle-project", |style| style.opacity(1.))
                    .child(icons::icon("chevron-right", palette.muted, 12.)),
            )
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_oracle_project(id.clone(), window, cx)
            }))
            .into_any_element()
    }

    // --- a thread in the pane ----------------------------------------------------------------

    fn oracle_thread_layer(
        &self,
        palette: Palette,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let overview = &self.home.overview;
        let thread = overview.thread.clone().or_else(|| overview.closing.clone());
        let live = overview.thread.is_some();
        self.thread_layer("oracle-thread", overview.thread_progress, width, palette)
            .when_some(thread, |layer, thread| {
                let status = self.oracle_thread_status(&thread.session, palette);
                layer
                    .child(
                        div()
                            .flex_none()
                            .border_b_1()
                            .border_color(palette.hairline)
                            .child(
                                self.thread_bar(
                                    "oracle",
                                    icon_button("oracle-thread-back", "chevron-left", palette)
                                        .tooltip(tooltip_with(
                                            if self.attention_supported() {
                                                "Back to your sessions"
                                            } else {
                                                "Back to the overview"
                                            },
                                            Some("Esc"),
                                            palette,
                                        ))
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.close_oracle_thread(window, cx)
                                        })),
                                    &thread.title,
                                    Some(thread.context.clone()),
                                    status,
                                    palette,
                                ),
                            ),
                    )
                    .when(live, |layer| {
                        layer.child(match self.boards.shown.and_then(|key| self.tile_ref(key)) {
                            // The real chat: its transcript, composer, approvals and stop.
                            Some(tile) => self
                                .chat_surface(tile, palette, None, false, cx)
                                .into_any_element(),
                            None => column()
                                .flex_1()
                                .items_center()
                                .justify_center()
                                .child(muted("Opening the thread…", palette))
                                .into_any_element(),
                        })
                    })
            })
    }

    /// The open thread's status chip, as the overview last read it.
    fn oracle_thread_status(&self, session: &str, palette: Palette) -> (SharedString, Hsla) {
        if self.attention_supported() {
            return self.attention_status(session, palette);
        }
        let read = self.home.overview.read.as_ref();
        let loose =
            read.and_then(|read| read.threads.iter().find(|thread| thread.session == session));
        if let Some(thread) = loose {
            return match thread.phase {
                model::Phase::Started => ("Working".into(), status_tone(Status::Running, palette)),
                model::Phase::Blocked => (
                    needs_label(thread.waiting_on),
                    status_tone(Status::NeedsYou, palette),
                ),
                model::Phase::Stalled => ("Stalled".into(), status_tone(Status::NeedsYou, palette)),
                model::Phase::Unknown => ("Thread".into(), palette.muted),
            };
        }
        let need = read.and_then(|read| {
            read.projects
                .iter()
                .flat_map(|project| &project.needs)
                .find(|need| need.session.as_deref() == Some(session))
        });
        if let Some(need) = need {
            (
                needs_label(need.waiting_on),
                status_tone(Status::NeedsYou, palette),
            )
        } else {
            ("Thread".into(), palette.muted)
        }
    }

    // --- the conversations -------------------------------------------------------------------

    /// The live card for a thread Oracle handed off: its name, what it is doing now, and its
    /// status, all from the attention feed. The whole card opens the thread; a note about the
    /// project itself opens the project.
    pub(crate) fn project_note_card(
        &self,
        msg_ix: usize,
        note: ProjectNote,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = note.target().unwrap_or(&note.project).to_owned();
        let feed = self.home.attention.feed.as_ref();
        let live = feed.and_then(|feed| feed.session(&target));
        let wait = live
            .filter(|row| row.state == "needs_you")
            .and_then(|row| row.waiting_on)
            .and_then(|kind| Some((kind.label()?, kind.icon())));
        let (label, icon, tone) = match live.map(|row| row.state.as_str()) {
            Some("needs_you") if wait.is_some() => {
                let (label, icon) = wait.unwrap_or_default();
                (label, icon, status_tone(Status::NeedsYou, palette))
            }
            Some("needs_you") => ("Needs you", "bell", status_tone(Status::NeedsYou, palette)),
            Some("running") => (
                "In progress",
                "pending",
                status_tone(Status::Running, palette),
            ),
            Some("done") => ("Done", "circle-check", palette.online),
            // The feed drops a thread that was dismissed or went quiet; the note is older news.
            _ if note.kind == NoteKind::Finished => ("Done", "circle-check", palette.online),
            _ if feed.is_some() => ("Idle", "circle", palette.muted),
            _ if note.kind == NoteKind::NeedsYou => {
                ("Needs you", "bell", status_tone(Status::NeedsYou, palette))
            }
            _ => ("Handed off", "circle", palette.muted),
        };
        let title = live
            .map(|row| row.title.clone())
            .filter(|title| !title.is_empty())
            .or_else(|| {
                self.known_session_title(note.session.as_deref()?)
                    .map(str::to_owned)
            })
            .or_else(|| note.title.clone())
            .unwrap_or_else(|| note.name.clone());
        let line = live
            .map(|row| self.attention_line(row))
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| note.detail().to_owned());
        let line = super::session_links::plain(line, cx);
        let asks = label == "Needs you" || wait.is_some();
        let key = format!("{target}/{msg_ix}");
        let record = self.probe.clone().map(|probe| {
            let name = format!("oracle-card/{key}");
            let shown = serde_json::json!({"title": title, "line": line, "status": label});
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| probe.record(name.into(), bounds, None, Some(shown)),
            )
            .absolute()
            .inset_0()
        });
        let opens = (note.session.clone(), title.clone(), note.name.clone());
        let project = note.project.clone();
        column()
            .id(("oracle-card", msg_ix))
            .relative()
            .w_full()
            .min_w_0()
            .px(px(14.))
            .py(px(11.))
            .gap(px(4.))
            .rounded(px(10.))
            .border_1()
            .border_color(if asks {
                palette.brand_ink.opacity(0.4)
            } else {
                palette.line
            })
            .bg(palette.elevated)
            .cursor_pointer()
            .hover(move |style| style.border_color(palette.ink.opacity(0.24)))
            .children(record)
            // In a row, like every other one-line label here: truncated text placed straight in a
            // column is measured before it has a width, and paints as a lone ellipsis.
            .child(
                row().w_full().min_w_0().child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::scaled(15.))
                        .line_height(crate::theme::scaled(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.ink)
                        .child(title),
                ),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .line_clamp(3)
                    .text_ellipsis()
                    .text_size(crate::theme::scaled(14.))
                    .line_height(crate::theme::scaled(20.))
                    .text_color(palette.ink.opacity(0.8))
                    .child(line),
            )
            .child(
                row()
                    .pt(px(4.))
                    .gap(px(7.))
                    .min_w_0()
                    .text_size(crate::theme::scaled(12.))
                    .child(self.project_mark(&note.project, palette))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(palette.muted)
                            .child(note.name),
                    )
                    .child(
                        row()
                            .relative()
                            .flex_none()
                            .gap(px(5.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tone)
                            .children(probe::region(
                                &self.probe,
                                format!("oracle-card-status/{key}"),
                                None,
                            ))
                            .child(icons::icon(icon, tone, 13.))
                            .child(label),
                    ),
            )
            .on_click(cx.listener(move |app, _, window, cx| match opens.clone() {
                (Some(session), title, context) => {
                    app.open_oracle_thread(session, title, context, window, cx)
                }
                _ => app.open_oracle_project(project.clone(), window, cx),
            }))
            .into_any_element()
    }

    /// A message Oracle sent a Project Manager for the person: the bubble, labelled as Oracle's.
    pub(crate) fn oracle_handoff_row(
        &self,
        msg_ix: usize,
        text: &str,
        bubble: Div,
        running: bool,
        palette: Palette,
    ) -> AnyElement {
        // The bubble's row keeps its clearance above; the label sits in it, close to the bubble.
        let lift = if running || palette.classic {
            0.
        } else {
            hermes_desktop_gpui::landing::PROMPT_CLEARANCE - 3.
        };
        // The probe records what the bubble shows, so a journey can tell the preface is gone.
        let record = self.probe.clone().map(|probe| {
            let shown = text.to_owned();
            canvas(
                |_, _, _| (),
                move |bounds, _, _, _| {
                    probe.record(
                        format!("oracle-handoff/{msg_ix}").into(),
                        bounds,
                        None,
                        Some(serde_json::json!({"text": shown})),
                    )
                },
            )
            .absolute()
            .inset_0()
        });
        // The bubble's row stretches as every message row does; only the label is set right.
        column()
            .w_full()
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .relative()
                    .gap(px(5.))
                    .pr(px(2.))
                    .pt(px(4.))
                    .mb(px(-lift))
                    .children(record)
                    .child(crate::brand::eye(palette.muted, 13.))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .child(format!("From {}", self.home_name())),
                    ),
            )
            .child(bubble)
            .into_any_element()
    }
}
