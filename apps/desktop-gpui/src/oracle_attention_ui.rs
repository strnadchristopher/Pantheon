//! Oracle's attention panel, drawn (`home_attention`): beside Oracle's conversation, every
//! session that needs the person, is working or recently finished, grouped Needs You / In
//! Progress / Done and by project. A row that needs the person carries the buttons that answer
//! it on the spot; a working row its live step; a finished row its outcome and a dismiss. The
//! row opens its chat in the pane, over the list.
use super::Workspace;
use super::approval_ui::wait_label;
use super::board_ui::{card_fill, status_tone};
use super::live_progress_ui::progress_time;
use super::manager_ui::working_mark;
use super::work_ui::strand;
use crate::{
    icons, probe,
    scrollbar::Scrolls,
    shell_widgets::{tooltip, tooltip_with},
    theme::{Palette, scaled},
    ui::{button, column, keyboard_focus, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    oracle_attention::{
        self as model, Act, AskKind, Checks, GroupKey, Item, Primary, Shown, ShownGroup,
    },
    project_board::Status,
};

const PAD: f32 = 16.;
const ROW_RADIUS: f32 = 10.;
/// The space above a group after the first.
const GROUP_GAP: f32 = 24.;

pub(crate) fn group_tone(key: GroupKey, palette: Palette) -> Hsla {
    match key {
        GroupKey::NeedsYou => status_tone(Status::NeedsYou, palette),
        GroupKey::Running => status_tone(Status::Running, palette),
        GroupKey::Review => status_tone(Status::Done, palette),
        GroupKey::Done => palette.muted.opacity(0.55),
    }
}

/// A group's dot, name and count: Oracle's list and the sidebar's chats head a group the same.
fn group_name(key: GroupKey, count: usize, palette: Palette) -> Div {
    row()
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .mr(px(4.))
                .size(px(6.))
                .rounded_full()
                .bg(group_tone(key, palette)),
        )
        .child(
            div()
                .text_size(scaled(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.ink)
                .child(key.label()),
        )
        .when(count > 0, |name| {
            name.child(
                div()
                    .text_size(scaled(12.5))
                    .text_color(palette.muted)
                    .child(count.to_string()),
            )
        })
}

fn checks_tone(checks: Checks, palette: Palette) -> Hsla {
    match checks {
        Checks::Passing => status_tone(Status::Done, palette),
        Checks::Failing => palette.error,
        Checks::Pending => status_tone(Status::Triage, palette),
        Checks::None | Checks::Unknown => palette.muted,
    }
}

/// A compact action on a row: the filled one leads, the rest are outlined.
pub(crate) fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    filled: bool,
    palette: Palette,
) -> Stateful<Div> {
    let base = button(id, label, palette)
        .relative()
        .flex_none()
        .h(px(28.))
        .px(px(12.))
        .rounded(px(7.))
        .text_size(scaled(12.5))
        .font_weight(FontWeight::MEDIUM)
        .justify_center();
    if filled {
        // A calm neutral solid: the row's one leading action, without a loud accent on every row.
        let fill = palette.ink.opacity(0.92);
        base.bg(fill)
            .text_color(palette.elevated.opacity(1.))
            .hover(move |style| style.bg(palette.ink.opacity(0.8)))
            // The shared hairline ring disappears against a solid fill.
            .when(keyboard_focus(), |button| {
                button.focus(move |style| {
                    style.shadow(vec![BoxShadow {
                        color: palette.brand_ink,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(1.),
                        spread_radius: px(2.),
                    }])
                })
            })
    } else {
        base.border_color(palette.line).text_color(palette.ink)
    }
}

/// Plain id-safe text for probe names (a choice's id may carry anything).
fn slug(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

impl Workspace {
    /// The same heading over the sidebar's chats.
    /// `count` is how many chats the group holds, or for Done how many of them are unread.
    pub(crate) fn chat_group_name(&self, key: GroupKey, count: usize, palette: Palette) -> Div {
        if key != GroupKey::Done {
            return group_name(key, count, palette);
        }
        group_name(key, 0, palette).when(count > 0, |name| {
            name.child(
                div()
                    .relative()
                    .ml_auto()
                    .text_size(scaled(12.))
                    .text_color(palette.muted)
                    .children(probe::region(&self.probe, "group-new", None))
                    .child(format!("{count} new")),
            )
        })
    }

    /// The pane's content when the gateway has the feed.
    pub(crate) fn attention_body(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let attention = &self.home.attention;
        if attention.feed.is_none() {
            return match &attention.error {
                Some(why) => self.attention_failed(why.clone(), palette, cx),
                None => self.attention_loading(palette),
            };
        }
        let groups = attention.groups();
        let offline = self.boot != super::Boot::Ready;
        let everything_quiet = groups.iter().all(|group| group.count() == 0);
        let focus = attention.focus.clone();
        let list = if everything_quiet {
            self.attention_all_clear(palette)
        } else {
            self.attention_list(&groups, palette, cx)
        };
        column()
            .id("attention-panel")
            .relative()
            .flex_1()
            .min_h_0()
            .children(probe::region(&self.probe, "attention-panel", None))
            .when_some(focus, |panel, focus| panel.track_focus(&focus))
            .on_hover(cx.listener(|app, over: &bool, _, cx| app.attention_hover(*over, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, window, cx| {
                    if let Some(focus) = app.home.attention.focus.clone() {
                        focus.focus(window);
                    }
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                let held = keys.modifiers.control || keys.modifiers.platform;
                let selected = app.home.attention.selected.clone();
                match keys.key.as_str() {
                    "down" | "j" if !held => app.attention_step(true, cx),
                    "up" | "k" if !held => app.attention_step(false, cx),
                    "enter" if held => {
                        if let Some(key) = selected {
                            app.attention_primary(key, window, cx);
                        }
                    }
                    "enter" => {
                        if let Some(key) = selected {
                            app.attention_open(key, window, cx);
                        }
                    }
                    "backspace" | "delete" => {
                        if let Some(key) = selected {
                            app.attention_dismiss(vec![key], cx);
                        }
                    }
                    "escape" => app.attention_escape(window, cx),
                    _ => return,
                }
                app.attention_scroll_to_selected();
                cx.stop_propagation();
            }))
            .children(
                (attention.feed.as_ref())
                    .and_then(|feed| feed.headline.clone())
                    .filter(|_| !everything_quiet)
                    .map(|headline| {
                        div()
                            .relative()
                            .flex_none()
                            .px(px(PAD))
                            .pt(px(PAD))
                            .text_size(scaled(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.ink)
                            .children(probe::region(&self.probe, "attention-headline", None))
                            .child(headline)
                    }),
            )
            .when(offline || attention.error.is_some(), |panel| {
                panel.child(self.attention_notice(offline, palette, cx))
            })
            .child(list)
            .into_any_element()
    }

    /// The keyboard's row comes into view.
    pub(crate) fn attention_scroll_to_selected(&self) {
        let attention = &self.home.attention;
        let Some(key) = attention.selected.as_deref() else {
            return;
        };
        let groups = attention.groups();
        let items = model::items(&groups);
        if let Some(index) = model::item_index(&groups, &items, key) {
            attention.scroll.scroll_to_item(index);
        }
    }

    fn attention_list(
        &self,
        groups: &[ShownGroup],
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items = model::items(groups);
        let now = crate::status_stack_ui::epoch_seconds();
        let mut first = true;
        let children: Vec<AnyElement> = items
            .iter()
            .map(|item| match item {
                Item::Group(key) => {
                    let group = groups
                        .iter()
                        .find(|group| group.key == *key)
                        .expect("listed");
                    let top = !std::mem::take(&mut first);
                    self.attention_group_header(group, top, palette, cx)
                }
                Item::Calm => self.attention_calm(palette),
                Item::Project { group, project } => {
                    let group = &groups[*group];
                    self.attention_project_header(group, &group.projects[*project], palette, cx)
                }
                Item::Row {
                    group,
                    project,
                    row,
                } => {
                    let shown = &groups[*group].projects[*project].rows[*row];
                    self.attention_row(shown, now, palette, cx)
                }
            })
            .collect();
        div()
            .id("attention-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(PAD - 4.))
            .pt(px(PAD - 4.))
            .pb(px(PAD + 8.))
            .children(children)
            .scrollbar_on(&self.home.attention.scroll, palette)
            .into_any_element()
    }

    // --- states ------------------------------------------------------------------------------

    /// Shaped like the list on its way: a header and a few rows.
    fn attention_loading(&self, palette: Palette) -> AnyElement {
        let shape = palette.ink.opacity(if palette.dark { 0.06 } else { 0.05 });
        column()
            .flex_1()
            .min_h_0()
            .p(px(PAD))
            .gap(px(GROUP_GAP))
            .children(probe::region(&self.probe, "attention-loading", None))
            .children([2usize, 3].map(|rows| {
                column()
                    .gap(px(8.))
                    .child(
                        div()
                            .ml(px(4.))
                            .h(px(10.))
                            .w(px(96.))
                            .rounded(px(5.))
                            .bg(shape),
                    )
                    .children((0..rows).map(|_| {
                        div()
                            .h(px(56.))
                            .rounded(px(ROW_RADIUS))
                            .bg(card_fill(palette).opacity(0.6))
                    }))
            }))
            .into_any_element()
    }

    fn attention_failed(
        &self,
        why: String,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                    .text_size(scaled(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .children(probe::region(&self.probe, "attention-error", None))
                    .child("Your sessions couldn't load"),
            )
            .child(
                muted(model::read_failure(&why), palette)
                    .text_size(scaled(13.))
                    .text_center(),
            )
            .child(
                action("attention-retry", "Try again", false, palette)
                    .mt(px(8.))
                    .children(probe::region(&self.probe, "attention-retry", None))
                    .on_click(cx.listener(|app, _, _, cx| app.retry_attention(cx))),
            )
            .into_any_element()
    }

    /// Nothing needs the person and nothing is running: one calm, centred line.
    fn attention_all_clear(&self, palette: Palette) -> AnyElement {
        column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .px(px(32.))
            .gap(px(12.))
            .child(
                div()
                    .size(px(40.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(status_tone(Status::Done, palette).opacity(0.12))
                    .child(icons::icon(
                        "check",
                        status_tone(Status::Done, palette),
                        18.,
                    )),
            )
            .child(
                div()
                    .relative()
                    .text_size(scaled(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.ink)
                    .children(probe::region(&self.probe, "attention-empty", None))
                    .child("Nothing needs you"),
            )
            .child(
                muted("No sessions are running or waiting on you.", palette)
                    .text_size(scaled(13.))
                    .text_center(),
            )
            .into_any_element()
    }

    /// Offline, or the last refresh failed: the list stays, and says so quietly.
    fn attention_notice(&self, offline: bool, palette: Palette, cx: &mut Context<Self>) -> Div {
        let text: SharedString = if offline {
            "Offline. The list shows where things stood.".into()
        } else {
            "Couldn't refresh. The list shows where things stood.".into()
        };
        row()
            .relative()
            .flex_none()
            .mx(px(PAD - 4.))
            .mt(px(PAD - 4.))
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(palette.ink.opacity(0.05))
            .children(probe::region(
                &self.probe,
                if offline {
                    "attention-offline"
                } else {
                    "attention-stale"
                },
                None,
            ))
            .child(
                div()
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(if offline {
                        palette.muted
                    } else {
                        palette.error
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_clamp(1)
                    .text_ellipsis()
                    .text_size(scaled(12.5))
                    .text_color(palette.muted)
                    .child(text),
            )
            .when(!offline, |notice| {
                notice.child(
                    div()
                        .id("attention-refresh")
                        .relative()
                        .flex_none()
                        .cursor_pointer()
                        .text_size(scaled(12.5))
                        .text_color(palette.ink)
                        .hover(|style| style.underline())
                        .children(probe::region(&self.probe, "attention-refresh", None))
                        .child("Try again")
                        .on_click(cx.listener(|app, _, _, cx| app.retry_attention(cx))),
                )
            })
    }

    fn attention_calm(&self, palette: Palette) -> AnyElement {
        row()
            .relative()
            .gap(px(8.))
            .px(px(8.))
            .pt(px(2.))
            .pb(px(4.))
            .children(probe::region(&self.probe, "attention-calm", None))
            .child(icons::icon(
                "check",
                status_tone(Status::Done, palette),
                14.,
            ))
            .child(
                div()
                    .text_size(scaled(13.))
                    .text_color(palette.muted)
                    .child("Nothing needs you right now"),
            )
            .into_any_element()
    }

    // --- headers -----------------------------------------------------------------------------

    fn attention_group_header(
        &self,
        group: &ShownGroup,
        top: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = group.key;
        let collapsed = group.collapsed;
        let count = group.count();
        let done = key == GroupKey::Done;
        let dismissible = done
            && group
                .projects
                .iter()
                .flat_map(|project| project.rows.iter())
                .any(|shown| shown.row.dismissible && !shown.pending);
        row()
            .relative()
            .h(px(32.))
            .when(top, |header| header.mt(px(GROUP_GAP - 8.)))
            .gap(px(4.))
            .child(
                row()
                    .id(SharedString::from(format!("attention-fold:{}", key.id())))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(4.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(palette.hover))
                    .children(probe::region(
                        &self.probe,
                        format!("attention-group:{}", key.id()),
                        None,
                    ))
                    .child(icons::icon(
                        if collapsed {
                            "chevron-right"
                        } else {
                            "chevron-down"
                        },
                        palette.muted,
                        14.,
                    ))
                    .child(group_name(key, count, palette))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.attention_fold(key.id().to_owned(), !collapsed, cx)
                    })),
            )
            .when(key == GroupKey::Review && !collapsed, |header| {
                header.child(
                    button("attention-review-all", "Mark all reviewed", palette)
                        .relative()
                        .flex_none()
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .text_size(scaled(12.5))
                        .text_color(palette.muted)
                        .children(probe::region(&self.probe, "attention-review-all", None))
                        .on_click(cx.listener(|app, _, _, cx| app.attention_review_all(cx))),
                )
            })
            .when(dismissible && !collapsed, |header| {
                header.child(
                    button("attention-dismiss-all", "Dismiss all", palette)
                        .relative()
                        .flex_none()
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .text_size(scaled(12.5))
                        .text_color(palette.muted)
                        .children(probe::region(&self.probe, "attention-dismiss-all", None))
                        .on_click(cx.listener(|app, _, _, cx| app.attention_dismiss_all(cx))),
                )
            })
            .into_any_element()
    }

    fn attention_project_header(
        &self,
        group: &ShownGroup,
        project: &model::ShownProject,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = project.key.clone();
        let collapsed = project.collapsed;
        let fold_key = key.clone();
        let mark = match project
            .project_id
            .as_deref()
            .and_then(|id| self.pantheon.project(id))
        {
            Some(known) => crate::ui::pantheon_ui::project_dot(&known.color, palette).size(px(7.)),
            None => div()
                .flex_none()
                .size(px(7.))
                .rounded_full()
                .border_1()
                .border_color(palette.muted.opacity(0.6)),
        };
        row()
            .id(SharedString::from(format!("attention-project:{key}")))
            .relative()
            .h(px(28.))
            .mt(px(4.))
            .pl(px(10.))
            .pr(px(4.))
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |style| style.bg(palette.hover))
            .children(probe::region(
                &self.probe,
                format!("attention-project:{key}"),
                None,
            ))
            .child(mark)
            .child(
                div()
                    .min_w_0()
                    .line_clamp(1)
                    .text_ellipsis()
                    .text_size(scaled(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.muted)
                    .child(project.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(scaled(12.))
                    .text_color(palette.muted.opacity(0.8))
                    .child(project.rows.len().to_string()),
            )
            .child(div().flex_1())
            .child(icons::icon(
                if collapsed {
                    "chevron-right"
                } else {
                    "chevron-down"
                },
                palette.muted.opacity(0.7),
                12.,
            ))
            .tooltip(tooltip(
                if collapsed {
                    format!("Show {} in {}", group.key.label(), project.name)
                } else {
                    format!("Hide {} in {}", group.key.label(), project.name)
                },
                palette,
            ))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.attention_fold(fold_key.clone(), !collapsed, cx)
            }))
            .into_any_element()
    }

    // --- rows --------------------------------------------------------------------------------

    fn attention_row(
        &self,
        shown: &Shown,
        now: f64,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row_data = &shown.row;
        let key = row_data.key.clone();
        let selected = self.home.attention.selected.as_deref() == Some(key.as_str());
        let ask = row_data.work.clone();
        let asks = shown.group == GroupKey::NeedsYou && !shown.pending;
        let review = shown.group == GroupKey::Review && !shown.pending;
        let needs = asks || review;
        let running = shown.group == GroupKey::Running;
        let done = shown.group == GroupKey::Done;
        let elapsed = model::elapsed(row_data.since, now);
        let line = crate::workspace::session_links::plain(self.attention_line(row_data), cx);
        let progress = (self.live_progress(row_data)).filter(|_| running && !shown.pending);
        // The command as typed stays a hover away; its output is in the chat the row opens.
        let command = progress
            .map(|progress| progress.command.clone())
            .filter(|said| !said.is_empty());
        let indent = if (running && ask.is_none()) || done || shown.pending {
            14.
        } else {
            0.
        };
        let confirm = self.home.attention.confirm_merge.as_deref() == Some(key.as_str());
        let open_key = key.clone();
        // Several threads: the row opens to them, and each opens its own chat.
        let many = (ask.as_ref().filter(|item| item.many())).map(|item| item.id.clone());
        let fill = if needs {
            card_fill(palette)
        } else {
            gpui::transparent_black()
        };
        column()
            .id(SharedString::from(format!("attention-row:{key}")))
            .relative()
            .mt(px(if needs { 8. } else { 2. }))
            .px(px(12.))
            .py(px(if needs { 12. } else { 8. }))
            .gap(px(4.))
            .rounded(px(ROW_RADIUS))
            .bg(fill)
            .cursor_pointer()
            .when(selected, |row| {
                row.bg(if needs { fill } else { palette.selected })
                    .border_1()
                    .border_color(palette.ink.opacity(0.22))
            })
            .when(!selected, |row| {
                row.border_1().border_color(gpui::transparent_black())
            })
            .hover(move |style| {
                style.bg(if needs {
                    fill.opacity(1.)
                } else {
                    palette.hover
                })
            })
            .children(probe::region(
                &self.probe,
                format!("attention-row:{key}"),
                None,
            ))
            // The title line: what it is, and how long it has been like this.
            .child(
                row()
                    .gap(px(8.))
                    .min_w_0()
                    .when(running && !shown.pending && ask.is_none(), |line| {
                        line.child(working_mark(&key, palette))
                    })
                    .when(shown.pending, |line| {
                        line.child(
                            div()
                                .flex_none()
                                .size(px(6.))
                                .rounded_full()
                                .bg(palette.muted),
                        )
                    })
                    .when(done && !shown.pending, |line| {
                        line.child(icons::icon(
                            "check",
                            status_tone(Status::Done, palette),
                            12.,
                        ))
                    })
                    .child(crate::agent_avatar_ui::beside(
                        row_data.agent_name.as_deref(),
                        16.,
                        div()
                            .flex_1()
                            .min_w_0()
                            .line_clamp(1)
                            .text_ellipsis()
                            .text_size(scaled(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.ink)
                            .child(hermes_desktop_gpui::wire::thread_label(
                                row_data.agent_name.as_deref(),
                                &row_data.title,
                            )),
                    ))
                    .when_some(ask.as_ref(), |line, item| {
                        line.child(strand(item, "panel", palette))
                    })
                    .when(!elapsed.is_empty(), |line| {
                        line.child(
                            div()
                                .flex_none()
                                .text_size(scaled(12.))
                                .text_color(palette.muted)
                                .child(elapsed),
                        )
                    })
                    .when(done && row_data.dismissible && !shown.pending, |line| {
                        let dismiss = key.clone();
                        line.child(
                            div()
                                .id(SharedString::from(format!("attention-dismiss:{key}")))
                                .relative()
                                .flex_none()
                                .size(px(24.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |style| style.bg(palette.hover))
                                .child(icons::icon("close", palette.muted.opacity(0.75), 12.))
                                .children(probe::region(
                                    &self.probe,
                                    format!("attention-dismiss:{key}"),
                                    None,
                                ))
                                .tooltip(tooltip_with("Dismiss", Some("⌫"), palette))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    app.attention_dismiss(vec![dismiss.clone()], cx)
                                })),
                        )
                    }),
            )
            // What kind of wait this is, so an approval never reads like a question.
            .children(
                row_data
                    .waiting_on
                    .filter(|_| asks)
                    .and_then(|kind| wait_label(kind, palette))
                    .map(|label| {
                        label.relative().children(probe::region(
                            &self.probe,
                            format!("attention-waiting:{key}"),
                            None,
                        ))
                    }),
            )
            .children(
                (ask.as_ref().filter(|_| review))
                    .and_then(|item| self.result_kind(item, palette))
                    .map(|chip| row().child(chip)),
            )
            // The second line: the ask, the live step, or the outcome.
            .child(
                row()
                    .min_w_0()
                    .gap(px(8.))
                    .pl(px(indent))
                    .child(
                        div()
                            .id(SharedString::from(format!("attention-line:{key}")))
                            .flex_1()
                            .min_w_0()
                            .when_some(command, |line, command| {
                                line.tooltip(tooltip(command, palette))
                            })
                            // An ask is shown whole, however many lines it takes: the last one is often the question.
                            .when(!needs, |text| text.line_clamp(1).text_ellipsis())
                            .text_size(scaled(13.))
                            .line_height(scaled(19.))
                            .text_color(if needs && !confirm {
                                palette.ink.opacity(0.82)
                            } else {
                                palette.muted
                            })
                            .when(row_data.line_kind == "stalled", |text| {
                                text.text_color(status_tone(Status::NeedsYou, palette))
                            })
                            .child(if confirm {
                                self.attention_merge_question(row_data)
                            } else if line.is_empty() {
                                "Waiting for you".to_owned()
                            } else {
                                line
                            }),
                    )
                    .children(progress.and_then(|progress| progress_time(progress, now, palette))),
            )
            .children(progress.map(|progress| {
                self.progress_body(&key, progress, now, palette)
                    .pl(px(indent))
            }))
            .children(row_data.unseen_command().filter(|_| needs).map(|command| {
                row().min_w_0().child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .line_clamp(3)
                        .text_ellipsis()
                        .font_family("JetBrains Mono")
                        .text_size(scaled(12.))
                        .line_height(scaled(18.))
                        .text_color(palette.ink.opacity(0.7))
                        .children(probe::region(
                            &self.probe,
                            format!("attention-command:{key}"),
                            None,
                        ))
                        .child(command.to_owned()),
                )
            }))
            .children(shown.refused.clone().map(|why| {
                div()
                    .relative()
                    .text_size(scaled(12.5))
                    .line_height(scaled(18.))
                    .text_color(palette.error)
                    .children(probe::region(
                        &self.probe,
                        format!("attention-refused:{key}"),
                        None,
                    ))
                    .child(why)
            }))
            .children((ask.as_ref()).and_then(|item| self.ask_details(item, palette, cx)))
            .when(needs, |row| {
                row.child(self.attention_actions(shown, confirm, palette, cx))
            })
            .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                if event.is_keyboard() {
                    return;
                }
                match &many {
                    Some(id) => app.toggle_ask(id, cx),
                    None => app.attention_open(open_key.clone(), window, cx),
                }
            }))
            .into_any_element()
    }

    fn attention_merge_question(&self, row: &model::Row) -> String {
        let pr = row.ask.as_ref().and_then(|ask| ask.pr.as_ref());
        match pr {
            Some(pr) if !pr.base.is_empty() => format!(
                "Merge PR #{} into {}?",
                pr.number.unwrap_or_default(),
                pr.base
            ),
            Some(pr) => format!("Merge PR #{}?", pr.number.unwrap_or_default()),
            None => "Merge the pull request?".into(),
        }
    }

    /// The buttons that answer a row on the spot.
    fn attention_actions(
        &self,
        shown: &Shown,
        confirm: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let row_data = &shown.row;
        let key = row_data.key.clone();
        let primary = model::primary(row_data);
        let ask = row_data.ask.clone().unwrap_or_default();
        let mut buttons: Vec<AnyElement> = Vec::new();
        let named = |what: &str| SharedString::from(format!("attention-{what}:{key}"));
        if confirm {
            let merge = key.clone();
            buttons.push(
                action(named("merge-confirm"), "Merge", true, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("attention-merge-confirm:{key}"),
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.attention_merge(merge.clone(), cx)
                    }))
                    .into_any_element(),
            );
            buttons.push(
                action(named("merge-cancel"), "Cancel", false, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("attention-merge-cancel:{key}"),
                        None,
                    ))
                    .on_click(cx.listener(|app, _, _, cx| {
                        cx.stop_propagation();
                        app.attention_cancel_merge(cx)
                    }))
                    .into_any_element(),
            );
            return row().pt(px(6.)).gap(px(8.)).flex_wrap().children(buttons);
        }
        match ask.kind {
            AskKind::Approval | AskKind::Clarify if !(ask.multi_select || ask.free_text) => {
                for choice in &model::arranged(&ask) {
                    let filled = primary == Primary::Choice(choice.clone());
                    let id = format!("attention-choice:{key}:{}", slug(&choice.id));
                    let (target, picked) = (key.clone(), choice.clone());
                    buttons.push(
                        action(
                            SharedString::from(id.clone()),
                            choice.label.clone(),
                            filled,
                            palette,
                        )
                        .when(model::reaches_further(&ask, choice), |button| {
                            button
                                .px(px(6.))
                                .border_color(gpui::transparent_black())
                                .text_color(palette.muted)
                                .hover(move |style| style.bg(palette.hover).text_color(palette.ink))
                        })
                        .children(probe::region(&self.probe, id, None))
                        .when(filled, |button| {
                            button.tooltip(tooltip_with(
                                choice.label.clone(),
                                Some("Ctrl+Enter"),
                                palette,
                            ))
                        })
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.stop_propagation();
                            app.attention_answer(target.clone(), picked.clone(), cx)
                        }))
                        .into_any_element(),
                    );
                }
            }
            AskKind::Merge => {
                if let Some(pr) = &ask.pr {
                    buttons.push(
                        self.attention_checks(&key, pr.checks, palette)
                            .into_any_element(),
                    );
                    if pr.merge_ready() && row_data.card.is_some() {
                        let merge = key.clone();
                        buttons.push(
                            action(named("merge"), "Merge", true, palette)
                                .children(probe::region(
                                    &self.probe,
                                    format!("attention-merge:{key}"),
                                    None,
                                ))
                                .tooltip(tooltip_with("Merge", Some("Ctrl+Enter"), palette))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    app.attention_merge(merge.clone(), cx)
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
            AskKind::Review if row_data.card.is_some() => {
                let done = key.clone();
                buttons.push(
                    action(
                        named("done"),
                        "Mark done",
                        primary == Primary::MarkDone,
                        palette,
                    )
                    .children(probe::region(
                        &self.probe,
                        format!("attention-done:{key}"),
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.attention_mark_done(done.clone(), cx)
                    }))
                    .into_any_element(),
                );
            }
            _ => {}
        }
        if let Some(item) = (row_data.work.as_ref()).filter(|item| item.key() == GroupKey::Review) {
            buttons.extend(self.delivered_buttons(item, palette, cx));
            if primary == Primary::Reviewed {
                let target = key.clone();
                let seen = action(named("reviewed"), "Looks good", true, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("attention-reviewed:{key}"),
                        None,
                    ))
                    .tooltip(tooltip_with("Move to Done", Some("Ctrl+Enter"), palette))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        app.attention_reviewed(vec![target.clone()], cx)
                    }));
                buttons.insert(0, seen.into_any_element());
            }
        } else if let Some(review) = &row_data.review {
            let target = key.clone();
            let label = if review.is_pr() {
                "Review PR"
            } else {
                "Review"
            };
            buttons.push(
                action(named("review"), label, primary == Primary::Review, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("attention-review:{key}"),
                        None,
                    ))
                    .when(!review.label.is_empty(), |button| {
                        button.tooltip(tooltip(format!("Open {}", review.label), palette))
                    })
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.attention_review(target.clone(), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        let missed = row_data.missed().is_some();
        if missed {
            for (what, label, act) in [
                ("ask-again", "Ask again", Act::AskAgain),
                ("let-go", "Dismiss", Act::LetGo),
            ] {
                let (target, filled) = (key.clone(), act == Act::AskAgain);
                buttons.push(
                    action(named(what), label, filled, palette)
                        .when(!filled, |button| button.text_color(palette.muted))
                        .children(probe::region(
                            &self.probe,
                            format!("attention-{what}:{key}"),
                            None,
                        ))
                        .when(filled, |button| {
                            button.tooltip(tooltip_with(label, Some("Ctrl+Enter"), palette))
                        })
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.stop_propagation();
                            app.attention_missed(target.clone(), act.clone(), cx)
                        }))
                        .into_any_element(),
                );
            }
        }
        let answers_in_chat = (matches!(ask.kind, AskKind::Answer) && !missed)
            || (matches!(ask.kind, AskKind::Approval | AskKind::Clarify)
                && (ask.multi_select || ask.free_text || ask.choices.is_empty()));
        if answers_in_chat {
            let target = key.clone();
            buttons.push(
                action(named("answer"), "Answer", true, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("attention-answer:{key}"),
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.attention_open(target.clone(), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        // Several threads: the row opens to them, so the one that waits gets its own way in.
        if buttons.is_empty() {
            let target = key.clone();
            buttons.push(
                action(named("open"), "Open chat", true, palette)
                    .children(probe::region(
                        &self.probe,
                        format!("attention-open:{key}"),
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.attention_open(target.clone(), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        row().pt(px(6.)).gap(px(8.)).flex_wrap().children(buttons)
    }

    /// A pull request's checks beside Merge, so a red one is never merged by accident.
    fn attention_checks(&self, key: &str, checks: Checks, palette: Palette) -> Div {
        let tone = checks_tone(checks, palette);
        row()
            .relative()
            .flex_none()
            .h(px(28.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(7.))
            .bg(tone.opacity(0.1))
            .children(probe::region(
                &self.probe,
                format!("attention-checks:{key}"),
                None,
            ))
            .child(div().flex_none().size(px(6.)).rounded_full().bg(tone))
            .child(
                div()
                    .text_size(scaled(12.5))
                    .text_color(if checks == Checks::Failing {
                        palette.error
                    } else {
                        palette.ink.opacity(0.8)
                    })
                    .child(checks.label()),
            )
    }

    /// The open chat's status chip in the pane, as the list last read it.
    pub(crate) fn attention_status(&self, session: &str, palette: Palette) -> (SharedString, Hsla) {
        let shown = self.home.attention.placed().remove(session).map(|shown| {
            let wait = shown.row.waiting_on.and_then(|kind| kind.label());
            let waits = shown.group == GroupKey::NeedsYou && !shown.pending;
            (shown.group, wait.filter(|_| waits))
        });
        match shown {
            Some((key, wait)) => (wait.unwrap_or(key.label()).into(), group_tone(key, palette)),
            None => ("Chat".into(), palette.muted),
        }
    }
}
