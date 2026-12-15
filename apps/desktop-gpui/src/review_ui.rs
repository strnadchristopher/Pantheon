//! Working-tree scope, changed-file tree and explicit repository actions.
use super::artifacts::shortened;
use super::*;

impl Workspace {
    pub(super) fn right_changes(
        &self,
        palette: Palette,
        data: Option<&Panel>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut content = column().min_h_0().flex_shrink();
        let Some(data) = data else {
            return content
                .child(muted("Select Changes to load this worktree.", palette).p(px(20.)))
                .into_any_element();
        };
        if data.cwd.is_empty() {
            return content
                .child(muted("This chat has no project folder.", palette).p(px(20.)))
                .into_any_element();
        }
        let branch = data
            .repo
            .as_ref()
            .map(|r| r.branch.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Working tree");
        let base = data
            .review
            .as_ref()
            .and_then(|r| r.base.as_deref())
            .unwrap_or("HEAD");
        content = content.child(
            column()
                .px(px(20.))
                .py(px(16.))
                .gap(px(6.))
                .flex_none()
                .child(
                    div()
                        .text_size(crate::theme::scaled(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(branch.to_owned()),
                )
                .child(
                    muted(format!("{} · base {base}", shortened(&data.cwd)), palette)
                        .text_size(crate::theme::scaled(12.))
                        .line_clamp(1),
                ),
        );
        if data.loading {
            content = content.child(
                muted("Refreshing changes…", palette)
                    .px(px(20.))
                    .pb(px(12.)),
            );
        }
        if let Some(error) = &data.error {
            content = content.child(
                muted(error.clone(), palette)
                    .children(probe::region(&self.probe, "rightbar-error", None))
                    .px(px(20.))
                    .pb(px(12.))
                    .text_color(palette.error),
            );
        }
        let Some(review) = data.review.as_ref().filter(|_| data.error.is_none()) else {
            return content.into_any_element();
        };
        if review.files.is_empty() {
            return content
                .child(
                    muted("No uncommitted changes.", palette)
                        .px(px(20.))
                        .pb(px(20.)),
                )
                .into_any_element();
        }
        let busy = self.tile().running || data.mutation || data.loading;
        let mut tree = column()
            .id("rightbar-tree")
            .min_h_0()
            .max_h(px(if data.preview.is_some() { 190. } else { 440. }))
            .overflow_y_scroll()
            .px(px(12.));
        let mut last_parent = String::new();
        for (index, file) in review.files.iter().enumerate() {
            let (parent, name) = file
                .path
                .rsplit_once('/')
                .unwrap_or(("", file.path.as_str()));
            if parent != last_parent && !parent.is_empty() {
                tree = tree.child(
                    muted(parent.to_owned(), palette)
                        .text_size(crate::theme::scaled(11.))
                        .px(px(8.))
                        .pt(px(12.))
                        .pb(px(5.)),
                );
            }
            last_parent = parent.to_owned();
            let path = file.path.clone();
            let selected = data.selected.as_ref() == Some(&path);
            let total = (file.added + file.removed).max(1) as f32;
            tree = tree.child(
                row()
                    .id(("rightbar-file", index))
                    .h(px(36.))
                    .px(px(8.))
                    .gap(px(8.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(selected, |r| r.bg(palette.selected))
                    .hover(|s| s.bg(palette.hover))
                    .children(probe::region(
                        &self.probe,
                        format!("rightbar-file-{index}"),
                        None,
                    ))
                    .child(
                        muted(file.status.clone(), palette)
                            .text_size(crate::theme::scaled(11.))
                            .w(px(12.)),
                    )
                    .child(row_title(name.to_owned()).text_size(crate::theme::scaled(12.)))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(11.))
                            .text_color(palette.online)
                            .child(format!("+{}", file.added)),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::scaled(11.))
                            .text_color(palette.error)
                            .child(format!("−{}", file.removed)),
                    )
                    .child(
                        row()
                            .w(px(28.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .h(px(3.))
                                    .w(px(26. * file.added as f32 / total))
                                    .bg(palette.online.opacity(0.65)),
                            )
                            .child(
                                div()
                                    .h(px(3.))
                                    .w(px(26. * file.removed as f32 / total))
                                    .bg(palette.error.opacity(0.65)),
                            ),
                    )
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.select_right_diff(path.clone(), cx)),
                    ),
            );
        }
        content = content.child(tree);
        if let Some(file) = review
            .files
            .iter()
            .find(|f| data.selected.as_ref() == Some(&f.path))
        {
            let path = file.path.clone();
            content = content.child(
                row()
                    .px(px(20.))
                    .py(px(12.))
                    .gap(px(6.))
                    .when(!file.staged, |r| {
                        r.child(
                            button("rightbar-stage", "Stage file", palette)
                                .children(probe::region(&self.probe, "rightbar-stage", None))
                                .text_size(crate::theme::scaled(12.))
                                .when(!busy, |b| {
                                    b.on_click(cx.listener(move |app, _, _, cx| {
                                        app.right_mutation("stage", path.clone(), cx)
                                    }))
                                }),
                        )
                    })
                    .child(
                        button("rightbar-revert", "Revert…", palette)
                            .children(probe::region(&self.probe, "rightbar-revert", None))
                            .text_size(crate::theme::scaled(12.))
                            .when(!busy, |b| {
                                let path = file.path.clone();
                                b.on_click(cx.listener(move |app, _, _, cx| {
                                    app.right_sidebar
                                        .panels
                                        .get_mut(&app.active)
                                        .unwrap()
                                        .confirm_revert = Some(path.clone());
                                    cx.notify();
                                }))
                            }),
                    ),
            );
        }
        if let Some(path) = &data.confirm_revert {
            let path = path.clone();
            content = content.child(
                column()
                    .px(px(20.))
                    .pb(px(12.))
                    .gap(px(8.))
                    .child(
                        muted(format!("Discard uncommitted changes to {path}?"), palette)
                            .text_color(palette.error)
                            .text_size(crate::theme::scaled(12.)),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .child(
                                button("rightbar-confirm-revert", "Discard changes", palette)
                                    .children(probe::region(
                                        &self.probe,
                                        "rightbar-confirm-revert",
                                        None,
                                    ))
                                    .when(!busy, |b| {
                                        b.on_click(cx.listener(move |app, _, _, cx| {
                                            app.right_mutation("revert", path.clone(), cx)
                                        }))
                                    }),
                            )
                            .child(
                                button("rightbar-cancel-revert", "Cancel", palette)
                                    .children(probe::region(
                                        &self.probe,
                                        "rightbar-cancel-revert",
                                        None,
                                    ))
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.right_sidebar
                                            .panels
                                            .get_mut(&app.active)
                                            .unwrap()
                                            .confirm_revert = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        if review.files.iter().any(|f| f.staged) {
            content = content.child(
                row()
                    .px(px(20.))
                    .pb(px(12.))
                    .gap(px(8.))
                    .child(if let Some(editor) = &data.commit {
                        div()
                            .children(probe::region(&self.probe, "rightbar-commit-editor", None))
                            .on_action(cx.listener(|app, _: &crate::ui::Send, _, cx| {
                                app.right_mutation("commit", String::new(), cx);
                                cx.stop_propagation();
                            }))
                            .flex_1()
                            .min_w_0()
                            .child(editor.clone())
                            .into_any_element()
                    } else {
                        button("rightbar-commit-open", "Commit staged changes…", palette)
                            .children(probe::region(&self.probe, "rightbar-commit-open", None))
                            .text_size(crate::theme::scaled(12.))
                            .when(!busy, |b| {
                                b.on_click(cx.listener(|app, _, window, cx| {
                                    let editor =
                                        cx.new(|cx| Editor::new(cx, "Commit message", true));
                                    editor.read(cx).focus.focus(window);
                                    cx.observe(&editor, |_, _, cx| cx.notify()).detach();
                                    app.right_sidebar
                                        .panels
                                        .get_mut(&app.active)
                                        .unwrap()
                                        .commit = Some(editor);
                                    cx.notify();
                                }))
                            })
                            .into_any_element()
                    })
                    .when(data.commit.is_some(), |r| {
                        r.child(
                            button("rightbar-commit", "Commit", palette)
                                .children(probe::region(&self.probe, "rightbar-commit", None))
                                .text_size(crate::theme::scaled(12.))
                                .when(
                                    !busy
                                        && data
                                            .commit
                                            .as_ref()
                                            .is_some_and(|e| !e.read(cx).text.trim().is_empty()),
                                    |b| {
                                        b.on_click(cx.listener(|app, _, _, cx| {
                                            app.right_mutation("commit", String::new(), cx)
                                        }))
                                    },
                                ),
                        )
                    }),
            );
        }
        if data.mutation {
            content = content.child(muted("Applying…", palette).px(px(20.)).pb(px(12.)));
        }
        if self.tile().running {
            content = content.child(
                muted(
                    "Review available · actions pause while the agent works",
                    palette,
                )
                .text_size(crate::theme::scaled(11.))
                .px(px(20.))
                .pb(px(12.)),
            );
        }
        content.into_any_element()
    }
}
