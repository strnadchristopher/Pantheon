//! One picture over the whole window: aspect-fit and centred on a dark scrim, with
//! Download and Close. It paints above the window root, outside the `Workspace` key
//! context and occluding everything behind it, so clicks, scrolls and shortcuts never
//! reach the panes. A press anywhere but the picture or its controls closes it.
use super::Workspace;
use crate::{composer_ui::hint, probe, theme::Palette, ui::button};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::gateway::Mode;
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Room for the controls above the picture, mirrored below so it stays centred.
const BAR: f32 = 64.;
const MARGIN: f32 = 32.;

pub struct Viewer {
    focus: FocusHandle,
    open: Option<Open>,
    /// Bumped on every open and close, so late decodes and saves find their viewer gone.
    serial: u64,
    /// Where the last save went; offered first next time.
    directory: Option<PathBuf>,
}

struct Open {
    name: String,
    /// The original bytes: what Download writes.
    image: Arc<Image>,
    frames: Option<Arc<RenderImage>>,
    focus_pending: bool,
    restore: Option<FocusHandle>,
    saving: bool,
    status: Option<Result<String, String>>,
}

impl Viewer {
    pub fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            open: None,
            serial: 0,
            directory: None,
        }
    }
}

impl Workspace {
    pub(crate) fn open_image_viewer(
        &mut self,
        name: String,
        image: Arc<Image>,
        frames: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        let viewer = &mut self.image_viewer;
        viewer.serial += 1;
        let serial = viewer.serial;
        let decode = frames.is_none().then(|| image.clone());
        // Reopening over an open viewer keeps the focus it will give back.
        let restore = viewer.open.take().and_then(|open| open.restore);
        viewer.open = Some(Open {
            name,
            image,
            frames,
            focus_pending: true,
            restore,
            saving: false,
            status: None,
        });
        if let Some(image) = decode {
            let renderer = cx.svg_renderer();
            let task = cx.background_spawn(async move {
                image
                    .to_image_data(renderer)
                    .ok()
                    .filter(|frames| frames.frame_count() > 0)
            });
            cx.spawn(async move |app, cx| {
                let frames = task.await;
                let _ = app.update(cx, |app, cx| {
                    if app.image_viewer.serial == serial
                        && let Some(open) = app.image_viewer.open.as_mut()
                    {
                        match frames {
                            Some(frames) => open.frames = Some(frames),
                            None => open.status = Some(Err("This image could not be shown".into())),
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Closes the viewer and gives focus back; false when it was not open.
    pub(crate) fn close_image_viewer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = self.image_viewer.open.take() else {
            return false;
        };
        self.image_viewer.serial += 1;
        open.restore
            .unwrap_or_else(|| self.focus.clone())
            .focus(window);
        cx.notify();
        true
    }

    /// Save As through the platform chooser, which confirms any replacement. The
    /// rendered fixture reads its choice from a private manifest instead.
    fn save_viewed_image(&mut self, cx: &mut Context<Self>) {
        let fixture = matches!(self.launch.mode, Mode::Fixture { .. })
            .then(|| {
                self.state_dir
                    .as_ref()?
                    .parent()
                    .map(|private| private.join("image-save.json"))
            })
            .flatten()
            .and_then(|manifest| std::fs::read(manifest).ok())
            .and_then(|bytes| serde_json::from_slice::<Option<PathBuf>>(&bytes).ok());
        let directory = self
            .image_viewer
            .directory
            .clone()
            .unwrap_or_else(default_directory);
        let serial = self.image_viewer.serial;
        let Some(open) = self.image_viewer.open.as_mut().filter(|open| !open.saving) else {
            return;
        };
        open.saving = true;
        open.status = None;
        let image = open.image.clone();
        let name = suggested_name(&open.name, image.format());
        let native = fixture
            .is_none()
            .then(|| cx.prompt_for_new_path(&directory, Some(&name)));
        cx.spawn(async move |app, cx| {
            let choice = match (fixture, native) {
                (Some(choice), _) => Ok(choice),
                (None, Some(picker)) => match picker.await {
                    Ok(Ok(path)) => Ok(path),
                    _ => Err("Could not open the save dialog".to_owned()),
                },
                (None, None) => Ok(None),
            };
            let result = match choice {
                Ok(Some(path)) => Some(
                    cx.background_executor()
                        .spawn(async move {
                            write_replacing(&path, image.bytes())
                                .map(|()| path)
                                .map_err(|error| format!("Could not save: {error}"))
                        })
                        .await,
                ),
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            };
            let _ = app.update(cx, |app, cx| {
                if let Some(Ok(path)) = &result {
                    app.image_viewer.directory = path.parent().map(Path::to_path_buf);
                }
                let status =
                    result.map(|saved| saved.map(|path| format!("Saved to {}", path.display())));
                match app.image_viewer.open.as_mut() {
                    Some(open) if app.image_viewer.serial == serial => {
                        open.saving = false;
                        open.status = status;
                    }
                    // Closed while saving: a failure must still be seen.
                    _ => {
                        if let Some(Err(error)) = status {
                            app.banner = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn image_viewer_state(&self, window: &Window) -> serde_json::Value {
        let Some(open) = &self.image_viewer.open else {
            return serde_json::Value::Null;
        };
        serde_json::json!({
            "name": open.name,
            "focused": self.image_viewer.focus.is_focused(window),
            "ready": open.frames.is_some(),
            "saving": open.saving,
            "saved": open.status.as_ref().and_then(|status| status.as_ref().ok()),
            "error": open.status.as_ref().and_then(|status| status.as_ref().err()),
        })
    }

    pub(crate) fn image_viewer_layer(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let focus = self.image_viewer.focus.clone();
        let open = self.image_viewer.open.as_mut()?;
        if open.focus_pending {
            open.focus_pending = false;
            open.restore = open.restore.take().or_else(|| window.focused(cx));
            let target = focus.clone();
            window.on_next_frame(move |window, _| target.focus(window));
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        let room = size(
            (viewport.width - px(2. * MARGIN)).max(px(1.)),
            (viewport.height - px(2. * BAR)).max(px(1.)),
        );
        let picture = open.frames.clone().map(|frames| {
            let natural = frames.size(0).map(|value| value.0.max(1) as f32);
            let scale = (room.width / px(natural.width)).min(room.height / px(natural.height));
            div()
                .id("image-viewer-picture")
                .relative()
                .flex_none()
                .w(px(natural.width * scale))
                .h(px(natural.height * scale))
                // Presses on the picture stay; only the scrim around it closes.
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(img(frames).size_full().object_fit(ObjectFit::Contain))
                .children(probe::region(&self.probe, "image-viewer-picture", None))
        });
        let loading = picture.is_none() && open.status.is_none();
        let name = SharedString::from(open.name.clone());
        let saving = open.saving;
        let status = open.status.clone();
        let ink = palette.ink;
        let controls = div()
            .absolute()
            .top(px(16.))
            .right(px(16.))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(6.))
            .child(
                div()
                    .id("image-viewer-controls")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(40.))
                    .pl(px(12.))
                    .pr(px(5.))
                    .rounded(px(8.))
                    .bg(palette.elevated)
                    .border_1()
                    .border_color(palette.line)
                    .text_size(crate::theme::scaled(13.))
                    .text_color(ink)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .max_w(px(320.))
                            .mr(px(6.))
                            .truncate()
                            .text_color(palette.muted)
                            .child(name),
                    )
                    .child(
                        button("image-viewer-download", "", palette)
                            .relative()
                            .gap(px(6.))
                            .when(saving, |button| button.opacity(0.6))
                            .child(crate::icons::icon("download", ink, 14.))
                            .child(if saving { "Saving…" } else { "Download" })
                            .children(probe::region(&self.probe, "image-viewer-download", None))
                            .on_click(cx.listener(|app, _, _, cx| app.save_viewed_image(cx))),
                    )
                    .child(
                        button("image-viewer-close", "", palette)
                            .relative()
                            .size(px(30.))
                            .px_0()
                            .justify_center()
                            .child(crate::icons::icon("close", ink, 14.))
                            .children(probe::region(&self.probe, "image-viewer-close", None))
                            .tooltip(move |_, cx| hint("Close (Esc)", palette, cx))
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.close_image_viewer(window, cx);
                            })),
                    ),
            )
            .children(status.map(|status| {
                let (color, text) = match status {
                    Ok(saved) => (palette.muted, saved),
                    Err(error) => (palette.error, error),
                };
                div()
                    .id("image-viewer-status")
                    .relative()
                    .max_w(px(480.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(palette.elevated)
                    .border_1()
                    .border_color(palette.line)
                    .text_size(crate::theme::scaled(12.))
                    .text_color(color)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(text)
                    .children(probe::region(&self.probe, "image-viewer-status", None))
            }));
        Some(
            div()
                .id("image-viewer")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(black().opacity(0.82))
                .occlude()
                .track_focus(&focus)
                .key_context("ImageViewer")
                .children(probe::region(&self.probe, "image-viewer", None))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, window, cx| {
                        app.close_image_viewer(window, cx);
                    }),
                )
                .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        app.close_image_viewer(window, cx);
                    }
                    cx.stop_propagation();
                }))
                .children(picture)
                .when(loading, |scrim| {
                    scrim.child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(white().opacity(0.72))
                            .child("Loading image…"),
                    )
                })
                .child(controls)
                .into_any_element(),
        )
    }
}

fn default_directory() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .map(|home| {
            let downloads = home.join("Downloads");
            if downloads.is_dir() { downloads } else { home }
        })
        .unwrap_or_else(std::env::temp_dir)
}

fn suggested_name(name: &str, format: ImageFormat) -> String {
    let name = name.trim();
    let name = if name.is_empty() { "Image" } else { name };
    if Path::new(name).extension().is_some() {
        return name.to_owned();
    }
    let ext = match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        _ => return name.to_owned(),
    };
    format!("{name}.{ext}")
}

/// Writes beside the target, then renames over it, so a failed save never leaves a
/// partial file in place of one the chooser agreed to replace.
fn write_replacing(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let Some(name) = path.file_name() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "choose a file name",
        ));
    };
    let directory = path.parent().unwrap_or(Path::new("."));
    let temp = directory.join(format!(
        ".{}.{}.part",
        name.to_string_lossy(),
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            std::fs::rename(&temp, path)
        });
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::{suggested_name, write_replacing};
    use gpui::ImageFormat;

    #[test]
    fn names_keep_their_extension_or_gain_the_format() {
        assert_eq!(suggested_name("shot.jpeg", ImageFormat::Png), "shot.jpeg");
        assert_eq!(
            suggested_name("Pasted image", ImageFormat::Png),
            "Pasted image.png"
        );
        assert_eq!(suggested_name("  ", ImageFormat::Webp), "Image.webp");
    }

    #[test]
    fn saving_writes_exact_bytes_and_replaces_only_through_a_rename() {
        let dir = std::env::temp_dir().join(format!("image-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        write_replacing(&path, b"first").unwrap();
        write_replacing(&path, &[0, 159, 255]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), [0, 159, 255]);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "no temp file left"
        );
        assert!(write_replacing(&dir.join("missing/a.png"), b"x").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
