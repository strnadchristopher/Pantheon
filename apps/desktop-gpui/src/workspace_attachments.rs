use super::{Operation, PastedImage, Tile, Workspace};
use crate::{
    composer_ui::hint,
    probe,
    theme::Palette,
    ui::{button, row},
};
use base64::Engine;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{gateway::Reply, wire::*};
use std::{io::Read, path::PathBuf};

const MAX_ATTACHMENT: u64 = 5 * 1024 * 1024;
/// The backend's decoded cap for `media.attach_bytes` (`_MEDIA_ATTACH_BYTES_MAX_BYTES`).
const MAX_MEDIA_ATTACHMENT: u64 = 64 * 1024 * 1024;
const MAX_ATTACHMENTS: usize = 8;

impl Workspace {
    pub(crate) fn pick_attachments(&mut self, key: u64, cx: &mut Context<Self>) {
        // Isolated rendered fixture supplies chooser results; production always opens the OS picker.
        if matches!(
            self.launch.mode,
            hermes_desktop_gpui::gateway::Mode::Fixture { .. }
        ) {
            let paths = self
                .state_dir
                .as_ref()
                .and_then(|state| state.parent())
                .map(|private| private.join("composer-files.json"))
                .and_then(|manifest| std::fs::read(manifest).ok())
                .and_then(|bytes| serde_json::from_slice::<Vec<PathBuf>>(&bytes).ok());
            if let Some(paths) = paths {
                self.attach_paths(key, paths, cx);
                return;
            }
        }
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        if tile.picking_attachments {
            return;
        }
        tile.picking_attachments = true;
        let owner = tile.draft.entity_id();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |app, cx| {
                let Some(tile) = app
                    .tile_mut(key)
                    .filter(|tile| tile.draft.entity_id() == owner)
                else {
                    return;
                };
                tile.picking_attachments = false;
                match result {
                    Ok(Ok(Some(paths))) => app.attach_paths(key, paths, cx),
                    Ok(Ok(None)) => {}
                    _ => {
                        tile.notice =
                            Some("Could not open the file picker. Try dropping files here.".into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn attach_paths(&mut self, key: u64, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let owner = tile.draft.entity_id();
        let room = MAX_ATTACHMENTS.saturating_sub(tile.images.len());
        if paths.len() > room {
            tile.notice = Some("Attach up to 8 files at a time".into());
        }
        let jobs: Vec<_> = paths
            .into_iter()
            .take(room)
            .map(|path| {
                tile.next_image += 1;
                let id = tile.next_image;
                tile.images.push(PastedImage {
                    id,
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    ext: image_extension(&path),
                    bytes: Vec::new(),
                    staged: None,
                    reference: None,
                    error: None,
                    uploading: true,
                    source: Some(path.clone()),
                    preview: None,
                });
                (id, path)
            })
            .collect();
        let read = cx.background_executor().spawn(async move {
            jobs.into_iter()
                .map(|(id, path)| {
                    let (limit, limit_label) = if is_media_extension(image_extension(&path)) {
                        (MAX_MEDIA_ATTACHMENT, "64 MB")
                    } else {
                        (MAX_ATTACHMENT, "5 MB")
                    };
                    let bytes = std::fs::metadata(&path)
                        .map_err(|_| "Could not read this file".to_owned())
                        .and_then(|meta| {
                            if !meta.is_file() || meta.len() > limit {
                                return Err(format!("Choose a file smaller than {limit_label}"));
                            }
                            let mut bytes = Vec::new();
                            std::fs::File::open(path)
                                .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
                                .map_err(|_| "Could not read this file".to_owned())?;
                            if bytes.is_empty() || bytes.len() as u64 > limit {
                                return Err(format!(
                                    "Choose a nonempty file smaller than {limit_label}"
                                ));
                            }
                            Ok(bytes)
                        });
                    (id, bytes)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = read.await;
            let _ = this.update(cx, |app, cx| {
                let Some(tile) = app
                    .tile_mut(key)
                    .filter(|tile| tile.draft.entity_id() == owner)
                else {
                    return;
                };
                for (id, result) in results {
                    if let Some(image) = tile.images.iter_mut().find(|image| image.id == id) {
                        image.uploading = false;
                        match result {
                            Ok(bytes) => {
                                image.preview = PastedImage::preview_of(image.ext, &bytes);
                                image.bytes = bytes;
                            }
                            Err(reason) => image.error = Some(reason),
                        }
                    }
                }
                app.stage_attachment(key, None, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn stage_attachment(
        &mut self,
        key: u64,
        continuation: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tile) = self.tile_ref(key) else {
            return false;
        };
        if tile.staging {
            return false;
        }
        let Some(session) = tile.session.as_ref() else {
            return false;
        };
        let Some(image) = tile.images.iter().find(|image| {
            image.staged.is_none()
                && image.reference.is_none()
                && !image.uploading
                && image.error.is_none()
        }) else {
            return false;
        };
        let id = image.id;
        let session_id = session.session_id.clone();
        let content_base64 = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
        let sent = if image.ext.is_empty() {
            self.call(
                Operation::StageFile(key, id, continuation),
                StageFile {
                    session_id,
                    data_url: format!("data:application/octet-stream;base64,{content_base64}"),
                    name: image.name.clone(),
                },
                cx,
            )
        } else if is_media_extension(image.ext) {
            // Audio files and videos reach the model natively; the reply has the same shape as an image's.
            self.call(
                Operation::StageImage(key, id, continuation),
                StageMedia {
                    session_id,
                    content_base64,
                    ext: image.ext.to_owned(),
                    filename: image.name.clone(),
                },
                cx,
            )
        } else {
            self.call(
                Operation::StageImage(key, id, continuation),
                StageImage {
                    session_id,
                    content_base64,
                    ext: image.ext.to_owned(),
                },
                cx,
            )
        };
        if let Some(tile) = self.tile_mut(key) {
            tile.staging = sent;
            if let Some(image) = tile.images.iter_mut().find(|image| image.id == id) {
                image.uploading = sent;
                if !sent {
                    image.error = Some("Upload did not start".into());
                }
            }
        }
        sent
    }

    pub(super) fn attachment_staged(
        &mut self,
        key: u64,
        id: u64,
        continuation: Option<(String, bool)>,
        file: bool,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        tile.staging = false;
        let Some(image) = tile.images.iter_mut().find(|image| image.id == id) else {
            return;
        };
        image.uploading = false;
        let result = if file {
            reply
                .decode::<StageFile>()
                .map(|staged| image.reference = Some(staged.ref_text))
        } else {
            reply
                .decode::<StageImage>()
                .map(|staged| image.staged = Some(staged.attachment(image.ext)))
        };
        match result {
            Ok(()) => {
                if tile
                    .notice
                    .as_deref()
                    .is_some_and(|notice| notice.starts_with("Attachment upload failed"))
                {
                    tile.notice = None;
                }
                if let Some((text, typed)) = continuation {
                    self.submit_text(key, text, typed, cx);
                } else {
                    if !self.stage_attachment(key, None, cx) {
                        self.drain_outbox(key, false, cx);
                    }
                }
            }
            Err(reason) => {
                image.error = Some(reason);
                tile.notice = Some("Attachment upload failed · retry or remove the file".into());
                if let Some(send) = &mut tile.optimistic {
                    send.fail(false);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn attachment_chips(
        &self,
        tile: &Tile,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = tile.key;
        row()
            .flex_wrap()
            .gap(px(6.))
            .children(tile.images.iter().map(|image| {
                if let Some(preview) = &image.preview {
                    return self.attachment_thumbnail(key, image, preview.clone(), palette, cx);
                }
                let id = image.id;
                let status = if image.error.is_some() {
                    " · Retry"
                } else if image.uploading {
                    " · Uploading…"
                } else if image.staged.is_some() || image.reference.is_some() {
                    ""
                } else {
                    " · Ready to send"
                };
                let error = image.error.clone();
                row()
                    .rounded(px(6.))
                    .bg(palette.ink.opacity(0.04))
                    .border_1()
                    .border_color(palette.line.opacity(0.5))
                    .gap(px(2.))
                    .child(
                        button(
                            ("attachment", id as usize),
                            format!("{}{status}", image.name),
                            palette,
                        )
                        .text_size(crate::theme::scaled(12.))
                        .text_color(if error.is_some() {
                            palette.error
                        } else {
                            palette.muted
                        })
                        .relative()
                        .children(probe::region(
                            &self.probe,
                            format!("composer-attachment-{id}"),
                            None,
                        ))
                        .tooltip(move |_, cx| {
                            hint(
                                error.clone().unwrap_or_else(|| "Attached file".into()),
                                palette,
                                cx,
                            )
                        })
                        .on_click(
                            cx.listener(move |app, _, _, cx| app.retry_attachment(key, id, cx)),
                        ),
                    )
                    .child(
                        button(("remove-attachment", id as usize), "", palette)
                            .size(px(24.))
                            .px_0()
                            .justify_center()
                            .relative()
                            .child(crate::icons::icon("close", palette.muted, 12.))
                            .text_size(crate::theme::scaled(14.))
                            .children(probe::region(
                                &self.probe,
                                format!("composer-attachment-remove/{key}-{id}"),
                                None,
                            ))
                            .tooltip(move |_, cx| hint("Remove attachment", palette, cx))
                            .on_click(
                                cx.listener(move |app, _, _, cx| {
                                    app.remove_attachment(key, id, cx)
                                }),
                            ),
                    )
                    .into_any_element()
            }))
    }

    /// Retry a failed read or upload; an unread file is read again from its path.
    fn retry_attachment(&mut self, key: u64, id: u64, cx: &mut Context<Self>) {
        let source = self
            .tile_mut(key)
            .and_then(|tile| tile.images.iter_mut().find(|image| image.id == id))
            .and_then(|image| {
                image.error = None;
                image
                    .bytes
                    .is_empty()
                    .then(|| image.source.clone())
                    .flatten()
            });
        if let Some(path) = source {
            if let Some(tile) = self.tile_mut(key) {
                tile.images.retain(|image| image.id != id);
            }
            self.attach_paths(key, vec![path], cx);
            return;
        }
        self.stage_attachment(key, None, cx);
        cx.notify();
    }

    fn remove_attachment(&mut self, key: u64, id: u64, cx: &mut Context<Self>) {
        let detach = self
            .tile_mut(key)
            .and_then(|tile| {
                let image = tile.images.iter().find(|image| image.id == id)?;
                let detach = tile.session.as_ref().zip(image.staged.as_ref()).map(
                    |(session, attachment)| DetachImage {
                        session_id: session.session_id.clone(),
                        path: attachment.path.clone(),
                    },
                );
                tile.images.retain(|image| image.id != id);
                Some(detach)
            })
            .flatten();
        if let Some(detach) = detach {
            self.call(Operation::Detach, detach, cx);
        }
        cx.notify();
    }

    /// An image in the draft: the picture itself, with its remove control on it.
    fn attachment_thumbnail(
        &self,
        key: u64,
        image: &PastedImage,
        preview: std::sync::Arc<Image>,
        palette: Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = image.id;
        let failed = image.error.is_some();
        let tip = match (&image.error, image.uploading) {
            (Some(error), _) => format!("{error} · Click to retry"),
            (None, true) => format!("{} · Uploading…", image.name),
            (None, false) => image.name.clone(),
        };
        let muted = palette.muted;
        div()
            .relative()
            .flex_none()
            .size(px(THUMBNAIL))
            .child(
                div()
                    .id(("attachment", id as usize))
                    .relative()
                    .size_full()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(if failed { palette.error } else { palette.line })
                    .bg(palette.ink.opacity(0.04))
                    .cursor_pointer()
                    .hover(move |style| {
                        style.border_color(if failed {
                            palette.error
                        } else {
                            palette.ink.opacity(0.28)
                        })
                    })
                    .child(
                        img(ImageSource::Image(preview))
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .opacity(if image.uploading || failed { 0.55 } else { 1. })
                            .with_fallback(move || {
                                div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(crate::icons::icon("image", muted, 16.))
                                    .into_any_element()
                            }),
                    )
                    .children(probe::region(
                        &self.probe,
                        format!("composer-attachment-{id}"),
                        None,
                    ))
                    .children(probe::region(
                        &self.probe,
                        format!("composer-thumbnail/{key}-{id}"),
                        None,
                    ))
                    .tooltip(move |_, cx| hint(tip.clone(), palette, cx))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let Some(image) = app
                            .tile_mut(key)
                            .and_then(|tile| tile.images.iter().find(|image| image.id == id))
                        else {
                            return;
                        };
                        if image.error.is_some() {
                            app.retry_attachment(key, id, cx);
                        } else if let Some(preview) = image.preview.clone() {
                            let name = image.name.clone();
                            app.open_image_viewer(name, preview, None, cx);
                        }
                    })),
            )
            .child(
                div()
                    .id(("remove-attachment", id as usize))
                    .absolute()
                    .top(px(3.))
                    .right(px(3.))
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(palette.elevated.opacity(0.92))
                    .border_1()
                    .border_color(palette.line)
                    .cursor_pointer()
                    .hover(move |style| style.bg(palette.elevated))
                    .child(crate::icons::icon("close", palette.ink, 11.))
                    .children(probe::region(
                        &self.probe,
                        format!("composer-attachment-remove/{key}-{id}"),
                        None,
                    ))
                    .tooltip(move |_, cx| hint("Remove image", palette, cx))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.remove_attachment(key, id, cx);
                        cx.stop_propagation();
                    })),
            )
            .into_any_element()
    }
}

/// Large enough to recognise the picture, small enough for a narrow tile.
const THUMBNAIL: f32 = 56.;

fn image_extension(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "png",
        "jpg" | "jpeg" => "jpg",
        "webp" => "webp",
        "gif" => "gif",
        "bmp" => "bmp",
        // Audio and video the backend takes through `media.attach_bytes` (`agent/media_input.py`).
        "wav" => "wav",
        "mp3" => "mp3",
        "m4a" => "m4a",
        "aac" => "aac",
        "ogg" => "ogg",
        "oga" => "oga",
        "opus" => "opus",
        "flac" => "flac",
        "weba" => "weba",
        "aiff" => "aiff",
        "aif" => "aif",
        "amr" => "amr",
        "mp4" => "mp4",
        "mov" => "mov",
        "m4v" => "m4v",
        "mkv" => "mkv",
        "avi" => "avi",
        "mpeg" => "mpeg",
        "mpg" => "mpg",
        "3gp" => "3gp",
        "wmv" => "wmv",
        "flv" => "flv",
        "webm" => "webm",
        _ => "",
    }
}

fn is_media_extension(ext: &str) -> bool {
    !matches!(ext, "" | "png" | "jpg" | "webp" | "gif" | "bmp")
}
