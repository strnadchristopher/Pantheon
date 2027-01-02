pub mod agent_avatar;
pub mod agent_mentions;
pub mod agent_messages;
pub mod backend_update;
pub mod conclave;
pub mod frontend_switch;
pub mod gateway;
mod local_attach;
pub mod local_runtime;
pub mod machines;
pub mod main_chat;
pub mod native_update;
pub mod notifications;
#[cfg(feature = "desktop")]
pub mod os_notice;
pub mod remote;
pub mod whats_new;
pub mod window_chrome;
pub mod windows_identity;
pub mod wire;
pub mod work;
pub mod workflow_reads;

pub mod clock;
pub mod closed_chats;
pub mod drafts;
pub mod error_log;
pub mod freeze_log;
pub mod saved_pages;
pub mod saves;
pub mod tiling;

pub mod approvals;
pub mod card_ref;
pub mod chat_files;
pub mod frame_stats;
pub mod kpi;
pub mod landing;
pub mod live_progress;
pub mod markdown;
pub mod message_reactions;
pub mod model_catalog;
pub mod model_routing;
pub mod mvp;
pub mod oracle_attention;
pub mod oracle_overview;
pub mod oracle_steps;
pub mod project_board;
pub mod project_manager;
pub mod quota_view;
pub mod reveal;
pub mod rfb;
pub mod routines;
pub mod session_ref;
pub mod sidebar_groups;
pub mod sidebar_motion;

pub mod transcript;
pub mod ui_settings;

pub mod workspace_lifecycle;

pub mod native_inventory_sync;
pub mod native_plugins;

pub mod activity_state;
pub mod activity_summary;
pub mod artifact_media;
pub mod dictation;
pub mod goal_status;
pub mod voice;
pub mod voice_io;

pub mod busy_attachments;
pub mod card_motion;
pub mod delivery;
pub mod optimistic_send;
pub mod pane_motion;
pub mod praxis;
pub mod prompt_history;
pub mod stt_settings;
pub mod usage_hold;
pub mod user_device;
pub mod user_echo;
pub mod user_images;

pub mod artifacts;
pub mod avatar_choice;
pub mod context_usage;
pub mod credentials;
pub mod daily_results;
pub mod fleet;
pub mod next_prompt;
pub mod recovery;
