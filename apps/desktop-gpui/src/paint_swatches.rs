use crate::{DesktopAssets, portal_background::sidebar_surface, theme::Palette, workspace::Theme};
use gpui::{prelude::*, *};
use std::process::ExitCode;

const WIDTH: f32 = 272.;
const HEIGHT: f32 = 160.;

struct Swatches;

impl Render for Swatches {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .children([Theme::Dark, Theme::Light].map(|theme| {
                let palette = Palette::new(theme, window.appearance());
                let cell = || div().w(px(WIDTH)).h(px(HEIGHT)).flex_none();
                div()
                    .flex()
                    .child(cell().bg(palette.canvas))
                    .children([false, true].map(|grain| {
                        cell().bg(palette.canvas).child(
                            sidebar_surface(px(WIDTH), px(HEIGHT), palette.dark, grain).size_full(),
                        )
                    }))
                    .child(
                        cell()
                            .flex()
                            .child(
                                div()
                                    .w(px(WIDTH / 2.))
                                    .h_full()
                                    .bg(black())
                                    .child(div().size_full().bg(white().opacity(0.5))),
                            )
                            .child(div().w(px(WIDTH / 2.)).h_full().bg(rgb(0x808080))),
                    )
            }))
    }
}

pub(crate) fn run() -> ExitCode {
    // GPUI's run callback is 'static, so a window-open failure terminates this fixture directly.
    Application::new()
        .with_assets(DesktopAssets::default())
        .run(|cx| {
            let bounds = Bounds::centered(None, size(px(4. * WIDTH), px(2. * HEIGHT)), cx);
            if let Err(error) = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Hermes · Paint swatches".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Swatches),
            ) {
                eprintln!("Could not open paint swatches: {error}");
                std::process::exit(1);
            }
            cx.on_window_closed(|cx| cx.quit()).detach();
            cx.activate(true);
        });
    ExitCode::SUCCESS
}
