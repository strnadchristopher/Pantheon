use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StatusItem {
    Workspace,
    Approval,
    Quota,
    Plugins,
}

impl StatusItem {
    pub const ALL: [StatusItem; 4] = [Self::Workspace, Self::Approval, Self::Quota, Self::Plugins];

    pub fn label(self) -> &'static str {
        match self {
            Self::Workspace => "Working directory",
            Self::Approval => "Approval mode",
            Self::Quota => "Usage quota",
            Self::Plugins => "Plugin status",
        }
    }
}

/// The window's color scheme. `Walglass` paints from the wallpaper-derived
/// palette (`~/.local/share/wal-glass/palette.json`) and falls back to `Dark`
/// when that file is missing or invalid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Appearance {
    Dark,
    Light,
    /// Unknown future values fall back to the default rather than discarding
    /// the whole settings document.
    #[default]
    #[serde(other)]
    Walglass,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Self::Light, Self::Dark, Self::Walglass];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Walglass => "Walglass",
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettings {
    pub status_items: Vec<StatusItem>,
    pub status_open: bool,
    pub sidebar_width: Option<f32>,
    pub appearance: Appearance,
    #[serde(default = "yes")]
    pub window_transparent: bool,
    #[serde(default = "yes")]
    pub window_blur: bool,
    /// The backend's auto-archiver reads this key from the profile's
    /// `desktop/ui-settings.json`, so it keeps its snake_case name on disk.
    #[serde(
        rename = "auto_archive_inactive",
        alias = "autoArchiveInactive",
        default = "yes"
    )]
    pub auto_archive_inactive: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            status_items: StatusItem::ALL.to_vec(),
            status_open: true,
            sidebar_width: None,
            appearance: Appearance::default(),
            window_transparent: true,
            window_blur: true,
            auto_archive_inactive: true,
        }
    }
}

/// The window look, cached on this machine so the very first frame (before
/// the gateway answers `desktop.ui_settings.get`) already matches the
/// profile's saved choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowLook {
    pub appearance: Appearance,
    pub transparent: bool,
    pub blur: bool,
}

impl Default for WindowLook {
    fn default() -> Self {
        UiSettings::default().look()
    }
}

impl WindowLook {
    const FILE: &'static str = "window-look.json";

    pub fn load(dir: Option<&std::path::Path>) -> Self {
        dir.and_then(|dir| std::fs::read(dir.join(Self::FILE)).ok())
            .filter(|bytes| bytes.len() <= 4096)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn store(self, dir: Option<&std::path::Path>) {
        let Some(dir) = dir else { return };
        let Ok(body) = serde_json::to_vec(&self) else {
            return;
        };
        if std::fs::create_dir_all(dir).is_ok() {
            let temporary = dir.join(format!(".{}.tmp", Self::FILE));
            if std::fs::write(&temporary, body).is_ok() {
                let _ = std::fs::rename(temporary, dir.join(Self::FILE));
            }
        }
    }
}

impl UiSettings {
    pub fn from_value(value: serde_json::Value) -> Self {
        serde_json::from_value(value).unwrap_or_default()
    }

    pub fn look(&self) -> WindowLook {
        WindowLook {
            appearance: self.appearance,
            transparent: self.window_transparent,
            blur: self.window_blur,
        }
    }

    pub fn set_look(&mut self, look: WindowLook) {
        self.appearance = look.appearance;
        self.window_transparent = look.transparent;
        self.window_blur = look.blur;
    }

    pub fn shows(&self, item: StatusItem) -> bool {
        self.status_items.contains(&item)
    }

    pub fn toggle(&mut self, item: StatusItem) {
        if let Some(i) = self.status_items.iter().position(|x| *x == item) {
            self.status_items.remove(i);
        } else {
            self.status_items.push(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_and_garbage_fall_back() {
        assert_eq!(
            UiSettings::from_value(serde_json::json!({"x": 1})),
            UiSettings::default()
        );
        assert_eq!(
            UiSettings::from_value(serde_json::json!(7)),
            UiSettings::default()
        );
    }

    #[test]
    fn toggle_round_trips() {
        let mut s = UiSettings::default();
        s.toggle(StatusItem::Quota);
        assert!(!s.shows(StatusItem::Quota));
        s.toggle(StatusItem::Quota);
        assert!(s.shows(StatusItem::Quota));
    }

    #[test]
    fn serializes_camel_case() {
        let v = serde_json::to_value(UiSettings::default()).unwrap();
        assert_eq!(v["statusItems"][0], "workspace");
        assert_eq!(v["appearance"], "walglass");
        assert_eq!(v["windowTransparent"], true);
        assert_eq!(v["windowBlur"], true);
        assert_eq!(v["auto_archive_inactive"], true);
    }

    #[test]
    fn old_documents_default_to_archie_glass() {
        let s = UiSettings::from_value(serde_json::json!({"statusOpen": false}));
        assert!(!s.status_open);
        assert_eq!(s.appearance, Appearance::Walglass);
        assert!(s.window_transparent && s.window_blur && s.auto_archive_inactive);
    }

    #[test]
    fn appearance_choices_round_trip_and_unknown_values_fall_back() {
        let s = UiSettings::from_value(serde_json::json!({
            "appearance": "light", "windowTransparent": false, "windowBlur": false,
            "autoArchiveInactive": false,
        }));
        assert_eq!(s.appearance, Appearance::Light);
        assert!(!s.window_transparent && !s.window_blur && !s.auto_archive_inactive);
        let back = UiSettings::from_value(serde_json::to_value(&s).unwrap());
        assert_eq!(back, s);
        let future = UiSettings::from_value(serde_json::json!({"appearance": "neon"}));
        assert_eq!(future.appearance, Appearance::Walglass);
    }

    #[test]
    fn window_look_cache_round_trips_and_tolerates_garbage() {
        let dir = std::env::temp_dir().join(format!("ui-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(WindowLook::load(Some(&dir)), WindowLook::default());
        let look = WindowLook {
            appearance: Appearance::Dark,
            transparent: false,
            blur: true,
        };
        look.store(Some(&dir));
        assert_eq!(WindowLook::load(Some(&dir)), look);
        std::fs::write(dir.join(WindowLook::FILE), b"{not json").unwrap();
        assert_eq!(WindowLook::load(Some(&dir)), WindowLook::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
