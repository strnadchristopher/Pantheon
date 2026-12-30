//! Click an element, get the line that built it (developer builds only).
//!
//! Ctrl+Shift+C (Cmd on macOS) starts GPUI's element picker. A click puts
//! `apps/desktop-gpui/src/<file>.rs:<line>` in the message box and on the clipboard; it never
//! sends. Escape or the shortcut again leaves. GPUI records where each element was constructed,
//! so a shared builder needs `#[track_caller]` to report its caller instead of itself.
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, DispatchPhase, Entity, Inspector, Keystroke,
    MouseUpEvent, Pixels, Size, Window, canvas, px, rems,
};

use crate::ui::{column, muted};
use crate::workspace::Workspace;

const CRATE: &str = "apps/desktop-gpui/";
const HINT: &str = "Click to add it to your message. Scroll reaches what is behind. Esc cancels.";

pub fn install(cx: &mut App) {
    cx.set_inspector_renderer(Box::new(panel));
    // Before the key bindings: while picking, Escape must not also close what is on screen.
    cx.intercept_keystrokes(|event, window, cx| {
        let leaving = event.keystroke.key == "escape" && window.is_inspector_picking(cx);
        if leaving || is_shortcut(&event.keystroke) {
            window.toggle_inspector(cx);
            cx.stop_propagation();
        }
    })
    .detach();
}

/// The workspace lays itself out from the window's size, and GPUI's panel covers the last 30rem
/// of it. Without this the right side of the app would be under the panel, out of reach.
pub fn make_room(size: &mut Size<Pixels>, window: &Window, cx: &App) {
    if window.is_inspector_picking(cx) {
        size.width = (size.width - rems(30.).to_pixels(window.rem_size())).max(px(0.));
    }
}

fn is_shortcut(key: &Keystroke) -> bool {
    key.key == "c" && key.modifiers.shift && key.modifiers.secondary() && !key.modifiers.alt
}

/// Cargo compiles this crate from its own folder, so `file` is relative to it. A dependency's
/// element reports an absolute path, which is already the whole answer.
fn repo_path(file: &str, line: u32) -> String {
    let file = file.replace('\\', "/");
    let absolute = file.starts_with('/') || file.contains(":/");
    format!("{}{file}:{line}", if absolute { "" } else { CRATE })
}

fn picked(inspector: &Inspector) -> Option<String> {
    let location = inspector.active_element_id()?.path.source_location;
    Some(repo_path(location.file(), location.line()))
}

/// The strip GPUI reserves beside the app while the picker is open.
fn panel(
    inspector: &mut Inspector,
    window: &mut Window,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let Some(Some(app)) = window.root::<Workspace>() else {
        return gpui::Empty.into_any_element();
    };
    let palette = app.read(cx).palette_for(window.appearance());
    let found = picked(inspector).unwrap_or_else(|| "Point at an element".into());
    let inspector = cx.entity();
    column()
        .size_full()
        .p(px(16.))
        .gap(px(8.))
        .bg(palette.elevated)
        .border_l_1()
        .border_color(palette.line)
        .font_family("JetBrains Mono")
        .text_size(crate::theme::scaled(13.))
        .text_color(palette.ink)
        .child(found)
        .child(muted(HINT, palette).font_family("Inter"))
        // The press that picks is swallowed by GPUI, which then stops picking. Its release is the
        // first event a listener sees, and it arrives even when nothing asked for a new frame.
        .child(canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        finish(&inspector, &app, window, cx);
                    }
                });
            },
        ))
        .into_any_element()
}

fn finish(
    inspector: &Entity<Inspector>,
    app: &Entity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let inspector = inspector.read(cx);
    let Some(source) = picked(inspector).filter(|_| !inspector.is_picking()) else {
        return;
    };
    cx.stop_propagation();
    window.toggle_inspector(cx);
    cx.write_to_clipboard(ClipboardItem::new_string(source.clone()));
    let draft = app.read(cx).tile().draft.clone();
    draft.update(cx, |draft, cx| {
        // An unfinished input-method composition owns the text; the clipboard still has the line.
        if draft.is_composing() {
            return;
        }
        let caret = draft.caret();
        let gap = draft.text[..caret]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_whitespace());
        let text = format!("{}{source} ", if gap { " " } else { "" });
        draft.replace_range(caret..caret, &text, cx);
        draft.focus_after_drop(window);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Palette;
    use crate::workspace::Theme;
    use gpui::{Element, WindowAppearance};

    #[test]
    fn a_pick_names_the_file_from_the_repository_root() {
        assert_eq!(repo_path("src/ui.rs", 42), "apps/desktop-gpui/src/ui.rs:42");
        assert_eq!(
            repo_path("src\\ui.rs", 42),
            "apps/desktop-gpui/src/ui.rs:42"
        );
        assert_eq!(repo_path("/cargo/gpui/div.rs", 7), "/cargo/gpui/div.rs:7");
        assert_eq!(repo_path("C:\\gpui\\div.rs", 7), "C:/gpui/div.rs:7");
    }

    #[test]
    fn shared_builders_report_the_line_that_called_them() {
        let palette = Palette::new(Theme::Dark, WindowAppearance::Dark);
        let here = |location: Option<&'static std::panic::Location<'static>>| {
            let location = location.expect("source location");
            assert_eq!(location.file(), file!());
            location.line()
        };
        assert_eq!(here(column().source_location()), line!());
        assert_eq!(here(crate::ui::row().source_location()), line!());
        assert_eq!(here(muted("a", palette).source_location()), line!());
        assert_eq!(here(crate::ui::row_title("a").source_location()), line!());
        let icon = crate::icons::icon("plus", palette.ink, 16.);
        assert_eq!(here(icon.source_location()), line!() - 1);
        let button = crate::ui::button("id", "a", palette);
        assert_eq!(here(button.source_location()), line!() - 1);
    }
}
