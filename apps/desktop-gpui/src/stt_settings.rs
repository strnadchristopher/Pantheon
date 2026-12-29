//! Settings → Voice: the speech-to-text providers the connected backend
//! reports for this profile (`GET /api/tools/toolsets/stt/config`, built-in
//! and plugin rows alike), each with its readiness. Nothing here lists
//! providers itself; a pick writes through `PUT .../stt/provider`, the same
//! path `pantheon tools` uses.
use crate::wire::Method;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct ReadSttProviders {}
impl Method for ReadSttProviders {
    const NAME: &'static str = STT_CONFIG_ROUTE;
    const HTTP_GET: bool = true;
    type Reply = SttConfig;
}

#[derive(Debug, Serialize)]
pub struct PickSttProvider {
    /// The row's `name`, as the backend listed it.
    pub provider: String,
}
impl Method for PickSttProvider {
    const NAME: &'static str = STT_PICK_ROUTE;
    const HTTP_PUT: bool = true;
    type Reply = PickReply;
}

pub const STT_CONFIG_ROUTE: &str = "/api/tools/toolsets/stt/config";
pub const STT_PICK_ROUTE: &str = "/api/tools/toolsets/stt/provider";

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SttConfig {
    #[serde(default)]
    pub providers: Vec<SttRow>,
    /// What an unset `stt.provider` runs (`None` once the user picked one).
    #[serde(default)]
    pub stt_auto_provider: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SttRow {
    pub name: String,
    #[serde(default)]
    pub badge: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub env_vars: Vec<EnvVar>,
    #[serde(default)]
    pub alt_env_vars: Vec<EnvVar>,
    /// `ready`, `needs_keys`, `needs_auth` or `needs_setup`.
    #[serde(default)]
    pub status: String,
    /// `signed_out` or `not_entitled` on a managed Nous row that needs auth.
    #[serde(default)]
    pub auth_detail: Option<String>,
    #[serde(default)]
    pub is_active: bool,
    /// The `stt.provider` value the row writes (`local`, `groq`, ...).
    #[serde(default)]
    pub stt_provider: Option<String>,
    /// Set on the managed Nous row.
    #[serde(default)]
    pub managed_nous_feature: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct EnvVar {
    pub key: String,
    #[serde(default)]
    pub is_set: bool,
}

#[derive(Debug, Deserialize)]
pub struct PickReply {
    #[serde(default)]
    pub ok: bool,
    /// The managed row was written, but this account cannot use it yet.
    #[serde(default)]
    pub needs_nous_auth: bool,
}

impl SttRow {
    pub fn ready(&self) -> bool {
        self.status == "ready"
    }

    /// Why the row cannot transcribe yet, in the user's words; `None` when ready.
    pub fn reason(&self) -> Option<String> {
        match self.status.as_str() {
            "ready" => None,
            "needs_keys" => {
                let missing: Vec<_> = self
                    .env_vars
                    .iter()
                    .filter(|var| !var.is_set)
                    .map(|var| var.key.as_str())
                    .collect();
                Some(if missing.is_empty() {
                    "Needs an API key".into()
                } else {
                    format!("Needs {}", missing.join(" and "))
                })
            }
            "needs_auth" if self.auth_detail.as_deref() == Some("not_entitled") => {
                Some("Your Nous plan does not include it".into())
            }
            "needs_auth" => Some(match self.alt_env_vars.first() {
                Some(alt) => format!("Sign in, or set {}", alt.key),
                None => "Sign in to Nous Portal".into(),
            }),
            "needs_setup" => Some("Not installed yet. Installs on first use".into()),
            _ => Some("Not available on this backend".into()),
        }
    }
}

impl SttConfig {
    pub fn active(&self) -> Option<&SttRow> {
        self.providers.iter().find(|row| row.is_active)
    }

    /// The row an unset `stt.provider` runs: `nous` is the managed row, any
    /// other value the plain row writing it.
    pub fn auto_row(&self) -> Option<&SttRow> {
        let auto = self.stt_auto_provider.as_deref()?;
        self.providers.iter().find(|row| {
            if auto == "nous" {
                row.managed_nous_feature.is_some()
            } else {
                row.managed_nous_feature.is_none() && row.stt_provider.as_deref() == Some(auto)
            }
        })
    }

    /// The note under the list while no provider is picked: what runs instead.
    pub fn default_note(&self) -> Option<String> {
        match self.stt_auto_provider.as_deref()? {
            "disabled" => Some("Speech-to-text is off for this profile.".into()),
            "none" => Some("No provider can transcribe yet. Choose one below.".into()),
            _ => {
                const FREE: &str = "Unset is free: Nous when you are signed in, otherwise Local Whisper on this machine.";
                Some(match self.auto_row().or_else(|| self.active()) {
                    Some(row) => format!("None chosen, so voice uses {}. {FREE}", row.name),
                    None => format!("None chosen. {FREE}"),
                })
            }
        }
    }
}

/// What Settings → Voice shows for the speech-to-text list.
#[derive(Debug, Default)]
pub struct SttSettings {
    pub config: Option<SttConfig>,
    pub loading: bool,
    /// The row a pick is being written for.
    pub picking: Option<String>,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config() -> SttConfig {
        serde_json::from_value(json!({
            "name": "stt", "has_category": true, "active_provider": "Local Whisper",
            "stt_auto_provider": "local",
            "providers": [
                {"name": "Local Whisper", "badge": "★ recommended · free", "tag": "faster-whisper on-device",
                 "env_vars": [], "status": "needs_setup", "is_active": true, "stt_provider": "local"},
                {"name": "Nous Subscription", "status": "needs_auth", "auth_detail": "not_entitled",
                 "managed_nous_feature": "stt", "env_vars": []},
                {"name": "Groq", "status": "needs_keys",
                 "env_vars": [{"key": "GROQ_API_KEY", "prompt": "Groq API key", "is_set": false}]},
                {"name": "xAI Grok", "status": "needs_auth", "alt_env_vars": [{"key": "XAI_API_KEY", "is_set": false}]},
                {"name": "Gemini Transcribe 1", "status": "ready",
                 "env_vars": [{"key": "GEMINI_API_KEY", "is_set": true}]},
                {"name": "Plugin STT", "status": "unknown_state"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn every_reported_row_says_whether_it_can_run_and_why_not() {
        let config = config();
        let reasons: Vec<_> = config.providers.iter().map(SttRow::reason).collect();
        assert_eq!(
            reasons,
            [
                Some("Not installed yet. Installs on first use".into()),
                Some("Your Nous plan does not include it".into()),
                Some("Needs GROQ_API_KEY".into()),
                Some("Sign in, or set XAI_API_KEY".into()),
                None,
                Some("Not available on this backend".into()),
            ]
        );
        assert!(config.providers[4].ready());
        assert_eq!(
            config.active().map(|row| row.name.as_str()),
            Some("Local Whisper")
        );
    }

    #[test]
    fn the_default_note_names_what_an_unset_choice_runs() {
        let mut config = config();
        assert!(
            config
                .default_note()
                .unwrap()
                .starts_with("None chosen, so voice uses Local Whisper. Unset is free")
        );
        // Nothing is active while unset; the auto answer still names the row.
        config.providers[0].is_active = false;
        assert!(
            config
                .default_note()
                .unwrap()
                .starts_with("None chosen, so voice uses Local Whisper.")
        );
        config.stt_auto_provider = Some("nous".into());
        assert!(
            config
                .default_note()
                .unwrap()
                .starts_with("None chosen, so voice uses Nous Subscription.")
        );
        config.stt_auto_provider = Some("disabled".into());
        assert_eq!(
            config.default_note().as_deref(),
            Some("Speech-to-text is off for this profile.")
        );
        config.stt_auto_provider = None;
        assert_eq!(config.default_note(), None);
    }
}
