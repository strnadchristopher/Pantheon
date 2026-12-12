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
        // Geist is the UI and composer face: static weights, so the Linux
        // shaper never falls back to a variable font's default instance.
        Cow::Borrowed(include_bytes!("../assets/fonts/Geist-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Geist-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Geist-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Geist-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/Geist-Italic.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/GeistMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/GeistMono-Medium.ttf")),
    ];
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("Editor font registration failed: {error}");
    }
}
