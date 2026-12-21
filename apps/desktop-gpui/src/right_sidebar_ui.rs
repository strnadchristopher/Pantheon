//! Docked, profile-scoped chat outputs and working-tree review.
#[path = "artifacts_ui.rs"]
mod artifacts;
#[path = "evidence_ui.rs"]
mod evidence;
#[path = "file_actions_ui.rs"]
mod file_actions;
pub(super) use evidence::DecisionOp;
#[path = "quota_ui.rs"]
mod quota;
#[path = "quota_ring.rs"]
pub(crate) mod quota_ring;
#[path = "review_ui.rs"]
mod review;
use super::{Operation, Workspace};
use crate::{
    editor::Editor,
    probe,
    theme::{self, Palette},
    ui::{button, column, muted, row, row_title},
};
use artifacts::{data_image, markdown_preview, text_preview};
use gpui::{prelude::*, *};
pub use hermes_desktop_gpui::right_sidebar::RightTab;
use hermes_desktop_gpui::{
    artifact_media::{self as media, Second, ThumbQueue, ThumbSource, Video},
    gateway::Reply,
    right_sidebar::*,
    sidebar_motion::Motion,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct State {
    pub prefs: Preferences,
    path: Option<PathBuf>,
    panels: BTreeMap<u64, Panel>,
    pub drag: Option<(Pixels, f32)>,
    motion: Option<Motion>,
    progress: f32,
    quota: quota::Quota,
    /// Proof of work and project decisions above the Artifacts list.
    evidence: evidence::Evidence,
    /// The tile whose inline video holds frames (playing, paused or ended).
    playing: Option<u64>,
    /// Paces the playing video; ends itself once the video is not playing.
    video_task: Option<Task<()>>,
    /// Output only, open while a video has played audio.
    speaker: Option<media::Speaker>,
    /// Decoded frames no longer shown, released from the window's atlas on
    /// the next tick or Play.
    retired: Vec<Arc<RenderImage>>,
    /// The Artifacts list, so an opened item scrolls into view.
    items_scroll: ScrollHandle,
    /// Set by `open_artifact`: frames left to bring the selected row into view (GPUI scrolls
    /// against the list's previous bounds, so a list that just opened needs a frame or two).
    reveal: std::cell::Cell<u8>,
    /// A chat file card's right-click menu, and the line about the last file action.
    file_menu: Option<file_actions::FileMenu>,
    file_notice: Option<file_actions::FileNotice>,
    /// Journeys: what the system was last asked to open (path, as its folder).
    file_opened: Option<(String, bool)>,
    /// An item asked for on a chat that is still resuming (no session to read through, no
    /// list yet): `sync_right_sidebar` opens it once the chat has its session.
    pending_open: Option<(u64, ArtifactTarget)>,
}
const REVEAL_FRAMES: u8 = 12;
/// What [`Workspace::open_artifact`] opens: an id from the chat's list (a file's id is its path
/// as the chat wrote it), or an item the caller built (a check's output).
pub(crate) enum ArtifactTarget {
    Id(String),
    Item(Artifact),
}
impl From<&str> for ArtifactTarget {
    fn from(id: &str) -> Self {
        Self::Id(id.to_owned())
    }
}
impl From<String> for ArtifactTarget {
    fn from(id: String) -> Self {
        Self::Id(id)
    }
}
impl From<Artifact> for ArtifactTarget {
    fn from(item: Artifact) -> Self {
        Self::Item(item)
    }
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
    /// 48px Artifacts thumbnails, keyed by `artifact_media::thumb_key`.
    thumbs: ThumbQueue<Arc<Image>>,
    /// The selected video's inline player.
    video: Option<Video<Arc<RenderImage>>>,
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
    /// A Markdown file, rendered.
    Markdown {
        title: String,
        text: Arc<String>,
        blocks: Arc<Vec<crate::markdown::MdBlock>>,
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
    /// Played inline from gateway seconds; `thumb` keys its poster.
    Video {
        title: String,
        thumb: String,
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
    /// A list thumbnail; stale once its queue's generation moves on.
    Thumb {
        thumb: String,
        generation: u64,
    },
    /// One second of the panel's video; stale once its token moves on.
    Video {
        token: u64,
        second: u32,
    },
    Mutation,
    /// `fork.subscriptions` for the Quota tab; shared by every tile.
    Quota,
    /// A file on the connected machine, fetched to open or save here.
    Fetch {
        why: file_actions::Fetched,
        dest: PathBuf,
    },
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
    fn full_width(&self, available: f32) -> f32 {
        self.prefs.width.min((available - 360.).max(280.))
    }

    pub fn width(&self, available: f32) -> f32 {
        (self.full_width(available) * self.progress).round()
    }

    pub(crate) fn advance(&mut self, now: Instant, animate: bool) -> bool {
        let open = self.prefs.open;
        let motion = self.motion.get_or_insert_with(|| Motion::new(open));
        if !animate {
            *motion = Motion::new(open);
        } else if motion.open() != open {
            motion.set(open, now, true);
        }
        self.progress = motion.progress(now);
        motion.settle(now);
        motion.moving(now)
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
            // Unanswered media reads are gone: thumbnails retry, videos stop.
            panel.thumbs.reset();
            if let Some(video) = panel.video.as_mut() {
                video.stop();
                self.retired.extend(video.take_retired());
            }
        }
        self.playing = None;
        self.speaker = None;
        self.quota.disconnect();
        self.evidence.disconnect();
    }
    /// Hidden, switched away or deselected: the video releases its frames and
    /// the speaker closes. Play starts again from 0:00.
    fn stop_video(&mut self) {
        if let Some(key) = self.playing.take()
            && let Some(video) = self.panels.get_mut(&key).and_then(|p| p.video.as_mut())
        {
            video.stop();
            self.retired.extend(video.take_retired());
        }
        self.speaker = None;
    }
    /// A panel's player goes away with its preview.
    fn drop_video(&mut self, key: u64) {
        if self.playing == Some(key) {
            self.stop_video();
        }
        if let Some(mut video) = self.panels.get_mut(&key).and_then(|p| p.video.take()) {
            video.stop();
            self.retired.extend(video.take_retired());
        }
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
        self.right_sidebar.motion = None;
        self.right_sidebar.progress = if self.right_sidebar.prefs.open {
            1.
        } else {
            0.
        };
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
        let changed = self.right_sidebar.prefs.open != open;
        let tab_changed = self.right_sidebar.prefs.tab != tab;
        if !open || tab != RightTab::Artifacts {
            self.right_sidebar.stop_video();
        }
        if tab_changed {
            self.right_sidebar.drop_video(self.active);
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
        if open && tab == RightTab::Changes {
            self.refresh_right_sidebar(cx);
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
        // Another tile, a hidden panel or another tab: the video stops.
        if let Some(key) = self.right_sidebar.playing
            && (key != self.active
                || !self.right_sidebar.prefs.open
                || self.right_sidebar.prefs.tab != RightTab::Artifacts)
        {
            self.right_sidebar.stop_video();
        }
        if stale {
            self.right_sidebar.drop_video(self.active);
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
        match self.right_sidebar.pending_open.take() {
            Some((key, target)) if key == self.active && self.tile().session.is_some() => {
                self.open_artifact(key, target, cx);
            }
            // Still resuming: keep waiting. Another chat came forward: the request is dropped.
            Some(pending) if pending.0 == self.active => {
                self.right_sidebar.pending_open = Some(pending);
            }
            _ => {}
        }
        self.pump_right_thumbs(cx);
    }
    /// Lazy thumbnails for the open Artifacts list, in list order: inline
    /// images decode here, files read through the gateway at most
    /// `THUMB_READS` at a time, web URLs never. Runs from render, so it
    /// returns at once unless a slot is free and an item is unread.
    fn pump_right_thumbs(&mut self, cx: &mut Context<Self>) {
        let state = &self.right_sidebar;
        if !state.prefs.open || state.prefs.tab != RightTab::Artifacts {
            return;
        }
        let key = self.active;
        let Some(panel) = state.panels.get(&key) else {
            return;
        };
        let free = panel.thumbs.free();
        if free == 0 {
            return;
        }
        let todo: Vec<(String, String, bool)> = self
            .tile()
            .artifacts
            .iter()
            .filter_map(|item| media::thumb_source(&item.output))
            .filter(|source| panel.thumbs.get(&media::thumb_key(source.path())).is_none())
            .take(free)
            .map(|source| {
                (
                    media::thumb_key(source.path()).into_owned(),
                    source.path().to_owned(),
                    matches!(source, ThumbSource::Inline(_)),
                )
            })
            .collect();
        if todo.is_empty() {
            return;
        }
        let session_id = self
            .tile()
            .session
            .as_ref()
            .map(|s| s.session_id.clone())
            .unwrap_or_default();
        let cwd = self.tile().cwd.clone();
        let mut decoded = false;
        for (thumb, path, inline) in todo {
            let Some(panel) = self.right_sidebar.panels.get_mut(&key) else {
                return;
            };
            if !panel.thumbs.start(&thumb) {
                continue;
            }
            let generation = panel.thumbs.generation();
            if inline {
                let image = crate::transcript_media::data_image(&path);
                panel.thumbs.finish(generation, &thumb, image);
                decoded = true;
                continue;
            }
            let revision = panel.revision;
            let accepted = self.call(
                Operation::RightSidebar(Pending {
                    key,
                    revision,
                    read: Read::Thumb {
                        thumb: thumb.clone(),
                        generation,
                    },
                }),
                ReadMedia {
                    path: resolve(&path, cwd.as_deref()),
                    session_id: session_id.clone(),
                    preview: MediaPreview::Thumb,
                    second: 0,
                },
                cx,
            );
            if !accepted && let Some(panel) = self.right_sidebar.panels.get_mut(&key) {
                panel.thumbs.finish(generation, &thumb, None);
            }
        }
        if decoded {
            // The next inline image (if any) decodes on the next frame.
            cx.notify();
        }
    }
    fn right_thumb_response(
        &mut self,
        key: u64,
        thumb: String,
        generation: u64,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let task = cx.background_spawn(async move {
            reply
                .decode::<ReadMedia>()
                .ok()?
                .data_url
                .and_then(|url| crate::transcript_media::data_image(&url))
        });
        cx.spawn(async move |app, cx| {
            let image = task.await;
            let _ = app.update(cx, |app, cx| {
                if let Some(panel) = app.right_sidebar.panels.get_mut(&key)
                    && panel.thumbs.finish(generation, &thumb, image)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// Play, Pause or Replay the selected video.
    fn toggle_right_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.active;
        self.release_right_frames(window);
        if self
            .right_sidebar
            .playing
            .is_some_and(|playing| playing != key)
        {
            self.right_sidebar.stop_video();
        }
        let state = &mut self.right_sidebar;
        let Some(video) = state.panels.get_mut(&key).and_then(|p| p.video.as_mut()) else {
            return;
        };
        if video.active() {
            video.pause();
            if let Some(speaker) = &state.speaker {
                speaker.flush();
            }
            cx.notify();
            return;
        }
        video.play();
        state.playing = Some(key);
        self.fetch_right_video(key, cx);
        let step = Duration::from_secs(1) / media::FPS;
        self.right_sidebar.video_task = Some(cx.spawn_in(window, async move |app, cx| {
            let start = Instant::now();
            let mut due = 1u32;
            loop {
                let wait = (start + step * due).saturating_duration_since(Instant::now());
                cx.background_executor().timer(wait).await;
                // Behind after a stall: skip to now rather than burst frames.
                due = due.max((start.elapsed().as_nanos() / step.as_nanos()) as u32) + 1;
                let more = app
                    .update_in(cx, |app, window, cx| app.tick_right_video(key, window, cx))
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        }));
        cx.notify();
    }
    /// One paced frame; false once the video is not playing, ending the timer.
    fn tick_right_video(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let state = &mut self.right_sidebar;
        let mut more = false;
        if state.playing == Some(key)
            && let Some(video) = state.panels.get_mut(&key).and_then(|p| p.video.as_mut())
        {
            let tick = video.tick();
            if let Some(audio) = tick.audio {
                state
                    .speaker
                    .get_or_insert_with(media::Speaker::open)
                    .play(audio);
            }
            state.retired.extend(video.take_retired());
            more = video.active();
            if tick.changed {
                cx.notify();
            }
        }
        self.release_right_frames(window);
        if more {
            self.fetch_right_video(key, cx);
        }
        more
    }
    fn release_right_frames(&mut self, window: &mut Window) {
        for frame in self.right_sidebar.retired.drain(..) {
            let _ = window.drop_image(frame);
        }
    }
    /// Reads the seconds the player wants: the current one and one ahead.
    fn fetch_right_video(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(panel) = self.right_sidebar.panels.get_mut(&key) else {
            return;
        };
        let revision = panel.revision;
        let Some(video) = panel.video.as_mut() else {
            return;
        };
        let wanted = video.wanted();
        if wanted.is_empty() {
            return;
        }
        let token = video.token();
        let (path, session_id) = (video.path.clone(), video.session_id.clone());
        for second in wanted {
            let accepted = self.call(
                Operation::RightSidebar(Pending {
                    key,
                    revision,
                    read: Read::Video { token, second },
                }),
                ReadMedia {
                    path: path.clone(),
                    session_id: session_id.clone(),
                    preview: MediaPreview::Video,
                    second,
                },
                cx,
            );
            if !accepted
                && let Some(video) = self
                    .right_sidebar
                    .panels
                    .get_mut(&key)
                    .and_then(|p| p.video.as_mut())
            {
                video.receive(token, second, Err("Reconnect to play this video.".into()));
                cx.notify();
            }
        }
    }
    fn right_video_response(
        &mut self,
        key: u64,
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
                let state = &mut app.right_sidebar;
                match state.panels.get_mut(&key).and_then(|p| p.video.as_mut()) {
                    Some(video) => {
                        if video.receive(token, second, result) {
                            cx.notify();
                        }
                        state.retired.extend(video.take_retired());
                    }
                    None => {
                        if let Ok((stale, _)) = result {
                            state.retired.extend(stale.frames);
                        }
                    }
                }
                app.fetch_right_video(key, cx);
            });
        })
        .detach();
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
        // Media carries its own staleness (queue generation, player token), so a
        // Changes refresh bumping the panel revision cannot strand a read.
        match pending.read {
            Read::Quota => return self.right_quota_response(pending.revision, reply, cx),
            Read::Thumb { thumb, generation } => {
                return self.right_thumb_response(pending.key, thumb, generation, reply, cx);
            }
            Read::Video { token, second } => {
                return self.right_video_response(pending.key, token, second, reply, cx);
            }
            Read::Fetch { why, dest } => return self.right_fetch_response(why, dest, reply, cx),
            Read::Status
            | Read::Review
            | Read::Diff(_)
            | Read::Text(_)
            | Read::Image(_)
            | Read::Mutation => {}
        }
        let Some(panel) = self.right_sidebar.panels.get_mut(&pending.key) else {
            return;
        };
        if panel.revision != pending.revision {
            return;
        }
        let preview_id = match &pending.read {
            Read::Diff(id) | Read::Text(id) | Read::Image(id) => Some(id),
            Read::Status
            | Read::Review
            | Read::Thumb { .. }
            | Read::Video { .. }
            | Read::Mutation
            | Read::Fetch { .. }
            | Read::Quota => None,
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
                let markdown = panel
                    .file_path
                    .as_deref()
                    .is_some_and(|path| file_view(path) == FileView::Markdown);
                panel.preview_loading = false;
                match reply.decode::<ReadText>() {
                    Ok(text) if !text.binary => {
                        let note = text.truncated.then(|| {
                            format!(
                                "Showing the start of a {} file · Open it to read the rest",
                                byte_size(text.byte_size.unwrap_or_default())
                            )
                        });
                        panel.preview = Some(if markdown {
                            markdown_preview(title, text.text, note)
                        } else {
                            text_preview(
                                title,
                                text.language.unwrap_or_else(|| "text".into()),
                                text.text,
                                false,
                                note,
                            )
                        })
                    }
                    // The File preview already there keeps its actions.
                    Ok(_) => {
                        panel.preview_error =
                            Some("This file isn't text, so it can't be shown here.".into())
                    }
                    Err(reason) => panel.preview_error = Some(preview_refusal(&reason).into()),
                }
            }
            Read::Image(_) => {
                let title = panel.preview_title.clone();
                panel.preview_loading = false;
                match reply.decode::<ReadImage>() {
                    Ok(picture) => match data_image(&picture.data_url) {
                        Some(image) => panel.preview = Some(Preview::Image { title, image }),
                        None => {
                            panel.preview_error =
                                Some("This image's format can't be shown here.".into())
                        }
                    },
                    Err(reason) => panel.preview_error = Some(preview_refusal(&reason).into()),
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
            Read::Quota | Read::Thumb { .. } | Read::Video { .. } | Read::Fetch { .. } => {}
        }
        cx.notify();
    }
    /// The one way to open the Artifacts panel on an item, for every caller (chat chips and
    /// file cards, tool rows, checks, boards, notifications, Oracle): activates `tile`, opens
    /// the sidebar on Artifacts, selects the item, scrolls it into view and shows its preview.
    /// An id the list does not hold that names a file still opens that file.
    pub(crate) fn open_artifact(
        &mut self,
        tile: u64,
        target: impl Into<ArtifactTarget>,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.iter().any(|t| t.key == tile) {
            return;
        }
        self.activate_tile(tile, cx);
        if !self.right_sidebar.prefs.open || self.right_sidebar.prefs.tab != RightTab::Artifacts {
            self.open_right_sidebar(RightTab::Artifacts, cx);
        }
        // The panel belongs to this chat before the selection lands, or the next frame resets it.
        self.sync_right_sidebar(cx);
        let target = target.into();
        // A stored chat that is still resuming has neither its list nor a session to read
        // the file through: the item opens when it does.
        if self.tile().session.is_none() && self.tile().stored.is_some() {
            self.right_sidebar.pending_open = Some((tile, target));
            cx.notify();
            return;
        }
        let item = match target {
            ArtifactTarget::Id(id) => artifact_for(&self.tile().artifacts, &id).map(|(_, a)| a),
            ArtifactTarget::Item(item) => Some(item),
        };
        if let Some(item) = item {
            // A second click on what is already showing (or loading) does not read it again.
            let showing = self
                .right_sidebar
                .panels
                .get(&self.active)
                .is_some_and(|p| {
                    p.selected.as_deref() == Some(item.id.as_str())
                        && p.preview_error.is_none()
                        && (p.preview.is_some() || p.preview_loading)
                });
            if !showing {
                self.select_right_artifact(item, cx);
            }
            self.right_sidebar.reveal.set(REVEAL_FRAMES);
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
        self.right_sidebar.drop_video(key);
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
                let resolved = resolve(&path, cwd.as_deref());
                panel.file_path = Some(resolved.clone());
                // Local videos only: web and other schemes keep their link behavior.
                let video = matches!(
                    media::thumb_source(&Output::File(path.clone())),
                    Some(ThumbSource::Gateway { video: true, .. })
                );
                if video {
                    // Played inline; a video is never previewed as bytes or text.
                    panel.preview = Some(Preview::Video {
                        title: item.title,
                        thumb: media::thumb_key(&path).into_owned(),
                    });
                    panel.video = Some(Video::new(resolved, sid));
                } else if image && path.starts_with("https://") {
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
        let shown = state.width(available);
        if self.classic || shown == 0. {
            return div().into_any_element();
        }
        let width = state.full_width(available).round();
        let mut panel = column()
            .id("right-sidebar")
            .relative()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(width))
            .min_h_0()
            .overflow_hidden()
            .border_l_1()
            .border_color(palette.hairline)
            .bg(
                if self.boards.open || self.boards.moving || self.screen.open {
                    palette.elevated
                } else {
                    palette.sidebar
                },
            )
            .on_click(cx.listener(|app, _, window, cx| {
                let editing_commit = app
                    .right_sidebar
                    .panels
                    .get(&app.active)
                    .and_then(|p| p.commit.as_ref())
                    .is_some_and(|e| e.read(cx).focus.is_focused(window));
                let editing_decision = app.right_sidebar.evidence.editing(window, cx);
                if !editing_commit && !editing_decision {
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
                            .text_size(crate::theme::scaled(if tight { 12. } else { 14. }))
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
                        button("rightbar-refresh", "Refresh", palette)
                            .text_size(crate::theme::scaled(12.))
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
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.toggle_right_sidebar(cx);
                        app.focus_draft(window, cx);
                    })),
                ),
        );
        let data = state.panels.get(&self.active);
        panel = panel.child(
            muted(self.tile().title.clone(), palette)
                .text_size(crate::theme::scaled(12.))
                .px(px(20.))
                .pb(px(14.))
                .line_clamp(1)
                .flex_none(),
        );
        panel = panel.child(div().h(px(1.)).flex_none().bg(palette.line));
        panel = match tab {
            RightTab::Artifacts => panel.child(self.right_artifacts(palette, data, cx)),
            RightTab::Changes => panel.child(self.right_changes(palette, data, cx)),
            RightTab::Quota => panel.child(self.right_quota(palette)),
        };
        // Previews belong to the chat tabs; Quota has none.
        if let Some(data) = data.filter(|_| tab != RightTab::Quota) {
            // A preview carries its own loading and refusal lines under its heading.
            if let Some(preview) = &data.preview {
                panel = panel.child(self.right_preview(preview, palette, cx));
            } else {
                if data.preview_loading {
                    panel = panel.child(preview_skeleton(palette).p(px(20.)));
                }
                if let Some(error) = &data.preview_error {
                    panel = panel
                        .child(preview_refused(error.clone(), palette, &self.probe).p(px(20.)));
                }
            }
        }
        div()
            .relative()
            .w(px(shown))
            .flex_none()
            .min_h_0()
            .overflow_hidden()
            .children(probe::region(&self.probe, "rightbar-panel", None))
            .child(panel)
            .when(!state.prefs.open, |slot| {
                slot.child(div().absolute().inset_0().occlude())
            })
            .when(state.prefs.open && state.progress == 1., |slot| {
                slot.child(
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
                                app.right_sidebar.drag =
                                    Some((event.position.x, app.right_sidebar.prefs.width));
                                cx.stop_propagation();
                            }),
                        ),
                )
            })
            .into_any_element()
    }
}
/// Lines shaped like the text that is loading.
fn preview_skeleton(palette: Palette) -> Div {
    column()
        .gap(px(10.))
        .children([0.9, 0.72, 0.84, 0.5].map(|width| {
            div()
                .h(px(10.))
                .w(relative(width))
                .rounded(px(4.))
                .bg(palette.ink.opacity(if palette.dark { 0.07 } else { 0.06 }))
        }))
}
/// One plain sentence for a file that cannot be shown.
fn preview_refused(text: String, palette: Palette, probe: &Option<probe::Probe>) -> Div {
    row()
        .relative()
        .items_start()
        .gap(px(8.))
        .children(probe::region(probe, "rightbar-preview-error", None))
        .child(
            div()
                .mt(px(6.))
                .size(px(6.))
                .flex_none()
                .rounded_full()
                .bg(palette.error),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(crate::theme::scaled(12.5))
                .text_color(palette.ink.opacity(0.82))
                .child(text),
        )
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
    use super::{Panel, State, ThumbQueue, Video, media, resolve};

    #[test]
    fn disconnect_stops_inline_video_and_lets_thumbnails_retry() {
        let mut state = State::default();
        let mut video = Video::new("/work/demo.mp4".into(), "session".into());
        video.play();
        let mut thumbs = ThumbQueue::default();
        assert!(thumbs.start("demo.mp4"));
        state.panels.insert(
            3,
            Panel {
                video: Some(video),
                thumbs,
                ..Default::default()
            },
        );
        state.playing = Some(3);
        state.disconnect();
        let panel = &state.panels[&3];
        let video = panel.video.as_ref().unwrap();
        assert_eq!(video.status(), &media::Status::Idle);
        assert!(video.frame().is_none());
        assert!(
            panel.thumbs.get("demo.mp4").is_none(),
            "retried after reconnect"
        );
        assert!(state.playing.is_none() && state.speaker.is_none());
        state.drop_video(3);
        assert!(state.panels[&3].video.is_none());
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
