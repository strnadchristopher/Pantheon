//! Which Pantheon frontend the Start menu / desktop launcher opens. Both apps stay installed
//! side by side; a one-word preference (`native` or `electron`) says which.
//!
//! Layout (the Electron fork app owns the first path of each pair):
//! - Windows: `%LOCALAPPDATA%\Hermes-Fork\current\Hermes.exe`, GPUI under `...\Pantheon\gpui`
//!   (installs from before the rename keep running from `...\Hermes-Fork\gpui` until their next
//!   update), preference `%LOCALAPPDATA%\Pantheon\frontend`, `Pantheon.lnk` rewritten by
//!   `shortcut.ps1`.
//! - Linux: `~/.local/share/hermes-desktop-fork/current/Hermes`, GPUI `~/.local/share/pantheon-gpui`,
//!   preference `~/.local/share/pantheon-frontend`, launcher `~/.local/share/applications/ai.nous.hermes.gpui.desktop`.
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;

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
    pub fn electron_installed(&self) -> bool {
        self.electron_exe().is_file()
    }
    pub fn preference(&self) -> Frontend {
        std::fs::read_to_string(self.preference_file())
            .map_or(Frontend::Native, |text| Frontend::parse(&text))
    }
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
    fn preference_defaults_to_native_and_reads_the_file() {
        let layout = Layout {
            windows: false,
            data: temp("pref"),
        };
        assert_eq!(layout.preference(), Frontend::Native);
        std::fs::write(layout.preference_file(), "electron").unwrap();
        assert_eq!(layout.preference(), Frontend::Electron);
        assert_eq!(Frontend::parse("  Electron\r\n"), Frontend::Electron);
        assert_eq!(Frontend::parse("garbage"), Frontend::Native);
    }
}
