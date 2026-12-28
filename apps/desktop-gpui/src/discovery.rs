use crate::{
    probe,
    scrollbar::{Scrollbar, Scrolls},
    theme::{self, Palette},
    ui::column,
    workspace::Workspace,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::landing::{self, PLACES, Place};
use hermes_desktop_gpui::ui_settings::{Appearance, WindowLook};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    #[default]
    Places,
    Style,
}

impl Step {
    pub fn id(self) -> &'static str {
        match self {
            Self::Places => "places",
            Self::Style => "style",
        }
    }
}

pub fn eyebrow(text: &'static str, palette: Palette) -> Div {
    div()
        .font_family("JetBrains Mono")
        .text_size(crate::theme::scaled(landing::CAPTION))
        .line_height(crate::theme::scaled(landing::CAPTION * 1.6))
        .text_color(palette.ink.opacity(if palette.dark { 0.60 } else { 0.64 }))
        .child(text)
}

pub fn title(text: &'static str) -> Div {
    div()
        .font_family("Oswald")
        .font_weight(FontWeight::LIGHT)
        .text_size(crate::theme::scaled(landing::DISPLAY_SIZE))
        .line_height(crate::theme::scaled(landing::DISPLAY_LINE))
        .child(text)
}

fn control(id: &'static str, text: &'static str, palette: Palette, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .flex()
        .items_center()
        .h(px(44.))
        .px(px(16.))
        .rounded(px(6.))
        .text_size(crate::theme::scaled(landing::BODY))
        .line_height(crate::theme::scaled(21.))
        .font_weight(FontWeight::SEMIBOLD)
        .when(primary, |button| {
            button.bg(palette.brand).text_color(palette.on_brand)
        })
        .hover(move |button| {
            button.bg(if primary {
                palette.brand_ink
            } else {
                palette.hover
            })
        })
        .focus(move |button| {
            button.bg(if primary {
                palette.brand_ink
            } else {
                palette.selected
            })
        })
        .cursor_pointer()
        .child(text)
}

fn mono_description(text: &'static str, palette: Palette) -> Div {
    div()
        .font_family("JetBrains Mono")
        .text_size(crate::theme::scaled(landing::BODY))
        .line_height(crate::theme::scaled(landing::BODY * 1.2))
        .text_color(palette.ink.opacity(if palette.dark { 0.64 } else { 0.72 }))
        .child(text)
}

impl Workspace {
    pub fn welcome_surface(&self, palette: Palette, cx: &mut Context<Self>) -> Scrollbar {
        let style = self.discovery_step == Step::Style;
        column().id("discovery-splash").relative().flex_1().min_h_0().w_full().overflow_y_scroll()
            .items_center().pr(px(landing::PORTAL_SCROLLBAR))
            .track_focus(&self.discovery_focus)
            .children(probe::region(&self.probe, "welcome", None))
            .child(column().w_full().max_w(px(landing::LANDING_WIDTH)).flex_none()
                .pt(px(landing::WELCOME_TOP)).pb(px(landing::WELCOME_BOTTOM)).gap(px(landing::GROUP_GAP))
                .child(div().flex().justify_between().items_center().px(px(landing::LEADING_INSET))
                    .child(eyebrow(if style { "YOUR HERMES" } else { landing::EYEBROW }, palette))
                    .when(style, |group| group.child(control("welcome-back", "Back", palette, false)
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.discovery_step = Step::Places;
                            app.discovery_focus.focus(window);
                            cx.notify();
                        })))))
                .child(column().px(px(landing::LEADING_INSET)).gap(px(landing::HEADING_GAP))
                    .child(title(if style { "Make it yours" } else { landing::WELCOME }).relative()
                                .children(probe::region(&self.probe, "welcome-heading", None)))
                    .child(div().text_size(crate::theme::scaled(landing::BODY)).line_height(crate::theme::scaled(21.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.ink.opacity(if palette.dark { 0.70 } else { 0.80 }))
                        .child(landing::WELCOME_SUBTITLE)))
                .when(style || !crate::mvp::MVP, |card| card.child(if style { self.welcome_style(palette, cx) } else { self.welcome_places(palette, cx) }))
                .child(column().gap(px(if style { 8. } else { 4. })).px(px(landing::LEADING_INSET))
                    .child(div().text_size(crate::theme::scaled(landing::BODY)).line_height(crate::theme::scaled(21.)).font_weight(FontWeight::MEDIUM)
                        .text_color(palette.ink.opacity(if palette.dark { 0.70 } else { 0.80 }))
                        .child(if style { "Ready to get started?" } else { "Select your style" }))
                    .child(mono_description(if style { "Click anywhere in the nav to close. Find this again in notifications." }
                        else { "Theme and choose your Hermes artwork." }, palette)))
                .child(div().flex().gap(px(12.)).px(px(landing::LEADING_INSET))
                    .when(!style, |actions| actions.child(control("welcome-start", "Start chatting", palette, true)
                        .on_click(cx.listener(|app, _, _, cx| app.close_welcome(cx)))))
                    .child(control("welcome-action", if style { "Let’s get to work" } else { "Make it yours" }, palette, style)
                        .relative().children(probe::region(&self.probe, "welcome-action", None))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if style { app.close_welcome(cx); }
                            else {
                                app.discovery_step = Step::Style;
                                app.welcome_place = None;
                                app.discovery_focus.focus(window);
                                cx.notify();
                            }
                        })))))
.scrollbar(palette)
    }

    fn welcome_places(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        column()
            .px(px(15.))
            .py(px(16.))
            .rounded(px(theme::FRAME_RADIUS))
            .bg(theme::portal_paint(landing::welcome_card(palette.dark)))
            .children(PLACES.iter().enumerate().map(|(index, copy)| {
                let place = copy.place;
                let chosen = self.welcome_place == Some(place);
                let previous = index.checked_sub(1).map(|i| PLACES[i].place);
                div()
                    .relative()
                    .when(
                        index != 0 && !chosen && previous != self.welcome_place,
                        |row| {
                            row.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left(px(17.))
                                    .right(px(17.))
                                    .h(px(1.))
                                    .bg(palette.line),
                            )
                        },
                    )
                    .child(
                        div()
                            .id(("welcome-place", index))
                            .tab_index(0)
                            .relative()
                            .flex()
                            .min_h(px(landing::WELCOME_ROW_MIN))
                            .py(px(12.))
                            .px(px(17.))
                            .gap(px(16.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(chosen, |row| row.bg(palette.selected))
                            .focus(move |row| row.bg(palette.hover))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.welcome_place = Some(place);
                                cx.notify();
                            }))
                            .on_hover(cx.listener(move |app, entered: &bool, _, cx| {
                                app.welcome_place = if *entered {
                                    Some(place)
                                } else {
                                    app.welcome_place.filter(|current| *current != place)
                                };
                                cx.notify();
                            }))
                            .child(div().mt(px(2.5)).flex_none().child(theme::icon(
                                copy.icon,
                                palette.ink.opacity(if chosen { 0.70 } else { 0.70 * 0.65 }),
                                16.,
                            )))
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(crate::theme::scaled(landing::BODY))
                                            .line_height(crate::theme::scaled(21.))
                                            .font_weight(if chosen {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .child(copy.label),
                                    )
                                    .child(mono_description(copy.description, palette)),
                            ),
                    )
            }))
    }

    fn welcome_style(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        column()
            .px(px(landing::LEADING_INSET))
            .gap(px(12.))
            .child(div().child("Light, dark or from your wallpaper"))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .children(Appearance::ALL.map(|appearance| {
                        let label = appearance.label();
                        control(
                            label,
                            label,
                            palette,
                            self.ui_settings.appearance == appearance,
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let look = WindowLook {
                                appearance,
                                ..app.ui_settings.look()
                            };
                            app.set_look(look, cx);
                        }))
                    })),
            )
    }

    pub fn welcome_rail_spot(&self, place: Place) -> bool {
        self.welcome_place == Some(place) && self.discovery_step == Step::Places
    }
}
