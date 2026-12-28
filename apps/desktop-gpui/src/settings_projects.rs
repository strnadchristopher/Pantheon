//! Settings → Projects and Helper model (`pantheon-r5-v1` backends only).
use super::{button, column, muted, row, row_title};
use crate::{
    probe,
    shell_widgets::{section, tooltip},
    theme::Palette,
    ui::pantheon_ui::project_dot,
    workspace::{Workspace, pantheon_state::HelperChoice},
};
use gpui::{prelude::*, *};

impl Workspace {
    pub(super) fn project_settings_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.pantheon_supported() {
            return Vec::new();
        }
        let mut rows = vec![
            row()
                .id("projects-settings")
                .anchor_scroll(Some(self.pantheon.projects_place.anchor.clone()))
                .justify_between()
                .pr(px(4.))
                .child(section("Projects", palette))
                .child(
                    button("project-new", "", palette)
                        .relative()
                        .h(px(26.))
                        .px(px(8.))
                        .gap(px(6.))
                        .rounded(px(6.))
                        .text_size(crate::theme::scaled(13.))
                        .text_color(palette.ink.opacity(0.85))
                        .children(probe::region(&self.probe, "project-new", None))
                        .child(crate::icons::icon("plus", palette.ink.opacity(0.8), 14.))
                        .child("New project")
                        .on_click(cx.listener(|app, _, window, cx| app.create_project(window, cx))),
                )
                .into_any_element(),
        ];
        let projects = &self.pantheon.projects;
        if projects.is_empty() {
            rows.push(match &self.pantheon.projects_error {
                Some(reason) => row()
                    .px(px(10.))
                    .pb(px(6.))
                    .gap(px(8.))
                    .child(
                        muted(
                            format!(
                                "Projects couldn't be loaded: {}",
                                crate::workspace::pantheon_state::one_line_reason(reason, 80)
                            ),
                            palette,
                        )
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(crate::theme::scaled(12.)),
                    )
                    .child(
                        button("projects-settings-retry", "Retry", palette)
                            .relative()
                            .h(px(26.))
                            .px(px(8.))
                            .text_size(crate::theme::scaled(12.))
                            .on_click(cx.listener(|app, _, _, cx| app.load_projects(cx))),
                    )
                    .into_any_element(),
                None => muted(
                    "No projects yet. Pantheon makes one when a chat starts working in a new folder, or add your own.",
                    palette,
                )
                .px(px(10.))
                .pb(px(6.))
                .text_size(crate::theme::scaled(12.))
                .into_any_element(),
            });
        }
        for project in projects {
            let id = project.id.clone();
            let open = self
                .pantheon
                .editing
                .as_ref()
                .filter(|edit| edit.id == project.id);
            let toggle_id = id.clone();
            rows.push(
                button(SharedString::from(format!("project-{id}")), "", palette)
                    .relative()
                    .h(px(36.))
                    .px(px(10.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .when(open.is_some(), |row| row.bg(palette.selected))
                    .children(probe::region(
                        &self.probe,
                        format!("project-{}", project.name),
                        None,
                    ))
                    .child(self.project_badge(&project.id, &project.color, 9., 18., palette))
                    .child(row_title(project.name.clone()).text_color(palette.ink))
                    .when(project.auto_created, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(crate::theme::scaled(11.5))
                                .text_color(palette.muted)
                                .child("Auto"),
                        )
                    })
                    .child(crate::icons::icon(
                        if open.is_some() {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        palette.muted,
                        14.,
                    ))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.open_project_editor(toggle_id.clone(), window, cx)
                    }))
                    .into_any_element(),
            );
            if let Some(edit) = open {
                rows.push(self.project_editor(project, edit, palette, cx));
            }
        }
        if let Some(note) = &self.pantheon.project_note {
            rows.push(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.error)
                    .child(note.clone())
                    .into_any_element(),
            );
        }
        rows.extend(self.helper_rows(palette, cx));
        rows
    }

    fn project_editor(
        &self,
        project: &crate::workspace::pantheon_state::Project,
        edit: &crate::workspace::pantheon_state::ProjectEdit,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let logo = self.logo_field(project, palette, cx);
        let label = |text: &'static str| {
            div()
                .text_size(crate::theme::scaled(12.))
                .text_color(palette.muted)
                .child(text)
        };
        let field = |child: AnyElement| {
            div()
                .w_full()
                .px(px(8.))
                .py(px(5.))
                .rounded(px(6.))
                .border_1()
                .border_color(palette.line)
                .text_size(crate::theme::scaled(13.5))
                .child(child)
        };
        let swatches =
            self.pantheon.colors().into_iter().map(|color| {
                let chosen = color.eq_ignore_ascii_case(&project.color);
                let id = project.id.clone();
                let pick = color.clone();
                button(
                    SharedString::from(format!("project-color-{color}")),
                    "",
                    palette,
                )
                .relative()
                .size(px(26.))
                .px(px(0.))
                .rounded_full()
                .justify_center()
                .when(chosen, |swatch| {
                    swatch.border_color(palette.ink.opacity(0.7))
                })
                .children(probe::region(
                    &self.probe,
                    format!("project-color-{color}"),
                    None,
                ))
                .child(project_dot(&color, palette).size(px(14.)))
                .tooltip(tooltip(
                    if chosen {
                        "Current color"
                    } else {
                        "Use this color"
                    },
                    palette,
                ))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.set_project_color(id.clone(), pick.clone(), cx)
                }))
            });
        let id = project.id.clone();
        let keep_id = project.id.clone();
        let delete = if edit.confirm_delete {
            column()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(palette.line)
                .child(
                    div()
                        .text_size(crate::theme::scaled(13.))
                        .text_color(palette.ink)
                        .child(format!(
                            "Delete {}? Its chats and files stay where they are; they just won't belong to a project.",
                            project.name
                        )),
                )
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            button("project-delete-confirm", "Delete project", palette)
                                .relative()
                                .h(px(28.))
                                .rounded(px(6.))
                                .text_size(crate::theme::scaled(13.))
                                .text_color(palette.error)
                                .children(probe::region(&self.probe, "project-delete-confirm", None))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.delete_project(id.clone(), cx);
                                    // The editor (and whatever field had focus) goes with the
                                    // project: keep the sheet focused so Escape still closes it.
                                    app.overlay_focus.focus(window);
                                })),
                        )
                        .child(
                            button("project-delete-keep", "Keep", palette)
                                .h(px(28.))
                                .rounded(px(6.))
                                .text_size(crate::theme::scaled(13.))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(edit) = &mut app.pantheon.editing
                                        && edit.id == keep_id
                                    {
                                        edit.confirm_delete = false;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .into_any_element()
        } else {
            button("project-delete", "Delete project…", palette)
                .relative()
                .h(px(28.))
                .rounded(px(6.))
                .text_size(crate::theme::scaled(13.))
                .text_color(palette.error)
                .children(probe::region(&self.probe, "project-delete", None))
                .on_click(cx.listener(move |app, _, _, cx| app.delete_project(id.clone(), cx)))
                .into_any_element()
        };
        column()
            .gap(px(10.))
            .mx(px(10.))
            .mb(px(8.))
            .pl(px(28.))
            .pt(px(6.))
            .child(
                column().gap(px(4.)).child(label("Name")).child(
                    field(edit.name.clone().into_any_element())
                        .relative()
                        .children(probe::region(&self.probe, "project-name", None)),
                ),
            )
            .children(logo.map(|logo| column().gap(px(6.)).child(label("Logo")).child(logo)))
            .child(
                column()
                    .gap(px(6.))
                    .child(label("Color"))
                    .child(row().flex_wrap().gap(px(4.)).children(swatches)),
            )
            .child(
                column()
                    .gap(px(4.))
                    .child(label("Instructions"))
                    .child(
                        field(edit.instructions.clone().into_any_element())
                            .relative()
                            .children(probe::region(&self.probe, "project-instructions", None)),
                    )
                    .child(
                        muted("Added to every chat in this project.", palette)
                            .text_size(crate::theme::scaled(12.)),
                    ),
            )
            .children(self.board_project_fields(&project.id, palette, cx))
            .child(div().child(delete))
            .into_any_element()
    }

    fn helper_rows(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![
            section("Helper model", palette).into_any_element(),
            muted(
                "A small, fast model for titles, projects, routing and prompt enhancement.",
                palette,
            )
            .px(px(10.))
            .pb(px(4.))
            .text_size(crate::theme::scaled(12.))
            .into_any_element(),
        ];
        let Some(helper) = &self.pantheon.helper else {
            rows.push(
                muted(
                    self.pantheon
                        .helper_error
                        .clone()
                        .unwrap_or_else(|| "Loading…".into()),
                    palette,
                )
                .px(px(10.))
                .text_size(crate::theme::scaled(12.))
                .into_any_element(),
            );
            return rows;
        };
        for option in &helper.options {
            let choice = HelperChoice {
                provider: option.provider.clone(),
                model: option.model.clone(),
            };
            let chosen = helper.current == choice;
            let automatic = choice.provider == "auto";
            let detail = automatic
                .then(|| helper.effective.as_ref())
                .flatten()
                .filter(|effective| !effective.model.is_empty())
                .map(|effective| format!("now {}", effective.model));
            let label = if option.label.is_empty() {
                option.model.clone()
            } else {
                option.label.clone()
            };
            let id = format!("helper-{}-{}", option.provider, option.model);
            rows.push(
                button(SharedString::from(id.clone()), "", palette)
                    .relative()
                    .h(px(34.))
                    .px(px(10.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .children(probe::region(&self.probe, id, None))
                    .child(div().w(px(14.)).flex_none().when(chosen, |mark| {
                        mark.child(crate::icons::icon("check", palette.ink, 14.))
                    }))
                    .child(row_title(label).text_size(crate::theme::scaled(13.5)))
                    .children(detail.map(|detail| {
                        div()
                            .flex_none()
                            .max_w(relative(0.45))
                            .truncate()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .child(detail)
                    }))
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.choose_helper(choice.clone(), cx)),
                    )
                    .into_any_element(),
            );
        }
        if let Some(error) = &self.pantheon.helper_error {
            rows.push(
                div()
                    .px(px(10.))
                    .text_size(crate::theme::scaled(12.))
                    .text_color(palette.error)
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        rows
    }
}
