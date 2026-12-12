use super::{
    Boot, Tile, Workspace,
    home::{FEED_LIMIT, Linked},
};
use crate::{
    probe,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    landing,
    routines::{self, Action, Item, Kind, Write},
};

impl Workspace {
    pub(crate) fn home_sidebar(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.home_enabled() {
            return None;
        }
        let (attention, unread) =
            self.routines
                .snapshot
                .as_ref()
                .map_or((false, false), |snapshot| {
                    (
                        snapshot
                            .routines
                            .iter()
                            .any(|job| job.notify != routines::Notify::Off && job.attention())
                            || snapshot
                                .items
                                .iter()
                                .any(|item| matches!(item.kind, Kind::Decision | Kind::Failure)),
                        snapshot
                            .items
                            .iter()
                            .take(FEED_LIMIT)
                            .any(|item| !self.home.saved.seen.contains(&item.id)),
                    )
                });
        let current = self.is_home(self.tile());
        Some(
            button("noah-home", "", palette)
                .group("home-launcher")
                .rounded(px(8.))
                .active(move |style| style.bg(palette.ink.opacity(0.15)))
                .relative()
                .w_full()
                .h(px(32.))
                .gap(px(8.))
                .px(px(10.))
                .when(current, |entry| entry.bg(palette.selected))
                .child(
                    div()
                        .flex_none()
                        .relative()
                        .size(px(16.))
                        .id("home-bot")
                        .when(!crate::shell_widgets::reduced_motion(), |bot| {
                            bot.group_hover("home-launcher", |s| s.top(px(-1.)))
                                .group_active("home-launcher", |s| s.top(px(1.)))
                        })
                        .child(crate::icons::icon("agent", palette.ink, 16.))
                        // Light the antenna as the bot perks up.
                        .child(
                            div()
                                .absolute()
                                .left(px(6.))
                                .top_0()
                                .size(px(4.))
                                .rounded_full()
                                .bg(palette.brand_ink)
                                .opacity(if current { 1. } else { 0. })
                                .group_hover("home-launcher", |s| s.opacity(1.)),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .line_clamp(1)
                        .child(self.home_name().to_owned()),
                )
                .when(attention || unread, |entry| {
                    entry.child(div().ml_auto().size(px(6.)).flex_none().rounded_full().bg(
                        if attention {
                            palette.error
                        } else {
                            palette.muted
                        },
                    ))
                })
                .children(probe::region(&self.probe, "noah-home", None))
                .on_click(cx.listener(|app, _, window, cx| app.open_home(window, cx)))
                .into_any_element(),
        )
    }

    pub(crate) fn home_rail(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (self.is_home(tile) && self.home_has_room())
            .then(|| self.home_content(tile, palette, cx).into_any_element())
    }

    pub(crate) fn linked_to_home(&self, tile: &Tile) -> bool {
        let linked = self
            .home
            .saved
            .threads
            .iter()
            .any(|thread| thread.matches(tile.key, tile.stored.as_deref()))
            || tile
                .stored
                .as_ref()
                .is_some_and(|id| self.home.saved.previous.as_ref() == Some(id));
        self.home_enabled() && linked
    }

    fn home_content(&self, tile: &Tile, palette: Palette, cx: &mut Context<Self>) -> Div {
        let can_link = self.home_linked_available() && tile.key == self.active;
        let previous = self.home.saved.previous.clone();
        let items = self
            .routines
            .snapshot
            .as_ref()
            .map_or(&[][..], |snapshot| snapshot.items.as_slice());
        let ready = self.routines.online;
        let feed_height = (f32::from(self.stage_height) * 0.24).clamp(56., 168.);
        let mut body = column()
            .w_full()
            .max_w(px(landing::CONVERSATION_WIDTH))
            .flex_none()
            .px(px(16.))
            .pt(px(4.))
            .pb(px(8.))
            .gap(px(4.));
        body = body.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(px(4.))
                .child(self.hub_button(
                    "noah-thread",
                    "New thread",
                    can_link,
                    palette,
                    |app, window, cx| app.open_linked(Linked::Thread, None, window, cx),
                    cx,
                ))
                .when(
                    !self.home.saved.threads.is_empty()
                        || previous.is_some()
                        || tile.stored.is_some(),
                    |row| {
                        row.child(self.hub_button(
                            "noah-links",
                            "Chapters and threads",
                            true,
                            palette,
                            |app, _, cx| {
                                app.home.links_open = !app.home.links_open;
                                cx.notify();
                            },
                            cx,
                        ))
                    },
                ),
        );
        if self.home.links_open {
            body =
                body.child(
                    column()
                        .id("noah-links-list")
                        .max_h(px((feed_height * 0.67).min(112.)))
                        .overflow_y_scroll()
                        .child(
                            row()
                                .flex_wrap()
                                .gap(px(4.))
                                .when(
                                    tile.stored.is_some()
                                        && tile
                                            .messages
                                            .iter()
                                            .any(|message| message.role == "user")
                                        && !tile.running
                                        && !tile.refreshing
                                        && Self::draft_clear(tile, cx)
                                        && tile.outbox.is_empty()
                                        && tile.submission.pending().is_none(),
                                    |row| {
                                        row.child(self.hub_button(
                                            "noah-chapter",
                                            "New chapter",
                                            can_link,
                                            palette,
                                            |app, window, cx| {
                                                app.open_linked(Linked::Chapter, None, window, cx)
                                            },
                                            cx,
                                        ))
                                    },
                                )
                                .when_some(previous, |row, id| {
                                    row.child(self.session_link(
                                        "noah-previous",
                                        "Previous chapter",
                                        id,
                                        palette,
                                        cx,
                                    ))
                                }),
                        )
                        .children(self.home.saved.threads.iter().enumerate().map(
                            |(index, thread)| {
                                let title = thread
                                    .session
                                    .as_ref()
                                    .and_then(|id| {
                                        self.rows.iter().find(|row| &row.session_id == id)
                                    })
                                    .map(|row| row.title.as_str())
                                    .filter(|title| !title.trim().is_empty())
                                    .unwrap_or("Open thread")
                                    .to_owned();
                                let thread = thread.clone();
                                self.hub_button(
                                    format!("noah-thread-link-{index}"),
                                    "",
                                    self.boot == Boot::Ready,
                                    palette,
                                    {
                                        let title = title.clone();
                                        move |app, window, cx| {
                                            app.open_home_thread(&thread, &title, window, cx)
                                        }
                                    },
                                    cx,
                                )
                                .max_w_full()
                                .child(div().min_w_0().line_clamp(1).child(title))
                            },
                        )),
                );
        }
        if let Some(notice) = self.home.notice {
            body = body.child(muted(notice, palette).text_size(px(12.)));
        }
        if (!ready || self.routines.error.is_some() || self.routines.unsupported)
            && !(self.right_sidebar.prefs.open
                && self.right_sidebar.prefs.tab == super::right_sidebar::RightTab::Routines)
        {
            body = body.child(self.routine_status(true, palette, cx));
        } else if self.routines.snapshot.is_none() && self.routines.busy() {
            body = body.child(muted("Loading routine updates…", palette).text_size(px(12.)));
        }
        if items.is_empty() {
            return body;
        }
        body.child(self.hub_button(
            "noah-feed",
            if self.home.collapsed {
                "While you were away  ›"
            } else {
                "While you were away  ⌄"
            },
            true,
            palette,
            |app, _, cx| {
                app.home.collapsed = !app.home.collapsed;
                app.home_mark_seen(cx);
                cx.notify();
            },
            cx,
        ))
        .when(!self.home.collapsed, |body| {
            body.child(
                column()
                    .id("noah-items")
                    .max_h(px(feed_height))
                    .overflow_y_scroll()
                    .gap(px(8.))
                    .children(
                        items
                            .iter()
                            .take(FEED_LIMIT)
                            .enumerate()
                            .map(|(index, item)| self.home_item(index, item, palette, cx)),
                    ),
            )
        })
    }

    fn home_item(
        &self,
        index: usize,
        item: &Item,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = |base: &str| {
            if index == 0 {
                base.to_owned()
            } else {
                format!("{base}-{index}")
            }
        };
        let discuss = item.clone();
        let separate = item.clone();
        let id = item.id.clone();
        let routine = item.routine_id.clone();
        let open_routine = self
            .routines
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.routines.iter().any(|row| row.id == routine));
        column()
            .min_w_0()
            .flex_none()
            .gap(px(4.))
            .px(px(8.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .line_clamp(1)
                    .child(item.title.clone()),
            )
            .child(
                muted(item.summary.clone(), palette)
                    .text_size(px(12.))
                    .line_clamp(2),
            )
            .child(
                row()
                    .flex_wrap()
                    .gap(px(2.))
                    .child(
                        self.hub_button(
                            key("noah-discuss"),
                            "Discuss",
                            self.boot == Boot::Ready,
                            palette,
                            move |app, window, cx| app.discuss_home(&discuss, window, cx),
                            cx,
                        )
                        .bg(palette.selected)
                        .font_weight(FontWeight::MEDIUM),
                    )
                    .when_some(item.session_id.clone(), |row, session| {
                        row.child(self.session_link(
                            &key("noah-session"),
                            "Open session",
                            session,
                            palette,
                            cx,
                        ))
                    })
                    .when(open_routine, |row| {
                        row.child(self.hub_button(
                            key("noah-routine"),
                            "Routine",
                            true,
                            palette,
                            move |app, _, cx| {
                                app.routines.select(Some(routine.clone()));
                                app.open_right_sidebar(
                                    super::right_sidebar::RightTab::Routines,
                                    cx,
                                );
                            },
                            cx,
                        ))
                    })
                    .child(self.hub_button(
                        key("noah-separate"),
                        "Continue separately",
                        self.home_linked_available(),
                        palette,
                        move |app, window, cx| {
                            app.open_linked(
                                Linked::Thread,
                                Some(routines::discussion(&separate)),
                                window,
                                cx,
                            )
                        },
                        cx,
                    ))
                    .child(self.hub_button(
                        key("noah-dismiss"),
                        "Dismiss",
                        self.routines.writable(),
                        palette,
                        move |app, _, cx| {
                            app.write_routine(
                                Write {
                                    action: Action::Dismiss,
                                    id: id.clone(),
                                    value: None,
                                },
                                cx,
                            )
                        },
                        cx,
                    )),
            )
    }
}
