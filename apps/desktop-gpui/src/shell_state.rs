//! Shell-owned workspace state: the window look (appearance, transparency,
//! blur) and the archived-chats list. Lives under `workspace` so it can use
//! the workspace's request plumbing without widening it.
use super::{Operation, Workspace};
use crate::{theme::ArchieColors, workspace::Theme};
use gpui::{Context, Window, WindowBackgroundAppearance};
use hermes_desktop_gpui::{
    gateway::Reply,
    ui_settings::{Appearance, WindowLook},
    wire::{Method, SessionPage, SessionRow},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct Shell {
    applied_background: Option<WindowBackgroundAppearance>,
    /// Walglass was chosen but its palette file is missing or invalid, so
    /// the dark palette stands in.
    pub(crate) walglass_missing: bool,
    pub(crate) dragging_transparency: bool,
    pub(crate) archived: Archived,
    /// Set each frame: the sidebar is docked beside the stage.
    pub(crate) sidebar_docked: bool,
    /// The left sidebar's open/close travel (`sidebar_ui::advance_sidebar`).
    pub(crate) sidebar_motion: hermes_desktop_gpui::sidebar_motion::Motion,
    /// Set each frame: where the open sidebar goes at this window width…
    pub(crate) sidebar_placement: Option<hermes_desktop_gpui::sidebar_motion::Placement>,
    /// …and how much of it is showing right now (its animated width).
    pub(crate) sidebar_shown: f32,
    /// The sidebar is still sliding.
    pub(crate) sidebar_moving: bool,
    /// Chat rows gliding to a new place in the sidebar (`project_board_motion`).
    pub(crate) row_motion:
        std::rc::Rc<std::cell::RefCell<hermes_desktop_gpui::card_motion::CardMotion>>,
    /// The last frame drew the sidebar's chat rows.
    pub(crate) rows_drawn: std::cell::Cell<bool>,
    /// The tile at the stage's top-left corner, whose header carries the
    /// sidebar button while the sidebar is hidden.
    pub(crate) leading_tile: std::cell::Cell<Option<u64>>,
    /// Layout computed with this frame's dock widths and viewport.
    pub(crate) pane_layout: Option<(
        hermes_desktop_gpui::tiling::Node,
        hermes_desktop_gpui::tiling::Area,
    )>,
    pub(crate) pane_reflow: hermes_desktop_gpui::pane_motion::Reflow,
    pub(crate) auto_archive: AutoArchive,
}

/// "Auto Archive Inactive Chats" lives in the profile config
/// (`sessions.auto_archive`, read by the backend's retention sweep). An older
/// gateway that can't read the key leaves the switch on `UiSettings`.
#[derive(Default)]
pub(crate) struct AutoArchive {
    /// `None` until `config.get` answers; `Some(false)` after it refused.
    pub(crate) supported: Option<bool>,
    /// The config's value, once read.
    pub(crate) value: Option<bool>,
    pub(crate) reading: bool,
    /// A `config.set` chain is in flight.
    pub(crate) saving: bool,
}

#[derive(Default)]
pub(crate) struct Archived {
    /// `None` until the gateway has answered an `archived:"only"` list. An
    /// older gateway that rejects the parameter hides the entry for good.
    pub(crate) supported: Option<bool>,
    pub(crate) open: bool,
    pub(crate) rows: Vec<SessionRow>,
    pub(crate) cursor: Option<String>,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    /// Session ids with an archive/unarchive request in flight.
    pub(crate) busy: BTreeSet<String>,
}

pub(crate) enum ShellOp {
    ListArchived {
        append: bool,
    },
    Archive {
        session_id: String,
        archived: bool,
    },
    ReadAutoArchive,
    /// One write of the toggle chain: `rest` follows on success, and
    /// `previous` is shown again if any step fails.
    WriteAutoArchive {
        rest: Vec<ConfigSet>,
        previous: bool,
    },
}

const AUTO_ARCHIVE: &str = "sessions.auto_archive";
const AUTO_ARCHIVE_DAYS: &str = "sessions.auto_archive_days";

#[derive(Debug, Serialize)]
struct ConfigGet {
    key: &'static str,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ConfigValue {
    #[serde(default)]
    value: serde_json::Value,
}

impl Method for ConfigGet {
    const NAME: &'static str = "config.get";
    type Reply = ConfigValue;
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ConfigSet {
    key: &'static str,
    value: serde_json::Value,
}

impl Method for ConfigSet {
    const NAME: &'static str = "config.set";
    type Reply = serde_json::Value;
}

/// On: enable, then archive after one day. Off: only disable (the day count
/// stays for whoever turns it on again).
fn auto_archive_writes(on: bool) -> Vec<ConfigSet> {
    let mut writes = vec![ConfigSet {
        key: AUTO_ARCHIVE,
        value: on.into(),
    }];
    if on {
        writes.push(ConfigSet {
            key: AUTO_ARCHIVE_DAYS,
            value: 1.into(),
        });
    }
    writes
}

/// Config values arrive as JSON booleans; tolerate the word forms too.
fn config_bool(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(on) => Some(*on),
        serde_json::Value::Number(n) => n.as_f64().map(|n| n != 0.),
        serde_json::Value::String(word) => match word.trim().to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" | "1" => Some(true),
            "false" | "off" | "no" | "0" | "" => Some(false),
            _ => None,
        },
        serde_json::Value::Null => Some(false),
        _ => None,
    }
}

#[derive(Debug, Serialize)]
struct ListArchived {
    scope: &'static str,
    picker: bool,
    chats_only: bool,
    archived: &'static str,
    limit: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    compact: bool,
}

impl Method for ListArchived {
    const NAME: &'static str = "session.list";
    type Reply = SessionPage;
}

#[derive(Debug, Serialize)]
struct ArchiveSession {
    session_id: String,
    archived: bool,
}

impl Method for ArchiveSession {
    const NAME: &'static str = "session.archive";
    type Reply = serde_json::Value;
}

/// A stored chat with neither a title nor any preview text: nothing a person
/// could recognise. The backend stops creating these; this hides old ones.
pub(crate) fn is_blank(row: &SessionRow) -> bool {
    let title = row.title.trim();
    (title.is_empty() || title.eq_ignore_ascii_case("untitled")) && row.preview.trim().is_empty()
}

pub(crate) fn session_id(row: &SessionRow) -> String {
    row.resolved_id
        .clone()
        .unwrap_or_else(|| row.session_id.clone())
}

impl Workspace {
    /// Fixture observation of the shell's own state.
    pub(crate) fn shell_observation(&self) -> serde_json::Value {
        let look = self.ui_settings.look();
        let archived = &self.shell.archived;
        serde_json::json!({
            "appearance": look.appearance.label(),
            "transparent": look.transparent,
            "blur": look.blur,
            "background": format!("{:?}", self.window_background()),
            "backdrop": look.backdrop.label(),
            "backdropVeil": look.backdrop_veil,
            "walglassTransparency": look.walglass_transparency,
            "walglassMissing": self.shell.walglass_missing,
            "autoArchive": self.auto_archive_on(),
            "autoArchiveConfig": self.shell.auto_archive.supported,
            "archivedSupported": archived.supported,
            "archivedOpen": archived.open,
            "archivedRows": archived.rows.iter().map(session_id).collect::<Vec<_>>(),
            "archivedLoading": archived.loading,
            "sidebarRows": self.rows.iter().filter(|row| !is_blank(row)).count(),
            "blankRowsHidden": self.rows.iter().filter(|row| is_blank(row)).count(),
            "sidebarOpen": self.shell.sidebar_motion.open(),
            "sidebarShown": self.shell.sidebar_shown,
            "sidebarMoving": self.shell.sidebar_moving,
            "sidebarPushes": self.shell.sidebar_placement.is_some_and(|p| p.pushes()),
        })
    }

    /// The cached look for the first frame, before the gateway answers.
    pub(crate) fn adopt_cached_look(&mut self) {
        let look = WindowLook::load(self.state_dir.as_deref());
        self.ui_settings.set_look(look);
        self.apply_look();
    }

    /// The profile's saved look arrived (or a write echoed it back).
    pub(crate) fn adopt_saved_look(&mut self) {
        self.apply_look();
        self.ui_settings.look().store(self.state_dir.as_deref());
    }

    fn apply_look(&mut self) {
        let look = self.ui_settings.look();
        self.theme = match look.appearance {
            Appearance::Light => Theme::Light,
            Appearance::Dark | Appearance::Walglass => Theme::Dark,
        };
        let walglass = look.appearance == Appearance::Walglass;
        // Re-read on every selection so a regenerated wallpaper palette applies.
        self.archie = walglass.then(ArchieColors::load).flatten();
        self.shell.walglass_missing = walglass && self.archie.is_none();
    }

    /// Dragging changes only alpha. Avoid re-reading the wallpaper on each step.
    pub(crate) fn set_transparency(&mut self, level: u8, cx: &mut Context<Self>) {
        if self.ui_settings.walglass_transparency != level {
            self.ui_settings.walglass_transparency = level;
            self.ui_settings.look().store(self.state_dir.as_deref());
            self.save_ui_settings(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_look(&mut self, look: WindowLook, cx: &mut Context<Self>) {
        self.ui_settings.set_look(look);
        self.apply_look();
        look.store(self.state_dir.as_deref());
        self.save_ui_settings(cx);
        cx.notify();
    }

    /// What the switch shows: the profile config when this gateway exposes
    /// it, otherwise the local UiSettings stand-in.
    pub(crate) fn auto_archive_on(&self) -> bool {
        let auto = &self.shell.auto_archive;
        match (auto.supported, auto.value) {
            (Some(true), Some(on)) => on,
            _ => self.ui_settings.auto_archive_inactive,
        }
    }

    /// Read `sessions.auto_archive` (on connect and whenever Settings opens).
    pub(crate) fn read_auto_archive(&mut self, cx: &mut Context<Self>) {
        let auto = &self.shell.auto_archive;
        if auto.reading || auto.saving || auto.supported == Some(false) {
            return;
        }
        self.shell.auto_archive.reading = self.call(
            Operation::Shell(ShellOp::ReadAutoArchive),
            ConfigGet { key: AUTO_ARCHIVE },
            cx,
        );
    }

    pub(crate) fn set_auto_archive(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.shell.auto_archive.supported != Some(true) {
            self.ui_settings.auto_archive_inactive = on;
            self.save_ui_settings(cx);
            cx.notify();
            return;
        }
        if self.shell.auto_archive.saving {
            return;
        }
        let previous = self.auto_archive_on();
        self.shell.auto_archive.value = Some(on);
        self.write_auto_archive(auto_archive_writes(on), previous, cx);
        cx.notify();
    }

    fn write_auto_archive(
        &mut self,
        mut writes: Vec<ConfigSet>,
        previous: bool,
        cx: &mut Context<Self>,
    ) {
        if writes.is_empty() {
            self.shell.auto_archive.saving = false;
            return;
        }
        let first = writes.remove(0);
        let sent = self.call(
            Operation::Shell(ShellOp::WriteAutoArchive {
                rest: writes,
                previous,
            }),
            first,
            cx,
        );
        self.shell.auto_archive.saving = sent;
        if !sent {
            self.shell.auto_archive.value = Some(previous);
            self.report_error("Gateway disconnected".into());
        }
    }

    pub(crate) fn window_background(&self) -> WindowBackgroundAppearance {
        let look = self.ui_settings.look();
        // A painting fills the window: nothing behind it needs compositing.
        if look.backdrop.artwork().is_some() && !self.classic {
            return WindowBackgroundAppearance::Opaque;
        }
        match (look.transparent, look.blur) {
            (false, _) => WindowBackgroundAppearance::Opaque,
            (true, false) => WindowBackgroundAppearance::Transparent,
            (true, true) => WindowBackgroundAppearance::Blurred,
        }
    }

    /// Called every frame; only talks to the platform when the look changed.
    pub(crate) fn sync_window_background(&mut self, window: &mut Window) {
        let wanted = self.window_background();
        if self.shell.applied_background != Some(wanted) {
            window.set_background_appearance(wanted);
            self.shell.applied_background = Some(wanted);
        }
    }

    /// After the first page of the sidebar list: learn whether this gateway
    /// can list archived chats, without showing anything if it can't.
    pub(crate) fn probe_archived(&mut self, cx: &mut Context<Self>) {
        if self.shell.archived.supported.is_none() && !self.shell.archived.loading {
            self.list_archived(false, cx);
        }
    }

    pub(crate) fn list_archived(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.shell.archived.loading || self.shell.archived.supported == Some(false) {
            return;
        }
        let cursor = if append {
            self.shell.archived.cursor.clone()
        } else {
            None
        };
        self.shell.archived.error = None;
        self.shell.archived.loading = self.call(
            Operation::Shell(ShellOp::ListArchived { append }),
            ListArchived {
                scope: "stored",
                picker: true,
                chats_only: true,
                archived: "only",
                limit: 80,
                cursor,
                compact: self.compact_wire_supported(),
            },
            cx,
        );
        cx.notify();
    }

    pub(crate) fn open_archived(&mut self, open: bool, cx: &mut Context<Self>) {
        self.shell.archived.open = open;
        if open {
            self.list_archived(false, cx);
        }
        cx.notify();
    }

    pub(crate) fn archive_session(
        &mut self,
        session_id: String,
        archived: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.shell.archived.busy.insert(session_id.clone()) {
            return;
        }
        let sent = self.call(
            Operation::Shell(ShellOp::Archive {
                session_id: session_id.clone(),
                archived,
            }),
            ArchiveSession {
                session_id: session_id.clone(),
                archived,
            },
            cx,
        );
        if !sent {
            self.shell.archived.busy.remove(&session_id);
            self.report_error("Gateway disconnected".into());
        }
        cx.notify();
    }

    pub(super) fn finish_shell(&mut self, op: ShellOp, reply: Reply, cx: &mut Context<Self>) {
        match op {
            ShellOp::ReadAutoArchive => {
                let auto = &mut self.shell.auto_archive;
                auto.reading = false;
                match reply.decode::<ConfigGet>() {
                    Ok(answer) => match config_bool(&answer.value) {
                        Some(on) => {
                            auto.supported = Some(true);
                            // A read that lands mid-save must not undo the toggle.
                            if !auto.saving {
                                auto.value = Some(on);
                            }
                        }
                        None => auto.supported = Some(false),
                    },
                    // An older gateway has no such key: quietly stay local.
                    Err(_) if auto.supported.is_none() => auto.supported = Some(false),
                    // A transient failure after a good read keeps the last value.
                    Err(_) => {}
                }
            }
            ShellOp::WriteAutoArchive { rest, previous } => match reply.decode::<ConfigSet>() {
                Ok(_) => self.write_auto_archive(rest, previous, cx),
                Err(reason) => {
                    self.shell.auto_archive.saving = false;
                    self.shell.auto_archive.value = Some(previous);
                    self.report_error(format!("Could not change Auto Archive: {reason}"));
                }
            },
            ShellOp::ListArchived { append } => {
                let archived = &mut self.shell.archived;
                archived.loading = false;
                match reply.decode::<ListArchived>() {
                    Ok(mut page) => {
                        archived.supported = Some(true);
                        if !append {
                            archived.rows.clear();
                        }
                        page.sessions.retain(|row| {
                            row.is_chat()
                                && !is_blank(row)
                                && !archived
                                    .rows
                                    .iter()
                                    .any(|existing| existing.session_id == row.session_id)
                        });
                        archived.rows.extend(page.sessions);
                        archived.cursor = page.next_cursor;
                    }
                    // A gateway that doesn't know `archived` refuses the
                    // first probe: hide the entry instead of showing an error.
                    Err(_) if archived.supported.is_none() => {
                        archived.supported = Some(false);
                        archived.open = false;
                    }
                    Err(reason) => archived.error = Some(reason),
                }
            }
            ShellOp::Archive {
                session_id,
                archived,
            } => {
                self.shell.archived.busy.remove(&session_id);
                match reply.decode::<ArchiveSession>() {
                    Ok(_) => {
                        let same = |row: &SessionRow| {
                            row.session_id == session_id
                                || row.resolved_id.as_deref() == Some(session_id.as_str())
                        };
                        if archived {
                            if let Some(index) = self.rows.iter().position(same) {
                                let row = self.rows.remove(index);
                                self.shell.archived.rows.insert(0, row);
                            }
                            self.shell.archived.supported.get_or_insert(true);
                        } else if let Some(index) = self.shell.archived.rows.iter().position(same) {
                            self.shell.archived.rows.remove(index);
                        }
                        self.refresh_list(false, cx);
                    }
                    Err(reason) => {
                        self.report_error(format!(
                            "Could not {} the chat: {reason}",
                            if archived { "archive" } else { "restore" }
                        ));
                    }
                }
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, preview: &str) -> SessionRow {
        serde_json::from_value(serde_json::json!({
            "session_id": "s", "title": title, "preview": preview,
            "running": false, "resolved_id": null,
        }))
        .unwrap()
    }

    #[test]
    fn blank_rows_have_no_title_and_no_preview() {
        assert!(is_blank(&row("", "")));
        assert!(is_blank(&row("  ", "\n ")));
        assert!(is_blank(&row("Untitled", "")));
        assert!(!is_blank(&row("", "Fix the launcher")));
        assert!(!is_blank(&row("Plan Q1", "")));
        assert!(!is_blank(&row("Untitled", "a real first prompt")));
    }

    #[test]
    fn auto_archive_writes_the_profile_config() {
        let shapes = |on| {
            auto_archive_writes(on)
                .into_iter()
                .map(|write| serde_json::to_value(write).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shapes(true),
            vec![
                serde_json::json!({"key": "sessions.auto_archive", "value": true}),
                serde_json::json!({"key": "sessions.auto_archive_days", "value": 1}),
            ]
        );
        assert_eq!(
            shapes(false),
            vec![serde_json::json!({"key": "sessions.auto_archive", "value": false})]
        );
        assert_eq!(
            serde_json::to_value(ConfigGet { key: AUTO_ARCHIVE }).unwrap(),
            serde_json::json!({"key": "sessions.auto_archive"})
        );
        assert_eq!(ConfigGet::NAME, "config.get");
        assert_eq!(ConfigSet::NAME, "config.set");
    }

    #[test]
    fn auto_archive_reads_booleans_and_word_forms() {
        let read = |value| {
            let answer: ConfigValue = serde_json::from_value(
                serde_json::json!({"key": "sessions.auto_archive", "value": value}),
            )
            .unwrap();
            config_bool(&answer.value)
        };
        assert_eq!(read(serde_json::json!(true)), Some(true));
        assert_eq!(read(serde_json::json!(false)), Some(false));
        assert_eq!(read(serde_json::json!("on")), Some(true));
        assert_eq!(read(serde_json::json!(null)), Some(false));
        assert_eq!(read(serde_json::json!({"x": 1})), None);
    }

    #[test]
    fn archived_list_asks_only_for_archived_chats() {
        let params = serde_json::to_value(ListArchived {
            scope: "stored",
            picker: true,
            chats_only: true,
            archived: "only",
            limit: 80,
            cursor: None,
            compact: false,
        })
        .unwrap();
        assert_eq!(params["archived"], "only");
        assert!(params.get("cursor").is_none());
        let archive = serde_json::to_value(ArchiveSession {
            session_id: "s1".into(),
            archived: false,
        })
        .unwrap();
        assert_eq!(
            archive,
            serde_json::json!({"session_id": "s1", "archived": false})
        );
    }
}
