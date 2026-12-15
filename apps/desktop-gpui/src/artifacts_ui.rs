//! Compact chat output rows and read-only previews.
use super::*;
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
        column()
            .id("rightbar-items")
            .min_h_0()
            .max_h(relative(if data.is_some_and(|d| d.preview.is_some()) {
                0.43
            } else {
                1.
            }))
            .flex_shrink()
            .overflow_y_scroll()
            .p(px(12.))
            .children(self.proof_drawer(palette, cx))
            .children(self.decision_ledger(palette, cx))
            .when(items.is_empty(), |list| {
                list.child(
                    muted("No artifacts in this chat yet.", palette)
                        .text_size(crate::theme::scaled(12.))
                        .p(px(8.)),
                )
            })
            .children(items.into_iter().enumerate().map(|(index, item)| {
                let kind = match &item.output {
                    Output::Image(_) => "Image",
                    Output::Code { .. } => "Code",
                    Output::Metric(_) => "Metric",
                    Output::File(_) => "File",
                };
                let glyph = if kind == "Image" {
                    "circle-square"
                } else if kind == "Metric" {
                    "chart"
                } else {
                    "file"
                };
                let selected = data.and_then(|d| d.selected.as_deref()) == Some(item.id.as_str());
                row()
                    .id(("rightbar-item", index))
                    .w_full()
                    .min_h(px(68.))
                    .px(px(10.))
                    .py(px(12.))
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
                    .child(theme::icon(
                        glyph,
                        "",
                        palette.muted,
                        20.,
                        self.portal_icons,
                    ))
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
                                    if kind == "Image" && item.meta.starts_with("File") {
                                        "Image · in this chat".into()
                                    } else {
                                        item.meta.clone()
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
            | Preview::Image { title, .. }
            | Preview::Metric { title, .. }
            | Preview::File { title, .. } => title,
        };
        let mut heading = row()
            .px(px(20.))
            .py(px(12.))
            .gap(px(8.))
            .flex_none()
            .border_t_1()
            .border_color(palette.line)
            .child(
                row_title(title.clone())
                    .text_size(crate::theme::scaled(12.))
                    .font_weight(FontWeight::SEMIBOLD),
            );
        if let Preview::Text { text, .. } = preview {
            let text = text.clone();
            heading = heading.child(
                button("rightbar-copy", "Copy", palette)
                    .children(probe::region(&self.probe, "rightbar-copy", None))
                    .text_size(crate::theme::scaled(12.))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
                    }),
            );
        }
        if !matches!(preview, Preview::File { .. }) {
            if let Some(path) = self
                .right_sidebar
                .panels
                .get(&self.active)
                .and_then(|p| p.file_path.clone())
            {
                let reveal = path.clone();
                heading = heading
                    .child(
                        button(
                            "rightbar-open",
                            if self.launch.remote.is_none() {
                                "Open"
                            } else {
                                "Copy path"
                            },
                            palette,
                        )
                        .text_size(crate::theme::scaled(12.))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if app.launch.remote.is_some() {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                            } else {
                                app.open_right_file(&path, false, cx);
                            }
                        })),
                    )
                    .when(self.launch.remote.is_none(), |h| {
                        h.child(
                            right_icon("rightbar-reveal", "folder", "Show in folder", palette, cx)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.open_right_file(&reveal, true, cx)
                                })),
                        )
                    });
            }
        }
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
                        c.child(muted(n, palette).px(px(20.)).pb(px(8.)).text_size(crate::theme::scaled(11.)))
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
            Preview::Metric { value, .. } => div()
                .p(px(20.))
                .font_family("JetBrains Mono")
                .text_size(crate::theme::scaled(22.))
                .child(value.clone())
                .into_any_element(),
            Preview::File { path, .. } => {
                let path = path.clone();
                let reveal_path = path.clone();
                let remote = self.launch.remote.is_some() && !path.starts_with("http");
                row()
                    .px(px(20.))
                    .pb(px(16.))
                    .gap(px(8.))
                    .child(
                        button(
                            "rightbar-open-file",
                            if remote { "Copy path" } else { "Open file" },
                            palette,
                        )
                        .text_size(crate::theme::scaled(12.))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if remote {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                            } else {
                                app.open_right_file(&path, false, cx);
                            }
                        })),
                    )
                    .when(
                        self.launch.remote.is_none() && !reveal_path.starts_with("http"),
                        |r| {
                            r.child(
                                button("rightbar-reveal-file", "Show in folder", palette)
                                    .text_size(crate::theme::scaled(12.))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_right_file(&reveal_path, true, cx)
                                    })),
                            )
                        },
                    )
                    .into_any_element()
            }
        };
        column()
            .flex_1()
            .min_h_0()
            .children(probe::region(&self.probe, "rightbar-preview", None))
            .child(heading)
            .child(body)
            .into_any_element()
    }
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
