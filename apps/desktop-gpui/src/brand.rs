use gpui::{
    Div, ImageSource, ObjectFit, ParentElement, Resource, Result, Styled, StyledImage, Window, div,
    img, prelude::FluentBuilder, px, rgb,
};

pub const NAME: &str = "Pantheon";
pub const APP_ID: &str = "ai.nous.hermes.gpui";
const APP_ICON: &[u8] = include_bytes!("../assets/brand/pantheon-gpui.png");
/// Decode a bundled PNG through `PngDecoder` alone. `image::load_from_memory` guesses the
/// format at runtime, which instantiates every decoder GPUI's shared `image` enables (EXR,
/// TIFF, WebP, ...) once more for this reader type: about 380 KB of code. Same pixels.
pub fn decode_png(bytes: &[u8]) -> image::ImageResult<image::DynamicImage> {
    let decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes))?;
    image::DynamicImage::from_decoder(decoder)
}

/// The mark's own asset: the mascot's face in ink, a 6:7 portrait crop at
/// twice its 24x28 layout size (exact at 2x, a clean box filter at 1x).
pub const MARK_ASSET: &str = "pantheon-mark.png";
pub const MARK_BYTES: &[u8] = include_bytes!("../assets/brand/pantheon-mark.png");
/// Width over height of the mark's plate.
const MARK_ASPECT: f32 = 6. / 7.;
/// The wordmark: hand-drawn blade capitals with an eye for the O, one drawing
/// in ink for light surfaces and one in bone for dark ones. Each asset is
/// trimmed to its ink and stored at twice its 24px layout height.
pub const WORDMARK_ON_LIGHT: &str = "pantheon-wordmark-on-light.png";
pub const WORDMARK_ON_DARK: &str = "pantheon-wordmark-on-dark.png";
pub const WORDMARK_ON_LIGHT_BYTES: &[u8] =
    include_bytes!("../assets/brand/pantheon-wordmark-on-light.png");
pub const WORDMARK_ON_DARK_BYTES: &[u8] =
    include_bytes!("../assets/brand/pantheon-wordmark-on-dark.png");
/// The wordmark O, optically weighted for navigation sizes. Reflect each half
/// about the actual paint centre so the pupil and both tips share one axis.
pub fn eye(ink: gpui::Hsla, size: f32) -> Div {
    use gpui::{PathBuilder, canvas, point};
    div().flex_none().size(px(size)).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let c = bounds.center();
                let unit = size / 20.;
                for side in [-1., 1.] {
                    let p = |x: f32, y: f32| c + point(px(side * x * unit), px(y * unit));
                    let mut path = PathBuilder::fill();
                    path.move_to(p(0., -9.));
                    path.cubic_bezier_to(p(7., 0.), p(3., -6.4), p(5.9, -3.9));
                    path.cubic_bezier_to(p(0., 9.), p(5.9, 3.9), p(3., 6.4));
                    path.line_to(p(0., 7.1));
                    path.cubic_bezier_to(p(5., 0.), p(2.2, 5.), p(4.3, 2.5));
                    path.cubic_bezier_to(p(0., -7.1), p(4.3, -2.5), p(2.2, -5.));
                    path.close();
                    if let Ok(shape) = path.build() {
                        window.paint_path(shape, ink);
                    }
                }
                let mut pupil = PathBuilder::fill();
                let at = |x: f32, y: f32| c + point(px(x * unit), px(y * unit));
                pupil.move_to(at(0., -5.4));
                pupil.cubic_bezier_to(at(0., 5.4), at(1.35, -1.), at(1.35, 1.));
                pupil.cubic_bezier_to(at(0., -5.4), at(-1.35, 1.), at(-1.35, -1.));
                pupil.close();
                if let Ok(shape) = pupil.build() {
                    window.paint_path(shape, ink);
                }
            },
        )
        .size_full(),
    )
}

/// The wordmark's layout height beside the 28px mark.
pub const WORDMARK_HEIGHT: f32 = 24.;

/// The Pantheon wordmark for a `dark` or light surface. `height` is the whole
/// drawing, needle descenders included; the top margin equals the descender
/// depth so a centring row centres the capitals, not the needles.
pub fn wordmark(dark: bool, height: f32) -> Div {
    // (asset, width over height, share of the height above the baseline)
    let (asset, aspect, capitals) = if dark {
        (WORDMARK_ON_DARK, 3.8228, 0.7597)
    } else {
        (WORDMARK_ON_LIGHT, 4.0757, 0.7382)
    };
    div()
        .flex_none()
        .w(px((height * aspect).round()))
        .h(px(height))
        .mt(px((height * (1. - capitals)).round()))
        .child(
            img(ImageSource::Resource(Resource::Embedded(asset.into())))
                .size_full()
                .object_fit(ObjectFit::Contain),
        )
}

/// The Pantheon mark: the light (ink on white) mascot on a small white
/// plate, a little taller than wide so it stands like a cameo beside the
/// wordmark. `height` in px; the plate's radius scales with it.
pub fn mark(dark: bool, height: f32) -> Div {
    let width = (height * MARK_ASPECT).round();
    // GPUI clips children to rectangles, so the image carries the radius too.
    let radius = px((height * 0.2).round());
    div()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .rounded(radius)
        .bg(rgb(0xffffff))
        .p(px(2.))
        // On a light surface the white plate needs an edge; on dark it is its own.
        .when(!dark, |plate| {
            plate.border_1().border_color(gpui::black().opacity(0.10))
        })
        .child(
            img(ImageSource::Resource(Resource::Embedded(MARK_ASSET.into())))
                .size_full()
                .rounded(px(2.))
                .object_fit(ObjectFit::Cover),
        )
}

#[cfg(target_os = "linux")]
pub fn set_window_icon(_: &Window) -> Result<()> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    // Wayland resolves the icon through the desktop entry. GPUI 0.2.2's
    // X11 WindowHandle is unimplemented, so find our client by its PID and class.
    if gpui::guess_compositor() != "X11" {
        return Ok(());
    }
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    let pid = connection.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
    let clients = connection
        .intern_atom(false, b"_NET_CLIENT_LIST")?
        .reply()?
        .atom;
    let managed = connection
        .get_property(false, root, clients, AtomEnum::WINDOW, 0, u32::MAX)?
        .reply()?;
    let trees = connection.query_tree(root)?.reply()?;
    let own_window = trees
        .children
        .into_iter()
        .chain(managed.value32().into_iter().flatten())
        .find(|id| {
            let owner = connection
                .get_property(false, *id, pid, AtomEnum::CARDINAL, 0, 1)
                .ok()
                .and_then(|request| request.reply().ok());
            if owner.and_then(|reply| reply.value32()?.next()) != Some(std::process::id()) {
                return false;
            }
            connection
                .get_property(false, *id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64)
                .ok()
                .and_then(|request| request.reply().ok())
                .is_some_and(|reply| {
                    reply
                        .value
                        .split(|byte| *byte == 0)
                        .any(|class| class == APP_ID.as_bytes())
                })
        });
    let id = own_window
        .ok_or_else(|| std::io::Error::other("Pantheon X11 client window was not found"))?;
    let property = connection
        .intern_atom(false, b"_NET_WM_ICON")?
        .reply()?
        .atom;
    let source = decode_png(APP_ICON)?;
    let mut pixels = Vec::new();
    for size in [16, 32, 48, 64, 128] {
        let icon = source.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
        pixels.extend([size, size]);
        pixels.extend(icon.into_rgba8().pixels().map(|p| {
            let [r, g, b, a] = p.0;
            u32::from_be_bytes([a, r, g, b])
        }));
    }
    connection
        .change_property32(PropMode::REPLACE, id, property, AtomEnum::CARDINAL, &pixels)?
        .check()?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn tray_pixels() -> Result<String> {
    use std::fmt::Write as _;

    let image = decode_png(APP_ICON)?
        .resize_exact(24, 24, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let mut encoded = String::with_capacity(24 * 24 * 8);
    for pixel in image.pixels() {
        let [r, g, b, a] = pixel.0;
        write!(encoded, "{a:02x}{r:02x}{g:02x}{b:02x}")?;
    }
    Ok(encoded)
}

#[cfg(target_os = "macos")]
pub fn set_window_icon(_: &Window) -> Result<()> {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::c_void;

    // GPUI invokes this on AppKit's main thread. NSData copies the PNG bytes.
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let data: *mut Object = msg_send![class!(NSData),
            dataWithBytes: APP_ICON.as_ptr().cast::<c_void>() length: APP_ICON.len()];
        let image: *mut Object = msg_send![class!(NSImage), alloc];
        let image: *mut Object = msg_send![image, initWithData: data];
        if image.is_null() {
            return Err(std::io::Error::other("AppKit did not decode the Pantheon icon").into());
        }
        let _: () = msg_send![app, setApplicationIconImage: image];
        let _: () = msg_send![image, release];
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn set_window_icon(window: &Window) -> Result<()> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateIconFromResourceEx(
            bytes: *const u8,
            length: u32,
            icon: i32,
            version: u32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> isize;
        fn SendMessageW(window: isize, message: u32, wparam: usize, lparam: isize) -> isize;
    }

    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)
        .map_err(|error| std::io::Error::other(error.to_string()))?
        .as_raw()
    else {
        return Ok(());
    };
    // Windows keeps these handles for the lifetime of the process's main window.
    // WM_SETICON does not take ownership; the process releases them on exit.
    for (kind, size) in [(0, 16), (1, 32)] {
        let source = decode_png(APP_ICON)?;
        let image = source.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
        // Encode through PngEncoder, not `write_to(.., ImageFormat::Png)`: that dispatches on the
        // format at runtime and links every encoder GPUI's shared `image` enables (AVIF/rav1e,
        // EXR, TIFF...), about 4 MB of .text. The bytes are the same.
        let mut bytes = Vec::new();
        image.write_with_encoder(image::codecs::png::PngEncoder::new(&mut bytes))?;
        let icon = unsafe {
            CreateIconFromResourceEx(
                bytes.as_ptr(),
                bytes.len() as u32,
                1,
                0x0003_0000,
                size as i32,
                size as i32,
                0,
            )
        };
        if icon == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        unsafe { SendMessageW(handle.hwnd.get(), 0x0080, kind, icon) };
    }
    Ok(())
}
