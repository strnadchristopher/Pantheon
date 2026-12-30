//! One file from the chat over the whole window: text, Markdown, an image or a video, with the
//! file's own actions. Like the image viewer it paints above the window root, outside the
//! `Workspace` key context; Escape, Close or a press beside the card closes it, and so does
//! moving to another chat. Closing stops a video and lets go of its frames and the speaker.
#[path = "file_actions_ui.rs"]
mod file_actions;
#[path = "file_preview_ui.rs"]
mod preview;
use super::{Operation, Workspace};
use crate::{
    probe,
    theme::{self, Palette},
    ui::{button, column, muted, row, row_title},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    artifact_media::{self as media, Second, Video},
    chat_files::*,
    gateway::Reply,
};
use preview::{data_image, markdown_preview, text_preview};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

pub struct State {
    focus: FocusHandle,
    open: Option<Open>,
    /// Bumped on every open, close and lost connection, so late replies find their file gone.
    serial: u64,
    pub(super) scroll: ScrollHandle,
    /// Decoded frames no longer shown, released from the window's atlas on the next frame.
    retired: Vec<Arc<RenderImage>>,
    /// A chat file card's right-click menu, and the line about the last file action.
    file_menu: Option<file_actions::FileMenu>,
    file_notice: Option<file_actions::FileNotice>,
    /// Journeys: what the system was last asked to open (path, as its folder).
    file_opened: Option<(String, bool)>,
    /// A file asked for on a chat that is still resuming (no session to read through, no list
    /// yet): it opens once the chat has its session.
    pending: Option<(u64, String)>,
}

struct Open {
    tile: u64,
    /// The chat the tile showed; the tile moving to another one closes the viewer.
    owner: Option<String>,
    id: String,
    title: String,
    /// Where the file's actions find it; code and metrics have none.
    path: Option<String>,
    preview: Option<Preview>,
    loading: bool,
    error: Option<String>,
    player: Option<Player>,
    focus_pending: bool,
    restore: Option<FocusHandle>,
}

#[derive(Clone)]
enum Preview {
    Text {
        language: String,
        text: Arc<String>,
        lines: Arc<Vec<String>>,
        note: Option<String>,
    },
    /// A Markdown file, rendered.
    Markdown {
        text: Arc<String>,
        blocks: Arc<Vec<crate::markdown::MdBlock>>,
        note: Option<String>,
    },
    Image(ImageSource),
    Metric(String),
    File(String),
    /// Played inline from gateway seconds.
    Video,
}

/// The open video.
struct Player {
    video: Video<Arc<RenderImage>>,
    poster: Option<Arc<Image>>,
    /// Paces the video; ends itself once the video is not playing.
    task: Option<Task<()>>,
    /// Output only, open while the video has played audio.
    speaker: Option<media::Speaker>,
}

impl Player {
    fn new(path: String, session_id: String) -> Self {
        Self {
            video: Video::new(path, session_id),
            poster: None,
            task: None,
            speaker: None,
        }
    }
    /// Stops the video and closes the speaker; returns the frames to release.
    fn stop(&mut self) -> Vec<Arc<RenderImage>> {
        self.video.stop();
        self.speaker = None;
        self.task = None;
        self.video.take_retired()
    }
}

#[derive(Clone)]
pub(super) enum Read {
    Text(u64),
    Image(u64),
    /// The video's first frame, shown before Play.
    Poster(u64),
    /// One second of the open video; stale once its token moves on.
    Video {
        token: u64,
        second: u32,
    },
    /// A file on the connected machine, fetched to open or save here.
    Fetch {
        why: file_actions::Fetched,
        dest: PathBuf,
    },
}

impl State {
    pub fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            open: None,
            serial: 0,
            scroll: ScrollHandle::new(),
            retired: Vec::new(),
            file_menu: None,
            file_notice: None,
            file_opened: None,
            pending: None,
        }
    }

    pub fn disconnect(&mut self) {
        self.serial += 1;
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if std::mem::take(&mut open.loading) {
            open.error = Some("Connection lost. Open the file again to retry.".into());
        }
        if let Some(player) = open.player.as_mut() {
            self.retired.extend(player.stop());
        }
    }

    /// Takes the open file away, video, speaker and frames included.
    fn take(&mut self) -> Option<Open> {
        self.serial += 1;
        self.file_menu = None;
        self.scroll = ScrollHandle::new();
        let mut open = self.open.take()?;
        if let Some(player) = open.player.as_mut() {
            self.retired.extend(player.stop());
        }
        Some(open)
    }

    fn player(&mut self) -> Option<&mut Player> {
        self.open.as_mut()?.player.as_mut()
    }
}

impl Workspace {
    /// Once a frame: a viewer whose chat went away closes, a file waiting for its chat opens,
    /// and frames that are no longer shown are released.
    pub(crate) fn sync_file_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .file_viewer
            .open
            .as_ref()
            .is_some_and(|open| open.tile != self.active || open.owner != self.tile().stored)
        {
            self.focus_on_landing |= self.file_viewer.focus.is_focused(window);
            self.file_viewer.take();
        }
        match self.file_viewer.pending.take() {
            Some((tile, id)) if tile == self.active && self.tile().session.is_some() => {
                self.open_artifact(tile, id, cx);
            }
            // Still resuming: keep waiting. Another chat came forward: the request is dropped.
            Some(pending) if pending.0 == self.active => self.file_viewer.pending = Some(pending),
            _ => {}
        }
        for frame in self.file_viewer.retired.drain(..) {
            let _ = window.drop_image(frame);
        }
    }

    /// Closes the file menu when one is open, else the viewer (giving focus back); false when
    /// neither was open.
    pub(crate) fn close_file_viewer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.file_viewer.file_menu.take().is_some() {
            cx.notify();
            return true;
        }
        let Some(open) = self.file_viewer.take() else {
            return false;
        };
        open.restore
            .unwrap_or_else(|| self.focus.clone())
            .focus(window);
        cx.notify();
        true
    }

    /// The one way to open a file or output of `tile`'s chat, for every caller (links, file
    /// cards, tool rows, notifications, Oracle). `id` is its id in the chat's list (a file's is
    /// its path as the chat wrote it); a file the list does not hold still opens.
    pub(crate) fn open_artifact(
        &mut self,
        tile: u64,
        id: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.iter().any(|t| t.key == tile) {
            return;
        }
        let id = id.into();
        self.activate_tile(tile, cx);
        cx.notify();
        if self.tile().session.is_none() && self.tile().stored.is_some() {
            self.file_viewer.pending = Some((tile, id));
            return;
        }
        let Some((_, item)) = artifact_for(&self.tile().artifacts, &id) else {
            return;
        };
        let session_id = self
            .tile()
            .session
            .as_ref()
            .map(|s| s.session_id.clone())
            .unwrap_or_default();
        let cwd = self.tile().cwd.clone();
        self.view_output(item, session_id, cwd, cx);
    }

    /// Opens a stored artifact over whatever is showing, read through the thread that made it.
    pub(super) fn open_stored_file(
        &mut self,
        path: String,
        title: String,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some((_, mut item)) = artifact_for(&[], &path) else {
            return;
        };
        item.title = title;
        self.view_output(item, session_id, None, cx);
    }

    fn view_output(
        &mut self,
        item: Artifact,
        session_id: String,
        cwd: Option<String>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        // Opening over an open file keeps the focus it will give back.
        let restore = self.file_viewer.take().and_then(|open| open.restore);
        let serial = self.file_viewer.serial;
        let mut open = Open {
            tile: self.active,
            owner: self.tile().stored.clone(),
            id: item.id,
            title: item.title,
            path: None,
            preview: None,
            loading: false,
            error: None,
            player: None,
            focus_pending: true,
            restore,
        };
        let image = matches!(&item.output, Output::Image(_));
        let mut read = None;
        match item.output {
            Output::Code { language, text } => {
                open.preview = Some(text_preview(language, text, None));
            }
            Output::Metric(value) => open.preview = Some(Preview::Metric(value)),
            Output::Image(url) if url.starts_with("data:") => match data_image(&url) {
                Some(picture) => open.preview = Some(Preview::Image(picture)),
                None => open.error = Some("This image's format can't be shown here.".into()),
            },
            Output::File(path) | Output::Image(path) => {
                let web = path.starts_with("https://") || path.starts_with("http://");
                let path = resolve(&path, cwd.as_deref());
                open.path = Some(path.clone());
                if !image && media::is_local_video(&path) {
                    // Played inline; a video is never previewed as bytes or text.
                    open.preview = Some(Preview::Video);
                    open.player = Some(Player::new(path.clone(), session_id.clone()));
                    read = Some((Read::Poster(serial), path));
                } else if image && path.starts_with("https://") {
                    open.preview = Some(Preview::Image(path.into()));
                } else {
                    open.preview = Some(Preview::File(path.clone()));
                    open.loading = !web;
                    read = (!web).then(|| {
                        let read = if image {
                            Read::Image(serial)
                        } else {
                            Read::Text(serial)
                        };
                        (read, path)
                    });
                }
            }
        }
        self.file_viewer.open = Some(open);
        let Some((read, path)) = read else {
            return;
        };
        let poster = matches!(read, Read::Poster(_));
        let operation = Operation::Files(read.clone());
        let accepted = match read {
            Read::Text(_) => self.call(operation, ReadText { path, session_id }, cx),
            Read::Poster(_) => self.call(
                operation,
                ReadMedia {
                    path,
                    session_id,
                    preview: MediaPreview::Thumb,
                    second: 0,
                },
                cx,
            ),
            _ => self.call(operation, ReadImage { path, session_id }, cx),
        };
        if !accepted
            && !poster
            && let Some(open) = self.file_viewer.open.as_mut()
        {
            open.loading = false;
            open.error = Some("Reconnect to load this file.".into());
        }
    }

    pub(super) fn file_response(&mut self, read: Read, reply: Reply, cx: &mut Context<Self>) {
        let serial = match read {
            Read::Video { token, second } => {
                return self.file_video_response(token, second, reply, cx);
            }
            Read::Fetch { why, dest } => return self.file_fetched(why, dest, reply, cx),
            Read::Text(serial) | Read::Image(serial) | Read::Poster(serial) => serial,
        };
        if serial != self.file_viewer.serial {
            return;
        }
        let Some(open) = self.file_viewer.open.as_mut() else {
            return;
        };
        match read {
            Read::Text(_) => {
                open.loading = false;
                match reply.decode::<ReadText>() {
                    Ok(text) if !text.binary => {
                        let note = text.truncated.then(|| {
                            format!(
                                "Showing the start of a {} file · Open it to read the rest",
                                byte_size(text.byte_size.unwrap_or_default())
                            )
                        });
                        let markdown = open
                            .path
                            .as_deref()
                            .is_some_and(|path| file_view(path) == FileView::Markdown);
                        open.preview = Some(if markdown {
                            markdown_preview(text.text, note)
                        } else {
                            text_preview(
                                text.language.unwrap_or_else(|| "text".into()),
                                text.text,
                                note,
                            )
                        });
                    }
                    // The File preview already there keeps its actions.
                    Ok(_) => {
                        open.error = Some("This file isn't text, so it can't be shown here.".into())
                    }
                    Err(reason) => open.error = Some(preview_refusal(&reason).into()),
                }
            }
            Read::Image(_) => {
                open.loading = false;
                match reply.decode::<ReadImage>() {
                    Ok(picture) => match data_image(&picture.data_url) {
                        Some(image) => open.preview = Some(Preview::Image(image)),
                        None => {
                            open.error = Some("This image's format can't be shown here.".into())
                        }
                    },
                    Err(reason) => open.error = Some(preview_refusal(&reason).into()),
                }
            }
            Read::Poster(_) => {
                if let Some(player) = open.player.as_mut() {
                    player.poster = reply
                        .decode::<ReadMedia>()
                        .ok()
                        .and_then(|reply| reply.data_url)
                        .and_then(|url| crate::transcript_media::data_image(&url));
                }
            }
            Read::Video { .. } | Read::Fetch { .. } => {}
        }
        cx.notify();
    }

    /// Play, Pause or Replay the open video.
    fn toggle_file_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(player) = self.file_viewer.player() else {
            return;
        };
        cx.notify();
        if player.video.active() {
            player.video.pause();
            if let Some(speaker) = &player.speaker {
                speaker.flush();
            }
            return;
        }
        player.video.play();
        let step = Duration::from_secs(1) / media::FPS;
        player.task = Some(cx.spawn_in(window, async move |app, cx| {
            let start = Instant::now();
            let mut due = 1u32;
            loop {
                let wait = (start + step * due).saturating_duration_since(Instant::now());
                cx.background_executor().timer(wait).await;
                // Behind after a stall: skip to now rather than burst frames.
                due = due.max((start.elapsed().as_nanos() / step.as_nanos()) as u32) + 1;
                let more = app
                    .update(cx, |app, cx| app.tick_file_video(cx))
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        }));
        self.fetch_file_video(cx);
    }

    /// One paced frame; false once the video is not playing, ending the timer.
    fn tick_file_video(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(player) = self.file_viewer.player() else {
            return false;
        };
        let tick = player.video.tick();
        if let Some(audio) = tick.audio {
            player
                .speaker
                .get_or_insert_with(media::Speaker::open)
                .play(audio);
        }
        let retired = player.video.take_retired();
        let more = player.video.active();
        self.file_viewer.retired.extend(retired);
        if tick.changed {
            cx.notify();
        }
        if more {
            self.fetch_file_video(cx);
        }
        more
    }

    /// Reads the seconds the player wants: the current one and one ahead.
    fn fetch_file_video(&mut self, cx: &mut Context<Self>) {
        let Some(player) = self.file_viewer.player() else {
            return;
        };
        let wanted = player.video.wanted();
        let token = player.video.token();
        let (path, session_id) = (player.video.path.clone(), player.video.session_id.clone());
        for second in wanted {
            let accepted = self.call(
                Operation::Files(Read::Video { token, second }),
                ReadMedia {
                    path: path.clone(),
                    session_id: session_id.clone(),
                    preview: MediaPreview::Video,
                    second,
                },
                cx,
            );
            if !accepted && let Some(player) = self.file_viewer.player() {
                player
                    .video
                    .receive(token, second, Err("Reconnect to play this video.".into()));
                cx.notify();
            }
        }
    }

    fn file_video_response(
        &mut self,
        token: u64,
        second: u32,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let denied = matches!(&reply, Reply::Refused(reason) if reason == "http 403");
        let renderer = cx.svg_renderer();
        let task = cx.background_spawn(async move {
            if denied {
                return Err("The gateway denied access to this video.".to_owned());
            }
            let Ok(reply) = reply.decode::<ReadMedia>() else {
                return Err("Video unavailable. Press Retry or use Open.".to_owned());
            };
            if reply.frames.is_empty() && reply.data_url.is_some() {
                // An older gateway answered a plain read: never show the bytes.
                return Err("This gateway can't stream video yet. Use Open to watch it.".to_owned());
            }
            let frames: Vec<Arc<RenderImage>> = reply
                .frames
                .iter()
                .take(media::FPS as usize)
                .filter_map(|url| {
                    crate::transcript_media::data_image(url)?
                        .to_image_data(renderer.clone())
                        .ok()
                        .filter(|frames| frames.frame_count() > 0)
                })
                .collect();
            if frames.is_empty() && !reply.frames.is_empty() {
                return Err("This video's frames could not be decoded.".to_owned());
            }
            let audio = media::decode_pcm(&reply.audio);
            Ok((Second { frames, audio }, reply.done))
        });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| {
                let retired = match app.file_viewer.player() {
                    Some(player) => {
                        if player.video.receive(token, second, result) {
                            cx.notify();
                        }
                        player.video.take_retired()
                    }
                    None => result.map_or_else(|_| Vec::new(), |(stale, _)| stale.frames),
                };
                app.file_viewer.retired.extend(retired);
                app.fetch_file_video(cx);
            });
        })
        .detach();
    }
}

/// A chat-relative path resolves against the tile's working directory.
fn resolve(path: &str, cwd: Option<&str>) -> String {
    let relative = !path.starts_with(['/', '~'])
        && !path.contains("://")
        && path.as_bytes().get(1) != Some(&b':');
    match cwd {
        Some(cwd) if relative => format!("{cwd}/{}", path.trim_start_matches("./")),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` attribute would shadow the std one.
    use super::{Player, media, resolve};
    use gpui::RenderImage;
    use std::sync::Arc;

    #[test]
    fn stopping_the_player_ends_the_video_and_hands_back_its_frames() {
        let mut player = Player::new("/work/demo.mp4".into(), "session".into());
        player.video.play();
        player.video.wanted();
        let token = player.video.token();
        let frame = || Arc::new(RenderImage::new(Vec::<image::Frame>::new()));
        let second = media::Second {
            frames: vec![frame(), frame()],
            audio: Vec::new(),
        };
        assert!(player.video.receive(token, 0, Ok((second, false))));
        player.video.tick();
        assert_eq!(player.stop().len(), 3, "both buffered and the one shown");
        assert_eq!(player.video.status(), &media::Status::Idle);
        assert!(player.video.frame().is_none());
        assert!(player.speaker.is_none() && player.task.is_none());
    }

    #[test]
    fn chat_relative_media_resolves_against_the_tile() {
        assert_eq!(
            resolve("./out/demo.mp4", Some("/work")),
            "/work/out/demo.mp4"
        );
        assert_eq!(resolve("plot.png", Some("/work")), "/work/plot.png");
        assert_eq!(resolve("/abs/plot.png", Some("/work")), "/abs/plot.png");
        assert_eq!(
            resolve(r"C:\out\plot.png", Some("/work")),
            r"C:\out\plot.png"
        );
        assert_eq!(resolve("plot.png", None), "plot.png");
    }
}
