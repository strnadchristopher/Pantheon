use crate::workspace::{Overlay, Workspace};
use gpui::{App, WindowHandle};
use tray_icon::{
    Icon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};

pub fn install(window: WindowHandle<Workspace>, cx: &mut App) -> gpui::Result<()> {
    const OPEN: &str = "hermes-native.open";
    const NOTIFICATIONS: &str = "hermes-native.notifications";
    const QUIT: &str = "hermes-native.quit";
    #[cfg(target_os = "macos")]
    let source = include_bytes!("../assets/brand/tray-ink.png").as_slice();
    #[cfg(target_os = "windows")]
    let source = include_bytes!("../assets/brand/icon.png").as_slice();

    #[cfg(target_os = "windows")]
    let hwnd = platform::window();
    let image = crate::brand::decode_png(source)?
        .resize(32, 32, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let (width, height) = image.dimensions();
    let icon = Icon::from_rgba(image.into_raw(), width, height)?;
    let menu = Menu::new();
    menu.append_items(&[
        &MenuItem::with_id(OPEN, "Show Pantheon", true, None),
        &MenuItem::with_id(NOTIFICATIONS, "Notifications", true, None),
        &MenuItem::with_id(QUIT, "Quit Pantheon", true, None),
    ])?;
    let tray = TrayIconBuilder::new()
        .with_icon(icon)
        .with_tooltip(crate::brand::NAME)
        .with_icon_as_template(cfg!(target_os = "macos"))
        .with_menu(Box::new(menu))
        .build()?;
    let (send, receive) = async_channel::bounded(16);
    #[cfg(target_os = "windows")]
    {
        let sender = send.clone();
        tray_icon::TrayIconEvent::set_event_handler(Some(move |event| {
            use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                let _ = sender.try_send(tray_icon::menu::MenuId::new(OPEN));
            }
        }));
    }
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let _ = send.try_send(event.id);
    }));
    window.update(cx, move |_, native, cx| {
        native.on_window_should_close(cx, move |window, cx| {
            if let Some(Some(app)) = window.root::<Workspace>() {
                app.update(cx, |workspace, cx| {
                    workspace.end_voice(None);
                    workspace.persist_workspace(cx);
                });
            }
            #[cfg(target_os = "macos")]
            {
                cx.hide();
                false
            }
            #[cfg(target_os = "windows")]
            {
                !platform::hide(hwnd)
            }
        });
    })?;
    cx.spawn(async move |cx| {
        let _tray = tray;
        while let Ok(event) = receive.recv().await {
            match event.as_ref() {
                OPEN | NOTIFICATIONS => {
                    let shown = window.update(cx, |app, window, cx| {
                        #[cfg(target_os = "macos")]
                        platform::unhide();
                        #[cfg(target_os = "windows")]
                        platform::show(hwnd);
                        cx.activate(true);
                        window.activate_window();
                        if event.as_ref() == NOTIFICATIONS
                            && app.current_overlay() != Some(Overlay::Tray)
                        {
                            app.show(Overlay::Tray, window, cx);
                        }
                    });
                    if shown.is_err() {
                        break;
                    }
                }
                QUIT => {
                    let _ = cx.update(|cx| cx.quit());
                    break;
                }
                _ => {}
            }
        }
    })
    .detach();
    Ok(())
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{c_char, c_void};
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    pub fn unhide() {
        // GPUI's activation callback fronts a window, but NSApplication owns hidden state.
        unsafe {
            type Get = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
            type Send = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);
            let get: Get = std::mem::transmute(objc_msgSend as *const ());
            let send: Send = std::mem::transmute(objc_msgSend as *const ());
            let app = get(
                objc_getClass(c"NSApplication".as_ptr()),
                sel_registerName(c"sharedApplication".as_ptr()),
            );
            send(
                app,
                sel_registerName(c"unhide:".as_ptr()),
                std::ptr::null_mut(),
            );
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(callback: extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
        fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
        fn GetWindowTextLengthW(window: isize) -> i32;
        fn IsWindowVisible(window: isize) -> i32;
        fn SetFocus(window: isize) -> isize;
        fn ShowWindow(window: isize, command: i32) -> i32;
    }

    fn owned(window: isize) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        pid == std::process::id()
    }

    pub fn window() -> isize {
        extern "system" fn visit(current: isize, data: isize) -> i32 {
            if owned(current)
                && unsafe { IsWindowVisible(current) != 0 && GetWindowTextLengthW(current) > 0 }
            {
                unsafe { *(data as *mut isize) = current };
                return 0;
            }
            1
        }
        let mut result = 0_isize;
        unsafe { EnumWindows(visit, &mut result as *mut isize as isize) };
        result
    }

    pub fn hide(window: isize) -> bool {
        if !owned(window) {
            return false;
        }
        unsafe {
            SetFocus(0);
            ShowWindow(window, 0);
        }
        true
    }

    pub fn show(window: isize) {
        if owned(window) {
            unsafe {
                ShowWindow(window, 9);
            }
        }
    }
}
