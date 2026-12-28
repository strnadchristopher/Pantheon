use crate::native_update::Channel;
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

/// How the sidebar groups chats. `Status` is Oracle's Needs You / In Progress / Done; it is saved
/// as `date`, the grouping it replaced, so older clients read the same document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionGrouping {
    Project,
    /// Unknown future values fall back to the default.
    #[default]
    #[serde(rename = "date", other)]
    Status,
}

impl SessionGrouping {
    pub const ALL: [SessionGrouping; 2] = [Self::Status, Self::Project];

    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Project => "Project",
        }
    }
}

/// What fills the window behind the UI. `Window` keeps the window look
/// (glass over the wallpaper, or plain, per Transparent and Blur); the others
/// are Pantheon's paintings, cover-fitted, softened and veiled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Backdrop {
    Hero,
    Conclave,
    Liveness,
    Janitor,
    TalkLikeMe,
    Measured,
    /// Unknown future values fall back to the window look.
    #[default]
    #[serde(other)]
    Window,
}

impl Backdrop {
    pub const ARTWORKS: [Backdrop; 6] = [
        Self::Hero,
        Self::Conclave,
        Self::Liveness,
        Self::Janitor,
        Self::TalkLikeMe,
        Self::Measured,
    ];

    /// The painting's file stem in `assets/pantheon/`, if this is one.
    pub fn artwork(self) -> Option<&'static str> {
        Some(match self {
            Self::Window => return None,
            Self::Hero => "hero",
            Self::Conclave => "conclave",
            Self::Liveness => "liveness",
            Self::Janitor => "janitor",
            Self::TalkLikeMe => "talk-like-me",
            Self::Measured => "measured",
        })
    }

    /// The painting's name in Settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Window => "Window",
            Self::Hero => "Cathedral",
            Self::Conclave => "Conclave",
            Self::Liveness => "Vigil",
            Self::Janitor => "Ashes",
            Self::TalkLikeMe => "Scribe",
            Self::Measured => "Scales",
        }
    }
}

/// One text size for the whole app: labels, the conversation and the
/// composer scale together; layout stays put.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextSize {
    Small,
    Large,
    Larger,
    /// Unknown future values fall back to the default size.
    #[default]
    #[serde(other)]
    Default,
}

impl TextSize {
    pub const ALL: [TextSize; 4] = [Self::Small, Self::Default, Self::Large, Self::Larger];

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Default => "Default",
            Self::Large => "Large",
            Self::Larger => "Larger",
        }
    }

    pub fn scale(self) -> f32 {
        match self {
            Self::Small => 0.9,
            Self::Default => 1.0,
            Self::Large => 1.1,
            Self::Larger => 1.2,
        }
    }
}

/// The scale every painted text size is multiplied by, as `f32` bits (1.0).
static TEXT_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

/// The current app-wide text scale.
pub fn text_scale() -> f32 {
    f32::from_bits(TEXT_SCALE.load(std::sync::atomic::Ordering::Relaxed))
}

/// Sets the app-wide text scale; true when it changed (so layouts must be redone).
pub fn set_text_scale(scale: f32) -> bool {
    TEXT_SCALE.swap(scale.to_bits(), std::sync::atomic::Ordering::Relaxed) != scale.to_bits()
}

/// Whether agents' names wear their avatars.
static AGENT_AVATARS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn agent_avatars() -> bool {
    AGENT_AVATARS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Shows or hides every avatar; true when it changed (so layouts must be redone).
pub fn set_agent_avatars(on: bool) -> bool {
    AGENT_AVATARS.swap(on, std::sync::atomic::Ordering::Relaxed) != on
}

/// How strongly the veil darkens (or, in Light, pales) an artwork, in
/// percent. Higher reads more calmly; lower shows more of the painting.
pub const VEIL_DEFAULT: u8 = 62;
pub const VEIL_MIN: u8 = 35;
pub const VEIL_MAX: u8 = 90;

/// Five steps relative to the wallpaper palette's original glass opacity.
pub const GLASS_DEFAULT: u8 = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettings {
    pub status_items: Vec<StatusItem>,
    pub status_open: bool,
    pub sidebar_width: Option<f32>,
    pub appearance: Appearance,
    pub window_transparent: bool,
    pub window_blur: bool,
    pub backdrop: Backdrop,
    pub backdrop_veil: u8,
    pub walglass_transparency: u8,
    /// The backend's auto-archiver reads this key from the profile's
    /// `desktop/ui-settings.json`, so it keeps its snake_case name on disk.
    #[serde(rename = "auto_archive_inactive", alias = "autoArchiveInactive")]
    pub auto_archive_inactive: bool,
    /// Prompt enhancement (the model picker's toggle): sent as
    /// `prompt.submit { enhance }` when the backend offers it.
    pub enhance_prompts: bool,
    /// Sessions show the model's thinking in full (each row can still be
    /// folded or opened on its own).
    pub expand_thinking: bool,
    /// Sidebar grouping: by date (the original) or by project.
    pub session_grouping: SessionGrouping,
    /// The sidebar sections folded to their heading (`sidebar_groups::section`).
    pub collapsed_sections: Vec<String>,
    /// The app-wide text size.
    pub text_size: TextSize,
    /// The release channel this app updates from. Unset follows the installed build's own
    /// channel (`native_update::installed_channel`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_channel: Option<Channel>,
    /// The release channel the backend's runtime follows. The backend reads this key from the
    /// profile's `desktop/ui-settings.json` (hermes_cli/fork_runtime_release.py). Unset means
    /// stable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_update_channel: Option<Channel>,
    /// The status bar's optional context-use chip. Its own key, not a `statusItems` entry:
    /// builds that predate it ignore an unknown key but would reject an unknown item.
    pub context_meter: bool,
    /// The composer's predicted next prompt after a reply (one small helper call per reply).
    pub suggest_next: bool,
    /// The radial context meter beside Live voice in the composer.
    pub composer_context_meter: bool,
    /// The creature beside each agent's name. Off, names keep their colour and their link.
    pub agent_avatars: bool,
    /// Avatars picked for or given to agents, by `avatar_choice::key`, as `avatar_choice::Choice`
    /// text. An agent that is not here has the one its name makes.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub avatar_choices: std::collections::BTreeMap<String, String>,
    /// Agents whose thread began after this time (Unix seconds) are given a PetDex pet. Unset: off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pets_since: Option<f64>,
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
            backdrop: Backdrop::Window,
            backdrop_veil: VEIL_DEFAULT,
            walglass_transparency: GLASS_DEFAULT,
            auto_archive_inactive: true,
            enhance_prompts: true,
            expand_thinking: false,
            session_grouping: SessionGrouping::Status,
            collapsed_sections: Vec::new(),
            text_size: TextSize::Default,
            update_channel: None,
            backend_update_channel: None,
            context_meter: false,
            suggest_next: true,
            composer_context_meter: true,
            agent_avatars: true,
            avatar_choices: Default::default(),
            pets_since: None,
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
    pub backdrop: Backdrop,
    pub backdrop_veil: u8,
    pub walglass_transparency: u8,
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
            backdrop: self.backdrop,
            backdrop_veil: self.backdrop_veil,
            walglass_transparency: self.walglass_transparency.clamp(1, 5),
        }
    }

    pub fn set_look(&mut self, look: WindowLook) {
        self.appearance = look.appearance;
        self.window_transparent = look.transparent;
        self.window_blur = look.blur;
        self.backdrop = look.backdrop;
        self.walglass_transparency = look.walglass_transparency.clamp(1, 5);
        self.backdrop_veil = look.backdrop_veil.clamp(VEIL_MIN, VEIL_MAX);
    }

    pub fn section_collapsed(&self, section: &str) -> bool {
        self.collapsed_sections.iter().any(|known| known == section)
    }

    pub fn toggle_section(&mut self, section: &str) {
        if self.section_collapsed(section) {
            self.collapsed_sections.retain(|known| known != section);
        } else {
            self.collapsed_sections.push(section.to_owned());
        }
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
    fn context_use_is_opt_in_and_keeps_status_items_readable_by_older_builds() {
        assert!(!UiSettings::default().context_meter);
        let before = serde_json::json!({"statusItems": ["quota"], "appearance": "dark"});
        assert!(!UiSettings::from_value(before).context_meter);
        let mut settings = UiSettings::default();
        settings.context_meter = true;
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["contextMeter"], true);
        // `statusItems` holds only values every build knows.
        assert!(
            saved["statusItems"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v != "context")
        );
        assert!(UiSettings::from_value(saved).context_meter);
    }

    #[test]
    fn folded_sections_round_trip_and_start_open() {
        let mut settings = UiSettings::from_value(serde_json::json!({"statusOpen": false}));
        assert!(!settings.section_collapsed("status:done"));
        settings.toggle_section("status:done");
        let mut settings = UiSettings::from_value(serde_json::to_value(&settings).unwrap());
        assert!(settings.section_collapsed("status:done"));
        settings.toggle_section("status:done");
        assert!(settings.collapsed_sections.is_empty());
    }

    #[test]
    fn next_prompt_and_composer_meter_default_on_and_opt_out_round_trips() {
        let old = UiSettings::from_value(serde_json::json!({"statusOpen": false}));
        assert!(old.suggest_next && old.composer_context_meter);
        let mut settings = UiSettings::default();
        settings.suggest_next = false;
        settings.composer_context_meter = false;
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["suggestNext"], false);
        let back = UiSettings::from_value(saved);
        assert!(!back.suggest_next && !back.composer_context_meter);
    }

    #[test]
    fn agent_avatars_default_on_and_opt_out_round_trips() {
        assert!(UiSettings::from_value(serde_json::json!({"statusOpen": false})).agent_avatars);
        let mut settings = UiSettings::default();
        settings.agent_avatars = false;
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["agentAvatars"], false);
        assert!(!UiSettings::from_value(saved).agent_avatars);
    }

    #[test]
    fn avatar_choices_round_trip_and_nobody_gets_a_pet_unasked() {
        let mut settings = UiSettings::from_value(serde_json::json!({"statusOpen": false}));
        assert!(settings.avatar_choices.is_empty() && settings.pets_since.is_none());
        settings
            .avatar_choices
            .insert("@main".into(), "pet:7:homelander".into());
        // A kind a newer build saved is kept for it.
        settings
            .avatar_choices
            .insert("gwen".into(), "photo:x".into());
        settings.pets_since = Some(1_798_000_000.5);
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["avatarChoices"]["@main"], "pet:7:homelander");
        assert_eq!(UiSettings::from_value(saved), settings);
    }

    #[test]
    fn prompt_enhancement_is_on_by_default_and_round_trips() {
        assert!(UiSettings::default().enhance_prompts);
        // A document saved before the toggle existed keeps it on.
        assert!(UiSettings::from_value(serde_json::json!({"statusOpen": false})).enhance_prompts);
        let mut settings = UiSettings::default();
        settings.enhance_prompts = false;
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["enhancePrompts"], false);
        assert!(!UiSettings::from_value(value).enhance_prompts);
    }

    #[test]
    fn expand_thinking_is_off_by_default_and_round_trips() {
        assert!(!UiSettings::default().expand_thinking);
        // A document saved before the toggle existed keeps thinking folded.
        assert!(!UiSettings::from_value(serde_json::json!({"statusOpen": false})).expand_thinking);
        let mut settings = UiSettings::default();
        settings.expand_thinking = true;
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["expandThinking"], true);
        assert!(UiSettings::from_value(value).expand_thinking);
    }

    #[test]
    fn text_size_defaults_and_round_trips() {
        assert_eq!(UiSettings::default().text_size, TextSize::Default);
        // A document saved before the setting existed, or by a newer build, keeps the default.
        let old = UiSettings::from_value(serde_json::json!({"statusOpen": false}));
        assert_eq!(old.text_size, TextSize::Default);
        let newer = UiSettings::from_value(serde_json::json!({"textSize": "huge"}));
        assert_eq!(newer.text_size, TextSize::Default);
        let mut settings = UiSettings::default();
        settings.text_size = TextSize::Larger;
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["textSize"], "larger");
        assert_eq!(UiSettings::from_value(value).text_size, TextSize::Larger);
        assert!(
            TextSize::ALL
                .windows(2)
                .all(|w| w[0].scale() < w[1].scale())
        );
        assert_eq!(TextSize::Default.scale(), 1.0);
    }

    #[test]
    fn session_grouping_defaults_to_status_and_round_trips() {
        assert_eq!(
            UiSettings::default().session_grouping,
            SessionGrouping::Status
        );
        // A document saved before the toggle existed takes the default grouping.
        let old = UiSettings::from_value(serde_json::json!({"statusOpen": false}));
        assert_eq!(old.session_grouping, SessionGrouping::Status);
        let mut settings = UiSettings::default();
        assert_eq!(
            serde_json::to_value(&settings).unwrap()["sessionGrouping"],
            "date"
        );
        settings.session_grouping = SessionGrouping::Project;
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["sessionGrouping"], "project");
        assert_eq!(UiSettings::from_value(value), settings);
        let future = UiSettings::from_value(serde_json::json!({"sessionGrouping": "folder"}));
        assert_eq!(future.session_grouping, SessionGrouping::Status);
    }

    #[test]
    fn release_channels_round_trip_and_stay_unset_until_chosen() {
        let fresh = serde_json::to_value(UiSettings::default()).unwrap();
        assert!(
            fresh.get("updateChannel").is_none() && fresh.get("backendUpdateChannel").is_none()
        );
        let s = UiSettings::from_value(serde_json::json!({
            "updateChannel": "beta", "backendUpdateChannel": "beta",
        }));
        assert_eq!(s.update_channel, Some(Channel::Beta));
        assert_eq!(s.backend_update_channel, Some(Channel::Beta));
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["updateChannel"], "beta");
        assert_eq!(v["backendUpdateChannel"], "beta");
        assert_eq!(UiSettings::from_value(v), s);
        // A channel this build has never heard of is stable, not a discarded document.
        let future = UiSettings::from_value(
            serde_json::json!({"updateChannel": "canary", "statusOpen": false}),
        );
        assert_eq!(future.update_channel, Some(Channel::Stable));
        assert!(!future.status_open);
    }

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
    fn backdrop_round_trips_and_old_or_future_documents_fall_back() {
        let old = UiSettings::from_value(serde_json::json!({"appearance": "dark"}));
        assert_eq!(old.backdrop, Backdrop::Window);
        assert_eq!(old.backdrop_veil, VEIL_DEFAULT);
        let mut s = UiSettings::default();
        s.set_look(WindowLook {
            backdrop: Backdrop::TalkLikeMe,
            backdrop_veil: 200,
            ..s.look()
        });
        assert_eq!(s.backdrop_veil, VEIL_MAX, "the veil is clamped");
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["backdrop"], "talk-like-me");
        assert_eq!(v["backdropVeil"], VEIL_MAX);
        assert_eq!(UiSettings::from_value(v), s);
        let future = UiSettings::from_value(serde_json::json!({"backdrop": "nebula"}));
        assert_eq!(future.backdrop, Backdrop::Window);
        // An old local look cache (no backdrop yet) still loads.
        let cached: WindowLook =
            serde_json::from_value(serde_json::json!({"appearance": "light"})).unwrap();
        assert_eq!(cached.backdrop, Backdrop::Window);
        assert_eq!(cached.backdrop_veil, VEIL_DEFAULT);
        for art in Backdrop::ARTWORKS {
            assert!(art.artwork().is_some() && !art.label().is_empty());
        }
        assert_eq!(Backdrop::Window.artwork(), None);
    }

    #[test]
    fn walglass_transparency_defaults_clamps_and_round_trips() {
        let mut settings = UiSettings::from_value(serde_json::json!({}));
        assert_eq!(settings.look().walglass_transparency, 3);
        for (input, expected) in [(0, 1), (4, 4), (255, 5)] {
            settings.set_look(WindowLook {
                walglass_transparency: input,
                ..settings.look()
            });
            let value = serde_json::to_value(&settings).unwrap();
            assert_eq!(value["walglassTransparency"], expected);
            assert_eq!(UiSettings::from_value(value), settings);
        }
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
            backdrop: Backdrop::Conclave,
            backdrop_veil: 70,
            walglass_transparency: 4,
        };
        look.store(Some(&dir));
        assert_eq!(WindowLook::load(Some(&dir)), look);
        std::fs::write(dir.join(WindowLook::FILE), b"{not json").unwrap();
        assert_eq!(WindowLook::load(Some(&dir)), WindowLook::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
