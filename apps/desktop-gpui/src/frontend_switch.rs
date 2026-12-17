//! Which Pantheon frontend the Start menu / desktop launcher opens, and the hand-off to the
//! other one. Both apps stay installed side by side; this only flips a one-word preference
//! (`native` or `electron`), rewrites the launcher to match, then starts the other app.
//!
//! Layout (the Electron fork app owns the first path of each pair):
//! - Windows: `%LOCALAPPDATA%\Hermes-Fork\current\Hermes.exe`, GPUI under `...\Pantheon\gpui`
//!   (installs from before the rename keep running from `...\Hermes-Fork\gpui` until their next
//!   update), preference `%LOCALAPPDATA%\Pantheon\frontend`, `Pantheon.lnk` rewritten by
//!   `shortcut.ps1`.
//! - Linux: `~/.local/share/hermes-desktop-fork/current/Hermes`, GPUI `~/.local/share/pantheon-gpui`,
//!   preference `~/.local/share/pantheon-frontend`, launcher `~/.local/share/applications/ai.nous.hermes.gpui.desktop`.
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frontend {
    Native,
    Electron,
}

impl Frontend {
    pub fn word(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Electron => "electron",
        }
    }
    pub fn parse(text: &str) -> Self {
        if text.trim().eq_ignore_ascii_case("electron") {
            Self::Electron
        } else {
            Self::Native
        }
    }
}

/// Where everything lives, rooted at the per-user data directory
/// (`%LOCALAPPDATA%` on Windows, `$XDG_DATA_HOME` or `~/.local/share` on Linux).
#[derive(Clone, Debug)]
pub struct Layout {
    pub windows: bool,
    pub data: PathBuf,
}

impl Layout {
    pub fn current() -> Result<Self> {
        let windows = cfg!(target_os = "windows");
        let absolute = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let data = if windows {
            absolute("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable")?
        } else {
            absolute("XDG_DATA_HOME")
                .or_else(|| absolute("HOME").map(|h| h.join(".local/share")))
                .ok_or("HOME is unavailable")?
        };
        Ok(Self { windows, data })
    }
    fn electron_root(&self) -> PathBuf {
        if self.windows {
            self.data.join("Hermes-Fork")
        } else {
            self.data.join("hermes-desktop-fork")
        }
    }
    pub fn electron_exe(&self) -> PathBuf {
        self.electron_root().join("current").join(if self.windows {
            "Hermes.exe"
        } else {
            "Hermes"
        })
    }
    pub fn native_root(&self) -> PathBuf {
        if self.windows {
            let root = self.data.join("Pantheon/gpui");
            let legacy = self.data.join("Hermes-Fork/gpui");
            // Where the native app really is: an install from before the rename keeps its
            // old tree until an update installs into the new one.
            if !root.join("current").exists() && legacy.join("current").exists() {
                legacy
            } else {
                root
            }
        } else {
            self.data.join("pantheon-gpui")
        }
    }
    pub fn native_exe(&self) -> PathBuf {
        self.native_root().join("current").join(if self.windows {
            "hermes-desktop-gpui.exe"
        } else {
            "hermes-desktop-gpui"
        })
    }
    pub fn preference_file(&self) -> PathBuf {
        if self.windows {
            let file = self.data.join("Pantheon/frontend");
            let legacy = self.data.join("Hermes-Fork/frontend");
            if !file.exists() && legacy.exists() {
                legacy
            } else {
                file
            }
        } else {
            self.data.join("pantheon-frontend")
        }
    }
    pub fn desktop_entry(&self) -> PathBuf {
        self.data.join("applications/ai.nous.hermes.gpui.desktop")
    }
    pub fn electron_installed(&self) -> bool {
        self.electron_exe().is_file()
    }
    pub fn preference(&self) -> Frontend {
        std::fs::read_to_string(self.preference_file())
            .map_or(Frontend::Native, |text| Frontend::parse(&text))
    }
    pub fn set_preference(&self, frontend: Frontend) -> Result<()> {
        let path = self.preference_file();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, frontend.word()).map_err(|e| e.to_string())
    }
}

/// The Linux launcher for `exec`, in the same shape `install-gpui.sh` writes.
pub fn desktop_entry(exec: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Pantheon\nComment=Pantheon desktop client\nExec={}\nIcon=ai.nous.hermes.gpui\nStartupWMClass=ai.nous.hermes.gpui\nCategories=Development;\nTerminal=false\n",
        exec.display()
    )
}

/// Make the launcher open `frontend`. Windows rewrites `Pantheon.lnk` through the bundled
/// `shortcut.ps1`, which reads the preference; Linux rewrites the `.desktop` file.
pub fn apply_launcher(layout: &Layout, frontend: Frontend) -> Result<()> {
    layout.set_preference(frontend)?;
    if layout.windows {
        return refresh_windows_shortcut(&layout.native_root());
    }
    let exec = match frontend {
        Frontend::Native => layout.native_exe(),
        Frontend::Electron => layout.electron_exe(),
    };
    let path = layout.desktop_entry();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let temp = path.with_extension("desktop.tmp");
    std::fs::write(&temp, desktop_entry(&exec)).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &path).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn refresh_windows_shortcut(root: &Path) -> Result<()> {
    run_shortcut_script(root).map(|_| ())
}

/// Rewrite `Pantheon.lnk` with this build's `shortcut.ps1`; returns what the script printed.
#[cfg(windows)]
pub fn run_shortcut_script(root: &Path) -> Result<String> {
    use std::os::windows::process::CommandExt;
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("../packaging/shortcut.ps1"),
        ])
        .env("PANTHEON_GPUI_ROOT", root)
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| e.to_string())?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
        .ok_or_else(|| "Could not update the Pantheon shortcut".into())
}
#[cfg(not(windows))]
fn refresh_windows_shortcut(_: &Path) -> Result<()> {
    Err("Windows shortcuts are unavailable on this platform".into())
}

/// Start `exe` detached from this process so it survives our exit.
pub fn launch_detached(exe: &Path) -> Result<()> {
    let mut command = std::process::Command::new(exe);
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0208); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start {}: {e}", exe.display()))
}

/// Make the launcher open the Electron app, then start it. The caller quits afterwards.
pub fn switch_to_electron(layout: &Layout) -> Result<()> {
    if !layout.electron_installed() {
        return Err("The Electron app is not installed.".into());
    }
    apply_launcher(layout, Frontend::Electron)?;
    launch_detached(&layout.electron_exe())
}

/// Undo [`switch_to_electron`] without launching anything (used when Electron is absent).
pub fn use_native(layout: &Layout) -> Result<()> {
    apply_launcher(layout, Frontend::Native)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("frontend-switch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn preference_defaults_to_native_and_round_trips() {
        let layout = Layout {
            windows: false,
            data: temp("pref"),
        };
        assert_eq!(layout.preference(), Frontend::Native);
        layout.set_preference(Frontend::Electron).unwrap();
        assert_eq!(layout.preference(), Frontend::Electron);
        layout.set_preference(Frontend::Native).unwrap();
        assert_eq!(layout.preference(), Frontend::Native);
        assert_eq!(Frontend::parse("  Electron\r\n"), Frontend::Electron);
        assert_eq!(Frontend::parse("garbage"), Frontend::Native);
    }

    #[test]
    fn linux_launcher_follows_the_choice_and_is_reversible() {
        let layout = Layout {
            windows: false,
            data: temp("desktop"),
        };
        apply_launcher(&layout, Frontend::Electron).unwrap();
        let entry = std::fs::read_to_string(layout.desktop_entry()).unwrap();
        assert!(entry.contains(&format!("Exec={}", layout.electron_exe().display())));
        apply_launcher(&layout, Frontend::Native).unwrap();
        let entry = std::fs::read_to_string(layout.desktop_entry()).unwrap();
        assert!(entry.contains(&format!("Exec={}", layout.native_exe().display())));
        assert_eq!(layout.preference(), Frontend::Native);
    }

    #[test]
    fn switching_requires_an_installed_electron_app_and_changes_nothing_otherwise() {
        let layout = Layout {
            windows: false,
            data: temp("missing"),
        };
        assert!(!layout.electron_installed());
        assert!(switch_to_electron(&layout).is_err());
        assert!(!layout.preference_file().exists());
        assert!(!layout.desktop_entry().exists());
    }
}
