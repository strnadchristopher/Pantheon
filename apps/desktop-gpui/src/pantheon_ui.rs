//! Round 5 surfaces: project and agent labels, the chat row menu,
//! inline rename and the Undo row for a deleted chat.
use super::{button, column, probe, row, row_title};
use crate::{
    agent_avatar_ui::{self, agent_ink, avatar},
    shell_widgets::tooltip,
    theme::Palette,
    workspace::{
        Workspace,
        pantheon_state::{MenuPage, RowView, parse_color},
    },
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::wire::ProjectRef;

pub(crate) const MENU_ROW: f32 = 28.;

/// A project's color as text ink: a tonal step of the hue, pulled toward the
/// theme's ink so it reads as a tint (and holds contrast) on glass, dark and light.
pub(crate) fn project_ink(color: &str, palette: Palette) -> Hsla {
    let Some(rgb) = parse_color(color) else {
        return palette.muted;
    };
    let ink = Rgba::from(palette.ink);
    let channel = |shift: u32, toward: f32| {
        let value = ((rgb >> shift) & 0xff) as f32 / 255.;
        value * 0.6 + toward * 0.4
    };
    Hsla::from(Rgba {
        r: channel(16, ink.r),
        g: channel(8, ink.g),
        b: channel(0, ink.b),
        a: 1.,
    })
}

/// The project's own color for its dot.
pub(crate) fn project_dot(color: &str, palette: Palette) -> Div {
    let fill = parse_color(color).map_or(palette.muted, |rgb| Hsla::from(gpui::rgb(rgb)));
    div().flex_none().size(px(7.)).rounded_full().bg(fill)
}

/// Names longer than this are cut before layout, so one never pushes the other pill out.
const PILL_CHARS: usize = 24;

/// A capsule over a sidebar row's title.
fn pill(text: &str, ink: Hsla, fill: Hsla) -> Div {
    let mut label: String = text.chars().take(PILL_CHARS).collect();
    if label.len() < text.len() {
        label = format!("{}…", label.trim_end());
    }
    row()
        .relative()
        .h(px(17.))
        .px(px(7.))
        .gap(px(4.))
        .rounded_full()
        .bg(fill)
        .text_size(crate::theme::scaled(11.))
        .line_height(px(17.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(
            div()
                .min_w_0()
                .line_clamp(1)
                .text_ellipsis()
                .child(SharedString::from(label)),
        )
}

/// Who a chat belongs to: its project's pill in the project's colour, then its agent's. A long
/// project name gives way before the agent's.
pub(crate) fn owner_pills(
    project: Option<&ProjectRef>,
    agent: Option<&str>,
    palette: Palette,
) -> Div {
    row()
        .w_full()
        .min_w_0()
        .gap(px(5.))
        .children(project.map(|project| {
            let fill = project_fill(Some(project), palette.muted).opacity(0.18);
            pill(&project.name, project_ink(&project.color, palette), fill)
                .flex_shrink()
                .min_w(px(36.))
        }))
        .children(agent.map(|agent| {
            row()
                .flex_none()
                .gap(px(4.))
                .children(avatar(agent, agent_avatar_ui::INLINE))
                .child(pill(
                    agent,
                    agent_ink(agent, palette),
                    palette.ink.opacity(0.08),
                ))
        }))
}

/// `● Project / Agent / Title` on one line, without the parts a chat does not have. The project
/// part takes at most about 45% of the width; it and the title truncate with an ellipsis.
pub(crate) fn chat_name(
    project: Option<&ProjectRef>,
    agent: Option<&str>,
    title: impl Into<SharedString>,
    ink: Hsla,
    palette: Palette,
) -> Div {
    let title = title.into();
    if project.is_none() && agent.is_none() {
        return row_title(title).text_color(ink);
    }
    let slash = || {
        div()
            .flex_none()
            .px(px(4.))
            .text_color(palette.muted.opacity(0.8))
            .child("/")
    };
    row()
        .flex_1()
        .min_w_0()
        .gap(px(6.))
        .children(project.map(|project| project_dot(&project.color, palette)))
        .children(agent.and_then(|agent| avatar(agent, agent_avatar_ui::INLINE)))
        .child(
            row()
                .flex_1()
                .min_w_0()
                .children(project.map(|project| {
                    div()
                        .flex_shrink()
                        .min_w_0()
                        .max_w(relative(0.45))
                        .line_clamp(1)
                        .text_ellipsis()
                        .text_color(project_ink(&project.color, palette))
                        .child(SharedString::from(project.name.clone()))
                }))
                .children(project.map(|_| slash()))
                .children(agent.map(|agent| {
                    // An agent's name is short and never cut.
                    div()
                        .flex_none()
                        .text_color(agent_ink(agent, palette))
                        .child(SharedString::from(agent.to_owned()))
                }))
                .children(agent.map(|_| slash()))
                .child(row_title(title).text_color(ink)),
        )
}

/// The project's colour as a fill, or `fallback` when it has none.
pub(crate) fn project_fill(project: Option<&ProjectRef>, fallback: Hsla) -> Hsla {
    project
        .and_then(|project| parse_color(&project.color))
        .map_or(fallback, |rgb| Hsla::from(gpui::rgb(rgb)))
}

/// A session-list title. Unread ones are full ink and semibold; read ones step back.
pub(crate) fn session_name(view: &RowView, selected: bool, palette: Palette) -> Div {
    let (ink, weight) = match (view.unread, selected) {
        (true, _) => (palette.ink, FontWeight::SEMIBOLD),
        (false, true) => (palette.ink, FontWeight::NORMAL),
        (false, false) => (palette.ink.opacity(0.66), FontWeight::NORMAL),
    };
    row_title(view.title.clone())
        .text_color(ink)
        .font_weight(weight)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MenuAction {
    Rename,
    Projects,
    Pin(bool),
    Archive,
    Delete,
    Back,
    Project(Option<ProjectRef>),
    ProjectSettings,
    OpenBoard,
}

pub(crate) struct MenuItem {
    pub id: String,
    pub label: SharedString,
    pub action: MenuAction,
    pub checked: bool,
    pub danger: bool,
    pub color: Option<String>,
}

impl Workspace {
    /// The items of the open row menu's current page.
    pub(crate) fn menu_items(&self) -> Vec<MenuItem> {
        let Some(menu) = &self.pantheon.menu else {
            return Vec::new();
        };
        let view = self.row(&menu.sid).map(|row| self.row_view(row));
        let item = |id: &str, label: &str, action| MenuItem {
            id: id.into(),
            label: SharedString::from(label.to_owned()),
            action,
            checked: false,
            danger: false,
            color: None,
        };
        match menu.page {
            MenuPage::Project => vec![
                item(
                    "menu-project-settings",
                    "Project settings",
                    MenuAction::ProjectSettings,
                ),
                item("menu-open-board", "Open board", MenuAction::OpenBoard),
            ],
            MenuPage::Main => {
                let pinned = view.as_ref().is_some_and(|view| view.pinned);
                let mut items = vec![item("menu-rename", "Rename", MenuAction::Rename)];
                if self.pantheon.supported {
                    items.push(item("menu-project", "Change project", MenuAction::Projects));
                }
                items.push(item(
                    "menu-pin",
                    if pinned { "Unpin" } else { "Pin" },
                    MenuAction::Pin(!pinned),
                ));
                items.push(item("menu-archive", "Archive", MenuAction::Archive));
                items.push(MenuItem {
                    danger: true,
                    ..item("menu-delete", "Delete", MenuAction::Delete)
                });
                items
            }
            MenuPage::Projects => {
                let current = view.and_then(|view| view.project).map(|project| project.id);
                let mut items = vec![
                    item("menu-back", "Change project", MenuAction::Back),
                    MenuItem {
                        checked: current.is_none(),
                        ..item("menu-project-none", "No project", MenuAction::Project(None))
                    },
                ];
                items.extend(
                    self.pantheon
                        .projects
                        .iter()
                        .filter(|p| !p.id.starts_with("new-"))
                        .map(|project| MenuItem {
                            id: format!("menu-project-{}", project.id),
                            label: SharedString::from(project.name.clone()),
                            checked: current.as_deref() == Some(project.id.as_str()),
                            danger: false,
                            color: Some(project.color.clone()),
                            action: MenuAction::Project(Some(project.reference())),
                        }),
                );
                items
            }
        }
    }

    pub(crate) fn menu_activate(
        &mut self,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.pantheon.menu.as_ref().map(|menu| menu.sid.clone()) else {
            return;
        };
        match action {
            MenuAction::Rename => self.start_rename(sid, window, cx),
            MenuAction::Projects | MenuAction::Back => {
                if let Some(menu) = &mut self.pantheon.menu {
                    menu.page = if action == MenuAction::Back {
                        MenuPage::Main
                    } else {
                        MenuPage::Projects
                    };
                    menu.index = 0;
                }
                if action == MenuAction::Projects {
                    // Pick up projects the backend made since the last look.
                    self.load_projects(cx);
                }
                cx.notify();
            }
            MenuAction::Pin(_) => {
                self.pantheon.menu = None;
                self.focus_draft(window, cx);
                self.toggle_pin(sid, cx);
            }
            MenuAction::Archive => {
                self.pantheon.menu = None;
                self.archive_session(sid, true, cx);
                self.focus_draft(window, cx);
            }
            MenuAction::Delete => self.delete_row(sid, window, cx),
            MenuAction::Project(project) => self.set_row_project(sid, project, window, cx),
            MenuAction::ProjectSettings => {
                self.pantheon.menu = None;
                self.open_project_settings(sid, window, cx);
            }
            MenuAction::OpenBoard => {
                self.pantheon.menu = None;
                self.open_board(sid, window, cx);
            }
        }
    }

    fn menu_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.menu_items();
        let Some(menu) = &mut self.pantheon.menu else {
            return;
        };
        let count = items.len().max(1);
        match event.keystroke.key.as_str() {
            "down" | "tab" if !event.keystroke.modifiers.shift => {
                menu.index = (menu.index + 1) % count
            }
            "up" | "tab" => menu.index = (menu.index + count - 1) % count,
            "home" => menu.index = 0,
            "end" => menu.index = count - 1,
            "left" if menu.page == MenuPage::Projects => {
                menu.page = MenuPage::Main;
                menu.index = 0;
            }
            "right"
                if items
                    .get(menu.index)
                    .is_some_and(|i| i.action == MenuAction::Projects) =>
            {
                self.menu_activate(MenuAction::Projects, window, cx);
            }
            "enter" | "space" => {
                if let Some(item) = items.into_iter().nth(menu.index) {
                    self.menu_activate(item.action, window, cx);
                }
            }
            "escape" => self.close_row_menu(window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The open row menu, drawn above everything at the row's ⋯ button.
    pub(crate) fn row_menu(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.pantheon.menu.as_ref()?;
        let focus = self.pantheon.menu_focus.clone()?;
        let items = self.menu_items();
        let highlighted = menu.index;
        Some(
            anchored()
                .position(menu.position)
                .anchor(if menu.page == MenuPage::Project {
                    Corner::TopLeft
                } else {
                    Corner::TopRight
                })
                .snap_to_window_with_margin(px(8.))
                .child(
                    column()
                        .id("row-menu")
                        .track_focus(&focus)
                        .relative()
                        .occlude()
                        .min_w(px(190.))
                        .max_w(px(280.))
                        .py(px(4.))
                        .bg(palette.elevated)
                        .border_1()
                        .border_color(palette.line)
                        .rounded(px(8.))
                        .text_size(crate::theme::scaled(13.))
                        .text_color(palette.ink)
                        .children(probe::region(&self.probe, "row-menu", None))
                        .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                            if app.pantheon.menu.take().is_some() {
                                cx.notify();
                            }
                        }))
                        .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                            app.menu_key(event, window, cx)
                        }))
                        .children(items.into_iter().enumerate().map(|(index, item)| {
                            let ink = if item.danger {
                                palette.error
                            } else {
                                palette.ink
                            };
                            let action = item.action.clone();
                            let icon = match &item.action {
                                MenuAction::Rename => Some("edit"),
                                MenuAction::Projects => Some("folder"),
                                MenuAction::Pin(true) => Some("pin"),
                                MenuAction::Pin(false) => Some("unpin"),
                                MenuAction::Archive => Some("archive"),
                                MenuAction::Delete => Some("cross"),
                                MenuAction::Back => Some("chevron-left"),
                                MenuAction::Project(_) => None,
                                MenuAction::ProjectSettings => Some("settings"),
                                MenuAction::OpenBoard => Some("layout-columns"),
                            };
                            let lead = match (&item.color, icon) {
                                (Some(color), _) => div()
                                    .w(px(16.))
                                    .flex_none()
                                    .flex()
                                    .justify_center()
                                    .child(super::pantheon_ui::project_dot(color, palette))
                                    .into_any_element(),
                                (None, Some(icon)) => {
                                    crate::icons::icon(icon, ink.opacity(0.8), 16.)
                                        .into_any_element()
                                }
                                (None, None) => div().w(px(16.)).flex_none().into_any_element(),
                            };
                            row()
                                .id(SharedString::from(item.id.clone()))
                                .relative()
                                .h(px(MENU_ROW))
                                .mx(px(4.))
                                .px(px(8.))
                                .gap(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .text_color(ink)
                                .when(index == highlighted, |r| r.bg(palette.hover))
                                .hover(move |r| r.bg(palette.hover))
                                .when(item.action == MenuAction::Back, |r| {
                                    r.text_color(palette.muted)
                                })
                                .children(probe::region(&self.probe, item.id.clone(), None))
                                .child(lead)
                                .child(row_title(item.label.clone()))
                                .when(item.action == MenuAction::Projects, |r| {
                                    r.child(crate::icons::icon("chevron-right", palette.muted, 14.))
                                })
                                .when(item.checked, |r| {
                                    r.child(crate::icons::icon("check", palette.ink, 14.))
                                })
                                .on_mouse_move(cx.listener(move |app, _, _, cx| {
                                    if let Some(menu) = &mut app.pantheon.menu
                                        && menu.index != index
                                    {
                                        menu.index = index;
                                        cx.notify();
                                    }
                                }))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.menu_activate(action.clone(), window, cx);
                                }))
                        })),
                )
                .into_any_element(),
        )
    }

    /// Open the row menu from the keyboard, at the row's right edge.
    pub(crate) fn row_menu_from_keys(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = self.pantheon.row_bounds.borrow().get(&sid).copied();
        let project = self.pantheon.project(&sid).is_some();
        let position = bounds.map_or_else(
            || point(px(240.), px(120.)),
            |bounds| {
                let side = if project {
                    bounds.left() + px(36.)
                } else {
                    bounds.right() - px(6.)
                };
                point(side, bounds.bottom() - px(4.))
            },
        );
        let page = if project {
            MenuPage::Project
        } else {
            MenuPage::Main
        };
        self.open_menu(sid, page, position, window, cx);
    }

    /// The row above the chat list while a deleted chat can still be brought back.
    pub(crate) fn undo_row(&self, palette: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.pantheon.deleting.as_ref()?;
        let focus = self.pantheon.undo_focus.clone()?;
        let title = self.row_view(&pending.row).title;
        Some(
            row()
                .h(px(super::SESSION_ROW_HEIGHT))
                .w_full()
                .flex_none()
                .px(px(9.))
                .gap(px(8.))
                .text_size(crate::theme::scaled(13.))
                .child(row_title(format!("Deleted · {title}")).text_color(palette.muted))
                .child(
                    button("undo-delete", "Undo", palette)
                        .track_focus(&focus)
                        .relative()
                        .flex_none()
                        .h(px(26.))
                        .rounded(px(6.))
                        .text_size(crate::theme::scaled(13.))
                        .text_color(palette.ink)
                        .font_weight(FontWeight::MEDIUM)
                        .children(probe::region(&self.probe, "undo-delete", None))
                        .tooltip(tooltip("Bring the chat back", palette))
                        .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                            let key = event.keystroke.key.as_str();
                            if matches!(key, "enter" | "space")
                                || (key == "z" && event.keystroke.modifiers.secondary())
                            {
                                cx.stop_propagation();
                                app.undo_delete(window, cx);
                            }
                        }))
                        .on_click(cx.listener(|app, _, window, cx| app.undo_delete(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// The chat row's label: inline rename editor, or its title
    /// with read chats a little greyer.
    pub(crate) fn row_label(
        &self,
        sid: &str,
        view: &RowView,
        selected: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(renaming) = self.pantheon.renaming.as_ref().filter(|r| r.sid == sid) {
            return div()
                .flex_1()
                .min_w_0()
                .h(px(26.))
                .px(px(6.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .border_1()
                .border_color(palette.ink.opacity(0.28))
                .bg(palette.canvas.opacity(0.4))
                .text_size(crate::theme::scaled(14.))
                // Clicking into the field must not open the chat.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Clicking away keeps the new name, as Enter does.
                .on_mouse_down_out(cx.listener(|app, _, window, cx| app.commit_rename(window, cx)))
                .child(renaming.editor.clone())
                .into_any_element();
        }
        session_name(view, selected, palette).into_any_element()
    }
}
