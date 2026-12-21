//! A delivered `MEDIA:<path>` file in its authored place in a reply.
//!
//! Images load through the gateway's authenticated file route for the tile's
//! stored session (the same route and guards as the Artifacts preview), so a
//! gateway reads from the session's configured file backend. Only absolute or
//! home-relative image paths are requested; everything else, and any refusal, is a
//! quiet file card.
//!
//! A plain click reads the file in the right sidebar (its Artifacts row selected), or opens
//! it with the computer's app when the sidebar cannot show it. Hover shows the other
//! actions; a right click lists them all (`file_actions_ui`).
use crate::{
    probe::Probe,
    theme::Palette,
    transcript_selection::{Binding, FileRequest, FileVerb, Media, ViewImage},
    ui::{column, row},
};
use base64::Engine as _;
use gpui::{prelude::*, *};
use hermes_desktop_gpui::right_sidebar::{self, FileView};
use std::sync::Arc;

/// The formats the transcript can decode from the route's data URL.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg"];
const MAX_HEIGHT: f32 = 420.;
const PLACEHOLDER_HEIGHT: f32 = 168.;

fn is_image(path: &str) -> bool {
    file_name(path)
        .rsplit_once('.')
        .is_some_and(|(_, ext)| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Paths the transcript can ask the gateway's file backend to resolve.
fn fetchable(path: &str) -> bool {
    if path.contains(char::is_control) {
        return false;
    }
    if let Some(path) = path.strip_prefix("file://") {
        let path = path.strip_prefix("localhost").unwrap_or(path);
        return path.starts_with('/') && !path.starts_with("//");
    }
    (path.starts_with('/') && !path.starts_with("//"))
        || path.starts_with("~/")
        || matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

fn file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(trimmed)
}

#[derive(IntoElement)]
pub struct MediaBlock {
    pub path: String,
    pub settled: bool,
    pub binding: Option<Binding>,
    pub palette: Palette,
    pub probe: Option<Probe>,
}

impl MediaBlock {
    fn region(&self, kind: &str) -> Option<Canvas<()>> {
        let probe = self.probe.as_ref()?;
        let key = self.binding.as_ref().map_or((0, 0), |b| b.key);
        Some(probe.region(format!("media-{kind}/{}-{}", key.0, key.1), None))
    }
}

pub(crate) fn data_image(url: &str) -> Option<Arc<Image>> {
    let (header, data) = url.split_once(',')?;
    if data.len() > 12 * 1024 * 1024 {
        return None;
    }
    let format = match header
        .strip_prefix("data:image/")?
        .strip_suffix(";base64")?
    {
        "png" => ImageFormat::Png,
        "jpeg" | "jpg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "svg+xml" => ImageFormat::Svg,
        _ => return None,
    };
    Some(Arc::new(Image::from_bytes(
        format,
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?,
    )))
}

/// A small icon action over a file card or image, shown on hover.
fn hover_action(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    palette: Palette,
    probe: Option<Canvas<()>>,
) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .size(px(28.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        // One depth cue: an opaque fill, readable over a picture and over glass.
        .bg(palette.elevated)
        .hover(move |s| s.bg(palette.hover))
        .children(probe)
        .tooltip(crate::shell_widgets::tooltip(label, palette))
        .child(crate::icons::icon(icon, palette.ink.opacity(0.8), 14.))
}

/// The folder a file sits in, shortened to its last two parts.
fn folder(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let (parent, _) = trimmed.rsplit_once(['/', '\\'])?;
    let parts: Vec<&str> = parent
        .rsplit(['/', '\\'])
        .filter(|p| !p.is_empty())
        .take(3)
        .collect();
    match parts.len() {
        0 => Some("/".into()),
        1 | 2 => Some(parent.to_owned()).filter(|p| !p.is_empty()),
        _ => Some(format!("…/{}/{}", parts[1], parts[0])),
    }
}

impl RenderOnce for MediaBlock {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.palette;
        let image = is_image(&self.path) && fetchable(&self.path);
        let mut state = self
            .settled
            .then(|| {
                self.binding
                    .as_ref()
                    .and_then(|b| b.state.read(cx).media.get(&self.path).cloned())
            })
            .flatten();
        if image
            && self.settled
            && state.is_none()
            && let Some(binding) = &self.binding
            && binding.state.read(cx).media_scope.is_some()
        {
            let path = self.path.clone();
            binding
                .state
                .update(cx, |selection, cx| selection.want_media(&path, cx));
            state = Some(Media::Loading);
        }
        let name = SharedString::from(file_name(&self.path).to_owned());
        // A delivered file answers once its reply settles; while it streams it is only named.
        let live = self.settled.then(|| self.binding.clone()).flatten();
        let request = {
            let binding = live.clone();
            let path = self.path.clone();
            move |verb: FileVerb, cx: &mut App| {
                if let Some(binding) = &binding {
                    let request = FileRequest(path.clone(), verb);
                    binding.state.update(cx, |_, cx| cx.emit(request));
                }
            }
        };
        let click = {
            let request = request.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                request(FileVerb::Read, cx);
                cx.stop_propagation();
            }
        };
        let menu = {
            let request = request.clone();
            move |event: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                request(FileVerb::Menu(event.position), cx);
                cx.stop_propagation();
            }
        };
        let action = |id: &'static str, icon, label, verb: FileVerb, region: &str| {
            let request = request.clone();
            hover_action(id, icon, label, palette, self.region(region)).on_click(
                move |event: &ClickEvent, _, cx: &mut App| {
                    let verb = match verb {
                        FileVerb::Menu(_) => FileVerb::Menu(event.position()),
                        verb => verb,
                    };
                    request(verb, cx);
                    cx.stop_propagation();
                },
            )
        };
        let key = self.binding.as_ref().map_or(0, |binding| binding.key.1);
        let id = ("transcript-media", key);
        let group = SharedString::from(format!("transcript-media-{key}"));
        match state {
            Some(Media::Ready(source, original)) if image => {
                let dimensions = source.size(0).map(|value| px(value.0 as f32));
                let height = dimensions.height.min(px(MAX_HEIGHT));
                let width = dimensions.width * (height / dimensions.height);
                let mut frame = div()
                    .id("image")
                    .relative()
                    .w_full()
                    .cursor_pointer()
                    .children(self.region("image"));
                frame.style().aspect_ratio = Some(dimensions.width / dimensions.height);
                let view = self.binding.clone();
                let file = name.to_string();
                let frames = source.clone();
                let full = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    if let Some(binding) = &view {
                        let request = ViewImage(file.clone(), original.clone(), frames.clone());
                        binding.state.update(cx, |_, cx| cx.emit(request));
                    }
                    cx.stop_propagation();
                };
                column()
                    .id(id)
                    .group(group.clone())
                    .relative()
                    .w(width)
                    .max_w_full()
                    .flex_none()
                    .gap(px(6.))
                    .child(
                        frame
                            .on_click(click.clone())
                            .on_mouse_down(MouseButton::Right, menu.clone())
                            .child(
                                img(source)
                                    .absolute()
                                    .inset_0()
                                    .size_full()
                                    .rounded(px(8.))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .when(live.is_some(), |frame| {
                                frame.child(
                                    row()
                                        .absolute()
                                        .top(px(8.))
                                        .right(px(8.))
                                        .gap(px(4.))
                                        .invisible()
                                        .group_hover(group.clone(), |s| s.visible())
                                        .child(
                                            hover_action(
                                                "media-view",
                                                "fullscreen",
                                                "View full size",
                                                palette,
                                                self.region("view"),
                                            )
                                            .on_click(full),
                                        )
                                        .child(action(
                                            "media-save",
                                            "download",
                                            "Save as…",
                                            FileVerb::SaveAs,
                                            "save",
                                        ))
                                        .child(action(
                                            "media-more",
                                            "more",
                                            "More for this file",
                                            FileVerb::Menu(Point::default()),
                                            "more",
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("caption")
                            .cursor_pointer()
                            .on_click(click)
                            .on_mouse_down(MouseButton::Right, menu)
                            .child(caption(name, palette)),
                    )
                    .into_any_element()
            }
            Some(Media::Loading) if image => column()
                .w_full()
                .relative()
                .flex_none()
                .gap(px(6.))
                .children(self.region("loading"))
                .child(
                    row()
                        .w_full()
                        .h(px(PLACEHOLDER_HEIGHT))
                        .justify_center()
                        .gap(px(8.))
                        .rounded(px(8.))
                        .bg(palette
                            .ink
                            .opacity(if palette.dark { 0.045 } else { 0.035 }))
                        .border_1()
                        .border_color(palette.ink.opacity(0.06))
                        .text_size(crate::theme::scaled(12.))
                        .text_color(palette.muted)
                        .child(crate::icons::icon("image", palette.muted, 14.))
                        .child("Loading image…"),
                )
                .child(caption(name, palette))
                .into_any_element(),
            other => {
                let failed = matches!(other, Some(Media::Failed(_)));
                let kind = right_sidebar::file_kind(&self.path);
                let external = right_sidebar::file_view(&self.path) == FileView::External;
                let note: SharedString = match other {
                    Some(Media::Failed(reason)) => reason,
                    _ if !self.settled => "Receiving…".into(),
                    _ => match folder(&self.path) {
                        Some(folder) => format!("{kind} · {folder}").into(),
                        None => kind.into(),
                    },
                };
                let icon = match right_sidebar::file_view(&self.path) {
                    FileView::Image => "image",
                    FileView::Markdown => "book",
                    FileView::External if kind == "Archive" => "archive",
                    FileView::Text if kind == "Code" => "terminal",
                    FileView::Text if kind == "Data" || kind == "Table" => "database",
                    FileView::Video => "panel-bottom",
                    _ => "file",
                };
                let retry = failed.then(|| self.binding.clone()).flatten();
                let path = self.path.clone();
                let tile = div()
                    .size(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(palette.ink.opacity(if palette.dark { 0.06 } else { 0.045 }))
                    .child(crate::icons::icon(icon, palette.ink.opacity(0.7), 16.));
                row()
                    .id(id)
                    .group(group.clone())
                    .w_full()
                    .max_w(px(560.))
                    .relative()
                    .flex_none()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(palette.line)
                    .children(self.region("fallback"))
                    .when(live.is_some(), |card| {
                        card.cursor_pointer()
                            .hover(move |s| s.bg(palette.hover))
                            .on_click(click)
                            .on_mouse_down(MouseButton::Right, menu)
                    })
                    .child(tile)
                    .child(
                        column()
                            .min_w_0()
                            .flex_1()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.ink)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(palette.muted)
                                    .truncate()
                                    .child(note),
                            ),
                    )
                    .when(live.is_some(), |card| {
                        card.child(
                            row()
                                .gap(px(4.))
                                .flex_none()
                                .invisible()
                                .group_hover(group.clone(), |s| s.visible())
                                .child(if external {
                                    action(
                                        "media-preview",
                                        "sidebar-right",
                                        "Open in sidebar",
                                        FileVerb::Preview,
                                        "preview",
                                    )
                                } else {
                                    action(
                                        "media-open",
                                        "arrow-right",
                                        "Open with default app",
                                        FileVerb::OpenWithApp,
                                        "open",
                                    )
                                })
                                .child(action(
                                    "media-save",
                                    "download",
                                    "Save as…",
                                    FileVerb::SaveAs,
                                    "save",
                                ))
                                .child(action(
                                    "media-more",
                                    "more",
                                    "More for this file",
                                    FileVerb::Menu(Point::default()),
                                    "more",
                                )),
                        )
                    })
                    .when_some(retry, |row, binding| {
                        row.child(crate::ui::button("retry-media", "Retry", palette).on_click(
                            move |_, _, cx| {
                                binding.state.update(cx, |selection, cx| {
                                    if matches!(selection.media.get(&path), Some(Media::Failed(_)))
                                    {
                                        selection.media.remove(&path);
                                        selection.want_media(&path, cx);
                                        cx.notify();
                                    }
                                });
                                cx.stop_propagation();
                            },
                        ))
                    })
                    .into_any_element()
            }
        }
    }
}

fn caption(name: SharedString, palette: Palette) -> impl IntoElement {
    row()
        .gap(px(5.))
        .text_size(crate::theme::scaled(12.))
        .text_color(palette.muted)
        .child(crate::icons::icon("image", palette.muted, 12.))
        .child(div().truncate().child(name))
}

#[cfg(test)]
mod tests {
    use super::{fetchable, file_name, folder, is_image};

    #[test]
    fn a_card_names_the_folder_briefly() {
        assert_eq!(
            folder("/home/u/project/docs/notes.md").as_deref(),
            Some("…/project/docs")
        );
        assert_eq!(folder("/tmp/a.md").as_deref(), Some("/tmp"));
        assert_eq!(folder("/a.md").as_deref(), Some("/"));
        assert_eq!(
            folder("C:\\work\\out\\a b.txt").as_deref(),
            Some("…/work/out")
        );
        assert_eq!(folder("notes.md"), None);
    }

    #[test]
    fn only_absolute_image_paths_are_requested() {
        assert!(is_image("/home/u/.cache/praxis/launcher-dark.png"));
        assert!(is_image("/tmp/Shot.JPEG"));
        assert!(!is_image("/workspace/report.pdf"));
        assert!(!is_image("/etc/passwd"));
        assert!(fetchable("/home/u/a.png") && fetchable("~/a.png") && fetchable("C:\\a.png"));
        assert!(fetchable("file:///tmp/a.png"));
        assert!(fetchable("file://localhost/tmp/a.png"));
        assert!(!fetchable("file://other-host/tmp/a.png"));
        assert!(!fetchable("//other-host/share/a.png"));
        assert!(!fetchable("a.png") && !fetchable("./a.png") && !fetchable("https://x/a.png"));
        assert_eq!(
            file_name("/home/u/.cache/x/launcher-dark.png"),
            "launcher-dark.png"
        );
        assert_eq!(file_name("C:\\shots\\a.png"), "a.png");
    }
}
