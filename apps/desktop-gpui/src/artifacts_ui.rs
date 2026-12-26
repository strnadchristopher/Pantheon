//! The Artifacts page: what every thread made, newest first (`artifacts.rs`). A card opens the
//! artifact; the thread named under it opens the chat that made it.
use super::{Boot, Operation, Workspace, page_ui};
use crate::{
    editor::Editor,
    icons,
    pages::Page,
    probe,
    scrollbar::Scrollbar,
    theme::{Palette, scaled},
    transcript_selection::FileVerb,
    ui::{button, column, muted, row, row_title},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    artifact_media::is_local_video,
    artifacts::{Artifact, Gallery, Kind, ListArtifacts},
    chat_files::{MediaPreview, ReadMedia, opens_in_app},
    gateway::Reply,
    project_board,
};
use std::{
    collections::HashMap,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

const PICTURE: f32 = 176.;
const CARD: f32 = PICTURE + 68.;
/// Typing settles before the gateway is asked.
const SEARCH_AFTER: Duration = Duration::from_millis(220);
/// Pictures read at once, and kept decoded; the ones furthest out of view go first.
const READS: usize = 4;
const KEPT: usize = 48;

pub(crate) struct ArtifactsPage {
    pub(super) gallery: Gallery,
    search: Entity<Editor>,
    /// Counts edits, so only the last one asks the gateway.
    typed: u64,
    scroll: ScrollHandle,
    pictures: HashMap<String, Picture>,
}

enum Picture {
    Reading,
    Shown(Arc<Image>),
    /// Not one this gateway can draw: the card keeps its icon.
    Missing,
}

impl ArtifactsPage {
    pub(super) fn new(cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| Editor::new(cx, "Search artifacts", true));
        cx.observe(&search, |app, _, cx| app.artifacts_typed(cx))
            .detach();
        Self {
            gallery: Gallery::default(),
            search,
            typed: 0,
            scroll: ScrollHandle::new(),
            pictures: HashMap::new(),
        }
    }

    pub(super) fn disconnect(&mut self) {
        self.gallery.disconnect();
        self.pictures
            .retain(|_, picture| matches!(picture, Picture::Shown(_)));
    }
}

fn kind_label(kind: Option<Kind>) -> &'static str {
    match kind {
        None => "All",
        Some(Kind::Image) => "Images",
        Some(Kind::WebApp) => "Web apps",
        Some(Kind::Report) => "Reports",
        Some(Kind::File) => "Files",
    }
}

fn kind_icon(kind: Kind) -> &'static str {
    match kind {
        Kind::Image => "image",
        Kind::WebApp => "globe",
        Kind::Report => "chart",
        Kind::File => "file",
    }
}

fn is_url(path: &str) -> bool {
    path.starts_with("https://") || path.starts_with("http://")
}

/// Whether the gateway can draw a picture of it.
fn pictured(item: &Artifact) -> bool {
    !is_url(&item.path) && (item.kind == Kind::Image || is_local_video(&item.path))
}

impl Workspace {
    pub(crate) fn artifacts_navigation(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        button("sidebar-artifacts", "", palette)
            .relative()
            .h(px(32.))
            .gap(px(12.))
            .px(px(12.))
            .children(probe::region(&self.probe, "sidebar-artifacts", None))
            .child(icons::icon("image", palette.muted, 16.))
            .child(div().flex_1().child("Artifacts"))
            .when(
                matches!(self.visible_page(), Some(Page::Artifacts | Page::Results)),
                |row| row.bg(palette.selected),
            )
            .on_click(cx.listener(|app, _, window, cx| {
                app.show(super::Overlay::Page(Page::Artifacts), window, cx);
            }))
    }

    pub(crate) fn artifacts_loaded(&self) -> bool {
        self.artifacts.gallery.loaded()
    }

    pub(super) fn open_artifacts(&mut self, cx: &mut Context<Self>) {
        let read = self.artifacts.gallery.read_newest();
        self.read_artifacts(read, cx);
    }

    fn read_artifacts(&mut self, read: Option<(u64, ListArtifacts)>, cx: &mut Context<Self>) {
        let Some((token, read)) = read else {
            return;
        };
        if !self.call(Operation::Artifacts(token), read, cx) {
            self.artifacts
                .gallery
                .finish(token, Err("offline".into()), Instant::now());
        }
        cx.notify();
    }

    pub(super) fn artifacts_response(&mut self, token: u64, reply: Reply, cx: &mut Context<Self>) {
        self.artifacts
            .gallery
            .finish(token, reply.decode::<ListArtifacts>(), Instant::now());
        cx.notify();
    }

    /// While the page is open: what threads made since.
    pub(super) fn artifacts_poll(&mut self, cx: &mut Context<Self>) {
        if self.visible_page() == Some(Page::Artifacts) {
            let read = self.artifacts.gallery.read_due(Instant::now());
            self.read_artifacts(read, cx);
        }
    }

    fn artifacts_typed(&mut self, cx: &mut Context<Self>) {
        let editor = self.artifacts.search.read(cx);
        if editor.is_composing() || editor.text.trim() == self.artifacts.gallery.query() {
            return;
        }
        self.artifacts.typed += 1;
        let typed = self.artifacts.typed;
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(SEARCH_AFTER).await;
            let _ = app.update(cx, |app, cx| {
                if app.artifacts.typed == typed {
                    app.choose_artifacts(app.artifacts.gallery.kind(), cx);
                }
            });
        })
        .detach();
    }

    fn choose_artifacts(&mut self, kind: Option<Kind>, cx: &mut Context<Self>) {
        let query = self.artifacts.search.read(cx).text.trim().to_owned();
        if self.artifacts.gallery.choose(kind, &query) {
            self.artifacts.scroll.set_offset(Point::default());
            self.open_artifacts(cx);
        }
    }

    /// The cards on screen: read their pictures, let go of far ones, and read on near the end.
    fn artifacts_seen(&mut self, seen: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let page = &mut self.artifacts;
        let items = page.gallery.items();
        let near_end = seen.end + seen.len() >= items.len();
        let mut reading = page
            .pictures
            .values()
            .filter(|picture| matches!(picture, Picture::Reading))
            .count();
        let mut wanted = Vec::new();
        for item in items.get(seen.clone()).unwrap_or_default() {
            if reading < READS && pictured(item) && !page.pictures.contains_key(&item.id) {
                reading += 1;
                wanted.push(item.clone());
            }
        }
        let shown = page
            .pictures
            .values()
            .filter(|picture| matches!(picture, Picture::Shown(_)))
            .count();
        if shown > KEPT {
            let middle = seen.start + seen.len() / 2;
            let place = items
                .iter()
                .enumerate()
                .map(|(at, item)| (item.id.as_str(), at.abs_diff(middle)))
                .collect::<HashMap<_, _>>();
            let mut far = page
                .pictures
                .iter()
                .filter(|(_, picture)| matches!(picture, Picture::Shown(_)))
                .map(|(id, _)| {
                    (
                        place.get(id.as_str()).copied().unwrap_or(usize::MAX),
                        id.clone(),
                    )
                })
                .collect::<Vec<_>>();
            far.sort_unstable_by(|a, b| b.cmp(a));
            for (_, id) in far.into_iter().take(shown - KEPT) {
                if let Some(Picture::Shown(image)) = page.pictures.remove(&id) {
                    if let Some(frame) = image.clone().get_render_image(window, cx) {
                        let _ = window.drop_image(frame);
                    }
                    image.remove_asset(cx);
                }
            }
        }
        for item in wanted {
            let read = ReadMedia {
                path: item.path,
                session_id: item.session_id,
                preview: MediaPreview::Card,
                second: 0,
            };
            if !self.call(Operation::ArtifactPicture(item.id.clone()), read, cx) {
                break;
            }
            self.artifacts.pictures.insert(item.id, Picture::Reading);
        }
        if near_end {
            let read = self.artifacts.gallery.read_older();
            self.read_artifacts(read, cx);
        }
    }

    pub(super) fn artifact_picture(&mut self, id: String, reply: Reply, cx: &mut Context<Self>) {
        let picture = reply
            .decode::<ReadMedia>()
            .ok()
            .and_then(|reply| reply.data_url)
            .and_then(|url| crate::transcript_media::data_image(&url))
            .map_or(Picture::Missing, Picture::Shown);
        self.artifacts.pictures.insert(id, picture);
        cx.notify();
    }

    fn open_made(&mut self, item: &Artifact, cx: &mut Context<Self>) {
        if is_url(&item.path) {
            cx.open_url(&item.path);
        } else if opens_in_app(&item.path) {
            self.file_verb(self.active, item.path.clone(), FileVerb::OpenWithApp, cx);
        } else {
            self.open_stored_file(
                item.path.clone(),
                item.title.clone(),
                item.session_id.clone(),
                cx,
            );
        }
    }

    pub(super) fn artifacts_panel(
        &self,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let gallery = &self.artifacts.gallery;
        let grid = page_ui::columns(width, 3);
        let title = row()
            .gap(px(12.))
            .child(page_ui::page_title("Artifacts"))
            .when(gallery.gathering(), |row| {
                row.child(page_ui::small("Gathering from past threads…", palette))
            })
            .child(self.hub_button(
                "artifacts-recap",
                "Daily recap",
                true,
                palette,
                |app, window, cx| app.show(super::Overlay::Page(Page::Results), window, cx),
                cx,
            ));
        let retry = |cx: &mut Context<Self>| {
            self.hub_button(
                "artifacts-retry",
                "Try again",
                self.boot == Boot::Ready,
                palette,
                |app, _, cx| app.open_artifacts(cx),
                cx,
            )
            .into_any_element()
        };
        let failed = gallery.failed().map(|reason| {
            if reason.contains("unknown method") {
                "Update the gateway to see artifacts here"
            } else {
                "Could not load artifacts"
            }
        });
        let page = column()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(page_ui::page_header(title))
            .child(page_ui::page_header(self.artifacts_filter(palette, cx)));
        if gallery.items().is_empty() {
            let body = if let Some(failed) = failed {
                page_ui::blank(failed, None, Some(retry(cx)), palette)
            } else if !gallery.loaded() || gallery.gathering() {
                page_ui::skeleton(grid, palette)
            } else if gallery.query().is_empty() {
                page_ui::blank(
                    "Nothing here yet",
                    Some("Images, web apps, reports and files your threads make show up here."),
                    None,
                    palette,
                )
            } else {
                page_ui::blank("No matching artifacts", None, None, palette)
            };
            return page.child(page_ui::page_scroll("artifacts-blank", body));
        }
        let per_row = usize::from(grid);
        let rows = gallery.items().len().div_ceil(per_row);
        page.when_some(failed, |page, failed| {
            page.child(page_ui::page_header(page_ui::notice(
                failed,
                Some(retry(cx)),
                palette,
            )))
        })
        .child(
            div().flex_1().min_h_0().child(Scrollbar::uniform(
                "artifacts-scroll",
                &self.artifacts.scroll,
                palette,
                uniform_list(
                    "artifacts-grid",
                    rows,
                    cx.processor(move |app: &mut Self, lines: Range<usize>, window, cx| {
                        let count = app.artifacts.gallery.items().len();
                        let seen =
                            (lines.start * per_row).min(count)..(lines.end * per_row).min(count);
                        if !seen.is_empty() {
                            cx.defer_in(window, move |app, window, cx| {
                                app.artifacts_seen(seen, window, cx);
                            });
                        }
                        lines
                            .map(|line| app.artifacts_row(line, per_row, palette, cx))
                            .collect()
                    }),
                )
                .size_full(),
            )),
        )
    }

    /// What to show, and the search field.
    fn artifacts_filter(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        crate::ui::tint_editor(&self.artifacts.search, palette, cx);
        let gallery = &self.artifacts.gallery;
        let kinds = std::iter::once(None).chain(Kind::ALL.map(Some));
        row()
            .gap(px(4.))
            .flex_wrap()
            .children(kinds.enumerate().map(|(index, kind)| {
                let selected = gallery.kind() == kind;
                let count = gallery.count(kind);
                button(("artifacts-kind", index), kind_label(kind), palette)
                    .relative()
                    .h(px(32.))
                    .px(px(12.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .text_size(scaled(13.))
                    .when(selected, |tab| tab.bg(palette.selected))
                    .when(count > 0, |tab| {
                        tab.child(page_ui::small(count.to_string(), palette))
                    })
                    .children(probe::region(
                        &self.probe,
                        format!("artifacts-kind-{index}"),
                        None,
                    ))
                    .on_click(cx.listener(move |app, _, _, cx| app.choose_artifacts(kind, cx)))
            }))
            .child(div().flex_1())
            .child(
                row()
                    .id("artifacts-search")
                    .relative()
                    .w(px(220.))
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .bg(palette.ink.opacity(if palette.dark { 0.05 } else { 0.04 }))
                    .children(probe::region(&self.probe, "artifacts-search", None))
                    .child(icons::icon("search", palette.muted, 14.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .child(self.artifacts.search.clone()),
                    ),
            )
    }

    fn artifacts_row(
        &self,
        line: usize,
        per_row: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let items = self.artifacts.gallery.items();
        let cells = (line * per_row..(line + 1) * per_row).map(|index| {
            div().flex().flex_col().flex_1().min_w_0().children(
                items
                    .get(index)
                    .map(|item| self.artifact_card(item, index, palette, cx)),
            )
        });
        page_ui::page_line(
            div()
                .flex()
                .gap(px(page_ui::GAP))
                .pb(px(page_ui::GAP))
                .children(cells.collect::<Vec<_>>()),
        )
    }

    fn artifact_card(
        &self,
        item: &Artifact,
        index: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let source: Option<ImageSource> = match self.artifacts.pictures.get(&item.id) {
            Some(Picture::Shown(image)) => Some(image.clone().into()),
            _ if item.kind == Kind::Image && item.path.starts_with("https://") => {
                Some(SharedUri::from(item.path.clone()).into())
            }
            _ => None,
        };
        let age = project_board::age(project_board::now() - item.created_at as i64);
        let (open, menu) = (item.clone(), item.path.clone());
        let (session, thread) = (item.session_id.clone(), item.thread.clone());
        page_ui::card_button(SharedString::from(format!("artifact-{}", item.id)), palette)
            .h(px(CARD))
            .flex_none()
            .p(px(0.))
            .overflow_hidden()
            .children(probe::region(
                &self.probe,
                format!("artifact-card-{index}"),
                Some(probe::Control {
                    role: "button",
                    name: item.title.clone(),
                    focus: self.focus.clone(),
                    disabled: false,
                }),
            ))
            .child(
                div()
                    .h(px(PICTURE))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    // A cover-fitted image paints past its box: without this a tall one hides the title.
                    .overflow_hidden()
                    .rounded_t(px(11.))
                    .bg(palette.ink.opacity(if palette.dark { 0.04 } else { 0.03 }))
                    .child(match source {
                        Some(source) => img(source)
                            .size_full()
                            .rounded_t(px(11.))
                            .object_fit(ObjectFit::Cover)
                            .into_any_element(),
                        None => icons::icon(kind_icon(item.kind), palette.ink.opacity(0.35), 32.)
                            .into_any_element(),
                    }),
            )
            .child(
                column()
                    .px(px(12.))
                    .pt(px(10.))
                    .gap(px(2.))
                    .min_w_0()
                    .child(
                        row()
                            .text_size(scaled(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .child(row_title(item.title.clone())),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .text_size(scaled(12.))
                            .text_color(palette.muted)
                            .child(
                                row()
                                    .id(("artifact-thread", index))
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .py(px(2.))
                                    .cursor_pointer()
                                    .hover(move |link| link.text_color(palette.ink))
                                    .children(probe::region(
                                        &self.probe,
                                        format!("artifact-thread-{index}"),
                                        None,
                                    ))
                                    .child(row_title(item.thread.clone()))
                                    .on_click(cx.listener(move |app, _, window, cx| {
                                        cx.stop_propagation();
                                        app.open_stored(
                                            session.clone(),
                                            thread.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(muted(age, palette).text_size(scaled(12.)).flex_none()),
                    ),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    app.open_file_menu(app.active, menu.clone(), event.position, false, cx);
                }),
            )
            .on_click(cx.listener(move |app, _, _, cx| app.open_made(&open, cx)))
    }
}
