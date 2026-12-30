//! What the pages that take the sessions' place (Jobs, Artifacts) are built from: one scrolling
//! column on the sessions' own surface, cards in a grid, and the states before there are any.
use super::{
    Workspace,
    board_ui::{card_fill, icon_button},
};
use crate::{
    probe,
    shell_widgets::tooltip_with,
    theme::{Palette, scaled},
    ui::{column, keyboard_focus, muted, row},
};
use gpui::{prelude::*, *};

const PAD: f32 = 24.;
pub(super) const GAP: f32 = 16.;
/// How far a switch row sets its label in from its own edge.
pub(super) const SWITCH_INSET: f32 = 10.;
const MAX_WIDTH: f32 = 1080.;
/// The narrowest a card stays readable.
const CARD_MIN: f32 = 300.;

/// How many cards fit side by side on a page this wide, up to `most`.
pub(super) fn columns(width: f32, most: u16) -> u16 {
    let room = width.min(MAX_WIDTH) - 2. * PAD;
    (((room + GAP) / (CARD_MIN + GAP)).floor() as u16).clamp(1, most)
}

/// Cards side by side, each row as tall as its tallest. Rows of equal shares rather than GPUI's
/// grid, which sizes a row by its text wrapped narrower than it is drawn.
pub(super) fn grid<E: IntoElement + 'static>(count: u16, cards: Vec<E>) -> Div {
    let count = usize::from(count);
    let mut cards = cards.into_iter().peekable();
    let mut rows = Vec::new();
    while cards.peek().is_some() {
        let mut line = div().flex().gap(px(GAP)).min_w_0();
        for _ in 0..count {
            let cell = div().flex().flex_col().flex_1().min_w_0();
            line = line.child(cell.children(cards.next()));
        }
        rows.push(line);
    }
    column().gap(px(GAP)).min_w_0().children(rows)
}

/// The title row above the scroller, on the same edges as the cards under it.
pub(super) fn page_header(title: Div) -> Div {
    row().flex_none().justify_center().child(
        title
            .w_full()
            .max_w(px(MAX_WIDTH))
            .min_h(px(40.))
            .px(px(PAD))
            .pb(px(PAD)),
    )
}

pub(super) fn page_title(title: &'static str) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .text_size(scaled(24.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

/// One line of a page whose lines are drawn as they come into view, on the header's edges.
pub(super) fn page_line(line: Div) -> Div {
    row()
        .w_full()
        .justify_center()
        .child(line.w_full().max_w(px(MAX_WIDTH)).px(px(PAD)))
}

/// The page's scroller. It spans the page, so the wheel works beside the cards too.
pub(super) fn page_scroll(id: &'static str, body: Div) -> Stateful<Div> {
    column()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .items_center()
        .child(
            body.flex_none()
                .w_full()
                .max_w(px(MAX_WIDTH))
                .px(px(PAD))
                .pb(px(PAD)),
        )
}

pub(super) fn card(palette: Palette) -> Div {
    column()
        .relative()
        // Fills its place in a row of cards.
        .flex_grow()
        .min_w_0()
        .p(px(16.))
        .rounded(px(12.))
        .bg(card_fill(palette))
        .border_1()
        // White on near-white needs an edge; the other surfaces carry the card by its fill.
        .border_color(if palette.dark || palette.glass {
            transparent_black()
        } else {
            palette.hairline
        })
}

/// A card that opens something: hover and keyboard focus lift its edge.
pub(super) fn card_button(id: impl Into<ElementId>, palette: Palette) -> Stateful<Div> {
    card(palette)
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .hover(move |style| style.border_color(palette.ink.opacity(0.16)))
        .when(keyboard_focus(), |card| {
            card.focus(move |style| style.border_color(palette.ink.opacity(0.35)))
        })
}

/// The name of a group of cards.
pub(super) fn group_title(title: impl Into<SharedString>) -> Div {
    div()
        .text_size(scaled(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title.into())
}

pub(super) fn small(text: impl Into<SharedString>, palette: Palette) -> Div {
    muted(text, palette).text_size(scaled(12.))
}

/// As much of `text` as a card has room for, cut between words. GPUI's own ellipsis drops the font
/// from text it measured narrower first, and its line clamp cuts through a letter.
pub(super) fn brief(text: &str, limit: usize) -> String {
    let Some((end, _)) = text.char_indices().nth(limit) else {
        return text.to_owned();
    };
    let cut = &text[..end];
    let cut = cut.rfind(char::is_whitespace).map_or(cut, |at| &cut[..at]);
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

/// A card's title, on as many lines as it needs.
pub(super) fn card_title(text: &str, weight: FontWeight) -> Div {
    div()
        .min_w_0()
        .text_size(scaled(14.))
        .font_weight(weight)
        .child(brief(text, 90))
}

/// Cards shaped like the ones that are loading.
pub(super) fn skeleton(count: u16, palette: Palette) -> Div {
    let bar = |width: f32, height: f32| {
        div()
            .h(px(height))
            .w(relative(width))
            .rounded(px(4.))
            .bg(palette.ink.opacity(if palette.dark { 0.07 } else { 0.06 }))
    };
    let cards = (0..count * 2).map(|_| {
        card(palette)
            .gap(px(12.))
            .child(bar(0.55, 12.))
            .child(bar(0.9, 8.))
            .child(bar(0.7, 8.))
    });
    grid(count, cards.collect())
}

/// The page with nothing on it: what is missing, and the one thing to do about it.
pub(super) fn blank(
    title: impl Into<SharedString>,
    line: Option<&'static str>,
    action: Option<AnyElement>,
    palette: Palette,
) -> Div {
    column()
        .items_center()
        .gap(px(8.))
        .py(px(96.))
        .child(group_title(title))
        .children(line.map(|line| muted(line, palette).text_center()))
        .children(action.map(|action| div().pt(px(8.)).child(action)))
}

/// Something went wrong, said above the cards that are still there.
pub(super) fn notice(
    message: impl Into<SharedString>,
    action: Option<AnyElement>,
    palette: Palette,
) -> Div {
    card(palette)
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(GAP))
        .py(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(scaled(13.))
                .line_clamp(3)
                .child(message.into()),
        )
        .children(action)
}

impl Workspace {
    /// Jobs or Artifacts is in the sessions' place, so what is under it is not drawn: the surface is
    /// clear in glass themes and would show it.
    pub(crate) fn page_covers(&self) -> bool {
        !self.classic
            && self
                .visible_page()
                .is_some_and(|page| page.replaces_sessions())
    }

    /// The page covers the chat headers, which carry this button while the sidebar is hidden.
    pub(crate) fn page_show_sidebar(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        (self.page_covers() && !self.shell.sidebar_docked).then(|| {
            icon_button("page-show-sidebar", "layout-sidebar-left", palette)
                .children(probe::region(&self.probe, "page-show-sidebar", None))
                .tooltip(tooltip_with(
                    "Show sidebar",
                    Some(if cfg!(target_os = "macos") {
                        "⌘ D"
                    } else {
                        "Ctrl D"
                    }),
                    palette,
                ))
                .on_click(cx.listener(|app, _, window, cx| {
                    app.toggle_sidebar(window, cx);
                    // The button goes with the click: the page keeps the keys.
                    if app.page_covers() {
                        app.overlay_focus.focus(window);
                    }
                }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{brief, columns};

    #[test]
    fn long_text_is_cut_between_words() {
        assert_eq!(brief("Water the plants", 40), "Water the plants");
        assert_eq!(brief("Water the plants, daily", 18), "Water the plants…");
        assert_eq!(brief("界界界界", 2), "界界…");
    }

    #[test]
    fn cards_never_get_narrower_than_they_read() {
        assert_eq!(columns(320., 3), 1);
        assert_eq!(columns(684., 3), 2);
        assert_eq!(columns(1100., 3), 3);
        assert_eq!(columns(2400., 3), 3, "the page stops growing");
        assert_eq!(columns(1100., 2), 2);
    }
}
