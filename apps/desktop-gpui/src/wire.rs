//! View-specific projections of apps/shared/src/gateway-contract.generated.ts.
//! The connection ticket owns profile scope. Session calls never send a foreign selector.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub trait Method: Serialize {
    const NATIVE_PLUGIN: bool = false;
    const NAME: &'static str;
    const HTTP_GET: bool = false;
    const HTTP_POST: bool = false;
    /// A scoped write the transports allow by route (`/api/tools/toolsets/stt/provider`).
    const HTTP_PUT: bool = false;
    /// Settings → Credentials removes an API key (`/api/env`), allowed the same way.
    const HTTP_DELETE: bool = false;
    type Reply: DeserializeOwned;
}

macro_rules! method {
    ($name:ident, $method:literal, $reply:ty, {$($fields:tt)*}) => {
        #[derive(Debug, Serialize)]
        pub struct $name { $($fields)* }
        impl Method for $name {
            const NAME: &'static str = $method;
            type Reply = $reply;
        }
    };
}

#[derive(Debug, Deserialize)]
pub struct TurnFailure {
    pub kind: String,
    pub sentence: String,
    #[serde(default)]
    pub alternatives: Vec<RetryRoute>,
    /// `compaction_held`: how large the held send is (`error_surface.tokens`).
    #[serde(default)]
    pub tokens: Option<u64>,
    /// The gateway holds this chat (`usage_hold`): its card replaces the retry offer.
    #[serde(default)]
    pub usage_hold_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RetryRoute {
    pub route: String,
    pub label: String,
    pub model: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RetryReceipt {
    pub admission_id: String,
}

#[derive(Debug, Deserialize)]
pub struct UsageHoldRead {
    pub hold: Value,
}

#[derive(Debug, Deserialize)]
pub struct UsageHoldChoice {
    pub outcome: String,
    pub hold: Value,
}

#[derive(Debug, Deserialize)]
pub struct LoginRead {
    #[serde(default)]
    pub provider: Option<String>,
}

method!(ReadLogin, "session.info", LoginRead, {
    pub session_id: String,
});

method!(ReadUsageHold, "usage_hold.get", UsageHoldRead, {
    pub session_id: String,
});

method!(ChooseUsageHold, "usage_hold.choose", UsageHoldChoice, {
    pub session_id: String,
    pub hold_id: String,
    pub option_id: String,
    pub expected_state: String,
    pub request_id: String,
});

method!(RetryPrompt, "prompt.retry_with", RetryReceipt, {
    pub session_id: String,
    pub route: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub request_id: String,
    /// A held cold send (`compaction_held`): `send` as it is, or `compact` again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cold_compaction: Option<&'static str>
});

method!(Capabilities, "client.capabilities", Value, { pub desktop_local: bool });
// The computer this connection may act on; sent only to a gateway that answered `device_bridge`.
method!(DeclareDevice, "client.capabilities", Value, { pub device: Value });
method!(Describe, "runtime.describe", Runtime, {});
method!(SetupStatus, "setup.status", Readiness, {});
method!(ReadApprovalMode, "config.get", ApprovalSetting, { pub key: ApprovalKey });
method!(SetApprovalMode, "config.set", ApprovalSetting, {
    pub key: ApprovalKey,
    pub value: ApprovalMode,
});
method!(
    ReadApprovalSettings,
    "approvals.settings",
    ApprovalSettings,
    {}
);
method!(UpdateApprovalSettings, "approvals.settings.update", ApprovalSettings, {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_s: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoke: Option<String>,
});
method!(ReadReasoning, "config.get", ReasoningSetting, { pub key: ReasoningKey });
method!(ReadPromptCap, "config.get", PromptCap, { pub key: &'static str });
method!(SetPromptCap, "config.set", PromptCap, { pub key: &'static str, pub value: u64 });

#[derive(Debug, Deserialize)]
pub struct PromptCap {
    pub value: u64,
}
method!(ReadLiveAccess, "config.get", LiveAccess, { pub key: &'static str });
method!(SetLiveAuth, "config.set", LiveAuth, { pub key: &'static str, pub value: &'static str });

method!(ReadLiveDefault, "voice.live_default", LiveDefault, {});
method!(SetLiveDefault, "config.set", LiveAuth, { pub key: &'static str, pub value: String });

#[derive(Debug, Deserialize)]
pub struct LiveDefault {
    pub engine: String,
    pub label: String,
    pub source: String,
    pub fallbacks: Vec<String>,
}

/// `config.get voice.live_access`: each subscription-capable live engine's sign-in choice.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LiveAccess {
    #[serde(default)]
    pub engines: std::collections::BTreeMap<String, EngineAccess>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct EngineAccess {
    #[serde(default)]
    pub auth: String,
    #[serde(default)]
    pub credentials: AccessCredentials,
    /// `subscription` | `api_key`: what the next native call bills; `None` when none can start.
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct AccessCredentials {
    #[serde(default)]
    pub subscription: bool,
    #[serde(default)]
    pub api_key: bool,
}

#[derive(Debug, Deserialize)]
pub struct LiveAuth {
    pub value: String,
}
method!(SetReasoning, "session.mutate", ReasoningReceipt, {
    pub session_id: String,
    pub request_id: String,
    pub operation: ReasoningKey,
    pub expected_revision: u64,
    pub expected_generation: u64,
    pub payload: ReasoningChange,
});
method!(SetModel, "session.mutate", ModelReply, {
    pub session_id: String,
    pub request_id: String,
    pub operation: &'static str,
    pub expected_revision: u64,
    pub expected_generation: u64,
    pub payload: ModelChange,
});
#[derive(Debug, Serialize)]
pub struct ModelChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Effort>,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The token a `confirmation_required` reply handed out: only that exact token applies the
    /// guarded target (gateway/session_mutation_model.py::_selection_guard_refusal).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}
/// What a `model` mutation answers. Mid-chat the selection guards (large-context switch, cost,
/// data policy) may refuse a target with `status: confirmation_required`; that reply wrote
/// nothing and carries no revision, so it is its own shape, not a failed receipt.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum ModelReply {
    /// Committed, or deferred to the next turn (`status: deferred` carries the same fields).
    Applied(ModelReceipt),
    Confirm(ModelConfirmation),
    Unchanged(ModelNoop),
}
#[derive(Debug, Deserialize)]
pub struct ModelReceipt {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    pub session_id: String,
    pub revision: u64,
    pub execution_generation: u64,
    pub model: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmationRequired {
    ConfirmationRequired,
}
#[derive(Debug, Deserialize)]
pub struct ModelConfirmation {
    pub status: ConfirmationRequired,
    pub confirm: String,
    #[serde(default)]
    pub confirm_message: String,
    #[serde(default)]
    pub target_model: Option<String>,
    #[serde(default)]
    pub warnings: Vec<ModelWarning>,
}

#[derive(Debug, Deserialize)]
pub struct ModelWarning {
    pub kind: String,
}

impl ModelConfirmation {
    pub fn offers_compaction(&self) -> bool {
        self.warnings
            .iter()
            .any(|warning| matches!(warning.kind.as_str(), "context" | "context_cache"))
    }
}

method!(CompressSession, "session.mutate", CompressionReply, {
    pub session_id: String,
    pub request_id: String,
    pub operation: &'static str,
    pub expected_revision: u64,
    pub expected_generation: u64,
    pub payload: CompressPayload,
});

#[derive(Debug, Serialize)]
pub struct CompressPayload {}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum CompressionReply {
    Unchanged(CompressionNoop),
    Applied(CompressionReceipt),
}

#[derive(Debug, Deserialize)]
pub struct CompressionNoop {
    pub status: Noop,
    pub summary: CompressionSummary,
}

#[derive(Debug, Deserialize)]
pub struct CompressionSummary {
    pub headline: String,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CompressionReceipt {
    pub session_id: String,
    pub revision: u64,
    pub execution_generation: u64,
}

impl CompressionReceipt {
    pub fn matches_snapshot(&self, snapshot: &Snapshot) -> bool {
        snapshot.session_id == self.session_id
            && snapshot.revision == Some(self.revision)
            && snapshot.execution_generation == self.execution_generation
            && !snapshot.running
    }
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Noop {
    Noop,
}
/// A reset with no configured default to return to: nothing was written.
#[derive(Debug, Deserialize)]
pub struct ModelNoop {
    pub status: Noop,
    #[serde(default)]
    pub note: Option<String>,
}
/// The connected backend's own update state; the same routes Electron's updates store calls.
#[derive(Debug, Serialize)]
pub struct BackendUpdateCheck {
    pub force: bool,
}
impl Method for BackendUpdateCheck {
    const NAME: &'static str = "/api/hermes/update/check";
    const HTTP_GET: bool = true;
    type Reply = BackendUpdate;
}
#[derive(Debug, Serialize)]
pub struct BackendUpdateApply {}
impl Method for BackendUpdateApply {
    const NAME: &'static str = "/api/hermes/update";
    const HTTP_POST: bool = true;
    type Reply = BackendUpdateStarted;
}
#[derive(Debug, Serialize)]
pub struct BackendUpdateStatus {
    pub lines: u32,
}
impl Method for BackendUpdateStatus {
    const NAME: &'static str = "/api/actions/hermes-update/status";
    const HTTP_GET: bool = true;
    type Reply = BackendUpdateProgress;
}

#[derive(Debug, Deserialize)]
pub struct BackendUpdate {
    #[serde(default)]
    pub current_version: Option<String>,
    #[serde(default)]
    pub source_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub can_apply: bool,
    /// 0 current, -1 unknown count, null the check could not run.
    #[serde(default)]
    pub behind: Option<i64>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BackendUpdateStarted {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BackendUpdateProgress {
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub exit_code: Option<i64>,
    #[serde(default)]
    pub lines: Vec<String>,
}

method!(ReadCleanup, "cleanup.status", CleanupStatus, {});
method!(RunCleanup, "cleanup.run", CleanupStatus, {});
method!(ConfigureCleanup, "cleanup.configure", CleanupStatus, {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warn_mib: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub act_mib: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub critical_mib: Option<u32>,
});

#[derive(Debug, Clone, Deserialize)]
pub struct UiSettingsDoc {
    pub settings: Value,
    pub revision: u64,
}
method!(ReadUiSettings, "desktop.ui_settings.get", UiSettingsDoc, {});
method!(WriteUiSettings, "desktop.ui_settings.set", UiSettingsDoc, {
    pub settings: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<u64>,
});

#[derive(Debug, Deserialize)]
pub struct CleanupStatus {
    pub settings: CleanupSettings,
    pub last_run: Option<CleanupLastRun>,
    pub disk: Option<CleanupDiskState>,
}

#[derive(Debug, Deserialize)]
pub struct CleanupDiskState {
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub struct CleanupSettings {
    pub enabled: bool,
    pub warn_mib: u32,
    pub act_mib: u32,
    pub critical_mib: u32,
}

#[derive(Debug, Deserialize)]
pub struct CleanupLastRun {
    pub at: String,
    pub bytes_freed: u64,
    pub errors: u64,
}

pub const WRITING_STYLE_KEY: &str = "agent.talk_like_me";
pub const WRITING_STYLE_CAPABILITY: &str = "writing-style-v1";
pub const COMPACT_WIRE_CAPABILITY: &str = "compact-wire-v1";
/// `session.transcript`: a chat's stored rows by the page.
pub const TRANSCRIPT_PAGES_CAPABILITY: &str = "session-transcript-v1";
pub const LAZY_REASONING_CAPABILITY: &str = "session-transcript-lazy-reasoning-v1";
pub const COMPACT_WIRE_V2_CAPABILITY: &str = "compact-wire-v2";
method!(ReadWritingStyle, "config.get", WritingStyle, { pub key: &'static str });
method!(SetWritingStyle, "config.set", WritingStyle, { pub key: &'static str, pub value: bool });

#[derive(Debug, Deserialize)]
pub struct WritingStyle {
    pub value: bool,
    pub prompt: String,
}

impl WritingStyle {
    pub fn rules(&self) -> impl Iterator<Item = &str> {
        self.prompt
            .lines()
            .filter_map(|line| line.strip_prefix("- "))
    }
}

method!(ReadMetrics, "shared_metrics.status", MetricsConsent, {});
method!(SetMetrics, "shared_metrics.set", MetricsConsent, {
    pub enabled: bool,
    pub send: bool,
    pub first_run: bool,
});
method!(Onboarding, "onboarding.state", Guide, { pub sessionless: bool });
method!(FinishGuide, "onboarding.set_run", Guide, { pub sessionless: bool, pub run: bool });
/// `active_chats`: the one Active list every client of the profile shares.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ActiveChats {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub sessions: Vec<SessionRow>,
    /// Chats a person closed on any client and nobody opened since. Absent on older gateways.
    #[serde(default)]
    pub closed: Vec<String>,
}

method!(ReadActiveChats, "session.active_chats", ActiveChats, {});
method!(AddActiveChat, "session.active_chats.add", ActiveChats, { pub session_id: String });
method!(RemoveActiveChat, "session.active_chats.remove", ActiveChats, { pub session_id: String });

/// A `session.latest` push: the row line of `session_id` changed.
pub fn latest_line(event: &Event) -> Option<(String, String)> {
    let session = event.text("session_id").or(event.session_id.as_deref())?;
    let line = event.text("latest").map(str::trim).unwrap_or_default();
    (!session.is_empty()).then(|| (session.to_owned(), line.to_owned()))
}

method!(List, "session.list", SessionPage, {
    pub scope: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub picker: bool,
    /// Leave out scheduler runs, which otherwise fill the newest-first pages.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chats_only: bool,
    pub limit: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
});
method!(ReadActivity, "session.activity", SessionActivity, { pub session_id: String });
method!(ReadActiveList, "session.active_list", ActiveSessions, {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
});
method!(Create, "session.create", Snapshot, {
    pub source: &'static str,
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<ClientIdentity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Effort>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub model: Option<crate::model_catalog::ModelChoice>,
});
// Same resume protocol, with server-owned Home resolution before attachment.
method!(ResumeHome, "session.resume", Snapshot, {
    pub session_id: String,
    pub home: bool,
    pub display_projection: bool,
    pub display_only: bool,
    pub include_inventory: bool,
    /// The transcript is read apart, newest page first (`ReadTranscript`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub omit_messages: bool,
});
// One page of a chat's stored rows, newest page first; `cursor` continues to older ones.
method!(ReadTranscript, "session.transcript", TranscriptPage, {
    pub session_id: String,
    pub order: &'static str,
    pub limit: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<crate::conclave::View>,
    /// `omit`: rows say they have thinking and `ReadThinking` reads it (`LAZY_REASONING_CAPABILITY`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<&'static str>,
});
// The thinking of one row whose page left it out.
method!(ReadThinking, "session.reasoning", Reasoning, {
    pub session_id: String,
    pub row_id: u64,
});
method!(Resume, "session.resume", Snapshot, {
    pub session_id: String,
    pub display_projection: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub omit_messages: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub display_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_inventory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_message_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_display_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix_etag: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub compact_artifacts: bool,
});
method!(PollActivity, "session.poll_activity", PollActivityReply, {
    pub session_ids: Vec<String>,
    pub git_paths: Vec<String>,
    pub include_active_list: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
});
method!(EventsSince, "session.events.since", Replay, {
    pub session_id: String,
    pub last_sequence: u64,
    pub replay_epoch: String,
});
method!(Detach, "session.detach", Value, { pub session_id: String, pub subscription_id: String });
method!(Submit, "prompt.submit", SubmitReply, {
    pub session_id: String,
    pub input_id: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub typed_style: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued: Option<bool>,
    /// Images staged with `image.attach_bytes`; generated input, so never with `typed_style`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Round 5: let the backend's helper model sharpen the prompt. Absent = off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enhance: Option<bool>,
    /// A spoken delegation to the attached agent and its normal approval flow.
    #[serde(flatten)]
    pub voice: Option<VoiceTurn>,
});

pub const OUTBOX_REPLAY_CAPABILITY: &str = "outbox-replay-v1";

method!(OutboxSubmit, "prompt.submit", SubmitReply, {
    #[serde(flatten)]
    pub submit: Submit,
    /// For gateways advertising outbox replay, preserve the interruption fence.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub outbox_replay: bool,
});

/// The voice fields of a `prompt.submit` (all absent for typed turns).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct VoiceTurn {
    /// Requests the optional auxiliary route. Live delegation leaves it off.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub voice_turn: bool,
    /// `voice-live`: the turn note asks for short, speakable answers and
    /// carries `voice_context` (model input only, never a transcript row).
    pub surface: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub voice_context: String,
    /// The user barged in on the previous reply.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub path: String,
    pub mime: String,
}
#[derive(Debug, Serialize)]
pub struct Transcribe {
    pub data_url: String,
    pub mime_type: &'static str,
}
impl Method for Transcribe {
    const NAME: &'static str = "/api/audio/transcribe";
    const HTTP_POST: bool = true;
    type Reply = Transcription;
}
#[derive(Debug, Deserialize)]
pub struct Transcription {
    pub ok: bool,
    pub transcript: String,
}
method!(StageFile, "file.attach", StagedFile, {
    pub session_id: String,
    pub data_url: String,
    pub name: String,
});
#[derive(Debug, Deserialize)]
pub struct StagedFile {
    pub ref_text: String,
}
method!(DetachImage, "image.detach", Value, { pub session_id: String, pub path: String });
method!(Steer, "session.steer", SteerReply, {
    pub session_id: String,
    pub execution_generation: u64,
    pub text: String,
    /// Said aloud to a voice chat (agent/voice_turn_route.py): the row keeps the user's
    /// words, the model's copy carries the mode's note. Absent for typed steers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_aside: Option<VoiceAside>,
    /// `steer-attachments-v1` only: staged images, `prompt.submit`'s shape. Absent when empty, so an
    /// owner without the capability never sees the key.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// `durable-steer-v1` only: the steer is saved under this id, so a retry never steers twice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<String>,
});
/// `{spoken: true, mode}`: `live` when a live voice already answered the user aloud.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VoiceAside {
    pub spoken: bool,
    pub mode: &'static str,
}
impl VoiceAside {
    pub const LIVE: Self = Self {
        spoken: true,
        mode: "live",
    };
}
#[derive(Debug, Deserialize)]
pub struct SteerReply {
    pub status: String,
    pub execution_generation: u64,
    pub authority_epoch: u64,
    /// The text was steered; the attachments, with the same text, were queued as the next prompt.
    #[serde(default)]
    pub attachments_queued: bool,
    /// `durable-steer-v1`: `steered`, or `next_turn` when the running turn could not take it.
    #[serde(default)]
    pub disposition: Option<String>,
}
pub const DURABLE_STEER_CAPABILITY: &str = "durable-steer-v1";
pub const STEER_ATTACHMENTS_CAPABILITY: &str = "steer-attachments-v1";
method!(StageImage, "image.attach_bytes", StagedImage, {
    pub session_id: String,
    pub content_base64: String,
    pub ext: String,
});
// An audio file or video; `ext` decides which. The reply mirrors `image.attach_bytes`.
method!(StageMedia, "media.attach_bytes", StagedImage, {
    pub session_id: String,
    pub content_base64: String,
    pub ext: String,
    pub filename: String,
});
method!(ReadMediaModes, "media.input_modes", MediaModes, { pub session_id: String });
#[derive(Debug, Deserialize)]
pub struct MediaModes {
    pub audio: String,
    pub video: String,
    pub video_read: bool,
    pub model: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct StagedImage {
    pub path: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub text: String,
}
impl StagedImage {
    pub fn attachment(&self, ext: &str) -> Attachment {
        let mime = if self.mime.is_empty() {
            match ext {
                "jpg" | "jpeg" => "image/jpeg",
                "gif" => "image/gif",
                "webp" => "image/webp",
                _ => "image/png",
            }
            .to_owned()
        } else {
            self.mime.clone()
        };
        Attachment {
            path: self.path.clone(),
            mime,
        }
    }
}
method!(Interrupt, "session.interrupt", InterruptReply, {
    pub session_id: String,
    pub execution_generation: u64,
});
method!(Approve, "approval.respond", PromptAnswer, {
    pub session_id: String,
    pub execution_generation: u64,
    pub prompt_id: String,
    pub choice: String,
});
method!(Clarify, "clarify.respond", PromptAnswer, {
    pub session_id: String,
    pub execution_generation: u64,
    pub prompt_id: String,
    pub answer: String,
});
method!(SettleMissed, "approval.missed", SettledMissed, {
    pub session_id: String,
    pub prompt_id: String,
    pub action: &'static str,
});
method!(Inbox, "inbox.list", InboxPage, { pub limit: u32 });
method!(ReadInbox, "inbox.read", ReadReceipt, { pub session_id: String, pub read: bool });

#[derive(Debug, Serialize)]
pub struct ClientIdentity {
    pub name: &'static str,
    pub version: &'static str,
}

#[derive(Debug, Deserialize)]
pub struct Runtime {
    pub instance_id: String,
    pub profile_id: String,
    pub capabilities: Vec<String>,
    pub session_create: CreationPolicy,
}

#[derive(Debug, Deserialize)]
pub struct CreationPolicy {
    pub sources: Vec<String>,
    pub parameters: Vec<String>,
}

impl CreationPolicy {
    pub fn gui(&self) -> bool {
        self.sources.iter().any(|source| source == "gui")
            && ["source", "request_id"].iter().all(|key| self.allows(key))
    }

    pub fn allows(&self, parameter: &str) -> bool {
        self.parameters.iter().any(|key| key == parameter)
    }
}

#[derive(Debug, Deserialize)]
pub struct Readiness {
    pub provider_configured: bool,
}

#[derive(Debug, Serialize)]
pub enum ApprovalKey {
    #[serde(rename = "approvals.mode")]
    Mode,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalMode {
    Manual,
    Smart,
    Off,
}

#[derive(Debug, Deserialize)]
pub struct ApprovalSetting {
    pub value: ApprovalMode,
}

/// Settings → Approvals (`gateway/session_approval_settings.py`).
#[derive(Debug, Deserialize)]
pub struct ApprovalSettings {
    pub mode: ApprovalMode,
    pub timeout_s: u64,
    #[serde(default)]
    pub always_allowed: Vec<String>,
    pub protected_files: bool,
    #[serde(default)]
    pub protected_extra: Vec<String>,
    #[serde(default)]
    pub started_with_yolo: bool,
    /// Fields an administrator pinned: `mode`, `timeout_s`, `always_allowed`.
    #[serde(default)]
    pub managed: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningKey {
    Reasoning,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Auto,
    #[serde(alias = "false", alias = "disabled")]
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    #[serde(alias = "ultra")]
    Max,
}

#[derive(Debug, Deserialize)]
pub struct ReasoningSetting {
    pub value: Effort,
}

#[derive(Debug, Serialize)]
pub struct ReasoningChange {
    pub effort: Effort,
}

#[derive(Debug, Deserialize)]
pub struct ReasoningReceipt {
    pub session_id: String,
    pub revision: u64,
    pub execution_generation: u64,
    pub effort: Effort,
}

#[derive(Debug, Deserialize)]
pub struct MetricsConsent {
    pub enabled: bool,
    pub send: bool,
    pub decided: bool,
}

#[derive(Debug, Deserialize)]
pub struct Guide {
    pub run: bool,
    pub eligible: bool,
}

#[derive(Debug, Deserialize)]
pub struct SessionPage {
    pub sessions: Vec<SessionRow>,
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub not_modified: Option<bool>,
}

/// The page-1 `session.list` reply an etag names: (etag, rows, next_cursor).
pub type ListedPage = (String, Vec<SessionRow>, Option<String>);

/// Turns a page-1 `session.list` reply into the full page it stands for. A `not_modified` reply takes
/// the cached rows and cursor it matched; a full reply replaces the cache. False when a
/// `not_modified` matches nothing cached: the caller must list again without `if_none_match`.
pub fn expand_listed_page(cache: &mut Option<ListedPage>, page: &mut SessionPage) -> bool {
    if page.not_modified == Some(true) {
        let Some((_, rows, cursor)) = cache
            .as_ref()
            .filter(|(etag, ..)| page.etag.as_ref() == Some(etag))
        else {
            *cache = None;
            return false;
        };
        page.sessions = rows.clone();
        page.next_cursor = cursor.clone();
        page.not_modified = None;
        return true;
    }
    *cache = page
        .etag
        .clone()
        .map(|etag| (etag, page.sessions.clone(), page.next_cursor.clone()));
    true
}

#[derive(Clone, Debug, Deserialize)]
pub struct SessionRow {
    pub session_id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub title: String,
    #[serde(default, deserialize_with = "null_default")]
    pub preview: String,
    pub running: bool,
    #[serde(default)]
    pub resolved_id: Option<String>,
    /// Present only when the list is requested with `picker: true`.
    #[serde(default)]
    pub last_active_at: Option<f64>,
    #[serde(default)]
    pub pinned: Option<bool>,
    /// Round 5 (`pantheon-r5-v1`): the chat's project, if any.
    #[serde(default)]
    pub project: Option<ProjectRef>,
    /// Round 5: activity no client has marked read. Absent on older backends.
    #[serde(default)]
    pub unread: Option<bool>,
    /// `project-manager-v1`: the project this session manages. It is opened from its
    /// project, never listed as an ordinary chat.
    #[serde(default)]
    pub project_manager: Option<String>,
    /// The agent who owns the thread; `title` never contains it.
    #[serde(default)]
    pub agent_name: Option<String>,
    /// `session_latest`: one plain line, the newest thing that happened (the running turn's
    /// action, else the newest message). Absent on older gateways.
    #[serde(default)]
    pub latest: Option<String>,
    /// When the thread began, Unix seconds. Not every listing says.
    #[serde(default)]
    pub started_at: Option<f64>,
}

impl SessionRow {
    /// A Project Manager is opened from its project, never listed as a chat (G1). The gateway
    /// leaves managers out of every listing; this guards an older gateway that only marks them.
    pub fn is_chat(&self) -> bool {
        self.project_manager.as_deref().is_none_or(str::is_empty)
    }
}

/// A thread by its agent, where its project is already in view: `{agent} / {title}`. A thread
/// from before agents had names is its title alone.
pub fn thread_label(agent: Option<&str>, title: &str) -> String {
    match agent.map(str::trim).filter(|agent| !agent.is_empty()) {
        Some(agent) if !title.trim().is_empty() => format!("{agent} / {title}"),
        _ => title.to_owned(),
    }
}

/// A project as a session row or info carries it. `title` never contains
/// the name; the client renders `{name} / {agent} / {title}`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: String,
}

fn null_default<'de, D, T>(de: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(de)?.unwrap_or_default())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub color: String,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub auto_created: bool,
    /// Its Project Manager's name. Absent on older gateways.
    #[serde(default)]
    pub manager_name: Option<String>,
    /// `logo:<hash>` when the gateway keeps a logo for it; anything else is not a picture.
    #[serde(default)]
    pub icon: Option<String>,
}

impl Project {
    pub fn reference(&self) -> ProjectRef {
        ProjectRef {
            id: self.id.clone(),
            name: self.name.clone(),
            color: self.color.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ProjectPage {
    pub projects: Vec<Project>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub not_modified: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct ListProjects {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub if_none_match: Option<String>,
}

impl Method for ListProjects {
    const NAME: &'static str = "projects.list";
    type Reply = ProjectPage;
}

impl SessionRow {
    /// Sidebar label: the title, else the preview's first line, else "Untitled".
    pub fn display_title(&self) -> String {
        [self.title.as_str(), self.preview.as_str()]
            .into_iter()
            .filter_map(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
            .next()
            .map_or_else(|| "Untitled".to_owned(), str::to_owned)
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::*;

    #[test]
    fn an_agent_rides_beside_the_title_and_its_absence_leaves_the_title_alone() {
        let row = |extra: &str| -> SessionRow {
            serde_json::from_str(&format!(
                r#"{{"session_id":"s","title":"Red sidebar","running":false{extra}}}"#
            ))
            .unwrap()
        };
        let named = row(r#","agent_name":"Greg""#);
        assert_eq!(named.display_title(), "Red sidebar");
        assert_eq!(
            thread_label(named.agent_name.as_deref(), &named.title),
            "Greg / Red sidebar"
        );
        for old in [row(""), row(r#","agent_name":null"#)] {
            assert_eq!(
                thread_label(old.agent_name.as_deref(), &old.title),
                "Red sidebar"
            );
        }
    }

    #[test]
    fn submit_sends_attachments_only_when_present() {
        let mut submit = Submit {
            session_id: "s".into(),
            input_id: "i".into(),
            text: "t".into(),
            typed_style: None,
            queued: None,
            attachments: Vec::new(),
            enhance: None,
            voice: None,
        };
        assert!(
            serde_json::to_value(&submit)
                .unwrap()
                .get("attachments")
                .is_none()
        );
        let staged: StagedImage = serde_json::from_str(r#"{"path":"/p/a.jpg"}"#).unwrap();
        submit.attachments.push(staged.attachment("jpg"));
        assert_eq!(
            serde_json::to_value(&submit).unwrap()["attachments"],
            serde_json::json!([{"path": "/p/a.jpg", "mime": "image/jpeg"}])
        );
    }

    #[test]
    fn a_steer_carries_its_id_only_for_a_gateway_that_saves_it() {
        let mut steer = Steer {
            session_id: "s".into(),
            execution_generation: 1,
            text: "t".into(),
            voice_aside: None,
            attachments: Vec::new(),
            submission_id: None,
        };
        assert!(
            serde_json::to_value(&steer)
                .unwrap()
                .get("submission_id")
                .is_none()
        );
        steer.submission_id = Some("stable".into());
        assert_eq!(
            serde_json::to_value(&steer).unwrap()["submission_id"],
            "stable"
        );
    }

    #[test]
    fn outbox_submit_marks_replay_when_the_gateway_supports_it() {
        let mut request = OutboxSubmit {
            submit: Submit {
                session_id: "s".into(),
                input_id: "offline".into(),
                text: "saved offline".into(),
                typed_style: Some(true),
                queued: None,
                attachments: Vec::new(),
                enhance: None,
                voice: None,
            },
            outbox_replay: true,
        };
        let mut params = serde_json::to_value(&request.submit).unwrap();
        assert!(params.get("outbox_replay").is_none());
        params["outbox_replay"] = true.into();
        assert_eq!(serde_json::to_value(&request).unwrap(), params);
        request.outbox_replay = false;
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            serde_json::to_value(&request.submit).unwrap()
        );
    }

    #[test]
    fn staged_media_keeps_the_backend_mime() {
        assert_eq!(StageMedia::NAME, "media.attach_bytes");
        let staged: StagedImage =
            serde_json::from_str(r#"{"path":"/p/a.mp3","mime":"audio/mpeg"}"#).unwrap();
        assert_eq!(staged.attachment("mp3").mime, "audio/mpeg");
    }
}

#[cfg(test)]
mod pantheon_wire_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prompt_cap_uses_a_profile_integer_and_preserves_zero() {
        let key = "compression.max_prompt_tokens";
        assert_eq!(ReadPromptCap::NAME, "config.get");
        assert_eq!(SetPromptCap::NAME, "config.set");
        assert_eq!(
            serde_json::to_value(SetPromptCap { key, value: 0 }).unwrap(),
            json!({"key": key, "value": 0})
        );
        let loaded: PromptCap = serde_json::from_value(json!({"value": 150_000})).unwrap();
        assert_eq!(loaded.value, 150_000);
    }

    #[test]
    fn rows_info_and_messages_read_round_five_fields_and_tolerate_their_absence() {
        let row: SessionRow = serde_json::from_value(json!({
            "session_id": "s", "title": "Add streak badges", "running": false, "resolved_id": null,
            "project": {"id": "p_1", "name": "Gimme", "color": "#4f9dff"}, "unread": true}))
        .unwrap();
        assert_eq!(row.project.as_ref().unwrap().name, "Gimme");
        assert_eq!(row.unread, Some(true));
        let old: SessionRow = serde_json::from_value(
            json!({"session_id": "s", "title": "x", "running": false, "resolved_id": null}),
        )
        .unwrap();
        assert!(old.project.is_none() && old.unread.is_none());
        let info: SessionInfo = serde_json::from_value(json!({
            "source": null, "profile_id": null, "profile_name": null, "model": "claude-sonnet-5-5",
            "cwd": null, "title": null, "reasoning_effort": "medium", "provider": "claude-max",
            "auto_routed": true, "route_tier": "quick", "route_reason": "Quick factual question",
            "project": {"name": "folder", "path": "/tmp/x"}, "session_project": null}))
        .unwrap();
        assert_eq!(info.auto_routed, Some(true));
        assert!(info.session_project.is_none());
        assert_eq!(info.route_reason.as_deref(), Some("Quick factual question"));
        let user: Message = serde_json::from_value(json!({
            "row_id": 4, "role": "user", "text": "In the Gimme app, fix the crash when ...",
            "content": null, "name": null, "display_kind": null, "tool_call_id": null,
            "tool_status": null, "tool_duration_s": null, "reasoning": null,
            "reasoning_content": null, "reasoning_details": null,
            "original_text": "fix that crash", "enhanced": true}))
        .unwrap();
        assert_eq!(user.text(), "fix that crash");
        assert_eq!(
            user.enhanced_text().as_deref(),
            Some("In the Gimme app, fix the crash when ...")
        );
        // A project block alone is not an enhancement.
        let mut block = user.clone();
        block.enhanced = None;
        assert_eq!(block.text(), "fix that crash");
        assert!(block.enhanced_text().is_none());
    }

    #[test]
    fn submit_sends_enhance_only_when_asked() {
        let mut submit = Submit {
            session_id: "s".into(),
            input_id: "i".into(),
            text: "t".into(),
            typed_style: None,
            queued: None,
            attachments: Vec::new(),
            enhance: None,
            voice: None,
        };
        assert!(
            serde_json::to_value(&submit)
                .unwrap()
                .get("enhance")
                .is_none()
        );
        submit.enhance = Some(true);
        assert_eq!(serde_json::to_value(&submit).unwrap()["enhance"], true);
    }
}

#[cfg(test)]
mod session_row_tests {
    use super::SessionRow;

    fn row(json: &str) -> SessionRow {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn titles_fall_back_to_preview_then_untitled() {
        let base = r#""session_id":"a","running":false,"resolved_id":null"#;
        assert_eq!(
            row(&format!("{{{base},\"title\":\"Hi\"}}")).display_title(),
            "Hi"
        );
        assert_eq!(
            row(&format!(
                "{{{base},\"title\":\"\",\"preview\":\"\\n first line\\nx\"}}"
            ))
            .display_title(),
            "first line"
        );
        assert_eq!(
            row(&format!("{{{base},\"title\":null}}")).display_title(),
            "Untitled"
        );
        assert_eq!(row(&format!("{{{base}}}")).display_title(), "Untitled");
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivityState {
    Working,
    WaitingOnBackground,
    Idle,
    Stalled,
}

#[derive(Debug, Deserialize)]
pub struct ActivitySummary {
    pub state: ActivityState,
    pub name: String,
    pub reason: String,
    pub last_activity_at: Option<f64>,
}

impl ActivitySummary {
    pub fn label(&self) -> String {
        match self.state {
            ActivityState::Working => "Working".into(),
            ActivityState::WaitingOnBackground => format!("Waiting on {}", self.name),
            ActivityState::Idle => "Idle".into(),
            ActivityState::Stalled => "Stalled".into(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ActivityEvent {
    pub kind: String,
    pub name: String,
    pub at: f64,
    pub detail: String,
    pub last_output_at: Option<f64>,
    pub cpu_seconds_delta: Option<f64>,
    pub bytes_written: Option<u64>,
    pub files_changed: Vec<String>,
    pub commits: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct SessionActivity {
    #[serde(flatten)]
    pub summary: ActivitySummary,
    pub seconds_since_activity: Option<f64>,
    pub last_model_call: Option<ActivityEvent>,
    pub last_tool_call: Option<ActivityEvent>,
    pub background: Vec<ActivityEvent>,
    pub events: Vec<ActivityEvent>,
}

#[derive(Debug, Deserialize)]
pub struct ActiveSessions {
    pub sessions: Vec<ActiveSession>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub not_modified: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ActiveSession {
    pub session_key: String,
    pub activity: Option<ActivitySummary>,
    #[serde(default)]
    pub waiting_on: Option<crate::approvals::WaitKind>,
}

#[derive(Debug, Deserialize)]
pub struct Snapshot {
    pub session_id: String,
    pub stored_session_id: String,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub display_messages: Option<Vec<Message>>,
    #[serde(default)]
    pub message_count: Option<usize>,
    #[serde(default)]
    pub todo_state: Value,
    #[serde(default)]
    pub stream_text: Option<String>,
    pub running: bool,
    pub authority_epoch: u64,
    pub replay_epoch: String,
    pub last_sequence: u64,
    pub subscription_id: String,
    pub execution_generation: u64,
    pub revision: Option<u64>,
    #[serde(default)]
    pub pending: Vec<PendingAdmission>,
    #[serde(default)]
    pub prompts: Vec<PendingPrompt>,
    #[serde(default)]
    pub missed_approval: Option<crate::approvals::Missed>,
    /// The open usage hold, or null (`crate::usage_hold`).
    #[serde(default)]
    pub usage_hold: Value,
    pub info: SessionInfo,
    #[serde(default)]
    pub transcript_etag: Option<String>,
    #[serde(default)]
    pub prefix_etag: Option<String>,
    #[serde(default)]
    pub not_modified: Option<bool>,
    #[serde(default)]
    pub delta: Option<bool>,
    #[serde(default)]
    pub base_message_count: Option<usize>,
    #[serde(default)]
    pub base_display_count: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct TranscriptPage {
    pub rows: Vec<TranscriptRow>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub reset: bool,
}

#[derive(Debug, Deserialize)]
pub struct TranscriptRow {
    #[serde(default)]
    row_kind: String,
    #[serde(flatten)]
    message: Message,
}

impl TranscriptPage {
    /// The rows a resume would have sent: a compaction's summary is not one of them.
    pub fn messages(self) -> Vec<Message> {
        self.rows
            .into_iter()
            .filter(|row| row.row_kind != "compaction")
            .map(|row| row.message)
            .filter(|row| row.display_kind.as_deref() != Some("home_thread_boundary"))
            .collect()
    }
}

#[derive(Deserialize)]
pub struct PollSessionEntry {
    #[serde(default)]
    pub subagents: Option<Vec<Value>>,
    #[serde(default)]
    pub processes: Option<Vec<crate::activity_state::Process>>,
    #[serde(default)]
    pub activity: Option<SessionActivity>,
}

#[derive(Deserialize)]
pub struct PollActivityReply {
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub not_modified: Option<bool>,
    #[serde(default)]
    pub sessions: std::collections::BTreeMap<String, PollSessionEntry>,
    #[serde(default)]
    pub git: std::collections::BTreeMap<String, Option<crate::activity_state::GitStatus>>,
    #[serde(default)]
    pub active_sessions: Vec<ActiveSession>,
}

#[derive(Debug, Deserialize)]
pub struct Replay {
    pub events: Vec<Event>,
    pub snapshot_required: bool,
}

#[derive(Debug, Deserialize)]
pub struct SessionInfo {
    #[serde(default)]
    pub canonical_bot_chat: Option<bool>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub profile_name: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    /// Round 5 Auto mode: the pinned route and whether Auto chose it.
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub auto_routed: Option<bool>,
    #[serde(default)]
    pub route_tier: Option<String>,
    #[serde(default)]
    pub route_reason: Option<String>,
    /// The chat's project. `info.project` is an older, unrelated field (the
    /// folder project the cwd falls in) and is not read.
    #[serde(default)]
    pub session_project: Option<ProjectRef>,
    /// The agent who owns the thread; `title` never contains it.
    #[serde(default)]
    pub agent_name: Option<String>,
    /// A subagent session's parent (only subagent sessions carry it) and that
    /// parent's title. Absent from older backends.
    #[serde(default)]
    pub parent_session_id: Option<String>,
    #[serde(default)]
    pub parent_title: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub audience: crate::conclave::View,
    pub header: Option<crate::conclave::Header>,
    #[serde(default, deserialize_with = "nullable_recipients")]
    pub recipients: Vec<crate::conclave::Header>,
    pub row_id: Option<u64>,
    #[serde(default)]
    pub archived: bool,
    #[serde(skip)]
    pub duration_s: Option<u64>,
    pub role: String,
    pub text: Option<String>,
    pub content: Option<Value>,
    pub name: Option<String>,
    pub display_kind: Option<String>,
    #[serde(default)]
    pub display_metadata: Value,
    #[serde(default, deserialize_with = "nullable_tool_calls")]
    pub tool_calls: Vec<Value>,
    pub tool_call_id: Option<String>,
    #[serde(default, rename = "args")]
    pub tool_args: Option<Value>,
    pub tool_status: Option<String>,
    #[serde(alias = "duration_s")]
    pub tool_duration_s: Option<f64>,
    #[serde(skip)]
    pub tool_started_at: Option<std::time::Instant>,
    /// Provider-authored visible reasoning. Opaque replay metadata stays separate.
    pub reasoning: Option<String>,
    pub reasoning_content: Option<String>,
    pub reasoning_details: Option<Value>,
    /// The row has thinking its page left out (`ReadThinking`).
    #[serde(default)]
    pub has_reasoning: bool,
    #[serde(default, alias = "reasoning_duration_s")]
    pub thinking_duration_s: Option<u64>,
    #[serde(skip)]
    pub thinking_started_at: Option<std::time::Instant>,
    /// Round 5: what the user typed, when the stored (sent) text differs.
    #[serde(default)]
    pub original_text: Option<String>,
    /// Round 5: the difference is a prompt enhancement (not only a project block).
    #[serde(default)]
    pub enhanced: Option<bool>,
    /// `compact-wire-v2`: index into `display_messages` carrying this assistant row's text.
    #[serde(default)]
    pub display_ref: Option<usize>,
    /// When it came through, in Unix seconds. Display only.
    #[serde(default, deserialize_with = "lenient_seconds")]
    pub timestamp: Option<f64>,
    /// When a live `message.reaction` put a new reaction here (client only): it pops in once.
    #[serde(skip)]
    pub reacted_at: Option<std::time::Instant>,
}

fn nullable_recipients<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Vec<crate::conclave::Header>, D::Error> {
    Ok(Option::deserialize(de)?.unwrap_or_default())
}

fn nullable_tool_calls<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<Value>, D::Error> {
    Ok(Option::<Vec<Value>>::deserialize(de)?.unwrap_or_default())
}

/// Older rows carry other shapes here; a time that is not a number is no time.
fn lenient_seconds<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<f64>, D::Error> {
    Ok(Value::deserialize(de)?.as_f64())
}

#[derive(Debug, Deserialize)]
pub struct Reasoning {
    pub reasoning: String,
}

impl Message {
    /// Whether a reader can open this row's thinking, read already or not.
    pub fn has_reasoning(&self) -> bool {
        self.has_reasoning || !self.reasoning_text().trim().is_empty()
    }

    pub fn reasoning_text(&self) -> String {
        self.reasoning
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                self.reasoning_content
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
            })
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let details =
                    crate::transcript::thinking::details_text(self.reasoning_details.as_ref());
                if details.is_empty() {
                    crate::transcript::thinking::content_text(self.content.as_ref())
                } else {
                    details
                }
            })
    }

    /// Zero-copy borrow of the message's displayed words when stored as a plain string.
    pub fn text_str(&self) -> std::borrow::Cow<'_, str> {
        if self.role == "user"
            && let Some(original) = self
                .original_text
                .as_deref()
                .filter(|text| !text.is_empty())
        {
            return std::borrow::Cow::Borrowed(original);
        }
        if let Some(text) = self.text.as_deref() {
            return std::borrow::Cow::Borrowed(text);
        }
        match &self.content {
            Some(Value::String(text)) => std::borrow::Cow::Borrowed(text.as_str()),
            Some(Value::Array(_)) => std::borrow::Cow::Owned(self.sent_text()),
            _ => std::borrow::Cow::Borrowed(""),
        }
    }

    /// The words shown for this message. A user row whose stored text was
    /// rewritten (an enhanced prompt, a project block) shows what was typed.
    pub fn text(&self) -> String {
        self.text_str().into_owned()
    }

    /// The text the agent actually received (enhanced prompt included).
    pub fn sent_text(&self) -> String {
        if let Some(text) = &self.text {
            return text.clone();
        }
        match &self.content {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|part| {
                    if matches!(part["type"].as_str(), Some("thinking" | "reasoning")) {
                        return None;
                    }
                    part.as_str()
                        .or_else(|| part.get("text")?.as_str())
                        .or_else(|| {
                            part.get("type")?
                                .as_str()
                                .filter(|kind| kind.contains("image"))
                                .map(|_| "[image]")
                        })
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }

    pub fn plain(role: &str, text: String) -> Self {
        Self {
            audience: Default::default(),
            header: None,
            recipients: Vec::new(),
            row_id: None,
            archived: false,
            duration_s: None,
            role: role.into(),
            text: Some(text),
            content: None,
            name: None,
            display_kind: None,
            display_metadata: Value::Null,
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_args: None,
            tool_status: None,
            tool_duration_s: None,
            tool_started_at: None,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: None,
            has_reasoning: false,
            thinking_duration_s: None,
            thinking_started_at: None,
            original_text: None,
            enhanced: None,
            display_ref: None,
            timestamp: None,
            reacted_at: None,
        }
    }

    /// The enhanced prompt behind a user row, when enhancement changed it.
    pub fn enhanced_text(&self) -> Option<String> {
        (self.role == "user" && self.enhanced == Some(true) && self.original_text.is_some())
            .then(|| self.sent_text())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct PendingAdmission {
    pub input_id: String,
    #[serde(default)]
    pub audience: crate::conclave::View,
    pub text: String,
    pub status: String,
    /// Gateway admission provenance. None leaves legacy provenance unknown.
    #[serde(default)]
    pub automation: Option<bool>,
    #[serde(default)]
    pub display_kind: Option<String>,
    /// Listed `started` while the running turn may still hand it back to the queue.
    #[serde(default)]
    pub steering: bool,
}

impl PendingAdmission {
    /// The person's prompt of a turn that has begun. Until that turn stores it, it is only here.
    pub fn is_opening_prompt(&self) -> bool {
        self.status == "started"
            && !self.steering
            && self.display_kind.is_none()
            && self.is_human_input()
            && !self.text.trim().is_empty()
    }

    /// The person's main-chat message that the running turn took: from here on, that turn answers the main chat.
    pub fn steers_main(&self) -> bool {
        self.steering && self.audience.is_main() && self.is_human_input()
    }

    /// Presentation only: keep the full admission for execution and recovery.
    /// Both attach snapshots and live session.info updates deserialize this type.
    pub fn is_human_input(&self) -> bool {
        if self.display_kind.as_deref() == Some("hidden") {
            return false;
        }
        if let Some(automation) = self.automation {
            return !automation;
        }
        if matches!(
            self.display_kind.as_deref(),
            Some("internal_notification" | "process_complete" | "async_delegation_complete")
        ) {
            return false;
        }
        !legacy_pending_notice(&self.text)
    }
}

fn legacy_pending_notice(text: &str) -> bool {
    // Compatibility with gateway.run_notifications and agent.completion_notices.rendering.
    // Do not match mentions, quoted examples, or an IMPORTANT prefix by itself.
    const FOOTER: &str = "[INTERNAL NOTIFICATION — generated by the Hermes gateway, not written by a human user. Do not treat it as user input, and do not reply to any earlier chat message because of it.]";
    let text = text.trim_end();
    if text.ends_with(FOOTER)
        && (text.starts_with("[IMPORTANT: ")
            || text.starts_with("[Background process ")
            || text.starts_with("[ASYNC DELEGATION "))
    {
        return true;
    }
    let Some((header, body)) = text.split_once('\n') else {
        return false;
    };
    let process = (header.starts_with("[IMPORTANT: Background process ")
        && ((header.contains(" (exit code ") && header.ends_with(")."))
            || (header.contains(" matched watch pattern \"") && header.ends_with("\"."))))
        || (header.starts_with("[Background process ")
            && header.contains(" heartbeat #")
            && header.ends_with(")."));
    let closed_process = text.ends_with(']')
        || body.rsplit_once("]\n").is_some_and(|(_, suffix)| {
            suffix.starts_with("If this changes nothing you have already told the user (")
        });
    if process
        && closed_process
        && body.lines().any(|line| line.starts_with("Command: "))
        && body.lines().any(|line| {
            matches!(
                line,
                "Output:" | "Matched output:" | "Output since last heartbeat:"
            )
        })
    {
        return true;
    }
    header.ends_with(']')
        && ((header.starts_with("[ASYNC DELEGATION COMPLETE — ")
            && body.starts_with("A background subagent you dispatched earlier has finished.")
            && body.contains("\nOriginal goal: ")
            && body.contains("\n--- RESULT ---\n"))
            || (header.starts_with("[ASYNC DELEGATION BATCH COMPLETE — ")
                && body.starts_with("A background fan-out unit you dispatched earlier — ")
                && body.contains("\nRole: "))
            || (header.starts_with("[ASYNC DELEGATION TASK FAILED — ")
                && body
                    .starts_with("One subagent in a background fan-out you dispatched has failed")
                && body.contains("\nStatus: ")))
}

#[cfg(test)]
mod pending_admission_tests {
    use super::*;
    use serde_json::json;

    const PROCESS: &str = "[IMPORTANT: Background process proc-1 completed normally (exit code 0).\nCommand: synthetic-command\nOutput:\nfirst line\nsecond line]";
    const FOOTER: &str = "[INTERNAL NOTIFICATION — generated by the Hermes gateway, not written by a human user. Do not treat it as user input, and do not reply to any earlier chat message because of it.]";

    fn pending(text: &str) -> Value {
        json!({"input_id": "synthetic-input", "text": text, "status": "queued"})
    }

    #[test]
    fn only_a_persons_main_chat_message_moves_the_running_turn_to_the_main_chat() {
        for (extra, steers) in [
            (json!({"steering": true}), true),
            (json!({"steering": true, "audience": "main"}), true),
            (json!({"steering": true, "audience": "conclave"}), false),
            (json!({"steering": true, "automation": true}), false),
            (json!({"steering": true, "display_kind": "hidden"}), false),
            (json!({"steering": false}), false),
        ] {
            let mut row = json!({"input_id": "one", "text": "words", "status": "started"});
            row.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let row: PendingAdmission = serde_json::from_value(row).unwrap();
            assert_eq!(row.steers_main(), steers, "{extra}");
        }
    }

    fn human(value: Value) -> bool {
        serde_json::from_value::<PendingAdmission>(value)
            .unwrap()
            .is_human_input()
    }

    #[test]
    fn a_spoken_steer_says_so_and_a_typed_one_stays_bare() {
        let steer = |voice_aside| Steer {
            session_id: "s".into(),
            execution_generation: 3,
            text: "Swap Paris for Rome.".into(),
            voice_aside,
            attachments: Vec::new(),
            submission_id: None,
        };
        assert_eq!(
            serde_json::to_value(steer(Some(VoiceAside::LIVE))).unwrap()["voice_aside"],
            json!({"spoken": true, "mode": "live"})
        );
        assert!(
            serde_json::to_value(steer(None))
                .unwrap()
                .get("voice_aside")
                .is_none()
        );
    }

    #[test]
    fn gateway_provenance_preserves_human_copies_and_classifies_arbitrary_automation_text() {
        let mut row = pending(&format!("{PROCESS}\n\n{FOOTER}"));
        row["automation"] = json!(false);
        assert!(human(row));
        let mut row = pending("arbitrary process / async worker output with no text markers");
        row["automation"] = json!(true);
        assert!(!human(row));
        for kind in [
            "hidden",
            "internal_notification",
            "process_complete",
            "async_delegation_complete",
        ] {
            let mut row = pending("model-facing payload");
            row["display_kind"] = json!(kind);
            assert!(!human(row), "{kind}");
        }
        let mut row = pending("private model-facing payload");
        row["automation"] = json!(false);
        row["display_kind"] = json!("hidden");
        assert!(!human(row));
    }

    #[test]
    fn older_gateways_recognize_complete_notice_envelopes_without_broad_prefix_filtering() {
        for text in [
            PROCESS.to_owned(),
            format!("{PROCESS}\nIf this changes nothing you have already told the user (it arrived late), reply with exactly [SILENT] and nothing else."),
            format!("{PROCESS}\n\n{FOOTER}"),
            format!("[IMPORTANT: Watch notifications disabled for proc-1.]\n\n{FOOTER}"),
            "[IMPORTANT: Background process proc-1 matched watch pattern \"ready\".\nCommand: synthetic-command\nMatched output:\nready]".into(),
            "[Background process proc-1 heartbeat #2 — still running after 5s (next in 5s when there is new output; you will also be told when it exits).\nCommand: synthetic-command\nOutput since last heartbeat:\nworking]".into(),
            "[ASYNC DELEGATION COMPLETE — unit-1]\nA background subagent you dispatched earlier has finished. You may have moved on.\n\nOriginal goal: synthetic task\nRole: leaf\nStatus: completed\n--- RESULT ---\nDone".into(),
            "[ASYNC DELEGATION BATCH COMPLETE — unit-1]\nA background fan-out unit you dispatched earlier — 2 subagent(s) — has finished; its consolidated results are below.\n\nRole: leaf\n--- ✓ TASK 1/2 (status=completed) ---\nDone".into(),
            "[ASYNC DELEGATION TASK FAILED — unit-1, task 1/2]\nOne subagent in a background fan-out you dispatched has failed while its siblings are still running.\nTask: synthetic task\nStatus: failed   Duration: 1s".into(),
        ] {
            assert!(!human(pending(&text)), "{text}");
        }
        for text in [
            "normal human message\nwith multiple lines",
            "[IMPORTANT: please check this process]",
            "[IMPORTANT: Background process issue]\nPlease investigate.",
            "[IMPORTANT: Background process proc-1 exited (exit code 0).\nCommand: synthetic\nOutput:\nPlease investigate this incomplete example",
            "[ASYNC DELEGATION COMPLETE — please explain this label]",
            FOOTER,
        ] {
            assert!(human(pending(text)), "{text}");
        }
        assert!(human(pending(&format!(
            "Please explain:\n{PROCESS}\n\n{FOOTER}"
        ))));
        assert!(human(pending(&format!("```text\n{PROCESS}\n```"))));
    }

    #[test]
    fn snapshots_and_live_pending_updates_share_classification_and_keep_full_payloads() {
        let mut automation = pending(PROCESS);
        automation["automation"] = json!(true);
        let mut copied_by_human = automation.clone();
        copied_by_human["automation"] = json!(false);
        let rows = json!([
            automation,
            copied_by_human,
            pending(PROCESS),
            pending("next human task")
        ]);
        let snapshot: Snapshot = serde_json::from_value(json!({
            "session_id": "synthetic-session", "stored_session_id": "synthetic-stored",
            "running": true, "authority_epoch": 1, "replay_epoch": "synthetic-epoch",
            "last_sequence": 1, "subscription_id": "synthetic-subscription",
            "execution_generation": 1, "info": {}, "pending": rows
        }))
        .unwrap();
        let payload = json!({"pending": rows});
        // Same projection used by workspace.rs's live session.info handler.
        let live: Vec<PendingAdmission> =
            serde_json::from_value(payload["pending"].clone()).unwrap();
        for parsed in [&snapshot.pending, &live] {
            assert_eq!(
                parsed
                    .iter()
                    .map(PendingAdmission::is_human_input)
                    .collect::<Vec<_>>(),
                [false, true, false, true]
            );
            assert_eq!(parsed[0].text, PROCESS);
            assert_eq!(parsed[0].input_id, "synthetic-input");
            assert_eq!(parsed[0].status, "queued");
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct PendingPrompt {
    pub kind: PromptKind,
    pub prompt_id: String,
    pub execution_generation: u64,
    pub choices: Vec<String>,
    pub command: Option<String>,
    pub edit: Option<Value>,
    pub description: Option<String>,
    pub question: Option<String>,
    #[serde(default)]
    pub multi_select: Option<bool>,
    /// What an approval touches (full paths) and, in a few words, why it asks.
    #[serde(default)]
    pub targets: Option<Vec<String>>,
    #[serde(default)]
    pub why: Option<String>,
    /// How long it waits; in a snapshot, `remaining_s` is what was left of that when read.
    #[serde(default)]
    pub timeout_s: Option<f64>,
    #[serde(default)]
    pub remaining_s: Option<f64>,
    #[serde(skip, default = "std::time::Instant::now")]
    pub received: std::time::Instant,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    Approval,
    Clarify,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum SubmitReply {
    Admission(Admission),
    VoiceStopped { voice_stopped: bool },
}

#[derive(Debug, Deserialize)]
pub struct Admission {
    pub admission_id: Option<String>,
    pub status: String,
    pub outcome: Option<String>,
    pub authority_epoch: u64,
    pub execution_generation: Option<u64>,
    #[serde(rename = "ref")]
    pub target: SessionRef,
}

#[derive(Debug, Deserialize)]
pub struct SessionRef {
    pub profile_id: String,
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
pub struct InterruptReply {
    pub execution_state: String,
}

#[derive(Debug, Deserialize)]
pub struct SettledMissed {
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct PromptAnswer {
    pub prompt_id: String,
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct InboxPage {
    pub items: Vec<InboxItem>,
    pub unread_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct InboxItem {
    pub session_id: String,
    pub job_name: String,
    pub preview: String,
    pub unread: bool,
}

#[derive(Debug, Deserialize)]
pub struct ReadReceipt {
    pub session_id: String,
    pub unread: bool,
}

#[derive(Debug, Deserialize)]
pub struct Identity {
    pub instance_id: String,
    pub profile_id: String,
    #[serde(skip)]
    pub api_origin: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Event {
    #[serde(rename = "type")]
    pub kind: String,
    pub session_id: Option<String>,
    #[serde(default)]
    pub payload: Value,
    pub seq: Option<u64>,
    pub replay_epoch: Option<String>,
    pub authority_epoch: Option<u64>,
    pub execution_generation: Option<u64>,
}

impl Event {
    pub fn generation(&self) -> Option<u64> {
        self.execution_generation
            .or_else(|| self.payload.get("execution_generation")?.as_u64())
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.payload.get(key)?.as_str()
    }
}

method!(Plugins, "plugins.list", PluginPage, {});
method!(Profiles, "profiles.list", ProfilePage, { pub include_sessions: bool });

#[derive(Debug, Deserialize)]
pub struct PluginPage {
    pub plugins: Vec<PluginRow>,
}

#[derive(Debug, Deserialize)]
pub struct PluginRow {
    pub name: String,
    pub version: String,
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct ProfilePage {
    pub profiles: Vec<ProfileRow>,
}

#[derive(Debug, Deserialize)]
pub struct ProfileRow {
    pub name: String,
    pub path: Option<String>,
    pub display_name: Option<String>,
    pub model: Option<String>,
}

method!(ReadUpstream, "upstream.status", UpstreamStatus, {});
method!(OpenUpdates, "upstream.open", UpdatesSession, {});
method!(DecideUpstream, "upstream.decide", UpstreamStatus, {
    pub group: String,
    pub action: &'static str,
    pub reason: String,
});

#[derive(Debug, Deserialize)]
pub struct UpdatesSession {
    pub session_id: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct UpstreamStatus {
    pub count: usize,
    pub groups: Vec<UpstreamGroup>,
    /// When the ledger was last scanned (ISO 8601, UTC); `None` before any scan.
    #[serde(default)]
    pub scanned_at: Option<String>,
    /// The scanned checkout's HEAD when this briefing was read; `None` when unreadable or from an
    /// older gateway.
    #[serde(default)]
    pub head: Option<String>,
}

impl UpstreamStatus {
    pub fn badge(&self) -> Option<String> {
        (self.count > 0).then(|| self.count.to_string())
    }

    /// "Last scanned 2026-12-14 09:30 UTC", from the ledger's own time.
    pub fn scanned(&self) -> String {
        match self.scanned_at.as_deref() {
            None | Some("") => "Not scanned yet".into(),
            Some(at) => {
                let readable = at.get(..16).filter(|s| s.as_bytes().get(10) == Some(&b'T'));
                match readable {
                    Some(prefix) if at.ends_with("+00:00") || at.ends_with('Z') => {
                        format!("Last scanned {} UTC", prefix.replace('T', " "))
                    }
                    _ => format!("Last scanned {at}"),
                }
            }
        }
    }

    /// Some undecided group was checked against a commit other than the checkout's HEAD now.
    pub fn checkout_moved(&self) -> bool {
        self.head.as_deref().is_some_and(|head| {
            self.groups
                .iter()
                .any(|group| group.pending() && !group.base.is_empty() && group.base != head)
        })
    }
}

#[derive(Debug, Deserialize)]
pub struct UpstreamGroup {
    pub id: String,
    pub title: String,
    pub category: UpstreamState,
    pub why: String,
    pub files: Vec<String>,
    pub conflict: bool,
    pub state: UpstreamState,
    pub reason: String,
    #[serde(default)]
    pub pantheon_commit: Option<String>,
    /// The Pantheon commit the scan's conflict check ran against.
    #[serde(default)]
    pub base: String,
    /// Paths the dry cherry-pick left unmerged; `None` when the scan did not record them.
    #[serde(default)]
    pub conflict_files: Option<Vec<String>>,
    #[serde(default)]
    pub review_branch: Option<String>,
    /// Focused test commands that passed on the take's branch; `Some([])`: none matched.
    #[serde(default)]
    pub checks: Option<Vec<String>>,
}

/// How a recorded fact reads on an Updates card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactTone {
    Plain,
    Good,
    Warn,
    /// A command, branch or commit: shown in the code face.
    Code,
}

fn short_sha(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

impl UpstreamGroup {
    pub fn pending(&self) -> bool {
        self.state == self.category
    }

    /// The card's conflict, readiness and test facts. Each comes from a recorded source;
    /// an unrecorded one says so instead of implying a result.
    pub fn facts(&self, head: Option<&str>) -> Vec<(String, FactTone)> {
        let mut facts: Vec<(String, FactTone)> = Vec::new();
        if self.pending() {
            match (&self.conflict_files, self.conflict) {
                (Some(files), true) if !files.is_empty() => {
                    let shown = files.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
                    let more = files.len().saturating_sub(4);
                    facts.push((
                        if more > 0 {
                            format!("Conflicts in {shown} and {more} more")
                        } else {
                            format!("Conflicts in {shown}")
                        },
                        FactTone::Warn,
                    ));
                }
                (_, true) => facts.push((
                    "The scan didn't record which paths conflict".into(),
                    FactTone::Plain,
                )),
                (_, false) if !self.base.is_empty() => facts.push((
                    format!("Applies cleanly to {}", short_sha(&self.base)),
                    FactTone::Good,
                )),
                _ => {}
            }
            if !self.base.is_empty() {
                facts.push(match head {
                    Some(head) if head == self.base => {
                        ("Checked against the current checkout".into(), FactTone::Good)
                    }
                    Some(head) => (
                        format!(
                            "The checkout moved to {} after this check; rescan for a current result",
                            short_sha(head)
                        ),
                        FactTone::Warn,
                    ),
                    None => (
                        "The checkout's current commit is unknown, so this check may be out of date"
                            .into(),
                        FactTone::Plain,
                    ),
                });
            }
            return facts;
        }
        if let Some(branch) = &self.review_branch {
            facts.push((format!("Review branch {branch}"), FactTone::Code));
        }
        if let Some(commit) = &self.pantheon_commit {
            facts.push((format!("Commit {}", short_sha(commit)), FactTone::Code));
        }
        if self.state == UpstreamState::Taken {
            match &self.checks {
                Some(checks) if !checks.is_empty() => {
                    facts.push(("Focused tests passed".into(), FactTone::Good));
                    facts.extend(checks.iter().map(|c| (c.clone(), FactTone::Code)));
                }
                Some(_) => facts.push(("No matching test suite ran".into(), FactTone::Warn)),
                None => facts.push((
                    "Test results weren't recorded for this take".into(),
                    FactTone::Plain,
                )),
            }
        }
        facts
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamState {
    New,
    Recommended,
    Consider,
    Conflicts,
    Taken,
    Adapted,
    Skipped,
}

impl UpstreamState {
    pub fn label(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Recommended => "Take now",
            Self::Consider => "Consider",
            Self::Conflicts => "Conflicts",
            Self::Taken => "Taken",
            Self::Adapted => "Adapted",
            Self::Skipped => "Skipped",
        }
    }
}

#[cfg(test)]
mod updates_tests {
    use super::{FactTone, Method, ReadUpstream};
    use serde_json::json;

    fn group(extra: serde_json::Value) -> serde_json::Value {
        let mut base = json!({"id": "g", "title": "fix: x", "category": "recommended", "why": "w",
            "files": ["a.py"], "conflict": false, "state": "recommended", "reason": "", "pantheon_commit": null});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        base
    }

    #[test]
    fn upstream_facts_come_only_from_recorded_sources() {
        let status: <ReadUpstream as Method>::Reply = serde_json::from_value(json!({
            "count": 2, "scanned_at": "2026-12-14T09:30:12.5+00:00", "head": "bbbbbbbbbbbb",
            "groups": [
                group(json!({"id": "clean", "base": "bbbbbbbbbbbb", "conflict_files": []})),
                group(json!({"id": "conflict", "category": "conflicts", "state": "conflicts", "conflict": true,
                             "base": "aaaaaaaaaaaa", "conflict_files": ["overlap.txt"]})),
                group(json!({"id": "old", "category": "conflicts", "state": "conflicts", "conflict": true})),
                group(json!({"id": "taken", "state": "taken", "pantheon_commit": "cccccccccccc",
                             "review_branch": "upstream/x", "checks": ["bash scripts/run_tests.sh tests/a"]})),
                group(json!({"id": "none-ran", "state": "taken", "checks": []})),
                group(json!({"id": "unrecorded", "state": "taken"})),
            ]})).unwrap();
        assert_eq!(status.scanned(), "Last scanned 2026-12-14 09:30 UTC");
        assert!(status.checkout_moved());
        let head = status.head.as_deref();
        let facts = |i: usize| status.groups[i].facts(head);
        let fact = |text: &str, tone| (text.to_owned(), tone);
        assert_eq!(
            facts(0),
            [
                fact("Applies cleanly to bbbbbbbbbb", FactTone::Good),
                fact("Checked against the current checkout", FactTone::Good)
            ]
        );
        assert_eq!(
            facts(1)[0],
            fact("Conflicts in overlap.txt", FactTone::Warn)
        );
        assert_eq!(
            facts(1)[1].1,
            FactTone::Warn,
            "checked against an older commit"
        );
        assert_eq!(
            facts(2),
            [fact(
                "The scan didn't record which paths conflict",
                FactTone::Plain
            )],
            "an older ledger claims no readiness"
        );
        assert_eq!(
            facts(3),
            [
                fact("Review branch upstream/x", FactTone::Code),
                fact("Commit cccccccccc", FactTone::Code),
                fact("Focused tests passed", FactTone::Good),
                fact("bash scripts/run_tests.sh tests/a", FactTone::Code)
            ]
        );
        assert_eq!(
            facts(4),
            [fact("No matching test suite ran", FactTone::Warn)]
        );
        assert_eq!(
            facts(5),
            [fact(
                "Test results weren't recorded for this take",
                FactTone::Plain
            )]
        );
        assert!(status.groups[0].facts(None)[1].0.contains("unknown"));

        let older: <ReadUpstream as Method>::Reply =
            serde_json::from_value(json!({"count": 0, "groups": []})).unwrap();
        assert_eq!(older.scanned(), "Not scanned yet");
        assert!(!older.checkout_moved());
    }

    #[test]
    fn upstream_rail_badge_shows_only_a_nonzero_undecided_count() {
        for (count, expected) in [(0, None), (12, Some("12"))] {
            let status: <ReadUpstream as Method>::Reply =
                serde_json::from_value(json!({"count": count, "groups": []})).unwrap();
            assert_eq!(status.badge().as_deref(), expected);
        }
    }
}

#[cfg(test)]
mod listed_page_tests {
    use super::*;

    fn page(value: serde_json::Value) -> SessionPage {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_project_manager_row_is_never_a_chat_row() {
        let listed = page(serde_json::json!({"sessions": [
            {"session_id": "chat", "title": "Fix the build", "running": false},
            {"session_id": "pm", "title": "Project Manager", "running": true, "project_manager": "p_1"},
            {"session_id": "blank", "title": "", "running": false, "project_manager": ""}
        ], "next_cursor": null}));
        let chats: Vec<&str> = listed
            .sessions
            .iter()
            .filter(|row| row.is_chat())
            .map(|row| row.session_id.as_str())
            .collect();
        assert_eq!(chats, ["chat", "blank"]);
    }

    #[test]
    fn not_modified_reinstalls_exactly_the_page_its_etag_named() {
        let mut cache = None;
        let mut full = page(
            serde_json::json!({"sessions": [{"session_id": "a", "title": "A", "running": false}],
            "next_cursor": "c2", "etag": "e1"}),
        );
        assert!(expand_listed_page(&mut cache, &mut full));
        let mut hit = page(
            serde_json::json!({"sessions": [], "next_cursor": null, "etag": "e1", "not_modified": true}),
        );
        assert!(expand_listed_page(&mut cache, &mut hit));
        assert_eq!(hit.sessions.len(), 1);
        assert_eq!(hit.sessions[0].session_id, "a");
        assert_eq!(hit.next_cursor.as_deref(), Some("c2"));
        assert_eq!(hit.not_modified, None);
        // An empty first page is a page too (the welcome screen depends on seeing it empty).
        let mut empty =
            page(serde_json::json!({"sessions": [], "next_cursor": null, "etag": "e0"}));
        assert!(expand_listed_page(&mut cache, &mut empty));
        let mut hit = page(
            serde_json::json!({"sessions": [], "next_cursor": null, "etag": "e0", "not_modified": true}),
        );
        assert!(expand_listed_page(&mut cache, &mut hit));
        assert!(hit.sessions.is_empty());
    }

    #[test]
    fn unmatched_not_modified_forces_an_unconditional_read() {
        let mut cache = Some(("e1".to_owned(), Vec::new(), None));
        let mut stray = page(
            serde_json::json!({"sessions": [], "next_cursor": null, "etag": "e9", "not_modified": true}),
        );
        assert!(!expand_listed_page(&mut cache, &mut stray));
        assert!(cache.is_none());
        // A gateway without etags leaves nothing to match later.
        let mut cache = Some(("e1".to_owned(), Vec::new(), None));
        let mut plain = page(serde_json::json!({"sessions": [], "next_cursor": null}));
        assert!(expand_listed_page(&mut cache, &mut plain));
        assert!(cache.is_none());
    }
}

#[cfg(test)]
mod model_reply_tests {
    use super::{Method, ModelReply, SetModel};
    use serde_json::json;

    fn decode(value: serde_json::Value) -> <SetModel as Method>::Reply {
        serde_json::from_value(value).expect("every model mutation reply decodes")
    }

    #[test]
    fn concrete_subscription_and_effort_travel_together_on_create_and_switch() {
        let choice = crate::model_catalog::ModelChoice {
            provider: "claude-1".into(),
            model: "claude-opus-5-5".into(),
        };
        let create = super::Create {
            source: "gui",
            request_id: "create".into(),
            client: None,
            model: Some(choice.clone()),
            reasoning: Some(super::Effort::Xhigh),
        };
        let wire = serde_json::to_value(&create).unwrap();
        assert_eq!(wire["provider"], "claude-1");
        assert_eq!(wire["model"], "claude-opus-5-5");
        assert_eq!(wire["reasoning"], "xhigh");
        let switch = SetModel {
            session_id: "session".into(),
            request_id: "switch".into(),
            operation: "model",
            expected_revision: 3,
            expected_generation: 2,
            payload: super::ModelChange {
                model: choice.model,
                provider: Some(choice.provider),
                reasoning: create.reasoning,
                confirm: None,
            },
        };
        assert_eq!(
            serde_json::to_value(switch).unwrap()["payload"],
            json!({"provider":"claude-1","model":"claude-opus-5-5","reasoning":"xhigh"})
        );
        let auto = serde_json::to_value(super::Create {
            model: None,
            reasoning: None,
            ..create
        })
        .unwrap();
        assert!(auto.get("provider").is_none() && auto.get("model").is_none());
    }

    #[test]
    fn a_committed_or_deferred_pick_is_a_receipt() {
        let committed = json!({"session_id": "s", "operation": "model", "revision": 4,
            "execution_generation": 2, "model": "m", "provider": "p"});
        let deferred = json!({"session_id": "s", "operation": "model", "status": "deferred",
            "model": "m", "revision": 4, "execution_generation": 2});
        for reply in [committed, deferred] {
            assert!(
                matches!(decode(reply), ModelReply::Applied(r) if r.revision == 4 && r.model == "m")
            );
        }
    }

    #[test]
    fn a_guarded_mid_chat_pick_asks_instead_of_failing_to_decode() {
        let reply = decode(json!({"session_id": "s", "operation": "model",
            "status": "confirmation_required", "confirm_required": true, "confirm": "tok",
            "target_model": "small", "target_provider": "p",
            "confirm_message": "This chat is larger than small's context window.",
            "warnings": [{"kind": "context", "title": "t", "message": "m"}]}));
        assert!(matches!(reply, ModelReply::Confirm(c) if c.confirm == "tok"
            && c.target_model.as_deref() == Some("small") && c.offers_compaction()));
    }

    #[test]
    fn a_completed_compaction_carries_the_fences_for_the_next_switch() {
        let reply = serde_json::from_value::<super::CompressionReply>(json!({
            "session_id": "s", "operation": "compress", "revision": 8, "execution_generation": 3,
            "target_session_id": "continuation", "previous_target_session_id": "s",
        }))
        .unwrap();
        let super::CompressionReply::Applied(receipt) = reply else {
            panic!("expected a committed compression");
        };
        let mut snapshot = serde_json::from_value::<super::Snapshot>(json!({
            "session_id": "s", "stored_session_id": "s", "revision": 8, "execution_generation": 3,
            "running": false, "authority_epoch": 1, "replay_epoch": "1", "last_sequence": 7,
            "subscription_id": "new-subscription", "info": {}
        }))
        .unwrap();
        assert!(receipt.matches_snapshot(&snapshot));
        snapshot.running = true;
        assert!(!receipt.matches_snapshot(&snapshot));
        snapshot.running = false;
        snapshot.revision = Some(7);
        assert!(!receipt.matches_snapshot(&snapshot));
    }

    #[test]
    fn a_compression_noop_preserves_the_owners_reason() {
        let reply = serde_json::from_value::<super::CompressionReply>(json!({
            "status": "noop", "summary": {"headline": "Compression aborted", "note": "Summarizer unavailable"},
        }))
        .unwrap();
        assert!(matches!(reply, super::CompressionReply::Unchanged(r)
            if r.summary.note.as_deref() == Some("Summarizer unavailable")));
    }

    #[test]
    fn a_reset_with_nothing_to_reset_is_unchanged() {
        let reply = decode(
            json!({"session_id": "s", "operation": "model", "status": "noop",
            "model": "m", "note": "Already on m"}),
        );
        assert!(
            matches!(reply, ModelReply::Unchanged(n) if n.note.as_deref() == Some("Already on m"))
        );
    }
}

#[cfg(test)]
mod shared_home_tests {
    use super::*;

    #[test]
    fn home_resolves_over_resume_with_only_an_optional_migration_candidate() {
        let request = ResumeHome {
            session_id: "old-local-home".into(),
            home: true,
            display_projection: true,
            display_only: true,
            include_inventory: false,
            omit_messages: false,
        };
        assert_eq!(ResumeHome::NAME, "session.resume");
        let value = serde_json::to_value(request).unwrap();
        assert_eq!(value["home"], true);
        assert_eq!(value["session_id"], "old-local-home");
        assert!(value.get("request_id").is_none());
        // An owner without paged transcripts gets the request it always did.
        assert!(value.get("omit_messages").is_none());
    }

    #[test]
    fn a_transcript_page_keeps_the_rows_a_resume_would_have_sent() {
        let page: TranscriptPage = serde_json::from_value(serde_json::json!({
            "session_id": "s", "available": true, "next_cursor": "older",
            "rows": [
                {"row_id": 1, "row_kind": "compaction", "role": "user", "content": "summary"},
                {"row_id": 2, "row_kind": "message", "role": "user", "content": "hi"},
                {"row_id": 3, "role": "assistant", "content": "", "display_kind": "home_thread_boundary"},
                {"row_id": 4, "role": "assistant", "content": "hello"}
            ]
        }))
        .unwrap();
        assert_eq!(page.next_cursor.as_deref(), Some("older"));
        assert!(!page.reset);
        let ids: Vec<_> = page.messages().iter().map(|row| row.row_id).collect();
        assert_eq!(ids, [Some(2), Some(4)]);
    }

    #[test]
    fn subagent_lineage_is_optional_on_session_info() {
        let info: SessionInfo = serde_json::from_value(serde_json::json!({
            "source": "subagent", "parent_session_id": "p1", "parent_title": "Release notes"
        }))
        .unwrap();
        assert_eq!(info.source.as_deref(), Some("subagent"));
        assert_eq!(info.parent_session_id.as_deref(), Some("p1"));
        assert_eq!(info.parent_title.as_deref(), Some("Release notes"));
        let older: SessionInfo =
            serde_json::from_value(serde_json::json!({"desktop_protocol": "hermes-gateway-v1"}))
                .unwrap();
        assert!(older.parent_session_id.is_none() && older.parent_title.is_none());
    }
}
