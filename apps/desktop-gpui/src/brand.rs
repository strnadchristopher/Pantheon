use gpui::{ImageSource, Img, Resource, Result, Styled, Window, img, px};

pub const NAME: &str = "Pantheon";
const APP_ICON: &[u8] = include_bytes!("../../desktop/assets/icon.png");

pub fn mark(dark: bool, size: f32) -> Img {
    let name = if dark {
        "pantheon-light.png"
    } else {
        "pantheon-ink.png"
    };
    img(ImageSource::Resource(Resource::Embedded(name.into()))).size(px(size))
}

#[cfg(target_os = "linux")]
pub fn set_window_icon(window: &Window) -> Result<()> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    let id = match HasWindowHandle::window_handle(window)
        .map_err(|error| std::io::Error::other(error.to_string()))?
        .as_raw()
    {
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        RawWindowHandle::Xlib(handle) => handle.window as u32,
        // Wayland resolves the icon from the desktop entry matching the existing app_id.
        _ => return Ok(()),
    };
    let (connection, _) = x11rb::connect(None)?;
    let property = connection
        .intern_atom(false, b"_NET_WM_ICON")?
        .reply()?
        .atom;
    let source = image::load_from_memory(APP_ICON)?;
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

    let image = image::load_from_memory(APP_ICON)?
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
        let source = image::load_from_memory(APP_ICON)?;
        let image = source.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageOutputFormat::Png)?;
        let bytes = png.into_inner();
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
