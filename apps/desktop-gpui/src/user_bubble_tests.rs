//! Every message of the person's is inside its bubble, at any width: a bubble is exactly as tall as
//! its own blocks are when they are laid out at the width it was given.
use super::*;
// `gpui::test` expands to `#[test]`, which the glob above would read as itself.
use core::prelude::v1::test;
use gpui::TestAppContext;

const PATH: &str = "/home/christopher/.hermes/cache/documents/native-inputs/009ceb84637f42fb52abb7bd8b43ce06ce4fa5fc55e7d0f8e4c5b4d2a3b1c0de/upload_np35ydf3.png";

/// What draws the row: a stored message in its list, or one still on its way.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Stored,
    Unsent,
}

struct Sample {
    message: Message,
    palette: Palette,
    place: Place,
    /// The bubble's width, for the column it is compared with.
    given: Pixels,
}

impl Sample {
    fn blocks_alone(&self) -> Div {
        let chat = self.palette.reply.is_some();
        div().flex().child(
            column()
                .debug_selector(|| "blocks-alone".into())
                .flex_none()
                .w(self.given)
                .px(px(if chat { BUBBLE_PAD_X } else { 10. }))
                .py(px(if chat { BUBBLE_PAD_Y } else { 6. }))
                .gap(px(10.))
                .text_size(crate::theme::scaled(landing::CHAT_TEXT))
                .line_height(crate::theme::scaled(landing::CHAT_LINE))
                .children(
                    hermes_desktop_gpui::user_images::blocks(&self.message)
                        .iter()
                        .map(|block| render_md_block(block, self.palette, None, None, &[], None)),
                ),
        )
    }
}

impl Render for Sample {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = render_message(
            &self.message,
            None,
            self.palette,
            None,
            None,
            None,
            Default::default(),
        );
        let row = match self.place {
            Place::Stored => div().w_full().child(div().relative().w_full().child(row)),
            Place::Unsent => column().w_full().items_end().child(row),
        };
        column().w_full().child(row).child(self.blocks_alone())
    }
}

#[gpui::test]
fn a_bubble_encloses_its_message_at_every_width(cx: &mut TestAppContext) {
    let flat = Palette::new(crate::workspace::Theme::Dark, WindowAppearance::Dark);
    let mut chat = flat;
    chat.reply = Some(flat.bubble);
    let (view, cx) = cx.add_window_view(|_, _| Sample {
        message: Message::plain("user", "hi".into()),
        palette: flat,
        place: Place::Stored,
        given: px(100.),
    });
    let texts = [
        "hi".to_owned(),
        // A path the size of the one reported, which has no space to wrap at.
        PATH.to_owned(),
        format!("Something is wrong with tequila 1.1.0\n\n{PATH}"),
        format!("Something is wrong with tequila 1.1.0 {PATH}"),
        format!("Something is wrong with tequila 1.1.0\n\n@image:{PATH}"),
        // A message that wraps, over its picture.
        format!("{}{PATH}\n@image:{PATH}", "words that wrap ".repeat(12)),
        format!(
            "{}\n\nthen\n\n{}",
            "words that wrap ".repeat(12),
            "more of them ".repeat(30)
        ),
    ];
    let mut wrong = Vec::new();
    for (name, palette) in [("flat", flat), ("chat", chat)] {
        for place in [Place::Stored, Place::Unsent] {
            for text in &texts {
                for width in (320..1500).step_by(59) {
                    let width = px(width as f32);
                    view.update(cx, |sample, cx| {
                        sample.message = Message::plain("user", text.clone());
                        (sample.palette, sample.place) = (palette, place);
                        cx.notify();
                    });
                    cx.simulate_resize(size(width, px(2000.)));
                    cx.run_until_parked();
                    let bubble = cx.debug_bounds("user-bubble").unwrap();
                    view.update(cx, |sample, cx| {
                        sample.given = bubble.size.width;
                        cx.notify();
                    });
                    cx.run_until_parked();
                    let needed = cx.debug_bounds("blocks-alone").unwrap().size.height;
                    let inside = bubble.left() >= px(0.) && bubble.right() <= width + px(0.5);
                    if (bubble.size.height - needed).abs() > px(0.5) || !inside {
                        wrong.push(format!(
                            "{name} {place:?} {width:?} {:?}…: bubble {bubble:?}, needs {needed:?}",
                            &text[..text.len().min(24)]
                        ));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(12)].join("\n")
    );

    // A short message keeps a small bubble on the right.
    for (palette, place) in [
        (flat, Place::Stored),
        (chat, Place::Stored),
        (chat, Place::Unsent),
    ] {
        view.update(cx, |sample, cx| {
            sample.message = Message::plain("user", "hi".into());
            (sample.palette, sample.place) = (palette, place);
            cx.notify();
        });
        cx.simulate_resize(size(px(1000.), px(800.)));
        cx.run_until_parked();
        let bubble = cx.debug_bounds("user-bubble").unwrap();
        assert!(bubble.size.width < px(100.), "{bubble:?}");
        assert!((bubble.right() - px(1000.)).abs() < px(0.5), "{bubble:?}");
    }
}
