use super::{Recovery, Tile, Workspace};
use crate::{editor::Editor, theme};
use gpui::{AppContext, Context, Entity};
use hermes_desktop_gpui::drafts::{SavedWorkspace, State, Store, TileDraft, text_worth_saving};
use hermes_desktop_gpui::workspace_lifecycle::Submission;
use std::{collections::BTreeSet, time::Duration};

impl Workspace {
    pub(super) fn watch_draft(draft: &Entity<Editor>, cx: &mut Context<Self>) {
        let ready = |editor: &Editor| editor.has_content && !editor.is_composing();
        let mut has_content = ready(draft.read(cx));
        cx.observe(draft, move |app, draft, cx| {
            let current = ready(draft.read(cx));
            if current != has_content {
                has_content = current;
                cx.notify();
            }
            app.adopt_pasted_images(&draft, cx);
            app.slash_changed(&draft, cx);
            app.suggestion_changed(&draft, cx);
            // Only the editor repaints per keystroke: notifying the workspace would
            // re-lay out the whole transcript on every character typed.
            app.schedule_save(cx);
        })
        .detach();
    }

    pub(super) fn restore_workspace_state(&mut self, cx: &mut Context<Self>) {
        if self.state_store.is_some() {
            return;
        }
        let (Some(directory), Some(scope)) = (&self.state_dir, self.prompt_scope()) else {
            return;
        };
        let directory = directory.clone();
        self.restore_recovery(&directory, &scope);
        // A different machine/profile starts with only its own persisted catalog.
        // Reconnects keep the existing store and return above.
        self.models.catalog = None;
        self.models.selections.clear();
        self.models.favorites.clear();
        self.models.pins.clear();
        let mut store = Store::new(&directory, &scope);
        let state = match store.load() {
            Ok(state) => state,
            Err(_) => {
                self.report_error("Saved native workspace could not be read".into());
                return;
            }
        };
        self.state_store = Some(store);
        let Some(state) = state else {
            return;
        };
        self.home.saved = state.home;
        self.home.restored = true;
        let (permille, hidden) = (self.home.saved.pane_permille, self.home.saved.pane_hidden);
        self.home.overview.split.remember(permille, hidden);
        self.models.selections = state.model_choices;
        self.models.favorites = state.favorite_models;
        self.models.pins = state.pinned_subscriptions;
        self.models.catalog = state.model_catalog.map(Ok);
        self.welcome_seen = state.welcome_seen;
        self.chrome.usage_offer = state.usage_offer;
        self.boards.remember(state.board);
        let mut ids = BTreeSet::new();
        let mut saved_tiles = state.tiles.into_iter();
        let tiles = saved_tiles
            .by_ref()
            .take(16)
            .filter(|tile| {
                tile.key > 0
                    && tile.key < u64::MAX
                    && tile.text.len() <= 64 * 1024
                    && ids.insert(tile.key)
            })
            .map(|saved| Self::restore_tile(saved, cx))
            .collect::<Vec<_>>();
        if let Some(first) = tiles.first() {
            self.active = if ids.contains(&state.active) {
                state.active
            } else {
                first.key
            };
            self.tabs = tiles;
        }
        // Preserve unsent text and waiting messages of chats past the 16 that reopen.
        self.parked_drafts = saved_tiles
            .filter(TileDraft::kept_past_limit)
            .chain(state.parked)
            .take(32)
            .filter(|tile| {
                tile.key > 0
                    && tile.key < u64::MAX
                    && tile.text.len() <= 64 * 1024
                    && ids.insert(tile.key)
            })
            .collect();
        // An unsent linked chat can have a draft but no durable gateway ID.
        // Keep its local link only while the associated draft still exists.
        self.home
            .saved
            .threads
            .retain(|thread| thread.session.is_some() || ids.contains(&thread.key));
        if self.home.saved.session.is_none()
            && self.home.saved.key.is_some_and(|key| !ids.contains(&key))
        {
            self.home.saved.key = None;
        }
        self.next_tile = *ids.last().unwrap_or(&self.next_tile);
        self.sidebar_width = state
            .sidebar_width
            .clamp(theme::SIDEBAR_MIN, theme::SIDEBAR_MAX);
        self.tiling.preferences = state.tiling_preferences;
        if self.tiling.preferences.layouts.is_empty() {
            self.tiling.preferences.layouts = hermes_desktop_gpui::tiling::Layout::ALL.to_vec();
        }
        self.tiling.layout = if self.tiling.preferences.layouts.contains(&state.layout) {
            state.layout
        } else {
            self.tiling.preferences.layouts[0]
        };
        self.tiling.flipped = state.flipped;
        self.sidebar = state.sidebar_open;
        self.shell.sidebar_motion = hermes_desktop_gpui::sidebar_motion::Motion::new(self.sidebar);
        self.tiling.master_ratio = state.master_ratio.clamp(0.15, 0.85);
        self.tiling.workspaces = state.workspaces;
    }

    pub(super) fn restore_tile(mut saved: TileDraft, cx: &mut Context<Self>) -> Tile {
        let reclaimed = saved.reclaim_unuploaded();
        let mut tile = Tile::new(saved.key, cx);
        tile.title = saved.title;
        tile.stored = saved.stored;
        tile.draft_effort = saved.reasoning;
        tile.draft_model = saved.model;
        tile.subscription_pinned = saved.subscription_pinned;
        tile.outbox = saved.outbox;
        if let Some(reclaimed) = reclaimed {
            tile.notice = Some("Attachments did not finish uploading · attach them again".into());
            if !reclaimed.conclave.is_empty() {
                super::outbox::restore_images(&mut tile, &reclaimed.conclave);
                tile.park_conclave_images(cx);
            }
            super::outbox::restore_images(&mut tile, &reclaimed.main);
        }
        tile.optimistic = saved.optimistic.map(|mut send| {
            send.restore();
            send
        });
        let resending = tile.optimistic.as_ref().is_some_and(|send| send.waiting());
        if !saved.create_id.is_empty() {
            tile.create_id = saved.create_id;
            tile.create_pending = saved.create_pending && tile.stored.is_none();
        }
        if let Some(text) = saved.unsettled.filter(|_| !resending) {
            tile.transition_submission(Submission::Recovery(Recovery {
                text,
                uncertain: true,
            }));
        }
        tile.draft.update(cx, |editor, cx| {
            editor.expanded = saved.expanded;
            editor.set_text(saved.text, cx);
        });
        Self::watch_draft(&tile.draft, cx);
        if !saved.conclave_text.is_empty() {
            let state = tile.home_views(cx);
            state
                .draft
                .update(cx, |editor, cx| editor.set_text(saved.conclave_text, cx));
            Self::watch_draft(&state.draft, cx);
        }
        tile
    }

    pub fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.sidebar_width_dirty) {
            self.save_ui_settings(cx);
        }
        if self.state_store.is_none() {
            return;
        }
        let timer = cx.background_executor().timer(Duration::from_millis(200));
        self.save_task = Some(cx.spawn(async move |app, cx| {
            timer.await;
            let _ = app.update(cx, |app, cx| app.persist_workspace(cx));
        }));
    }

    pub(crate) fn save_workspace_for_restart(&mut self, cx: &mut Context<Self>) -> bool {
        self.capture_board_body(cx);
        if self.state_store.is_none()
            && (self.parked_drafts.iter().any(TileDraft::worth_saving)
                || !self.boards.memory().drafts.is_empty()
                || self
                    .tabs
                    .iter()
                    .chain(&self.closing)
                    .any(|tile| Self::needs_parking(tile, cx)))
        {
            return false;
        }
        self.persist_workspace_now(cx)
    }

    /// Saves and waits for the disk: for a step that leaves this workspace behind.
    pub fn persist_workspace_now(&mut self, cx: &mut Context<Self>) -> bool {
        self.persist_workspace(cx)
            && self
                .state_store
                .as_mut()
                .is_none_or(|store| store.settle().is_ok())
    }

    pub fn persist_workspace(&mut self, cx: &mut Context<Self>) -> bool {
        if self.state_store.is_none() {
            return true;
        }
        // The board's own chat is not a layout tile: its unsent words are parked
        // for that chat, and the workspace keeps the active chat the board set aside.
        let mut parked = self.parked_drafts.clone();
        parked.extend(self.board_parked_drafts(cx));
        // A tile closed mid-send is saved as a draft until its reply lands.
        parked.extend(self.closing.iter().map(|tile| Self::draft_values(tile, cx)));
        let state = State {
            active: self.persisted_active(),
            home: self.home.saved.clone(),
            model_choices: self.models.selections.clone(),
            model_catalog: self
                .models
                .catalog
                .as_ref()
                .and_then(|v| v.as_ref().ok())
                .cloned(),
            favorite_models: self.models.favorites.clone(),
            pinned_subscriptions: self.models.pins.clone(),
            layout: self.tiling.layout,
            flipped: self.tiling.flipped,
            sidebar_width: self.sidebar_width,
            sidebar_open: self.sidebar,
            master_ratio: self.tiling.master_ratio,
            tiling_preferences: self.tiling.preferences.clone(),
            workspaces: self.tiling.workspaces.clone(),
            welcome_seen: self.welcome_seen,
            usage_offer: self.chrome.usage_offer,
            tiles: self
                .tabs
                .iter()
                .filter(|tile| !self.is_board_tile(tile.key))
                .map(|tile| Self::draft_values(tile, cx))
                .collect(),
            parked,
            board: self.boards.memory(),
        };
        let store = self.state_store.as_mut().expect("checked above");
        if store.save(state).is_err() {
            self.report_error("Native workspace could not be saved".into());
            cx.notify();
            return false;
        }
        true
    }

    pub(super) fn holds_attachments(tile: &Tile) -> bool {
        !tile.images.is_empty() || tile.staging || tile.picking_attachments
    }

    /// The composer's text is worth saving once the tile is gone (`drafts::text_worth_saving`).
    pub(super) fn draft_worth_saving(tile: &Tile, cx: &gpui::App) -> bool {
        text_worth_saving(&tile.draft.read(cx).text, Self::holds_attachments(tile))
    }

    pub(super) fn draft_values(tile: &Tile, cx: &gpui::App) -> TileDraft {
        let editor = tile.main_draft().read(cx);
        let unsettled = tile
            .submission
            .pending()
            .map(|sent| sent.text.clone())
            .or_else(|| {
                tile.submission
                    .recovery()
                    .map(|recovery| recovery.text.clone())
            })
            .or_else(|| {
                tile.optimistic
                    .as_ref()
                    .filter(|send| send.visible())
                    .map(|send| send.text.clone())
            });
        TileDraft {
            key: tile.key,
            create_id: tile.create_id.clone(),
            create_pending: tile.create_pending,
            stored: tile.stored.clone(),
            title: tile.title.clone(),
            text: editor.text.clone(),
            expanded: editor.expanded,
            conclave_text: tile
                .conclave_draft()
                .map(|draft| draft.read(cx).text.clone())
                .unwrap_or_default(),
            reasoning: tile.draft_effort,
            model: tile
                .model_rollback
                .as_ref()
                .map_or_else(|| tile.draft_model.clone(), |(choice, _)| choice.clone()),
            subscription_pinned: tile
                .model_rollback
                .as_ref()
                .map_or(tile.subscription_pinned, |(_, pin)| *pin),
            unsettled,
            optimistic: tile
                .optimistic
                .as_ref()
                .filter(|send| send.visible())
                .cloned(),
            outbox: tile.outbox.clone(),
            board: false,
            attachments: Self::holds_attachments(tile),
        }
    }

    pub(super) fn load_workspace_names(&mut self, cx: &mut Context<Self>) {
        self.tiling.workspace_names = self
            .tiling
            .workspaces
            .iter()
            .map(|saved| {
                let input = cx.new(|cx| {
                    let mut editor = Editor::new(cx, "Workspace name", true);
                    editor.set_text(saved.name.clone(), cx);
                    editor
                });
                cx.observe(&input, |app, input, cx| {
                    let name = input.read(cx).text.trim().to_owned();
                    if !name.is_empty()
                        && let Some(index) = app
                            .tiling
                            .workspace_names
                            .iter()
                            .position(|editor| editor == &input)
                        && let Some(saved) = app.tiling.workspaces.get_mut(index)
                        && saved.name != name
                    {
                        saved.name = name;
                        app.schedule_save(cx);
                    }
                })
                .detach();
                input
            })
            .collect();
    }

    pub fn save_workspace(&mut self, cx: &mut Context<Self>) {
        let mut name = "Workspace".to_string();
        let mut suffix = 2;
        while self
            .tiling
            .workspaces
            .iter()
            .any(|saved| saved.name == name)
        {
            name = format!("Workspace {suffix}");
            suffix += 1;
        }
        if let Some(saved) = self.workspace_snapshot(name) {
            self.tiling.workspaces.push(saved);
            self.load_workspace_names(cx);
            self.schedule_save(cx);
            cx.notify();
        }
    }

    pub fn update_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(saved) = self.tiling.workspaces.get(index)
            && let Some(snapshot) = self.workspace_snapshot(saved.name.clone())
        {
            self.tiling.workspaces[index] = snapshot;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    pub fn delete_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.tiling.workspaces.len() {
            self.tiling.workspaces.remove(index);
            self.tiling.workspace_names.remove(index);
            self.schedule_save(cx);
            cx.notify();
        }
    }

    fn workspace_snapshot(&self, name: String) -> Option<SavedWorkspace> {
        let sessions = self
            .tabs
            .iter()
            .filter(|tile| !self.is_board_tile(tile.key))
            .filter_map(|tile| tile.stored.clone())
            .collect::<Vec<_>>();
        (!sessions.is_empty()).then_some(SavedWorkspace {
            name,
            sessions,
            layout: self.tiling.layout,
            flipped: self.tiling.flipped,
            master_ratio: self.tiling.master_ratio,
        })
    }

    pub fn restore_saved_layout(
        &mut self,
        index: usize,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.tiling.workspaces.get(index).cloned() else {
            return;
        };
        self.close_board(window, cx);
        if self.tiling.preferences.layouts.contains(&saved.layout) {
            self.tiling.layout = saved.layout;
        }
        self.tiling.flipped = saved.flipped;
        self.tiling.master_ratio = saved.master_ratio;
        let mut front = Vec::new();
        for sid in saved.sessions {
            let already_in_layout = self
                .tabs
                .iter()
                .any(|tile| !self.is_board_tile(tile.key) && tile.stored.as_deref() == Some(&sid));
            if already_in_layout || self.layout_count() < 16 {
                let key = self.stored_tile(sid, "New chat".into(), cx);
                self.claim_retired_tile(key);
                front.push(key);
            }
        }
        self.tabs.sort_by_key(|tile| {
            front
                .iter()
                .position(|key| *key == tile.key)
                .unwrap_or(usize::MAX)
        });
        self.tiling.fullscreen = None;
        if let Some(key) = front.first() {
            self.select(*key, window, cx);
        } else {
            self.dismiss(window, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }
}

impl Workspace {
    fn adopt_pasted_images(&mut self, draft: &Entity<Editor>, cx: &mut Context<Self>) {
        let (pasted, paths, paste_file_list) = draft.update(cx, |editor, _| {
            (
                std::mem::take(&mut editor.pasted),
                std::mem::take(&mut editor.pasted_paths),
                std::mem::take(&mut editor.paste_file_list),
            )
        });
        if pasted.is_empty() && paths.is_empty() && !paste_file_list {
            return;
        }
        let Some(tile) = self.tabs.iter_mut().find(|tile| tile.draft == *draft) else {
            return;
        };
        for (ext, bytes) in pasted {
            if bytes.len() > MAX_PASTED_IMAGE || tile.images.len() >= MAX_PASTED_IMAGES {
                tile.notice = Some("Image is too large or too many images are attached".into());
                continue;
            }
            tile.next_image += 1;
            tile.images.push(crate::workspace::PastedImage {
                id: tile.next_image,
                ext,
                preview: crate::workspace::PastedImage::preview_of(ext, &bytes),
                duration_s: None,
                bytes,
                staged: None,
                name: format!("Pasted image.{}", ext),
                reference: None,
                error: None,
                uploading: false,
                source: None,
            });
        }
        let key = tile.key;
        if !paths.is_empty() {
            self.attach_paths(key, paths, cx);
        } else if paste_file_list {
            self.paste_native_files(key, cx);
        }
        cx.notify();
    }
}

const MAX_PASTED_IMAGE: usize = 8 * 1024 * 1024;
const MAX_PASTED_IMAGES: usize = 8;
