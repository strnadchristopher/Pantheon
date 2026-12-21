//! Compact chat output rows and read-only previews.
use super::*;
use crate::transcript_selection::FileVerb;
use unicode_segmentation::UnicodeSegmentation;

impl Workspace {
    pub(super) fn right_artifacts(
        &self,
        palette: Palette,
        data: Option<&Panel>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tile = self.tile();
        let items = tile.artifacts.clone();
        let drawer = self.proof_drawer(palette, cx);
        let ledger = self.decision_ledger(palette, cx);
        // An item opened from elsewhere scrolls into view (its row follows the drawers), and
        // keeps asking until it is: the list may have only just opened.
        let reveal = &self.right_sidebar.reveal;
        if reveal.get() > 0
            && let Some(at) = data
                .and_then(|d| d.selected.as_deref())
                .and_then(|id| items.iter().position(|item| item.id == id))
        {
            let handle = &self.right_sidebar.items_scroll;
            let row = usize::from(drawer.is_some()) + usize::from(ledger.is_some()) + at;
            let view = handle.bounds();
            let offset = handle.offset().y;
            let shown = view.size.height > px(1.)
                && handle.bounds_for_item(row).is_some_and(|b| {
                    b.top() + offset >= view.top() - px(1.)
                        && b.bottom() + offset <= view.bottom() + px(1.)
                });
            if shown {
                reveal.set(0);
            } else {
                handle.scroll_to_item(row);
                reveal.set(reveal.get() - 1);
                cx.notify();
            }
        }
        column()
            .id("rightbar-items")
            .track_scroll(&self.right_sidebar.items_scroll)
            .min_h_0()
            .max_h(relative(if data.is_some_and(|d| d.preview.is_some()) {
                0.43
            } else {
                1.
            }))
            .flex_shrink()
            .overflow_y_scroll()
            .p(px(12.))
            .children(drawer)
            .children(ledger)
            .when(items.is_empty(), |list| {
                list.child(
                    muted("No artifacts in this chat yet.", palette)
                        .text_size(crate::theme::scaled(12.))
                        .p(px(8.)),
                )
            })
            .children(items.into_iter().enumerate().map(|(index, item)| {
                let source = media::thumb_source(&item.output);
                let video = matches!(source, Some(ThumbSource::Gateway { video: true, .. }));
                let kind = match &item.output {
                    Output::Image(_) => "Image",
                    Output::Code { .. } => "Code",
                    Output::Metric(_) => "Metric",
                    Output::File(_) if video => "Video",
                    Output::File(_) => "File",
                };
                let glyph = match kind {
                    "Image" => "image",
                    "Metric" => "chart",
                    _ => "file",
                };
                let thumb = source.and_then(|source| {
                    data?
                        .thumbs
                        .ready(&media::thumb_key(source.path()))
                        .cloned()
                });
                let selected = data.and_then(|d| d.selected.as_deref()) == Some(item.id.as_str());
                let portal_icons = self.portal_icons;
                // A fixed 48px tile whether or not (or however) the thumbnail loads.
                let tile = div()
                    .relative()
                    .size(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(palette.ink.opacity(0.05))
                    .child(match thumb {
                        Some(image) => img(image)
                            .size(px(48.))
                            .object_fit(ObjectFit::Cover)
                            .rounded(px(8.))
                            .with_fallback(move || {
                                theme::icon(glyph, "", palette.muted, 20., portal_icons)
                            })
                            .into_any_element(),
                        None => theme::icon(glyph, "", palette.muted, 20., self.portal_icons),
                    })
                    .when(video, |tile| {
                        tile.child(
                            div()
                                .absolute()
                                .right(px(4.))
                                .bottom(px(4.))
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(black().opacity(0.62))
                                .child(play_glyph(white(), 10.)),
                        )
                    });
                row()
                    .id(("rightbar-item", index))
                    .w_full()
                    .min_h(px(68.))
                    .px(px(10.))
                    .py(px(10.))
                    .gap(px(12.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .bg(palette.ink.opacity(if selected { 0.07 } else { 0.025 }))
                    .hover(|s| s.bg(palette.hover))
                    .mb(px(6.))
                    .children(probe::region(
                        &self.probe,
                        format!("rightbar-item-{index}"),
                        None,
                    ))
                    .child(tile)
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(5.))
                            .child(
                                row_title(item.title.clone())
                                    .text_size(crate::theme::scaled(14.5))
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                muted(
                                    match &item.output {
                                        // A file says what it is, as its card in the chat does.
                                        Output::Image(_) if item.meta.starts_with("File") => {
                                            "Image · in this chat".to_owned()
                                        }
                                        Output::File(path) if item.meta.starts_with("File") => {
                                            let kind =
                                                if video { "Video" } else { file_kind(path) };
                                            format!("{kind} · in this chat")
                                        }
                                        _ => item.meta.clone(),
                                    },
                                    palette,
                                )
                                .text_size(crate::theme::scaled(12.))
                                .line_clamp(1),
                            ),
                    )
                    .on_click(
                        cx.listener(move |app, _, _, cx| {
                            app.select_right_artifact(item.clone(), cx)
                        }),
                    )
            }))
    }
    pub(super) fn right_preview(
        &self,
        preview: &Preview,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = match preview {
            Preview::Text { title, .. }
            | Preview::Markdown { title, .. }
            | Preview::Image { title, .. }
            | Preview::Metric { title, .. }
            | Preview::File { title, .. }
            | Preview::Video { title, .. } => title,
        };
        let mut heading = row()
            .px(px(20.))
            .py(px(10.))
            .gap(px(6.))
            .flex_none()
            .border_t_1()
            .border_color(palette.line)
            .child(
                row_title(title.clone())
                    .flex_1()
                    .text_size(crate::theme::scaled(12.))
                    .font_weight(FontWeight::SEMIBOLD),
            );
        if let Preview::Text { text, .. } | Preview::Markdown { text, .. } = preview {
            let text = text.clone();
            heading = heading.child(
                button("rightbar-copy", "Copy", palette)
                    .children(probe::region(&self.probe, "rightbar-copy", None))
                    .text_size(crate::theme::scaled(12.))
                    .tooltip(crate::shell_widgets::tooltip("Copy the text", palette))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
                    }),
            );
        }
        let file = match preview {
            Preview::File { path, .. } => Some(path.clone()),
            _ => self
                .right_sidebar
                .panels
                .get(&self.active)
                .and_then(|p| p.file_path.clone()),
        };
        if let Some(path) = file {
            // Every file preview offers the same actions as its card in the chat.
            let tile = self.active;
            let open = path.clone();
            heading = heading
                .child(
                    right_icon(
                        "rightbar-open",
                        "arrow-right",
                        "Open with default app",
                        palette,
                        cx,
                    )
                    .children(probe::region(&self.probe, "rightbar-open", None))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.file_verb(tile, open.clone(), FileVerb::OpenWithApp, cx)
                    })),
                )
                .child(
                    right_icon(
                        "rightbar-file-more",
                        "more",
                        "More for this file",
                        palette,
                        cx,
                    )
                    .children(probe::region(&self.probe, "rightbar-file-more", None))
                    .on_click(cx.listener(
                        move |app, event: &ClickEvent, _, cx| {
                            app.open_file_menu(tile, path.clone(), event.position(), true, cx)
                        },
                    )),
                );
        }
        let panel = self.right_sidebar.panels.get(&self.active);
        let loading = panel.is_some_and(|p| p.preview_loading);
        let refused = panel.and_then(|p| p.preview_error.clone());
        let status = if let Some(reason) = refused.clone() {
            Some(
                super::preview_refused(reason, palette, &self.probe)
                    .px(px(20.))
                    .pb(px(12.)),
            )
        } else if loading {
            Some(super::preview_skeleton(palette).px(px(20.)).pb(px(16.)))
        } else {
            None
        };
        let body = match preview {
            Preview::Text {
                language,
                lines,
                diff,
                note,
                ..
            } => {
                let widest = lines
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, line)| line.len())
                    .map(|(i, _)| i);
                let lines = lines.clone();
                let diff = *diff;
                let language = language.clone();
                column()
                    .flex_1()
                    .min_h_0()
                    .when_some(note.clone(), |c, n| {
                        c.child(
                            muted(n, palette)
                                .px(px(20.))
                                .pb(px(8.))
                                .text_size(crate::theme::scaled(11.)),
                        )
                    })
                    .child(
                        uniform_list(
                            ("rightbar-preview", self.active as usize),
                            lines.len(),
                            move |range, _, _| {
                                range
                                    .map(|i| {
                                        let line = &lines[i];
                                        let (bg, ink) = if diff
                                            && line.starts_with('+')
                                            && !line.starts_with("+++")
                                        {
                                            (palette.online.opacity(0.06), palette.ink)
                                        } else if diff
                                            && line.starts_with('-')
                                            && !line.starts_with("---")
                                        {
                                            (palette.error.opacity(0.06), palette.ink)
                                        } else {
                                            (
                                                transparent_black(),
                                                if diff && line.starts_with("@@") {
                                                    palette.muted
                                                } else {
                                                    palette.ink
                                                },
                                            )
                                        };
                                        div()
                                            .h(px(22.))
                                            .px(px(20.))
                                            .bg(bg)
                                            .font_family("JetBrains Mono")
                                            .text_size(crate::theme::scaled(11.))
                                            .text_color(ink)
                                            .whitespace_nowrap()
                                            .child(highlight_line(line, &language, palette))
                                    })
                                    .collect()
                            },
                        )
                        .with_width_from_item(widest)
                        .with_horizontal_sizing_behavior(
                            ListHorizontalSizingBehavior::Unconstrained,
                        )
                        .h_full()
                        .min_h_0(),
                    )
                    .into_any_element()
            }
            Preview::Image { image, .. } => column()
                .id("rightbar-image-preview")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(20.))
                .children(probe::region(&self.probe, "rightbar-image", None))
                .child(
                    img(match image {
                        ImageSource::Resource(Resource::Uri(uri)) => {
                            crate::plugin_images::source(uri.to_string().into())
                        }
                        _ => image.clone(),
                    })
                    .id("artifact-picture")
                    .cursor_pointer()
                    .on_click(cx.listener({
                        let source = image.clone();
                        move |app, _, window, cx| match &source {
                            ImageSource::Image(bytes) => {
                                app.open_image_viewer("Image".into(), bytes.clone(), None, cx)
                            }
                            ImageSource::Resource(Resource::Uri(url)) => {
                                if let Some(crate::transcript_selection::ViewImage(
                                    name,
                                    image,
                                    frames,
                                )) = crate::plugin_images::loaded(url.as_ref(), window, cx)
                                {
                                    app.open_image_viewer(name, image, Some(frames), cx);
                                }
                            }
                            _ => {}
                        }
                    }))
                    .w_full()
                    .object_fit(ObjectFit::Contain)
                    .with_loading(move || {
                        muted("Loading image…", palette)
                            .text_size(crate::theme::scaled(12.))
                            .into_any_element()
                    })
                    .with_fallback(move || {
                        muted("Image unavailable. Select the artifact to retry.", palette)
                            .text_size(crate::theme::scaled(12.))
                            .into_any_element()
                    })
                    .rounded(px(8.)),
                )
                .into_any_element(),
            Preview::Video { thumb, .. } => self.right_video(thumb, palette, cx),
            Preview::Metric { value, .. } => div()
                .p(px(20.))
                .font_family("JetBrains Mono")
                .text_size(crate::theme::scaled(22.))
                .child(value.clone())
                .into_any_element(),
            Preview::File { path, .. } => {
                // A kind the sidebar cannot show (or not yet: while it loads): what it is, and
                // the one action that reads it.
                let tile = self.active;
                let path = path.clone();
                let kind = file_kind(&path);
                column()
                    .px(px(20.))
                    .pb(px(16.))
                    .gap(px(10.))
                    .when(!loading && refused.is_none(), |c| {
                        c.child(
                            muted(
                                if file_view(&path) == FileView::External {
                                    format!("{kind} · opens in its own app")
                                } else {
                                    kind.to_owned()
                                },
                                palette,
                            )
                            .text_size(crate::theme::scaled(12.)),
                        )
                    })
                    // Nothing to open once the file is gone.
                    .when(
                        refused.as_deref() != Some(preview_refusal("not found")),
                        |c| {
                            c.child(
                                row().gap(px(8.)).child(
                                    button("rightbar-open-file", "Open with default app", palette)
                                        .children(probe::region(
                                            &self.probe,
                                            "rightbar-open-file",
                                            None,
                                        ))
                                        .text_size(crate::theme::scaled(12.))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.file_verb(
                                                tile,
                                                path.clone(),
                                                FileVerb::OpenWithApp,
                                                cx,
                                            )
                                        })),
                                ),
                            )
                        },
                    )
                    .into_any_element()
            }
            Preview::Markdown { blocks, note, .. } => {
                let highlighting = self.highlighting.as_ref();
                column()
                    .id("rightbar-markdown")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .pb(px(20.))
                    .gap(px(10.))
                    .text_size(crate::theme::scaled(13.))
                    .text_color(palette.ink)
                    .children(probe::region(&self.probe, "rightbar-markdown", None))
                    .children(
                        note.clone()
                            .map(|n| muted(n, palette).text_size(crate::theme::scaled(11.))),
                    )
                    .children(blocks.iter().map(|block| {
                        crate::ui::render_md_block(
                            block,
                            palette,
                            None,
                            highlighting.map(|h| (h, &**cx)),
                            false,
                            None,
                        )
                    }))
                    .into_any_element()
            }
        };
        column()
            .flex_1()
            .min_h_0()
            .children(probe::region(&self.probe, "rightbar-preview", None))
            .child(heading)
            .children(status)
            .child(body)
            .into_any_element()
    }
    /// The inline player: the frame (or poster) on a 16:9 screen, one
    /// Play/Pause/Replay control and the elapsed clock. Never the file's bytes.
    fn right_video(&self, thumb: &str, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let panel = self.right_sidebar.panels.get(&self.active);
        let video = panel.and_then(|p| p.video.as_ref());
        let status = video.map_or(media::Status::Idle, |v| v.status().clone());
        let frame = video.and_then(|v| v.frame()).cloned();
        let poster = panel.and_then(|p| p.thumbs.ready(thumb)).cloned();
        let elapsed = media::clock(video.map_or(0, |v| v.elapsed_ms()));
        let active = matches!(status, media::Status::Playing | media::Status::Buffering);
        let (label, control) = match &status {
            media::Status::Playing | media::Status::Buffering => ("Pause", "rightbar-video-pause"),
            media::Status::Ended => ("Replay", "rightbar-video-play"),
            media::Status::Failed(_) => ("Retry", "rightbar-video-play"),
            media::Status::Idle | media::Status::Paused => ("Play", "rightbar-video-play"),
        };
        let failed = matches!(status, media::Status::Failed(_));
        let note = match status {
            media::Status::Buffering => Some("Loading…".to_owned()),
            media::Status::Ended => Some("Ended".to_owned()),
            media::Status::Failed(reason) => Some(reason),
            _ => None,
        };
        let no_sound = self
            .right_sidebar
            .speaker
            .as_ref()
            .and_then(|speaker| speaker.error());
        let picture = match (frame, poster) {
            (Some(frame), _) => img(frame)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            (None, Some(poster)) => img(poster)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            (None, None) => theme::icon("file", "", white().opacity(0.5), 24., self.portal_icons),
        };
        let mut screen = div()
            .id("rightbar-video-screen")
            .relative()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(black())
            .cursor_pointer()
            .children(probe::region(&self.probe, "rightbar-video", None))
            .when(video.is_some_and(|v| v.elapsed_ms() >= 1000), |screen| {
                screen.children(probe::region(&self.probe, "rightbar-video-advanced", None))
            })
            .child(picture)
            .when(!active, |screen| {
                screen.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(44.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(black().opacity(0.55))
                                .child(play_glyph(white(), 22.)),
                        ),
                )
            })
            .on_click(cx.listener(|app, _, window, cx| app.toggle_right_video(window, cx)));
        screen.style().aspect_ratio = Some(16. / 9.);
        column()
            .id("rightbar-video-preview")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(20.))
            .gap(px(10.))
            .child(screen)
            .child(
                row()
                    .gap(px(10.))
                    .child(
                        button(control, label, palette)
                            .text_size(crate::theme::scaled(12.))
                            .children(probe::region(&self.probe, control, None))
                            .on_click(
                                cx.listener(|app, _, window, cx| {
                                    app.toggle_right_video(window, cx)
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .child(elapsed),
                    )
                    .children(note.map(|note| {
                        muted(note, palette)
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::theme::scaled(12.))
                            .line_clamp(2)
                            .when(failed, |note| note.text_color(palette.error))
                    })),
            )
            .children(no_sound.map(|reason| {
                muted(format!("Playing without sound · {reason}"), palette)
                    .text_size(crate::theme::scaled(11.))
            }))
            .into_any_element()
    }
}

/// A filled play triangle (the icon set has none), drawn to fill its box.
fn play_glyph(color: Hsla, size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let mut path = PathBuilder::fill();
            path.move_to(point(px(x + w * 0.28), px(y + h * 0.18)));
            path.line_to(point(px(x + w * 0.84), px(y + h * 0.5)));
            path.line_to(point(px(x + w * 0.28), px(y + h * 0.82)));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(size))
}

pub(super) fn text_preview(
    title: String,
    language: String,
    text: String,
    diff: bool,
    note: Option<String>,
) -> Preview {
    let mut end = text.len().min(512 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let note = if end < text.len() {
        Some("Showing first 512 KB · Copy includes the full text".into())
    } else {
        note
    };
    let lines = Arc::new(text[..end].lines().map(str::to_owned).collect());
    Preview::Text {
        title,
        language,
        text: Arc::new(text),
        lines,
        diff,
        note,
    }
}
/// A Markdown file, rendered as the chat renders Markdown (bounded like a text preview).
pub(super) fn markdown_preview(title: String, text: String, note: Option<String>) -> Preview {
    let mut end = text.len().min(512 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let note = if end < text.len() {
        Some("Showing first 512 KB · Copy includes the full text".into())
    } else {
        note
    };
    let blocks = Arc::new(crate::markdown::parse(&text[..end]));
    Preview::Markdown {
        title,
        text: Arc::new(text),
        blocks,
        note,
    }
}
pub(super) fn shortened(path: &str) -> String {
    let parts = path
        .trim_end_matches('/')
        .rsplit('/')
        .take(2)
        .collect::<Vec<_>>();
    format!(
        "…/{}",
        parts.into_iter().rev().collect::<Vec<_>>().join("/")
    )
}
pub(super) fn data_image(url: &str) -> Option<ImageSource> {
    crate::transcript_media::data_image(url).map(ImageSource::Image)
}
fn highlight_line(line: &str, language: &str, palette: Palette) -> StyledText {
    let mut highlights = Vec::new();
    if language != "diff" {
        let comment = line.find("//").or_else(|| {
            (language == "python" || language == "sh")
                .then(|| line.find('#'))
                .flatten()
        });
        if let Some(start) = comment {
            highlights.push((
                start..line.len(),
                HighlightStyle {
                    color: Some(palette.muted),
                    ..Default::default()
                },
            ));
        } else {
            for (start, word) in line.unicode_word_indices() {
                if [
                    "fn", "let", "pub", "use", "const", "struct", "impl", "return", "def",
                    "import", "from", "class", "if", "else", "true", "false", "None", "Some",
                ]
                .contains(&word)
                {
                    highlights.push((
                        start..start + word.len(),
                        HighlightStyle {
                            color: Some(palette.brand_ink),
                            ..Default::default()
                        },
                    ));
                }
            }
        }
    }
    StyledText::new(line.to_owned()).with_highlights(highlights)
}

#[cfg(test)]
mod tests {
    use super::{Preview, text_preview};

    #[test]
    fn bounded_unicode_preview_keeps_the_full_clipboard_text() {
        let text = "é".repeat(300_000);
        let Preview::Text {
            text: copy,
            lines,
            note,
            ..
        } = text_preview(
            "Large text".into(),
            "text".into(),
            text.clone(),
            false,
            None,
        )
        else {
            panic!("expected text preview")
        };
        assert_eq!(copy.as_str(), text);
        assert!(lines.iter().map(String::len).sum::<usize>() <= 512 * 1024);
        assert!(note.unwrap().contains("full text"));
    }
}
