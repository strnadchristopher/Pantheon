//! A delivered `MEDIA:<path>` file in its authored place in a reply.
//!
//! Images load through the gateway's authenticated file route for the tile's
//! stored session (the same route and guards as the Artifacts preview), so a
//! gateway reads from the session's configured file backend. Only absolute or
//! home-relative image paths are requested; everything else, and any refusal, is a
//! quiet file row that keeps the path as a selectable literal.
use crate::{
    probe::Probe,
    theme::Palette,
    transcript_selection::{Binding, Media, OpenArtifacts, ViewImage},
    transcript_text::TranscriptText,
    ui::{column, row},
};
use base64::Engine as _;
use gpui::{prelude::*, *};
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
        let open = self.binding.clone();
        let open_artifacts = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(binding) = &open {
                binding.state.update(cx, |_, cx| cx.emit(OpenArtifacts));
            }
            cx.stop_propagation();
        };
        let key = self.binding.as_ref().map_or(0, |binding| binding.key.1);
        let id = ("transcript-media", key);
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
                column()
                    .id(id)
                    .relative()
                    .w(width)
                    .max_w_full()
                    .flex_none()
                    .gap(px(6.))
                    .child(
                        frame
                            .tooltip(crate::shell_widgets::tooltip("View image", palette))
                            .on_click(move |_, _, cx| {
                                if let Some(binding) = &view {
                                    let request =
                                        ViewImage(file.clone(), original.clone(), frames.clone());
                                    binding.state.update(cx, |_, cx| cx.emit(request));
                                }
                                cx.stop_propagation();
                            })
                            .child(
                                img(source)
                                    .absolute()
                                    .inset_0()
                                    .size_full()
                                    .rounded(px(8.))
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    // The caption keeps the existing way into Artifacts.
                    .child(
                        div()
                            .id("caption")
                            .cursor_pointer()
                            .tooltip(crate::shell_widgets::tooltip(
                                "View image in Artifacts",
                                palette,
                            ))
                            .on_click(open_artifacts)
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
                let (icon, note): (&str, SharedString) = match other {
                    Some(Media::Failed(reason)) => ("image", reason),
                    _ if image && !self.settled => ("image", "Receiving…".into()),
                    _ if image => ("image", "Open the chat to load this image".into()),
                    _ if is_image(&self.path) => (
                        "image",
                        "Image path needs a location on the connected machine".into(),
                    ),
                    _ => ("file", "File attachment".into()),
                };
                let retry = matches!(
                    self.binding
                        .as_ref()
                        .and_then(|b| b.state.read(cx).media.get(&self.path)),
                    Some(Media::Failed(_))
                )
                .then(|| self.binding.clone())
                .flatten();
                let literal = self.binding.clone();
                let path = self.path.clone();
                let show_artifacts = !is_image(&path) && self.settled && self.binding.is_some();
                row()
                    .id(id)
                    .w_full()
                    .relative()
                    .flex_none()
                    .items_start()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(palette.line)
                    .children(self.region("fallback"))
                    .child(div().pt(px(2.)).flex_none().child(crate::icons::icon(
                        icon,
                        palette.muted,
                        15.,
                    )))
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
                                    .child(note),
                            )
                            // The path stays exact and selectable, never a link.
                            .child(
                                div()
                                    .pt(px(4.))
                                    .text_color(palette.ink.opacity(0.78))
                                    .child(TranscriptText {
                                        value: self.path.clone(),
                                        selection: literal,
                                        links: Vec::new(),
                                        code: true,
                                        highlighting: None,
                                        paint: None,
                                        observe: None,
                                        spans: Vec::new(),
                                        size: None,
                                        accent: Some(palette.brand_ink),
                                        fade_tail: 0,
                                        fade_alphas: Vec::new(),
                                    }),
                            ),
                    )
                    .when(show_artifacts, |row| {
                        row.child(
                            crate::ui::button("view-media-artifact", "Artifacts", palette)
                                .on_click(open_artifacts),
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
    use super::{fetchable, file_name, is_image};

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
