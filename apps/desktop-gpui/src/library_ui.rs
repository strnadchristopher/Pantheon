use crate::{
    editor::Editor,
    pages::Page,
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::Workspace,
};
use gpui::{prelude::*, *};

const COLLECTIONS: [(&str, Option<&str>); 4] = [
    ("All", None),
    ("Images", Some("Image · ")),
    ("Files", Some("File · ")),
    ("Links", Some("Link · ")),
];

pub struct Library {
    collection: usize,
    search: Entity<Editor>,
}

impl Library {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| Editor::new(cx, "Search library", true));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            collection: 0,
            search,
        }
    }

    pub fn collection(&self) -> &'static str {
        COLLECTIONS[self.collection].0
    }
}

impl Workspace {
    pub fn library_page(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let data = self.page_data.0.get(&Page::Library);
        let rows = data
            .and_then(|data| data.as_ref().ok())
            .map_or(&[][..], |content| content.rows.as_slice());
        let query = self.library.search.read(cx).text.trim().to_lowercase();
        let selected_kind = COLLECTIONS[self.library.collection].1;
        let matching = rows
            .iter()
            .filter(|(title, detail)| {
                selected_kind.is_none_or(|kind| detail.starts_with(kind))
                    && (title.to_lowercase().contains(&query)
                        || detail.to_lowercase().contains(&query))
            })
            .collect::<Vec<_>>();
        let sidebar = column()
            .w(px(340.))
            .max_w(relative(0.40))
            .flex_none()
            .p(px(22.))
            .gap(px(10.))
            .bg(palette.panel)
            .child(
                div()
                    .font_family("Oswald")
                    .text_size(crate::theme::scaled(32.))
                    .child("Library"),
            )
            .child(muted(format!("{} items", rows.len()), palette))
            .children(
                COLLECTIONS
                    .into_iter()
                    .enumerate()
                    .map(|(index, (label, kind))| {
                        let count = rows
                            .iter()
                            .filter(|(_, detail)| kind.is_none_or(|kind| detail.starts_with(kind)))
                            .count();
                        button(label, label, palette)
                            .relative()
                            .justify_between()
                            .child(muted(count.to_string(), palette))
                            .children(probe::region(&self.probe, format!("library-{label}"), None))
                            .when(index == self.library.collection, |button| {
                                button.bg(palette.selected)
                            })
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.library.collection = index;
                                cx.notify();
                            }))
                    }),
            );
        let body = match data {
            None => column().child(muted("Loading…", palette)),
            Some(Err(error)) => column().child(muted(error.clone(), palette)),
            Some(Ok(content)) => column()
                .gap(px(8.))
                .when_some(content.warning.as_ref(), |body, warning| {
                    body.child(muted(warning.clone(), palette))
                })
                .when(matching.is_empty(), |body| {
                    body.child(
                        column()
                            .items_center()
                            .p(px(18.))
                            .gap(px(4.))
                            .bg(palette.canvas)
                            .child(if query.is_empty() {
                                "Nothing here yet"
                            } else {
                                "No matching items"
                            })
                            .when(query.is_empty(), |empty| {
                                empty.child(muted(
                                    "Images, files and links from your recent chats show up here.",
                                    palette,
                                ))
                            }),
                    )
                })
                .children(matching.into_iter().map(|(title, detail)| {
                    column()
                        .py(px(8.))
                        .border_b_1()
                        .border_color(palette.line)
                        .child(title.clone())
                        .child(muted(detail.clone(), palette))
                })),
        };
        div().flex().flex_1().min_h_0().child(sidebar).child(
            column()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .p(px(20.))
                .gap(px(12.))
                .child(
                    row()
                        .gap(px(8.))
                        .justify_between()
                        .child(
                            div()
                                .font_family("Oswald")
                                .text_size(crate::theme::scaled(32.))
                                .child(self.library.collection()),
                        )
                        .child(
                            row()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .relative()
                                        .border_1()
                                        .border_color(palette.line)
                                        .px(px(8.))
                                        .w(px(245.))
                                        .child(self.library.search.clone()),
                                )
                                .child(button("refresh-library", "Refresh", palette).on_click(
                                    cx.listener(|app, _, _, cx| app.load_page(Page::Library, cx)),
                                )),
                        ),
                )
                .child(
                    column()
                        .id("library-items")
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(body)
                        .scrollbar(palette),
                ),
        )
    }
}
