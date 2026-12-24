//! The file viewer's card: a header with the file's actions, and its read-only preview.
use super::*;
use crate::scrollbar::{Scrollbar, Scrolls};
use crate::transcript_selection::FileVerb;
use unicode_segmentation::UnicodeSegmentation;

/// Room kept clear around the card.
const MARGIN: f32 = 32.;
const WIDTH: f32 = 900.;
const HEADER: f32 = 48.;
const LINE: f32 = 22.;

impl Workspace {
    pub(crate) fn file_viewer_layer(
        &mut self,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let focus = self.file_viewer.focus.clone();
        let open = self.file_viewer.open.as_mut()?;
        if open.focus_pending {
            open.focus_pending = false;
            open.restore = open.restore.take().or_else(|| window.focused(cx));
            let target = focus.clone();
            window.on_next_frame(move |window, _| target.focus(window));
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - 2. * MARGIN).clamp(1., WIDTH);
        let room = (f32::from(viewport.height) - 2. * MARGIN).max(1.);
        let open = self.file_viewer.open.as_ref()?;
        let card = column()
            .id("file-viewer-card")
            .relative()
            .w(px(width))
            .max_h(px(room))
            // The line list fills its card, so a short file needs the card's height spelled out.
            .when_some(
                match &open.preview {
                    Some(Preview::Text { lines, .. }) => Some(lines.len()),
                    _ => None,
                },
                |card, lines| card.h(px((HEADER + 56. + lines as f32 * LINE).min(room))),
            )
            .overflow_hidden()
            .rounded(px(10.))
            .bg(palette.elevated)
            .border_1()
            .border_color(palette.line)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(probe::region(&self.probe, "file-viewer-card", None))
            .child(self.file_header(open, palette, cx))
            .children(match (&open.error, open.loading) {
                (Some(reason), _) => Some(refused(reason.clone(), palette, &self.probe)),
                (None, true) => Some(skeleton(palette)),
                (None, false) => None,
            })
            .children(
                open.preview
                    .as_ref()
                    .map(|preview| self.file_body(open, preview, room, palette, cx)),
            );
        Some(
            div()
                .id("file-viewer")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(black().opacity(0.5))
                .font_family("Geist")
                .text_size(crate::theme::scaled(14.))
                .text_color(palette.ink)
                .occlude()
                .track_focus(&focus)
                .key_context("FileViewer")
                .children(probe::region(&self.probe, "file-viewer", None))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, event: &MouseDownEvent, window, cx| {
                        // The second press of a double click on the file's card lands here.
                        if event.click_count == 1 {
                            app.close_file_viewer(window, cx);
                        }
                    }),
                )
                .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        app.close_file_viewer(window, cx);
                    }
                    cx.stop_propagation();
                }))
                .child(card)
                .into_any_element(),
        )
    }

    fn file_header(&self, open: &Open, palette: Palette, cx: &mut Context<Self>) -> Div {
        let mut header = row()
            .w_full()
            .h(px(HEADER))
            .flex_none()
            .pl(px(20.))
            .pr(px(10.))
            .gap(px(4.))
            .child(
                row_title(open.title.clone())
                    .flex_1()
                    .text_size(crate::theme::scaled(13.))
                    .font_weight(FontWeight::SEMIBOLD),
            );
        if let Some(Preview::Text { text, .. } | Preview::Markdown { text, .. }) = &open.preview {
            let text = text.clone();
            header = header.child(
                viewer_icon("file-viewer-copy", "copy", "Copy the text", palette)
                    .children(probe::region(&self.probe, "file-viewer-copy", None))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
                    }),
            );
        }
        if let Some(path) = open.path.clone() {
            // The same actions as the file's card in the chat.
            let tile = open.tile;
            let target = path.clone();
            header = header
                .child(
                    viewer_icon(
                        "file-viewer-open",
                        "arrow-right",
                        "Open with default app",
                        palette,
                    )
                    .children(probe::region(&self.probe, "file-viewer-open", None))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.file_verb(tile, target.clone(), FileVerb::OpenWithApp, cx)
                    })),
                )
                .child(
                    viewer_icon("file-viewer-more", "more", "More for this file", palette)
                        .children(probe::region(&self.probe, "file-viewer-more", None))
                        .on_click(cx.listener(move |app, event: &ClickEvent, _, cx| {
                            app.open_file_menu(tile, path.clone(), event.position(), true, cx)
                        })),
                );
        }
        header.child(
            viewer_icon("file-viewer-close", "close", "Close (Esc)", palette)
                .children(probe::region(&self.probe, "file-viewer-close", None))
                .on_click(cx.listener(|app, _, window, cx| {
                    app.close_file_viewer(window, cx);
                })),
        )
    }

    fn file_body(
        &self,
        open: &Open,
        preview: &Preview,
        room: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match preview {
            Preview::Text {
                language,
                lines,
                note,
                ..
            } => {
                let widest = lines
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, line)| line.len())
                    .map(|(i, _)| i);
                let lines = lines.clone();
                let language = language.clone();
                column()
                    .flex_1()
                    .min_h_0()
                    .pb(px(12.))
                    .children(probe::region(&self.probe, "file-viewer-text", None))
                    .children(note.clone().map(|note| {
                        muted(note, palette)
                            .px(px(20.))
                            .pb(px(8.))
                            .text_size(crate::theme::scaled(11.))
                    }))
                    .child(Scrollbar::uniform(
                        "file-viewer-scroll",
                        &self.file_viewer.scroll,
                        palette,
                        uniform_list(
                            ("file-viewer-lines", self.file_viewer.serial as usize),
                            lines.len(),
                            move |range, _, _| {
                                range
                                    .map(|i| {
                                        div()
                                            .h(px(LINE))
                                            .px(px(20.))
                                            .font_family("JetBrains Mono")
                                            .text_size(crate::theme::scaled(11.))
                                            .text_color(palette.ink)
                                            .whitespace_nowrap()
                                            .child(highlight_line(&lines[i], &language, palette))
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
                    ))
                    .into_any_element()
            }
            Preview::Image(image) => div()
                .relative()
                .w_full()
                .min_h_0()
                .flex()
                .justify_center()
                .px(px(20.))
                .pb(px(20.))
                .children(probe::region(&self.probe, "file-viewer-image", None))
                .child(
                    img(match image {
                        ImageSource::Resource(Resource::Uri(uri)) => {
                            crate::plugin_images::source(uri.to_string().into())
                        }
                        _ => image.clone(),
                    })
                    .max_w_full()
                    .max_h(px((room - HEADER - 24.).max(1.)))
                    .object_fit(ObjectFit::Contain)
                    .with_loading(move || {
                        muted("Loading image…", palette)
                            .text_size(crate::theme::scaled(12.))
                            .into_any_element()
                    })
                    .with_fallback(move || {
                        muted("Image unavailable", palette)
                            .text_size(crate::theme::scaled(12.))
                            .into_any_element()
                    })
                    .rounded(px(8.)),
                )
                .into_any_element(),
            Preview::Video => match &open.player {
                Some(player) => self.file_video(player, palette, cx),
                None => div().into_any_element(),
            },
            Preview::Metric(value) => div()
                .px(px(20.))
                .pb(px(20.))
                .font_family("JetBrains Mono")
                .text_size(crate::theme::scaled(22.))
                .child(value.clone())
                .into_any_element(),
            // A kind that cannot be shown here (or not yet: while it loads). Its header opens it.
            Preview::File(path) => div()
                .px(px(20.))
                .pb(px(20.))
                .when(!open.loading && open.error.is_none(), |body| {
                    let kind = file_kind(path);
                    body.child(
                        muted(
                            if file_view(path) == FileView::External {
                                format!("{kind} · opens in its own app")
                            } else {
                                kind.to_owned()
                            },
                            palette,
                        )
                        .text_size(crate::theme::scaled(12.)),
                    )
                })
                .into_any_element(),
            Preview::Markdown { blocks, note, .. } => {
                let highlighting = self.highlighting.as_ref();
                column()
                    .id("file-viewer-markdown")
                    .flex_shrink()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .pb(px(20.))
                    .gap(px(10.))
                    .children(probe::region(&self.probe, "file-viewer-markdown", None))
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
                    .scrollbar(palette)
                    .into_any_element()
            }
        }
    }

    /// The inline player: the frame (or poster) on a 16:9 screen, one
    /// Play/Pause/Replay control and the elapsed clock. Never the file's bytes.
    fn file_video(&self, player: &Player, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let video = &player.video;
        let (label, control) = match video.status() {
            media::Status::Playing | media::Status::Buffering => {
                ("Pause", "file-viewer-video-pause")
            }
            media::Status::Ended => ("Replay", "file-viewer-video-play"),
            media::Status::Failed(_) => ("Retry", "file-viewer-video-play"),
            media::Status::Idle | media::Status::Paused => ("Play", "file-viewer-video-play"),
        };
        let failed = matches!(video.status(), media::Status::Failed(_));
        let note = match video.status() {
            media::Status::Buffering => Some("Loading…".to_owned()),
            media::Status::Ended => Some("Ended".to_owned()),
            media::Status::Failed(reason) => Some(reason.clone()),
            _ => None,
        };
        let no_sound = player.speaker.as_ref().and_then(|speaker| speaker.error());
        let picture = match (video.frame(), &player.poster) {
            (Some(frame), _) => img(frame.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            (None, Some(poster)) => img(poster.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            (None, None) => theme::icon("file", "", white().opacity(0.5), 24., self.portal_icons),
        };
        let mut screen = div()
            .id("file-viewer-video-screen")
            .relative()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(black())
            .cursor_pointer()
            .children(probe::region(&self.probe, "file-viewer-video", None))
            .when(video.elapsed_ms() >= 1000, |screen| {
                screen.children(probe::region(
                    &self.probe,
                    "file-viewer-video-advanced",
                    None,
                ))
            })
            .child(picture)
            .when(!video.active(), |screen| {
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
            .on_click(cx.listener(|app, _, window, cx| app.toggle_file_video(window, cx)));
        screen.style().aspect_ratio = Some(16. / 9.);
        column()
            .id("file-viewer-video-body")
            .flex_shrink()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(20.))
            .pb(px(16.))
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
                                cx.listener(|app, _, window, cx| app.toggle_file_video(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::scaled(12.))
                            .text_color(palette.muted)
                            .child(media::clock(video.elapsed_ms())),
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
            .scrollbar(palette)
            .into_any_element()
    }
}

fn viewer_icon(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    palette: Palette,
) -> Stateful<Div> {
    button(id, "", palette)
        .relative()
        .flex_none()
        .size(px(28.))
        .px_0()
        .justify_center()
        .child(crate::icons::icon(icon, palette.muted, 15.))
        .tooltip(crate::shell_widgets::tooltip(label, palette))
}

/// Lines shaped like the text that is loading.
fn skeleton(palette: Palette) -> Div {
    column()
        .px(px(20.))
        .pb(px(16.))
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
fn refused(text: String, palette: Palette, probe: &Option<probe::Probe>) -> Div {
    row()
        .relative()
        .items_start()
        .px(px(20.))
        .pb(px(12.))
        .gap(px(8.))
        .children(probe::region(probe, "file-viewer-error", None))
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

/// The part of `text` a preview shows, and the note that says so when it is not all of it.
fn bounded(text: &str, note: Option<String>) -> (&str, Option<String>) {
    let mut end = text.len().min(512 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let note = if end < text.len() {
        Some("Showing first 512 KB · Copy includes the full text".into())
    } else {
        note
    };
    (&text[..end], note)
}

pub(super) fn text_preview(language: String, text: String, note: Option<String>) -> Preview {
    let (shown, note) = bounded(&text, note);
    let lines = Arc::new(shown.lines().map(str::to_owned).collect());
    Preview::Text {
        language,
        text: Arc::new(text),
        lines,
        note,
    }
}

/// A Markdown file, rendered as the chat renders Markdown (bounded like a text preview).
pub(super) fn markdown_preview(text: String, note: Option<String>) -> Preview {
    let (shown, note) = bounded(&text, note);
    let blocks = Arc::new(crate::markdown::parse(shown));
    Preview::Markdown {
        text: Arc::new(text),
        blocks,
        note,
    }
}

pub(super) fn data_image(url: &str) -> Option<ImageSource> {
    crate::transcript_media::data_image(url).map(ImageSource::Image)
}

fn highlight_line(line: &str, language: &str, palette: Palette) -> StyledText {
    let mut highlights = Vec::new();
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
                "fn", "let", "pub", "use", "const", "struct", "impl", "return", "def", "import",
                "from", "class", "if", "else", "true", "false", "None", "Some",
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
        } = text_preview("text".into(), text.clone(), None)
        else {
            panic!("expected text preview")
        };
        assert_eq!(copy.as_str(), text);
        assert!(lines.iter().map(String::len).sum::<usize>() <= 512 * 1024);
        assert!(note.unwrap().contains("full text"));
    }
}
