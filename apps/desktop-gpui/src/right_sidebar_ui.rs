//! Docked, profile-scoped chat outputs and working-tree review.
#[path = "artifacts_ui.rs"]
mod artifacts;
#[path = "quota_ui.rs"]
mod quota;
#[path = "quota_ring.rs"]
mod quota_ring;
#[path = "review_ui.rs"]
mod review;
use super::{Operation, Workspace};
use crate::{
    editor::Editor,
    probe,
    theme::{self, Palette},
    ui::{button, column, muted, row, row_title},
};
use artifacts::{data_image, text_preview};
use gpui::{prelude::*, *};
pub use hermes_desktop_gpui::right_sidebar::RightTab;
use hermes_desktop_gpui::{gateway::Reply, right_sidebar::*};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// Closed means gone: the opener lives in the top-right chat header.
const CLOSED: f32 = 0.;
#[derive(Default)]
pub struct State {
    pub prefs: Preferences,
    path: Option<PathBuf>,
    panels: BTreeMap<u64, Panel>,
    pub drag: Option<(Pixels, f32)>,
    animation: Option<(Instant, f32, f32)>,
    animation_task: Option<Task<()>>,
    pub(crate) praxis: super::praxis_ui::View,
    quota: quota::Quota,
}
#[derive(Default)]
struct Panel {
    owner: Option<String>,
    cwd: String,
    revision: u64,
    repo: Option<RepoStatus>,
    review: Option<Review>,
    loading: bool,
    error: Option<String>,
    selected: Option<String>,
    preview_title: String,
    file_path: Option<String>,
    preview: Option<Preview>,
    preview_loading: bool,
    preview_error: Option<String>,
    confirm_revert: Option<String>,
    mutation: bool,
    commit: Option<Entity<Editor>>,
}
#[derive(Clone)]
enum Preview {
    Text {
        title: String,
        language: String,
        text: Arc<String>,
        lines: Arc<Vec<String>>,
        diff: bool,
        note: Option<String>,
    },
    Image {
        title: String,
        image: ImageSource,
    },
    Metric {
        title: String,
        value: String,
    },
    File {
        title: String,
        path: String,
    },
}
#[derive(Clone)]
pub(super) struct Pending {
    key: u64,
    revision: u64,
    read: Read,
}
#[derive(Clone)]
enum Read {
    Status,
    Review,
    Diff(String),
    Text(String),
    Image(String),
    Mutation,
    /// `fork.subscriptions` for the Quota tab; shared by every tile.
    Quota,
}

macro_rules! mutation {
    ($name:ident, $route:literal, {$($fields:tt)*}) => {
        #[derive(Serialize)] struct $name { $($fields)* }
        impl hermes_desktop_gpui::wire::Method for $name {
            const NAME: &'static str = $route; const HTTP_POST: bool = true; type Reply = Value;
        }
    };
}
mutation!(Stage, "/api/git/review/stage", { path: String, file: String });
mutation!(Revert, "/api/git/review/revert", { path: String, file: String });
mutation!(Commit, "/api/git/review/commit", { path: String, message: String, push: bool });

impl State {
    pub fn width(&self, available: f32) -> f32 {
        let target = if self.prefs.open {
            self.prefs.width.min((available - 360.).max(280.))
        } else {
            CLOSED
        };
        if let Some((at, from, to)) = self.animation {
            let t = (at.elapsed().as_secs_f32() / 0.18).min(1.);
            if t < 1. {
                return from + (to.min(target.max(CLOSED)) - from) * (1. - (1. - t).powi(3));
            }
        }
        target
    }
    pub fn disconnect(&mut self) {
        for panel in self.panels.values_mut() {
            panel.revision += 1;
            if panel.loading || panel.mutation {
                panel.error = Some(
                    "Connection lost. Refresh to check the repository before retrying.".into(),
                );
            }
            if panel.preview_loading {
                panel.preview_error =
                    Some("Connection lost. Select the artifact or file to retry.".into());
            }
            panel.loading = false;
            panel.mutation = false;
            panel.preview_loading = false;
            panel.confirm_revert = None;
        }
        self.quota.disconnect();
    }
    fn save(&self) {
        if let Some(path) = &self.path {
            let _ = self.prefs.save(path);
        }
    }
}

impl Workspace {
    pub(super) fn restore_right_sidebar_prefs(&mut self, directory: &std::path::Path, scope: &str) {
        let path = Preferences::path(directory, scope);
        if self.right_sidebar.path.as_ref() != Some(&path) {
            self.right_sidebar.panels.clear();
        }
        self.right_sidebar.prefs = Preferences::load(&path);
        self.right_sidebar.path = Some(path);
    }
    /// Opens the active tile's panel. Shared entry point for the made-changes row.
    pub fn open_right_sidebar(&mut self, tab: RightTab, cx: &mut Context<Self>) {
        self.set_right_sidebar(true, tab, cx);
    }
    pub fn toggle_right_sidebar(&mut self, cx: &mut Context<Self>) {
        self.set_right_sidebar(
            !self.right_sidebar.prefs.open,
            self.right_sidebar.prefs.tab,
            cx,
        );
    }
    fn set_right_sidebar(&mut self, open: bool, tab: RightTab, cx: &mut Context<Self>) {
        let from = if self.right_sidebar.prefs.open {
            self.right_sidebar.prefs.width
        } else {
            CLOSED
        };
        let changed = self.right_sidebar.prefs.open != open;
        let tab_changed = self.right_sidebar.prefs.tab != tab;
        if tab_changed {
            if let Some(panel) = self.right_sidebar.panels.get_mut(&self.active) {
                panel.selected = None;
                panel.preview = None;
                panel.preview_error = None;
                panel.preview_loading = false;
            }
        }
        self.right_sidebar.prefs.open = open;
        self.right_sidebar.prefs.tab = tab;
        self.right_sidebar.save();
        if changed {
            let to = if open {
                self.right_sidebar.prefs.width
            } else {
                CLOSED
            };
            self.right_sidebar.animation = Some((Instant::now(), from, to));
            self.right_sidebar.animation_task = Some(cx.spawn(async |app, cx| {
                for _ in 0..13 {
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
                    if app.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
                let _ = app.update(cx, |app, cx| {
                    app.right_sidebar.animation = None;
                    cx.notify();
                });
            }));
        }
        if open && tab == RightTab::Changes {
            self.refresh_right_sidebar(cx);
        }
        if open && tab == RightTab::Routines && (changed || tab_changed) {
            self.open_routines(cx);
        }
        if open && tab == RightTab::Quota {
            self.refresh_right_quota(changed || tab_changed, cx);
        }
        cx.notify();
    }
    pub fn sync_right_sidebar(&mut self, cx: &mut Context<Self>) {
        let owner = self.tile().stored.clone();
        let stale = self.right_sidebar.panels.get(&self.active).is_none_or(|p| {
            p.owner != owner || p.cwd != self.tile().cwd.clone().unwrap_or_default()
        });
        if stale {
            let revision = self
                .right_sidebar
                .panels
                .get(&self.active)
                .map_or(1, |p| p.revision + 1);
            let cwd = self.tile().cwd.clone().unwrap_or_default();
            self.right_sidebar.panels.insert(
                self.active,
                Panel {
                    owner,
                    cwd,
                    revision,
                    ..Default::default()
                },
            );
            self.refresh_right_sidebar(cx);
        }
    }
    pub fn refresh_right_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.right_sidebar.prefs.tab == RightTab::Quota {
            // A restored Quota tab reads once; tile switches do not re-read providers.
            self.refresh_right_quota(false, cx);
            return;
        }
        if !self.right_sidebar.prefs.open || self.right_sidebar.prefs.tab != RightTab::Changes {
            return;
        }
        let key = self.active;
        let cwd = self.tile().cwd.clone().unwrap_or_default();
        let panel = self.right_sidebar.panels.entry(key).or_default();
        if panel.loading || panel.mutation {
            return;
        }
        panel.revision += 1;
        panel.cwd = cwd.clone();
        panel.loading = !cwd.is_empty();
        panel.error = None;
        panel.preview = None;
        panel.selected = None;
        panel.preview_error = None;
        panel.preview_loading = false;
        panel.confirm_revert = None;
        if cwd.is_empty() {
            cx.notify();
            return;
        }
        let revision = panel.revision;
        if !self.call(
            Operation::RightSidebar(Pending {
                key,
                revision,
                read: Read::Status,
            }),
            GitStatus { path: cwd.clone() },
            cx,
        ) {
            let panel = self.right_sidebar.panels.get_mut(&key).unwrap();
            panel.loading = false;
            panel.error = Some("Reconnect to refresh changes.".into());
            cx.notify();
            return;
        }
        self.call(
            Operation::RightSidebar(Pending {
                key,
                revision,
                read: Read::Review,
            }),
            GitReview {
                path: cwd,
                scope: "working",
            },
            cx,
        );
        cx.notify();
    }
    pub(super) fn right_sidebar_response(
        &mut self,
        pending: Pending,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        if let Read::Quota = pending.read {
            return self.right_quota_response(pending.revision, reply, cx);
        }
        let Some(panel) = self.right_sidebar.panels.get_mut(&pending.key) else {
            return;
        };
        if panel.revision != pending.revision {
            return;
        }
        let preview_id = match &pending.read {
            Read::Diff(id) | Read::Text(id) | Read::Image(id) => Some(id),
            _ => None,
        };
        if preview_id.is_some_and(|id| panel.selected.as_ref() != Some(id)) {
            return;
        }
        match pending.read {
            Read::Status => match reply.decode::<GitStatus>() {
                Ok(repo) => panel.repo = repo,
                Err(_) => panel.error = Some("Git status unavailable. Refresh to retry.".into()),
            },
            Read::Review => {
                panel.loading = false;
                match reply.decode::<GitReview>() {
                    Ok(review) => panel.review = Some(review),
                    Err(_) => {
                        panel.error =
                            Some("Changes unavailable on this gateway. Refresh to retry.".into())
                    }
                }
            }
            Read::Diff(title) => {
                panel.preview_loading = false;
                match reply.decode::<GitDiff>() {
                    Ok(diff) => {
                        panel.preview =
                            Some(text_preview(title, "diff".into(), diff.diff, true, None))
                    }
                    Err(_) => {
                        panel.preview_error =
                            Some("Diff unavailable. Select the file to retry.".into())
                    }
                }
            }
            Read::Text(_) => {
                let title = panel.preview_title.clone();
                panel.preview_loading = false;
                match reply.decode::<ReadText>() {
                    Ok(text) if !text.binary => {
                        panel.preview = Some(text_preview(
                            title,
                            text.language.unwrap_or_else(|| "text".into()),
                            text.text,
                            false,
                            text.truncated.then(|| {
                                format!(
                                    "Preview truncated · {}",
                                    byte_size(text.byte_size.unwrap_or_default())
                                )
                            }),
                        ))
                    }
                    Ok(_) => {
                        panel.preview_error = Some("Binary file. Use Open file to view it.".into())
                    }
                    Err(_) => {
                        panel.preview_error =
                            Some("Preview unavailable. Select the artifact to retry.".into())
                    }
                }
            }
            Read::Image(_) => {
                let title = panel.preview_title.clone();
                panel.preview_loading = false;
                match reply
                    .decode::<ReadImage>()
                    .ok()
                    .and_then(|p| data_image(&p.data_url))
                {
                    Some(image) => panel.preview = Some(Preview::Image { title, image }),
                    None => {
                        panel.preview_error =
                            Some("Image unavailable. Select the artifact to retry.".into())
                    }
                }
            }
            Read::Mutation => {
                panel.mutation = false;
                panel.confirm_revert = None;
                match reply.decode::<Stage>() {
                    Ok(v) if v.get("ok") != Some(&Value::Bool(false)) => {
                        panel.commit = None;
                        self.refresh_status_stack(pending.key, cx);
                        if pending.key == self.active {
                            self.refresh_right_sidebar(cx);
                        }
                    }
                    _ => {
                        panel.error = Some(
                            "Action failed. Your changes are still available; refresh and retry."
                                .into(),
                        )
                    }
                }
            }
            Read::Quota => {}
        }
        cx.notify();
    }
    fn select_right_artifact(&mut self, item: Artifact, cx: &mut Context<Self>) {
        let key = self.active;
        let sid = self
            .tile()
            .session
            .as_ref()
            .map(|s| s.session_id.clone())
            .unwrap_or_default();
        let cwd = self.tile().cwd.clone();
        let panel = self.right_sidebar.panels.entry(key).or_default();
        panel.selected = Some(item.id.clone());
        panel.preview_title = item.title.clone();
        panel.file_path = None;
        panel.preview_error = None;
        panel.preview_loading = false;
        panel.preview = None;
        let revision = panel.revision;
        let is_image = matches!(&item.output, Output::Image(_));
        match item.output {
            Output::Code { language, text } => {
                panel.preview = Some(text_preview(item.title, language, text, false, None))
            }
            Output::Metric(value) => {
                panel.preview = Some(Preview::Metric {
                    title: item.title,
                    value,
                })
            }
            Output::Image(path) if path.starts_with("data:") => {
                panel.preview = data_image(&path).map(|image| Preview::Image {
                    title: item.title,
                    image,
                });
                if panel.preview.is_none() {
                    panel.preview_error = Some("Unsupported image format.".into());
                }
            }
            Output::File(path) | Output::Image(path) => {
                let image = is_image;
                let relative = !path.starts_with(['/', '~'])
                    && !path.contains("://")
                    && path.as_bytes().get(1) != Some(&b':');
                let resolved = if relative {
                    cwd.map(|cwd| format!("{cwd}/{}", path.trim_start_matches("./")))
                        .unwrap_or(path.clone())
                } else {
                    path.clone()
                };
                panel.file_path = Some(resolved.clone());
                if image && path.starts_with("https://") {
                    panel.preview = Some(Preview::Image {
                        title: item.title,
                        image: path.into(),
                    });
                } else if path.starts_with("https://") || path.starts_with("http://") {
                    panel.preview = Some(Preview::File {
                        title: item.title,
                        path,
                    });
                } else {
                    panel.preview = Some(Preview::File {
                        title: item.title,
                        path: resolved.clone(),
                    });
                    panel.preview_loading = true;
                    let pending = Pending {
                        key,
                        revision,
                        read: if image {
                            Read::Image(item.id)
                        } else {
                            Read::Text(item.id)
                        },
                    };
                    let accepted = if image {
                        self.call(
                            Operation::RightSidebar(pending),
                            ReadImage {
                                path: resolved,
                                session_id: sid,
                            },
                            cx,
                        )
                    } else {
                        self.call(
                            Operation::RightSidebar(pending),
                            ReadText {
                                path: resolved,
                                session_id: sid,
                            },
                            cx,
                        )
                    };
                    if !accepted {
                        let panel = self.right_sidebar.panels.get_mut(&key).unwrap();
                        panel.preview_loading = false;
                        panel.preview_error = Some("Reconnect to load this preview.".into());
                    }
                }
            }
        }
        cx.notify();
    }
    fn select_right_diff(&mut self, path: String, cx: &mut Context<Self>) {
        let key = self.active;
        let Some(panel) = self.right_sidebar.panels.get_mut(&key) else {
            return;
        };
        panel.selected = Some(path.clone());
        panel.confirm_revert = None;
        panel.file_path = None;
        panel.preview = None;
        panel.preview_error = None;
        panel.preview_loading = true;
        let pending = Pending {
            key,
            revision: panel.revision,
            read: Read::Diff(path.clone()),
        };
        let cwd = panel.cwd.clone();
        if !self.call(
            Operation::RightSidebar(pending),
            GitDiff {
                path: cwd,
                file: path,
            },
            cx,
        ) {
            let panel = self.right_sidebar.panels.get_mut(&key).unwrap();
            panel.preview_loading = false;
            panel.preview_error = Some("Reconnect to load this diff.".into());
        }
        cx.notify();
    }
    fn right_mutation(&mut self, action: &'static str, file: String, cx: &mut Context<Self>) {
        let key = self.active;
        if self.tile().running {
            return;
        }
        let Some(panel) = self.right_sidebar.panels.get_mut(&key) else {
            return;
        };
        if panel.mutation || panel.loading {
            return;
        }
        let message = panel
            .commit
            .as_ref()
            .map(|editor| editor.read(cx).text.trim().to_owned())
            .unwrap_or_default();
        if action == "commit" && message.is_empty() {
            return;
        }
        if action == "revert" && panel.confirm_revert.as_deref() != Some(&file) {
            return;
        }
        panel.mutation = true;
        panel.error = None;
        let pending = Pending {
            key,
            revision: panel.revision,
            read: Read::Mutation,
        };
        let path = panel.cwd.clone();
        let operation = Operation::RightSidebar(pending);
        let accepted = match action {
            "stage" => self.call(operation, Stage { path, file }, cx),
            "revert" => self.call(operation, Revert { path, file }, cx),
            _ => self.call(
                operation,
                Commit {
                    path,
                    message,
                    push: false,
                },
                cx,
            ),
        };
        if !accepted {
            let panel = self.right_sidebar.panels.get_mut(&key).unwrap();
            panel.mutation = false;
            panel.error = Some("Reconnect before changing the repository.".into());
        }
        cx.notify();
    }
    pub fn drag_right_sidebar(&mut self, position: Pixels, cx: &mut Context<Self>) {
        if let Some((start, width)) = self.right_sidebar.drag {
            self.right_sidebar.prefs.width =
                (width + f32::from(start - position)).clamp(280., 640.);
            cx.notify();
        }
    }
    pub fn finish_right_sidebar_drag(&mut self) {
        if self.right_sidebar.drag.take().is_some() {
            self.right_sidebar.save();
        }
    }
    pub fn right_sidebar_panel(
        &self,
        palette: Palette,
        available: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.right_sidebar;
        let width = state.width(available);
        let open = state.prefs.open;
        if !open && state.animation.is_none() {
            return div().into_any_element();
        }
        let mut panel = column()
            .id("right-sidebar")
            .relative()
            .w(px(width))
            .flex_none()
            .min_h_0()
            .overflow_hidden()
            .border_l_1()
            .border_color(palette.hairline)
            .bg(palette.sidebar)
            .children(probe::region(&self.probe, "rightbar-panel", None))
            .on_click(cx.listener(|app, _, window, cx| {
                let editing_commit = app
                    .right_sidebar
                    .panels
                    .get(&app.active)
                    .and_then(|p| p.commit.as_ref())
                    .is_some_and(|e| e.read(cx).focus.is_focused(window));
                if !editing_commit && app.right_sidebar.prefs.tab != RightTab::Routines {
                    app.focus.focus(window);
                }
            }));
        let tab = state.prefs.tab;
        let fit = HeaderFit::for_width(width);
        let tight = fit != HeaderFit::Labels;
        panel = panel.child(
            row()
                .w_full()
                .h(px(48.))
                .px(px(if tight { 6. } else { 12. }))
                .gap(px(if tight { 1. } else { 4. }))
                .flex_none()
                .children(RightTab::ALL.into_iter().map(|(target, label, icon, id)| {
                    let ink = if tab == target {
                        palette.ink
                    } else {
                        palette.muted
                    };
                    let tab_button = if fit == HeaderFit::Icons {
                        button(id, "", palette)
                            .h(px(32.))
                            .w(px(32.))
                            .px_0()
                            .justify_center()
                            .child(theme::icon(icon, "", ink, 16., true))
                            .tooltip(crate::shell_widgets::tooltip(label, palette))
                    } else {
                        button(id, label, palette)
                            .h(px(32.))
                            .px(px(if tight { 4. } else { 8. }))
                            .text_size(px(if tight { 12. } else { 14. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                    };
                    tab_button
                        .flex_none()
                        .when(tab == target, |b| b.bg(palette.ink.opacity(0.045)))
                        .children(probe::region(&self.probe, id, None))
                        .on_click(
                            cx.listener(move |app, _, _, cx| app.open_right_sidebar(target, cx)),
                        )
                }))
                .child(div().flex_1())
                .when(tab == RightTab::Changes, |header| {
                    let refresh = if tight {
                        right_icon("rightbar-refresh", "retry", "Refresh changes", palette, cx)
                    } else {
                        button("rightbar-refresh", "Refresh", palette).text_size(px(12.))
                    };
                    header.child(
                        refresh
                            .children(probe::region(&self.probe, "rightbar-refresh", None))
                            .on_click(cx.listener(|app, _, _, cx| app.refresh_right_sidebar(cx))),
                    )
                })
                .when(tab == RightTab::Quota, |header| {
                    header.child(
                        right_icon(
                            "rightbar-quota-refresh",
                            "retry",
                            "Refresh quota",
                            palette,
                            cx,
                        )
                        .children(probe::region(&self.probe, "rightbar-quota-refresh", None))
                        .on_click(cx.listener(|app, _, _, cx| app.refresh_right_quota(true, cx))),
                    )
                })
                .child(
                    right_icon(
                        "rightbar-close",
                        "chevron-right",
                        if cfg!(target_os = "macos") {
                            "Close right sidebar · ⌘ Shift D"
                        } else {
                            "Close right sidebar · Ctrl Shift D"
                        },
                        palette,
                        cx,
                    )
                    .children(probe::region(&self.probe, "rightbar-close", None))
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_right_sidebar(cx))),
                ),
        );
        let data = if tab == RightTab::Routines {
            None
        } else {
            state.panels.get(&self.active)
        };
        if self.is_home(self.tile()) && !self.home_has_room() {
            panel = panel.child(
                div().flex_none().px(px(12.)).pb(px(8.)).child(
                    button("home-expand", "Catch up", palette)
                        .relative()
                        .w_full()
                        .justify_center()
                        .border_color(palette.line)
                        .text_color(palette.ink)
                        .children(probe::region(&self.probe, "home-expand", None))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.fullscreen_tile(cx);
                            app.home_mark_seen(cx);
                        })),
                ),
            );
        }
        panel = panel.when(tab != RightTab::Routines, |panel| {
            panel.child(
                muted(self.tile().title.clone(), palette)
                    .text_size(px(12.))
                    .px(px(20.))
                    .pb(px(14.))
                    .line_clamp(1)
                    .flex_none(),
            )
        });
        panel = panel.child(div().h(px(1.)).flex_none().bg(palette.line));
        panel = match tab {
            RightTab::Artifacts => panel.child(self.right_artifacts(palette, data, cx)),
            RightTab::Changes => panel.child(self.right_changes(palette, data, cx)),
            RightTab::Routines => panel.when(self.visible_page().is_none(), |panel| {
                panel.child(self.routines_panel(false, palette, cx))
            }),
            RightTab::Praxis => panel.child(self.right_praxis(palette, cx)),
            RightTab::Quota => panel.child(self.right_quota(palette)),
        };
        // Previews belong to the chat tabs; Quota has none.
        if let Some(data) = data.filter(|_| tab != RightTab::Quota) {
            if data.preview_loading {
                panel = panel.child(muted("Loading preview…", palette).p(px(20.)));
            }
            if let Some(error) = &data.preview_error {
                panel = panel.child(
                    muted(error.clone(), palette)
                        .children(probe::region(&self.probe, "rightbar-preview-error", None))
                        .p(px(20.))
                        .text_color(palette.error),
                );
            }
            if let Some(preview) = &data.preview {
                panel = panel.child(self.right_preview(preview, palette, cx));
            }
        }
        panel
            .child(
                div()
                    .id("rightbar-sash")
                    .absolute()
                    .left(px(-3.))
                    .top_0()
                    .bottom_0()
                    .w(px(7.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .children(probe::region(&self.probe, "rightbar-sash", None))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|app, event: &MouseDownEvent, _, cx| {
                            app.right_sidebar.animation = None;
                            app.right_sidebar.drag =
                                Some((event.position.x, app.right_sidebar.prefs.width));
                            cx.stop_propagation();
                        }),
                    ),
            )
            .into_any_element()
    }
    fn open_right_file(&mut self, path: &str, reveal: bool, cx: &mut Context<Self>) {
        if path.starts_with("https://") || path.starts_with("http://") {
            cx.open_url(path);
        } else if self.launch.remote.is_some() {
            self.right_sidebar
                .panels
                .entry(self.active)
                .or_default()
                .preview_error =
                Some("This file lives on the connected machine. Use its inline preview.".into());
        } else if reveal {
            cx.reveal_path(std::path::Path::new(path));
        } else {
            cx.open_with_system(std::path::Path::new(path));
        }
        cx.notify();
    }
}
fn right_icon(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    palette: Palette,
    _: &mut Context<Workspace>,
) -> Stateful<Div> {
    button(id, "", palette)
        .size(px(28.))
        .px_0()
        .justify_center()
        .child(theme::icon(icon, "›", palette.muted, 16., true))
        .tooltip(crate::shell_widgets::tooltip(label, palette))
}

#[cfg(test)]
mod tests {
    use super::{Panel, State};

    #[test]
    fn disconnect_releases_pending_reads_and_mutations_for_explicit_retry() {
        let mut state = State::default();
        state.panels.insert(
            7,
            Panel {
                revision: 12,
                loading: true,
                mutation: true,
                preview_loading: true,
                confirm_revert: Some("src/main.rs".into()),
                ..Default::default()
            },
        );
        state.disconnect();
        let panel = &state.panels[&7];
        assert_eq!(panel.revision, 13);
        assert!(!panel.loading && !panel.mutation && !panel.preview_loading);
        assert!(panel.confirm_revert.is_none());
        assert!(panel.error.as_deref().unwrap().contains("Refresh"));
        assert!(panel.preview_error.is_some());
    }
}
