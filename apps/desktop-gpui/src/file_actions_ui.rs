//! A delivered file's actions, the same wherever it shows (its chat card, the file viewer):
//! read it here, open it with the computer's own app, save a copy, show it in its folder,
//! copy its path. A file on the connected machine (the gateway's host, when
//! this window runs elsewhere) is fetched through the gateway's authenticated file route
//! (`/api/fs/read-data-url`, the route previews already use) before it opens or saves here.
use super::*;
use crate::transcript_selection::FileVerb;
use std::path::Path;

/// The right-click menu of a file card.
pub(crate) struct FileMenu {
    tile: u64,
    path: String,
    at: Point<Pixels>,
    /// Opened from the file viewer, which needs no "View".
    in_viewer: bool,
}

/// A short line about a file action ("Saved to Downloads", "This file is no longer there").
pub(crate) struct FileNotice {
    text: String,
    error: bool,
    at: Instant,
}
const NOTICE_FOR: Duration = Duration::from_secs(4);

/// What a fetched copy is for.
#[derive(Clone, Debug)]
pub(crate) enum Fetched {
    Open,
    Save,
}

/// The menu's rows: (verb, label, icon, probe id). Show in folder only for a file on this computer.
fn menu_rows(
    local: bool,
    view: FileView,
    in_viewer: bool,
) -> Vec<(FileVerb, &'static str, &'static str, &'static str)> {
    let mut rows = Vec::new();
    if view != FileView::External && !in_viewer {
        rows.push((FileVerb::Preview, "View", "eye", "file-menu-preview"));
    }
    rows.push((
        FileVerb::OpenWithApp,
        "Open with default app",
        "arrow-right",
        "file-menu-open",
    ));
    rows.push((FileVerb::SaveAs, "Save as…", "download", "file-menu-save"));
    if local {
        rows.push((
            FileVerb::Reveal,
            "Show in folder",
            "folder",
            "file-menu-reveal",
        ));
    }
    rows.push((FileVerb::CopyPath, "Copy path", "copy", "file-menu-copy"));
    rows
}

/// Journeys only (`HERMES_GPUI_PARITY_FIXTURE`): files act as if they were on another machine
/// (`PARITY_FILES_REMOTE`), Save as… writes into `PARITY_SAVE_DIR` without a dialog, and the
/// system is never asked to open anything (what would open is recorded instead).
fn parity(name: &str) -> Option<String> {
    (std::env::var("HERMES_GPUI_PARITY_FIXTURE").as_deref() == Ok("1"))
        .then(|| std::env::var(name).ok())
        .flatten()
        .filter(|value| !value.is_empty())
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Where Save as… starts: Downloads when there is one.
fn downloads() -> PathBuf {
    let home = home().unwrap_or_else(std::env::temp_dir);
    let downloads = home.join("Downloads");
    if downloads.is_dir() { downloads } else { home }
}

impl Workspace {
    /// Whether files the chat names live on this computer (the gateway runs here).
    pub(crate) fn files_are_local(&self) -> bool {
        self.launch.remote.is_none() && parity("PARITY_FILES_REMOTE").is_none()
    }

    /// Hands a file on this computer to the system: its app, or its folder.
    fn system_open(&mut self, path: &Path, reveal: bool, cx: &mut Context<Self>) {
        if std::env::var("HERMES_GPUI_PARITY_FIXTURE").as_deref() == Ok("1") {
            self.file_viewer.file_opened = Some((path.display().to_string(), reveal));
        } else if reveal {
            cx.reveal_path(path);
        } else {
            cx.open_with_system(path);
        }
    }

    /// A chat's path as this computer or the gateway should read it.
    fn file_target(&self, tile: u64, path: &str) -> String {
        let path = path.trim().trim_matches(['"', '\'', '`']);
        let path = path.strip_prefix("file://localhost").unwrap_or(path);
        let path = path.strip_prefix("file://").unwrap_or(path);
        let cwd = self.tile_ref(tile).and_then(|t| t.cwd.clone());
        let resolved = resolve(path, cwd.as_deref());
        match (self.files_are_local(), resolved.strip_prefix("~/")) {
            (true, Some(rest)) => {
                home().map_or(resolved.clone(), |h| h.join(rest).display().to_string())
            }
            _ => resolved,
        }
    }

    pub(crate) fn file_notice_shown(&self) -> bool {
        self.file_viewer.file_notice.is_some()
    }

    pub(crate) fn file_notice(
        &mut self,
        text: impl Into<String>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        let at = Instant::now();
        self.file_viewer.file_notice = Some(FileNotice {
            text: text.into(),
            error,
            at,
        });
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            let _ = app.update(cx, |app, cx| {
                if app
                    .file_viewer
                    .file_notice
                    .as_ref()
                    .is_some_and(|n| n.at == at)
                {
                    app.file_viewer.file_notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Every file action, from a chat card, its menu or a preview.
    pub(crate) fn file_verb(
        &mut self,
        tile: u64,
        path: String,
        verb: FileVerb,
        cx: &mut Context<Self>,
    ) {
        if !matches!(verb, FileVerb::Menu(_)) {
            self.file_viewer.file_menu = None;
        }
        let web = path.starts_with("https://") || path.starts_with("http://");
        let target = self.file_target(tile, &path);
        let local = self.files_are_local();
        match verb {
            FileVerb::Read if opens_in_app(&path) => {
                return self.file_verb(tile, path, FileVerb::OpenWithApp, cx);
            }
            FileVerb::Read | FileVerb::Preview => self.open_artifact(tile, path, cx),
            FileVerb::Menu(at) => return self.open_file_menu(tile, path, at, false, cx),
            FileVerb::CopyPath => {
                cx.write_to_clipboard(ClipboardItem::new_string(target));
                self.file_notice("Path copied", false, cx);
            }
            FileVerb::OpenWithApp | FileVerb::SaveAs if web => cx.open_url(&path),
            FileVerb::Reveal if local && !web => {
                if Path::new(&target).exists() {
                    self.system_open(Path::new(&target), true, cx);
                } else {
                    self.file_notice(preview_refusal("not found"), true, cx);
                }
            }
            FileVerb::Reveal => {}
            FileVerb::OpenWithApp if local => {
                if Path::new(&target).is_file() {
                    self.system_open(Path::new(&target), false, cx);
                } else {
                    self.file_notice(preview_refusal("not found"), true, cx);
                }
            }
            FileVerb::OpenWithApp => {
                // Journeys keep the copy in the acceptance home, where they can check it.
                let root = match parity("PARITY_FILES_REMOTE") {
                    Some(_) => home().unwrap_or_default().join("fetched-files"),
                    None => std::env::temp_dir().join("pantheon-files"),
                };
                let copy = fetched_copy(&root, &target);
                self.fetch_file(tile, target, Fetched::Open, copy, cx);
            }
            FileVerb::SaveAs => {
                let name = file_name(&target);
                if let Some(dir) = parity("PARITY_SAVE_DIR") {
                    let dest = home().unwrap_or_default().join(dir).join(&name);
                    if local {
                        self.save_local_copy(&target, &dest, cx);
                    } else {
                        self.fetch_file(tile, target, Fetched::Save, dest, cx);
                    }
                    return cx.notify();
                }
                let chosen = cx.prompt_for_new_path(&downloads(), Some(&name));
                cx.spawn(async move |app, cx| {
                    let Ok(Ok(Some(dest))) = chosen.await else {
                        return;
                    };
                    let _ = app.update(cx, |app, cx| {
                        if local {
                            app.save_local_copy(&target, &dest, cx);
                        } else {
                            app.fetch_file(tile, target, Fetched::Save, dest, cx);
                        }
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    pub(crate) fn open_file_menu(
        &mut self,
        tile: u64,
        path: String,
        at: Point<Pixels>,
        in_viewer: bool,
        cx: &mut Context<Self>,
    ) {
        self.file_viewer.file_menu = Some(FileMenu {
            tile,
            path,
            at,
            in_viewer,
        });
        cx.notify();
    }

    fn save_local_copy(&mut self, source: &str, dest: &Path, cx: &mut Context<Self>) {
        let copied = dest
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(source, dest));
        match copied {
            Ok(_) => self.file_notice(format!("Saved {}", saved_where(dest)), false, cx),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !Path::new(source).exists() => {
                self.file_notice(preview_refusal("not found"), true, cx)
            }
            Err(_) => self.file_notice(
                "Could not save the file there. Choose another folder.",
                true,
                cx,
            ),
        }
    }

    /// Reads a file on the connected machine through the gateway, then opens or saves it here.
    fn fetch_file(
        &mut self,
        tile: u64,
        path: String,
        why: Fetched,
        dest: PathBuf,
        cx: &mut Context<Self>,
    ) {
        // A file opened from Artifacts is read through the thread that made it.
        let session_id = match self.artifacts.gallery.thread_of(&path) {
            Some(thread) => thread.to_owned(),
            None => self
                .tile_ref(tile)
                .and_then(|t| t.session.as_ref().map(|s| s.session_id.clone()))
                .unwrap_or_default(),
        };
        if self.call(
            Operation::Files(Read::Fetch { why, dest }),
            ReadImage { path, session_id },
            cx,
        ) {
            self.file_notice("Getting the file from the connected machine…", false, cx);
        } else {
            self.file_notice("Reconnect to get this file.", true, cx);
        }
    }

    pub(super) fn file_fetched(
        &mut self,
        why: Fetched,
        dest: PathBuf,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let bytes = match reply.decode::<ReadImage>() {
            Ok(preview) => data_url_bytes(&preview.data_url),
            Err(reason) => return self.file_notice(preview_refusal(&reason), true, cx),
        };
        let Some(bytes) = bytes else {
            return self.file_notice(preview_refusal(""), true, cx);
        };
        let written = dest
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&dest, bytes));
        match (written, why) {
            (Err(_), _) => self.file_notice(
                "Could not save the file there. Choose another folder.",
                true,
                cx,
            ),
            (Ok(()), Fetched::Open) => {
                self.file_viewer.file_notice = None;
                self.system_open(&dest, false, cx);
                cx.notify();
            }
            (Ok(()), Fetched::Save) => {
                self.file_notice(format!("Saved {}", saved_where(&dest)), false, cx)
            }
        }
    }

    /// The file card menu and the action notice, above everything else.
    pub(crate) fn file_layer(&self, palette: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut layer = Vec::new();
        if let Some(menu) = &self.file_viewer.file_menu {
            let (tile, path) = (menu.tile, menu.path.clone());
            let web = path.starts_with("https://") || path.starts_with("http://");
            let rows = menu_rows(
                self.files_are_local() && !web,
                file_view(&path),
                menu.in_viewer,
            );
            let in_viewer = menu.in_viewer;
            layer.push(
                anchored()
                    .position(menu.at)
                    .anchor(Corner::TopLeft)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        column()
                            .id("file-menu")
                            .relative()
                            .occlude()
                            .min_w(px(210.))
                            .py(px(4.))
                            .bg(palette.elevated)
                            .border_1()
                            .border_color(palette.line)
                            .rounded(px(8.))
                            .font_family("Geist")
                            .text_size(crate::theme::scaled(13.))
                            .text_color(palette.ink)
                            .children(probe::region(&self.probe, "file-menu", None))
                            .on_mouse_down_out(cx.listener(move |app, _, _, cx| {
                                if app.file_viewer.file_menu.take().is_some() {
                                    cx.notify();
                                    // Over the viewer this press only puts the menu away.
                                    if in_viewer {
                                        cx.stop_propagation();
                                    }
                                }
                            }))
                            .child(
                                muted(file_name(&path), palette)
                                    .px(px(12.))
                                    .pt(px(4.))
                                    .pb(px(6.))
                                    .text_size(crate::theme::scaled(11.5))
                                    .truncate(),
                            )
                            .children(rows.into_iter().map(|(verb, label, icon, id)| {
                                let path = path.clone();
                                row()
                                    .id(id)
                                    .relative()
                                    .h(px(32.))
                                    .mx(px(4.))
                                    .px(px(8.))
                                    .gap(px(10.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(move |r| r.bg(palette.hover))
                                    .children(probe::region(&self.probe, id, None))
                                    .child(crate::icons::icon(icon, palette.muted, 15.))
                                    .child(label)
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        cx.stop_propagation();
                                        app.file_verb(tile, path.clone(), verb, cx);
                                    }))
                            })),
                    )
                    .into_any_element(),
            );
        }
        if let Some(notice) = &self.file_viewer.file_notice {
            layer.push(
                // Bottom right, above the status bar: clear of the composer and its controls.
                div()
                    .absolute()
                    .bottom(px(48.))
                    .right(px(16.))
                    .child(
                        row()
                            .id("file-notice")
                            .relative()
                            .occlude()
                            .max_w(px(460.))
                            .px(px(16.))
                            .py(px(8.))
                            .gap(px(8.))
                            .rounded(px(18.))
                            .bg(palette.elevated)
                            .border_1()
                            .border_color(palette.line)
                            .font_family("Geist")
                            .text_size(crate::theme::scaled(12.5))
                            .text_color(palette.ink)
                            .children(probe::region(&self.probe, "file-notice", None))
                            .child(div().size(px(6.)).flex_none().rounded_full().bg(
                                if notice.error {
                                    palette.error
                                } else {
                                    palette.online
                                },
                            ))
                            .child(div().min_w_0().truncate().child(notice.text.clone())),
                    )
                    .into_any_element(),
            );
        }
        layer
    }

    /// For journeys: the file menu, the notice, and what the viewer has open.
    pub(crate) fn file_observation(&self, window: &Window) -> Value {
        let state = &self.file_viewer;
        let open = state.open.as_ref();
        let preview = open
            .and_then(|open| open.preview.as_ref())
            .map(|preview| match preview {
                Preview::Text { language, .. } => language.as_str(),
                Preview::Markdown { .. } => "markdown",
                Preview::Image(_) => "image",
                Preview::Metric(_) => "metric",
                Preview::File(_) => "file",
                Preview::Video => "video",
            });
        serde_json::json!({
            "menu": state.file_menu.as_ref().map(|m| &m.path),
            "notice": state.file_notice.as_ref().map(|n| (&n.text, n.error)),
            "viewer": open.is_some(),
            "focused": state.focus.is_focused(window),
            "selected": open.map(|open| &open.id),
            "preview": preview,
            "previewLoading": open.is_some_and(|open| open.loading),
            "previewError": open.and_then(|open| open.error.as_ref()),
            "opened": state.file_opened,
        })
    }
}

/// "to Downloads as notes.md" in plain words.
fn saved_where(dest: &Path) -> String {
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match dest.parent().and_then(Path::file_name) {
        Some(folder) => format!("{name} to {}", folder.to_string_lossy()),
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use super::{FileView, Path, menu_rows, saved_where};

    #[test]
    fn the_menu_offers_what_this_computer_can_do() {
        let labels = |local, view| {
            menu_rows(local, view, false)
                .into_iter()
                .map(|r| r.1)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(true, FileView::Markdown),
            [
                "View",
                "Open with default app",
                "Save as…",
                "Show in folder",
                "Copy path"
            ]
        );
        // A file on the connected machine has no folder here.
        assert!(!labels(false, FileView::Text).contains(&"Show in folder"));
        // A PDF opens with its app; the viewer could only describe it.
        assert!(!labels(true, FileView::External).contains(&"View"));
        // The viewer already shows it.
        assert!(
            !menu_rows(true, FileView::Text, true)
                .iter()
                .any(|r| r.1 == "View")
        );
        assert_eq!(
            saved_where(Path::new("/home/u/Downloads/a b.md")),
            "a b.md to Downloads"
        );
    }
}
