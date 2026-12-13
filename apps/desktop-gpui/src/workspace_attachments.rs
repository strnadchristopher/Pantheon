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
                });
                (id, path)
            })
            .collect();
        let read = cx.background_executor().spawn(async move {
            jobs.into_iter()
                .map(|(id, path)| {
                    let bytes = std::fs::metadata(&path)
                        .map_err(|_| "Could not read this file".to_owned())
                        .and_then(|meta| {
                            if !meta.is_file() || meta.len() > MAX_ATTACHMENT {
                                return Err("Choose a file smaller than 5 MB".into());
                            }
                            let mut bytes = Vec::new();
                            std::fs::File::open(path)
                                .and_then(|file| {
                                    file.take(MAX_ATTACHMENT + 1).read_to_end(&mut bytes)
                                })
                                .map_err(|_| "Could not read this file".to_owned())?;
                            if bytes.is_empty() || bytes.len() as u64 > MAX_ATTACHMENT {
                                return Err("Choose a nonempty file smaller than 5 MB".into());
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
                            Ok(bytes) => image.bytes = bytes,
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
        let Some(tile) = self.tabs.iter().find(|tile| tile.key == key) else {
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
                        .text_size(px(12.))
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
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let source = app
                                .tile_mut(key)
                                .and_then(|tile| {
                                    tile.images.iter_mut().find(|image| image.id == id)
                                })
                                .and_then(|image| {
                                    image.error = None;
                                    image
                                        .bytes
                                        .is_empty()
                                        .then(|| image.source.clone())
                                        .flatten()
                                });
                            if let Some(path) = source {
                                if let Some(tile) = app.tile_mut(key) {
                                    tile.images.retain(|image| image.id != id);
                                }
                                app.attach_paths(key, vec![path], cx);
                                return;
                            }
                            app.stage_attachment(key, None, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        button(("remove-attachment", id as usize), "", palette)
                            .size(px(24.))
                            .px_0()
                            .justify_center()
                            .child(crate::icons::icon("close", palette.muted, 12.))
                            .text_size(px(14.))
                            .tooltip(move |_, cx| hint("Remove attachment", palette, cx))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let detach = app
                                    .tile_mut(key)
                                    .and_then(|tile| {
                                        let image =
                                            tile.images.iter().find(|image| image.id == id)?;
                                        let detach =
                                            tile.session.as_ref().zip(image.staged.as_ref()).map(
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
                                    app.call(Operation::Detach, detach, cx);
                                }
                                cx.notify();
                            })),
                    )
            }))
    }
}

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
        _ => "",
    }
}
