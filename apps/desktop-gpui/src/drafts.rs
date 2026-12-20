//! Private, profile-scoped native text drafts. The runtime owns session history.
use crate::tiling::Layout;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_FILE: u64 = 4 * 1024 * 1024;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TileDraft {
    pub key: u64,
    pub create_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub create_pending: bool,
    pub stored: Option<String>,
    pub title: String,
    pub text: String,
    pub expanded: bool,
    #[serde(default)]
    pub reasoning: Option<crate::wire::Effort>,
    #[serde(default)]
    pub model: Option<crate::model_catalog::ModelChoice>,
    /// The user picked the subscription by hand; Auto (false) re-ranks seats at send.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subscription_pinned: bool,
    pub unsettled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optimistic: Option<crate::optimistic_send::OptimisticSend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outbox: Vec<OutboxPrompt>,
    /// Parked by a project board's panel: kept for that chat, never listed in the sidebar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub board: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutboxPrompt {
    pub id: String,
    pub text: String,
    pub typed: bool,
    #[serde(default)]
    pub attachments: Vec<crate::wire::Attachment>,
    // A recovered entry retries its original input ID, even if the prior
    // process exited after admission was committed.
    #[serde(skip)]
    pub delivery: OutboxDelivery,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutboxDelivery {
    #[default]
    Queued,
    Sending,
    Sent,
    Failed {
        retry_on_attach: bool,
    },
}

impl OutboxDelivery {
    pub fn transition(self, next: Self) -> Option<Self> {
        use OutboxDelivery::*;
        matches!(
            (self, next),
            (Queued | Failed { .. }, Sending) | (Sending, Sent | Failed { .. })
        )
        .then_some(next)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub name: String,
    pub sessions: Vec<String>,
    pub layout: Layout,
    pub flipped: bool,
    pub master_ratio: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageOffer {
    #[default]
    Card,
    Tray,
    Cleared,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TilingPreferences {
    pub layouts: Vec<Layout>,
    pub follow_orientation: bool,
}

impl Default for TilingPreferences {
    fn default() -> Self {
        Self {
            layouts: Layout::ALL.to_vec(),
            follow_orientation: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HomeThread {
    pub key: u64,
    pub session: Option<String>,
}

impl HomeThread {
    pub fn matches(&self, key: u64, session: Option<&str>) -> bool {
        match self.session.as_deref() {
            Some(id) => session == Some(id),
            None => self.key == key && session.is_none(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Home {
    pub enabled: bool,
    pub key: Option<u64>,
    // Cache/migration candidate only: session.resume(home=true) owns Home identity.
    pub session: Option<String>,
    // Retained for reading old workspace files; Home no longer creates chapters or threads.
    pub previous: Option<String>,
    pub threads: Vec<HomeThread>,
    pub seen: Vec<String>,
    /// Oracle's overview pane (`home-overview-v1`): its share once the divider was dragged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_permille: Option<u16>,
    /// The person hid Oracle's overview pane.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pane_hidden: bool,
}

impl Home {
    /// Home is the tab holding its key. `session` is only a cache of the
    /// server's answer, so a tab still resolving Home is already Home.
    pub fn owns(&self, key: u64) -> bool {
        self.enabled && self.key == Some(key)
    }
}

impl Default for Home {
    fn default() -> Self {
        Self {
            enabled: true,
            key: None,
            session: None,
            previous: None,
            threads: Vec::new(),
            seen: Vec::new(),
            pane_permille: None,
            pane_hidden: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub active: u64,
    #[serde(default)]
    pub home: Home,
    pub tiles: Vec<TileDraft>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_choices: std::collections::BTreeMap<String, crate::model_catalog::ModelChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_catalog: Option<crate::model_catalog::ModelCatalog>,
    /// Starred models for this profile, by `model_routing::favorite_key`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorite_models: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub pinned_subscriptions: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub parked: Vec<TileDraft>,
    pub layout: Layout,
    pub flipped: bool,
    pub sidebar_width: f32,
    /// The left sidebar is open. Files written before it existed open it.
    #[serde(default = "open")]
    pub sidebar_open: bool,
    #[serde(default = "ratio")]
    pub master_ratio: f32,
    #[serde(default)]
    pub tiling_preferences: TilingPreferences,
    #[serde(default)]
    pub workspaces: Vec<SavedWorkspace>,
    #[serde(default)]
    pub welcome_seen: bool,
    #[serde(default)]
    pub usage_offer: UsageOffer,
    /// Project boards: the sidebar menu, the last project, unsent To Do text.
    #[serde(
        default,
        skip_serializing_if = "crate::project_board::Memory::is_empty"
    )]
    pub board: crate::project_board::Memory,
}

fn ratio() -> f32 {
    0.55
}

fn open() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u8,
    profile: String,
    state: State,
}

pub struct Store {
    path: PathBuf,
    profile: String,
    last: Option<State>,
}

impl Store {
    pub fn new(directory: &Path, profile: &str) -> Self {
        // Deterministic file name. The full authority identity is independently checked before restore.
        let key = profile.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
        Self {
            path: directory.join(format!("workspace-{key:016x}.json")),
            profile: profile.to_owned(),
            last: None,
        }
    }

    pub fn load(&mut self) -> io::Result<Option<State>> {
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut data = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_FILE {
            return Err(io::Error::other("native workspace exceeds the size limit"));
        }
        let document: Document = serde_json::from_slice(&data).map_err(io::Error::other)?;
        if document.version != 1 || document.profile != self.profile {
            return Err(io::Error::other("native workspace scope mismatch"));
        }
        self.last = Some(document.state.clone());
        Ok(Some(document.state))
    }

    pub fn save(&mut self, state: State) -> io::Result<()> {
        if self.last.as_ref() == Some(&state) {
            return Ok(());
        }
        let document = Document {
            version: 1,
            profile: self.profile.clone(),
            state,
        };
        let bytes = serde_json::to_vec(&document).map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(io::Error::other("native workspace exceeds the size limit"));
        }
        let directory = self.path.parent().expect("workspace directory");
        fs::create_dir_all(directory)?;
        let serial = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let temp = directory.join(format!(".draft-{}-{serial}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result?;
        self.last = Some(document.state);
        Ok(())
    }
}

pub fn app_directory() -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
    }
    .filter(|path| path.is_absolute())
    .map(|path| path.join("hermes-desktop-gpui"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_tab_is_identified_by_key_before_the_server_resolves_it() {
        let home = Home {
            key: Some(7),
            session: Some("cached-home".into()),
            ..Home::default()
        };
        // A freshly opened Home tab has no stored id until session.resume(home) answers.
        assert!(home.owns(7));
        assert!(!home.owns(8));
        assert!(
            !Home {
                enabled: false,
                ..home.clone()
            }
            .owns(7)
        );
        assert!(!Home::default().owns(7));
    }

    #[test]
    fn sidebar_open_round_trips_and_old_files_open_it() {
        let old = serde_json::json!({
            "active": 1, "tiles": [], "layout": "grid", "flipped": false, "sidebar_width": 300.0,
        });
        let restored: State = serde_json::from_value(old).unwrap();
        assert!(restored.home.enabled);
        assert_eq!(restored.home.session, None);
        assert!(
            restored.sidebar_open,
            "a file from before the toggle persisted opens it"
        );
        let closed = State {
            sidebar_open: false,
            ..restored
        };
        let again: State = serde_json::from_str(&serde_json::to_string(&closed).unwrap()).unwrap();
        assert!(!again.sidebar_open);
    }

    #[test]
    fn offline_outbox_reloads_the_in_flight_prompt_with_its_original_input_id() {
        let prompt = OutboxPrompt {
            id: "reliable-input".into(),
            text: "queued while disconnected".into(),
            typed: true,
            attachments: Vec::new(),
            delivery: OutboxDelivery::Queued
                .transition(OutboxDelivery::Sending)
                .unwrap(),
        };
        let saved = serde_json::to_string(&TileDraft {
            outbox: vec![prompt.clone()],
            ..TileDraft::default()
        })
        .unwrap();
        let restored: TileDraft = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.outbox[0].id, prompt.id);
        assert_eq!(restored.outbox[0].delivery, OutboxDelivery::Queued);
        assert_eq!(
            prompt.delivery.transition(OutboxDelivery::Sent),
            Some(OutboxDelivery::Sent)
        );
        assert_eq!(
            OutboxDelivery::Sent.transition(OutboxDelivery::Sending),
            None
        );
    }

    #[test]
    fn saved_draft_is_reopened_only_in_its_scope() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "hermes-gpui-drafts-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
        let mut store = Store::new(&dir, "profile-test-a");
        let state = State {
            active: 2,
            home: Home {
                enabled: false,
                session: Some("home-only-a".into()),
                threads: vec![HomeThread { key: 3, session: None }],
                ..Home::default()
            },
            model_catalog: Some(serde_json::from_value(serde_json::json!({
                "providers": [{"slug": "fixture", "name": "Fixture", "models": ["cached-model"]}]
            })).unwrap()),
            pinned_subscriptions:std::collections::BTreeSet::from(["chat".into()]),
            favorite_models: vec!["claude-opus-5-5".into(), "fork-openai:gpt-6.2-sol".into()],
            parked: vec![TileDraft {
                key: 3,
                board: true,
                text: "closed draft".into(),
                reasoning: Some(crate::wire::Effort::High),
                model: Some(crate::model_catalog::ModelChoice {
                    model: "claude-opus-5-5".into(),
                    provider: "claude-1".into(),
                }),
                subscription_pinned: true,
                ..TileDraft::default()
            }],
            model_choices: std::collections::BTreeMap::from([(
                "closed-session".into(),
                crate::model_catalog::ModelChoice {
                    model: "second-model".into(),
                    provider: "mock".into(),
                },
            )]),
            tiles: vec![TileDraft {
                key: 2,
                stored: Some("session-test".into()),
                text: "draft α\nsecond line".into(),
                ..TileDraft::default()
            }],
            layout: Layout::Master,
            flipped: true,
            sidebar_width: 340.,
            sidebar_open: false,
            master_ratio: 0.55,
            tiling_preferences: TilingPreferences::default(),
            workspaces: vec![],
            welcome_seen: true,
            usage_offer: UsageOffer::Tray,
            board: crate::project_board::Memory {
                menu_open: true,
                project: Some("project-a".into()),
                drafts: vec![crate::project_board::SavedDraft {
                    project_id: "project-a".into(),
                    id: "todo-a".into(),
                    body: "unsent task".into(),
                    revision: Some(2),
                }],
                ..Default::default()
            },
        };
        store.save(state.clone()).unwrap();
        assert_eq!(
            Store::new(&dir, "profile-test-a").load().unwrap(),
            Some(state)
        );
        // Favorites and the subscription pin belong to profile A only.
        assert_eq!(Store::new(&dir, "profile-test-b").load().unwrap(), None);
        assert_eq!(
            Store::new(&dir, "https://other.invalid\nprofile-test-a")
                .load()
                .unwrap(),
            None
        );
        let mut wrong_identity = Store::new(&dir, "profile-test-b");
        wrong_identity.path = store.path.clone();
        assert!(wrong_identity.load().is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
