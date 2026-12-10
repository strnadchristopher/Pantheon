//! Static faces avoid the Linux shaper treating every variable-font weight as
//! the source font's ExtraLight default. No dependency on host-installed fonts.
use gpui::App;
use std::borrow::Cow;
pub fn register(cx: &mut App) {
    let fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/PantheonEditor-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/PantheonEditor-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/PantheonEditor-Italic.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("Editor font registration failed: {error}");
    }
}
