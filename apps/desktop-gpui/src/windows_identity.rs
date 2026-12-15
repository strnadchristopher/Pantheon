//! One taskbar button on Windows.
//!
//! GPUI ignores `WindowOptions::app_id` on Windows, so without an explicit AppUserModelID the
//! taskbar groups the window by its executable path. That path is the versioned
//! `gpui\releases\<build>\hermes-desktop-gpui.exe` behind the `current` junction, while a pin
//! made from `Pantheon.lnk` is keyed by `gpui\current\...`: the running window got its own
//! button beside the pin, and every update moved it again. The process now sets a fixed ID
//! before any window opens, and `shortcut.ps1` stamps the same `System.AppUserModel.ID` on the
//! Start menu shortcut, so the pin and the window are one button whatever release is current.

use std::path::Path;

/// The Windows AppUserModelID, equal to the Linux app_id / WM_CLASS. `shortcut.ps1` repeats it.
pub const APP_USER_MODEL_ID: &str = "ai.nous.hermes.gpui";

/// Records under the native root that the shortcut carries [`APP_USER_MODEL_ID`].
const SHORTCUT_MARKER: &str = "shortcut-app-id";

/// Give every window of this process the Pantheon taskbar identity. Call before any window.
#[cfg(windows)]
pub fn adopt() {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(id: *const u16) -> i32;
    }
    let id: Vec<u16> = APP_USER_MODEL_ID.encode_utf16().chain([0]).collect();
    // SAFETY: `id` is a NUL-terminated UTF-16 string that outlives the call; shell32 copies it.
    let result = unsafe { SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) };
    if result < 0 {
        eprintln!("Could not set the Pantheon AppUserModelID: HRESULT {result:#010x}");
    }
}

/// Whether this launch should (re)stamp the Start menu shortcut: only an installed native build
/// (running from under `native_root`) whose shortcut has not been confirmed for this ID yet.
/// Updates from older builds rewrite the shortcut with their own script, which has no ID.
pub fn shortcut_needs_stamp(native_root: &Path, exe: &Path, marker: Option<&str>) -> bool {
    let lower = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let root = lower(native_root);
    let root = root.trim_end_matches('\\');
    let installed = lower(exe)
        .strip_prefix(root)
        .is_some_and(|rest| rest.starts_with('\\'));
    installed && marker.map(str::trim) != Some(APP_USER_MODEL_ID)
}

/// Whether `shortcut.ps1` reported the shortcut now carries [`APP_USER_MODEL_ID`].
pub fn shortcut_stamped(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.trim() == format!("Pantheon AppUserModelID: {APP_USER_MODEL_ID}"))
}

/// Repair a shortcut written before the ID existed, off the UI thread. Pins made from the old
/// shortcut keep their old identity; unpinning and pinning once picks this one up.
#[cfg(windows)]
pub fn stamp_shortcut_in_background() {
    use crate::frontend_switch::{Frontend, Layout, run_shortcut_script};
    let _ = std::thread::Builder::new()
        .name("pantheon-shortcut-id".into())
        .spawn(|| {
            let (Ok(layout), Ok(exe)) = (Layout::current(), std::env::current_exe()) else {
                return;
            };
            let root = layout.native_root();
            let marker = root.join(SHORTCUT_MARKER);
            let recorded = std::fs::read_to_string(&marker).ok();
            if layout.preference() == Frontend::Electron
                || !shortcut_needs_stamp(&root, &exe, recorded.as_deref())
            {
                return;
            }
            match run_shortcut_script(&root) {
                Ok(output) if shortcut_stamped(&output) => {
                    let _ = std::fs::write(&marker, APP_USER_MODEL_ID);
                }
                Ok(_) => eprintln!("The Pantheon shortcut did not take the AppUserModelID"),
                Err(error) => eprintln!("Could not refresh the Pantheon shortcut: {error}"),
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_script_stamps_the_same_id_the_window_uses() {
        let script = include_str!("../packaging/shortcut.ps1");
        assert!(script.contains(&format!("$appId = '{APP_USER_MODEL_ID}'")));
        assert!(script.contains("Pantheon AppUserModelID: $stamped"));
        assert!(shortcut_stamped(&format!(
            "noise\r\nPantheon AppUserModelID: {APP_USER_MODEL_ID}\r\n"
        )));
        assert!(!shortcut_stamped(
            "WARNING: Could not set the Pantheon shortcut AppUserModelID"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn the_process_carries_the_shortcut_id() {
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn GetCurrentProcessExplicitAppUserModelID(id: *mut *mut u16) -> i32;
        }
        #[link(name = "ole32")]
        unsafe extern "system" {
            fn CoTaskMemFree(memory: *mut core::ffi::c_void);
        }
        adopt();
        let mut id = std::ptr::null_mut();
        // SAFETY: shell32 writes a CoTaskMem-allocated, NUL-terminated string we free below.
        let id = unsafe {
            assert!(GetCurrentProcessExplicitAppUserModelID(&mut id) >= 0);
            let len = (0..).take_while(|&i| *id.add(i) != 0).count();
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(id, len));
            CoTaskMemFree(id.cast());
            text
        };
        assert_eq!(id, APP_USER_MODEL_ID);
    }

    #[test]
    fn only_installed_builds_without_a_confirmed_stamp_rewrite_the_shortcut() {
        let root = Path::new(r"C:\Users\c\AppData\Local\Hermes-Fork/gpui");
        let release = Path::new(
            r"c:\users\c\appdata\local\hermes-fork\gpui\releases\b1\hermes-desktop-gpui.exe",
        );
        assert!(shortcut_needs_stamp(root, release, None));
        assert!(shortcut_needs_stamp(root, release, Some("old")));
        assert!(!shortcut_needs_stamp(
            root,
            release,
            Some("ai.nous.hermes.gpui\r\n")
        ));
        let dev = Path::new(r"C:\src\Pantheon\target\release\hermes-desktop-gpui.exe");
        assert!(!shortcut_needs_stamp(root, dev, None));
        let sibling = Path::new(r"C:\Users\c\AppData\Local\Hermes-Fork\gpui-old\x.exe");
        assert!(!shortcut_needs_stamp(root, sibling, None));
    }
}
