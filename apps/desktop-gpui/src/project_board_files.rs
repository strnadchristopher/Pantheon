//! Files on project board tasks. The board composer takes them as a session composer does
//! (the + button, a paste, a drop) and each new task carries them: they go up after the card's
//! first save, one at a time, and Start waits for them. The gateway keeps them on the card and
//! gives them to the task's chat when it starts (`gateway/project_board_files.py`).
use super::{Operation, PastedImage, Workspace, board::BoardOp};
use crate::{composer_ui::hint, probe, theme::Palette, ui::row};
use base64::Engine;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    project_board::{self as model, Action, Card},
};
use std::{
    collections::{BTreeMap, VecDeque},
    io::Read,
    path::PathBuf,
    sync::Arc,
};

/// A picked or dropped file.
const MAX_FILE: u64 = 5 * 1024 * 1024;
/// Audio, video and pasted images: room for base64 and JSON inside the gateway's 8 MiB frame.
/// A file over it could never be sent, and would hold every file behind it.
const MAX_MEDIA: u64 = 6 * 1024 * 1024 - 8192;
/// Per task, as the gateway allows.
pub(crate) const MAX_FILES: usize = 8;

pub(crate) struct BoardFile {
    pub id: u64,
    pub name: String,
    /// `None` while it is read from disk.
    pub bytes: Option<Vec<u8>>,
    pub error: Option<String>,
    pub preview: Option<Arc<Image>>,
}

#[derive(Default)]
pub(crate) struct BoardFiles {
    /// Waiting in the composer for the next task.
    pub composer: Vec<BoardFile>,
    next: u64,
    picking: bool,
    pub notice: Option<String>,
    /// Files of new tasks not on the gateway yet, by card. The first is in flight once sent.
    outbox: BTreeMap<String, VecDeque<(String, BoardFile)>>,
    sending: Option<String>,
}

impl BoardFiles {
    /// Whether `card` still has files on their way up.
    pub(crate) fn uploading(&self, card: &str) -> bool {
        self.outbox.contains_key(card)
    }

    /// Nothing in flight will answer; what was unsent goes on the next read.
    pub(crate) fn disconnected(&mut self) {
        self.sending = None;
    }

    pub(crate) fn reading(&self) -> bool {
        self.composer
            .iter()
            .any(|file| file.bytes.is_none() && file.error.is_none())
    }

    fn push(&mut self, name: String, bytes: Option<Vec<u8>>) -> Option<u64> {
        if self.composer.len() >= MAX_FILES {
            self.notice = Some(format!("Attach up to {MAX_FILES} files"));
            return None;
        }
        self.next += 1;
        let preview = bytes
            .as_deref()
            .and_then(|bytes| PastedImage::preview_of(extension(&name), bytes));
        self.composer.push(BoardFile {
            id: self.next,
            name,
            bytes,
            error: None,
            preview,
        });
        Some(self.next)
    }

    /// A pasted image, refused here when it could never be sent.
    fn paste(&mut self, ext: &str, bytes: Vec<u8>) {
        if bytes.len() as u64 > MAX_MEDIA {
            self.notice = Some("Paste an image smaller than 6 MB".into());
            return;
        }
        self.push(format!("Pasted image.{ext}"), Some(bytes));
    }

    /// The composer's ready files, now the new card's. Failed ones are left out.
    pub(crate) fn take_for(&mut self, project: &str, card: &str) {
        let ready: VecDeque<_> = std::mem::take(&mut self.composer)
            .into_iter()
            .filter(|file| file.bytes.is_some())
            .map(|file| (project.to_owned(), file))
            .collect();
        self.notice = None;
        if !ready.is_empty() {
            self.outbox.insert(card.to_owned(), ready);
        }
    }
}

impl Workspace {
    pub(crate) fn focus_board_composer(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = &self.boards.composer {
            editor.read(cx).focus.focus(window);
        }
    }

    pub(crate) fn pick_board_files(&mut self, cx: &mut Context<Self>) {
        // An isolated rendered fixture supplies the chooser's answer, as the session composer's does.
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
                self.attach_board_paths(paths, cx);
                return;
            }
        }
        if std::mem::replace(&mut self.boards.files.picking, true) {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |app, cx| {
                app.boards.files.picking = false;
                match result {
                    Ok(Ok(Some(paths))) => app.attach_board_paths(paths, cx),
                    Ok(Ok(None)) => {}
                    _ => {
                        app.boards.files.notice =
                            Some("Could not open the file picker. Try dropping files here.".into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Files picked or dropped on the composer: read off the UI thread.
    pub(crate) fn attach_board_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let files = &mut self.boards.files;
        let jobs: Vec<_> = paths
            .into_iter()
            .filter_map(|path| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some((files.push(name, None)?, path))
            })
            .collect();
        cx.notify();
        if jobs.is_empty() {
            return;
        }
        let read = cx.background_executor().spawn(async move {
            jobs.into_iter()
                .map(|(id, path)| (id, read_file(&path)))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let results = read.await;
            let _ = this.update(cx, |app, cx| {
                for (id, result) in results {
                    let Some(file) = app
                        .boards
                        .files
                        .composer
                        .iter_mut()
                        .find(|file| file.id == id)
                    else {
                        continue;
                    };
                    match result {
                        Ok(bytes) => {
                            file.preview = PastedImage::preview_of(extension(&file.name), &bytes);
                            file.bytes = Some(bytes);
                        }
                        Err(reason) => file.error = Some(reason),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Images pasted into the composer join its files.
    pub(crate) fn adopt_board_paste(
        &mut self,
        editor: &Entity<crate::editor::Editor>,
        cx: &mut Context<Self>,
    ) {
        let pasted = editor.update(cx, |editor, _| std::mem::take(&mut editor.pasted));
        for (ext, bytes) in pasted {
            self.boards.files.paste(&ext, bytes);
        }
        cx.notify();
    }

    pub(crate) fn remove_board_file(&mut self, id: u64, cx: &mut Context<Self>) {
        self.boards.files.composer.retain(|file| file.id != id);
        self.boards.files.notice = None;
        cx.notify();
    }

    /// Send the next file waiting for a card the gateway has. One goes at a time.
    pub(crate) fn send_board_files(&mut self, cx: &mut Context<Self>) {
        if self.boards.files.sending.is_some() {
            return;
        }
        let ready = self.boards.files.outbox.iter().find_map(|(card, queue)| {
            let (project, file) = queue.front()?;
            self.boards.boards.get(project)?.card(card)?;
            Some((
                card.clone(),
                project.clone(),
                file.name.clone(),
                file.bytes.clone()?,
            ))
        });
        let Some((card, project, name, bytes)) = ready else {
            return;
        };
        self.boards.files.sending = Some(card.clone());
        let sent = self.call(
            Operation::Board(BoardOp::Attach {
                project: project.clone(),
                id: card.clone(),
            }),
            model::AttachToCard {
                project_id: project.clone(),
                id: card.clone(),
                name,
                content_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            },
            cx,
        );
        if !sent {
            // Offline: the files wait here for the next connection.
            self.boards.files.sending = None;
        }
    }

    pub(super) fn finish_board_attach(
        &mut self,
        project: String,
        id: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        if self.boards.files.sending.as_deref() == Some(id.as_str()) {
            self.boards.files.sending = None;
        }
        let queue = self.boards.files.outbox.get_mut(&id);
        let sent = queue.and_then(|queue| queue.pop_front().map(|(_, file)| file.name));
        match reply.decode::<model::AttachToCard>() {
            Ok(done) => self.boards.board(&project).attached(done.card),
            Err(reason) => {
                let name = sent.unwrap_or_default();
                self.boards.board(&project).note(
                    &id,
                    format!("{name} not attached · {}", model::short(&reason)),
                );
            }
        }
        self.board_files_settled(project, id, cx);
        self.send_board_files(cx);
    }

    /// A card's files are all up (or it is gone): a Start that waited goes now.
    fn board_files_settled(&mut self, project: String, id: String, cx: &mut Context<Self>) {
        if self
            .boards
            .files
            .outbox
            .get(&id)
            .is_some_and(VecDeque::is_empty)
        {
            self.boards.files.outbox.remove(&id);
        }
        if !self.boards.files.uploading(&id)
            && self.boards.board(&project).queued(&id) == Some(Action::Triage)
        {
            self.send_queued_act(project, id, cx);
        }
    }

    /// A card was deleted here: its unsent files go with it.
    pub(crate) fn forget_board_files(&mut self, id: &str) {
        self.boards.files.outbox.remove(id);
    }

    /// Take a file off a To Do card.
    pub(crate) fn detach_board_file(
        &mut self,
        card: String,
        attachment: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.boards.project.clone() else {
            return;
        };
        self.call(
            Operation::Board(BoardOp::Detach {
                project: project.clone(),
                id: card.clone(),
            }),
            model::DetachFromCard {
                project_id: project,
                id: card,
                attachment_id: attachment,
            },
            cx,
        );
    }

    pub(super) fn finish_board_detach(&mut self, project: String, id: String, reply: Reply) {
        match reply.decode::<model::DetachFromCard>() {
            Ok(done) => self.boards.board(&project).attached(done.card),
            Err(reason) => self
                .boards
                .board(&project)
                .note(&id, format!("Not removed · {}", model::short(&reason))),
        }
    }

    /// The composer's files, above its text.
    pub(crate) fn board_file_chips(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let files = &self.boards.files;
        if files.composer.is_empty() && files.notice.is_none() {
            return None;
        }
        let chips = files.composer.iter().map(|file| {
            let id = file.id;
            let tip = match (&file.error, &file.bytes) {
                (Some(error), _) => error.clone(),
                (None, None) => format!("{} · Reading…", file.name),
                (None, Some(_)) => file.name.clone(),
            };
            let failed = file.error.is_some();
            let face = match &file.preview {
                Some(preview) => div()
                    .size(px(22.))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .flex_none()
                    .child(
                        img(ImageSource::Image(preview.clone()))
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    )
                    .into_any_element(),
                None => crate::icons::icon("file", palette.muted, 13.).into_any_element(),
            };
            row()
                .id(("board-file", id as usize))
                .relative()
                .h(px(30.))
                .max_w(px(220.))
                .pl(px(4.))
                .gap(px(6.))
                .rounded(px(8.))
                .bg(palette.ink.opacity(0.04))
                .border_1()
                .border_color(if failed {
                    palette.error
                } else {
                    palette.line.opacity(0.6)
                })
                .children(probe::region(
                    &self.probe,
                    format!("board-composer-file-{id}"),
                    None,
                ))
                .child(face)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(if failed { palette.error } else { palette.muted })
                        .opacity(if file.bytes.is_none() && !failed {
                            0.6
                        } else {
                            1.
                        })
                        .child(file.name.clone()),
                )
                .tooltip(move |_, cx| hint(tip.clone(), palette, cx))
                .child(
                    crate::ui::button(("board-file-remove", id as usize), "", palette)
                        .size(px(24.))
                        .px_0()
                        .flex_none()
                        .justify_center()
                        .child(crate::icons::icon("close", palette.muted, 12.))
                        .tooltip(move |_, cx| hint("Remove attachment", palette, cx))
                        .on_click(cx.listener(move |app, _, _, cx| app.remove_board_file(id, cx))),
                )
                .into_any_element()
        });
        Some(
            row()
                .flex_wrap()
                .gap(px(6.))
                .children(chips)
                .children(files.notice.clone().map(|notice| {
                    div()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.muted)
                        .child(notice)
                }))
                .into_any_element(),
        )
    }

    /// A To Do card's files, in its panel: each can be taken off before Start.
    pub(crate) fn board_card_files(
        &self,
        card: &Card,
        editable: bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let uploading = self
            .boards
            .files
            .outbox
            .get(&card.id)
            .map_or(0, VecDeque::len);
        if card.attachments.is_empty() && uploading == 0 {
            return None;
        }
        let chips = card.attachments.iter().map(|file| {
            let card_id = card.id.clone();
            let attachment = file.id.clone();
            row()
                .h(px(28.))
                .max_w(px(240.))
                .pl(px(8.))
                .gap(px(6.))
                .rounded(px(8.))
                .bg(palette.ink.opacity(0.04))
                .border_1()
                .border_color(palette.line.opacity(0.6))
                .children(probe::region(
                    &self.probe,
                    format!("board-card-file:{}", file.name),
                    None,
                ))
                .child(crate::icons::icon(
                    if file.kind == "image" {
                        "image"
                    } else {
                        "file"
                    },
                    palette.muted,
                    13.,
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.muted)
                        .child(file.name.clone()),
                )
                .when(editable, |chip| {
                    chip.child(
                        crate::ui::button(
                            SharedString::from(format!("board-card-file-remove-{}", file.id)),
                            "",
                            palette,
                        )
                        .size(px(24.))
                        .px_0()
                        .flex_none()
                        .justify_center()
                        .child(crate::icons::icon("close", palette.muted, 12.))
                        .tooltip(move |_, cx| hint("Remove attachment", palette, cx))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.detach_board_file(card_id.clone(), attachment.clone(), cx)
                        })),
                    )
                })
                .when(!editable, |chip| chip.pr(px(8.)))
                .into_any_element()
        });
        Some(
            row()
                .flex_wrap()
                .gap(px(6.))
                .children(chips)
                .when(uploading > 0, |strip| {
                    strip.child(
                        div()
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .child(format!("Attaching {uploading}…")),
                    )
                })
                .into_any_element(),
        )
    }
}

fn extension(name: &str) -> &'static str {
    match std::path::Path::new(name)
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
        _ => "",
    }
}

fn is_media(name: &str) -> bool {
    const MEDIA: &[&str] = &[
        "wav", "mp3", "m4a", "aac", "ogg", "oga", "opus", "flac", "weba", "aiff", "aif", "amr",
        "mp4", "mov", "m4v", "mkv", "avi", "mpeg", "mpg", "3gp", "wmv", "flv", "webm",
    ];
    std::path::Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| MEDIA.contains(&ext.to_ascii_lowercase().as_str()))
}

fn read_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (limit, label) = if is_media(&name) {
        (MAX_MEDIA, "6 MB")
    } else {
        (MAX_FILE, "5 MB")
    };
    let meta = std::fs::metadata(path).map_err(|_| "Could not read this file".to_owned())?;
    if !meta.is_file() || meta.len() > limit {
        return Err(format!("Choose a file smaller than {label}"));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| "Could not read this file".to_owned())?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err(format!("Choose a nonempty file smaller than {label}"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui's `test` macro would shadow `#[test]`.
    use super::{BoardFiles, MAX_FILES, extension, is_media, read_file};

    #[test]
    fn a_new_card_takes_only_the_files_that_were_read() {
        let mut files = BoardFiles::default();
        files.push("a.png".into(), Some(vec![1]));
        let reading = files.push("b.txt".into(), None).unwrap();
        let failed = files.push("c.txt".into(), None).unwrap();
        files
            .composer
            .iter_mut()
            .find(|f| f.id == failed)
            .unwrap()
            .error = Some("x".into());
        assert!(files.reading());
        files.composer.retain(|f| f.id != reading);
        files.take_for("p", "card");
        assert!(files.composer.is_empty());
        assert!(files.uploading("card"));
        let names: Vec<_> = files.outbox["card"]
            .iter()
            .map(|(_, f)| f.name.as_str())
            .collect();
        assert_eq!(names, ["a.png"]);
    }

    #[test]
    fn the_composer_holds_at_most_the_gateways_limit() {
        let mut files = BoardFiles::default();
        for n in 0..MAX_FILES {
            assert!(files.push(format!("{n}.txt"), Some(vec![1])).is_some());
        }
        assert!(files.push("one-more.txt".into(), Some(vec![1])).is_none());
        assert!(files.notice.is_some());
    }

    /// Base64 makes 7 MiB larger than the 8 MiB frame, so it is refused before it can join the queue.
    #[test]
    fn a_file_the_gateway_frame_cannot_carry_is_refused_in_the_composer() {
        const TOO_LARGE: usize = 7 * 1024 * 1024;
        let path = std::env::temp_dir().join(format!("board-file-{}.mp4", std::process::id()));
        std::fs::write(&path, vec![1; TOO_LARGE]).unwrap();
        let read = read_file(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read.unwrap_err(), "Choose a file smaller than 6 MB");

        let mut files = BoardFiles::default();
        files.paste("png", vec![1; TOO_LARGE]);
        assert!(files.composer.is_empty());
        assert!(files.notice.is_some());
        files.paste("png", vec![1; 1024]);
        assert_eq!(files.composer.len(), 1);
    }

    #[test]
    fn media_gets_the_larger_cap() {
        assert!(is_media("clip.MP4"));
        assert!(!is_media("notes.txt"));
        assert_eq!(extension("Shot.JPEG"), "jpg");
    }
}
