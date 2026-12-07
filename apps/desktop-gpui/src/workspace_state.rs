use super::{Recovery, Tile, Workspace};
use crate::{editor::Editor, theme};
use gpui::{Context, Entity};
use hermes_desktop_gpui::drafts::{SavedWorkspace, State, Store, TileDraft};
use std::{collections::BTreeSet, time::Duration};

impl Workspace {
    pub(super) fn watch_draft(draft: &Entity<Editor>, cx: &mut Context<Self>) {
        cx.observe(draft, |app, _, cx| {
            app.schedule_save(cx);
            cx.notify();
        })
        .detach();
    }

    pub(super) fn restore_workspace_state(&mut self, cx: &mut Context<Self>) {
        if self.state_store.is_some() {
            return;
        }
        let (Some(directory), Some(identity)) = (&self.state_dir, &self.identity) else {
            return;
        };
        let mut store = Store::new(directory, &identity.profile_id);
        let state = match store.load() {
            Ok(state) => state,
            Err(_) => {
                self.banner = Some("Saved native workspace could not be read".into());
                return;
            }
        };
        self.state_store = Some(store);
        let Some(state) = state else {
            return;
        };
        self.welcome_seen = state.welcome_seen;
        self.chrome.usage_offer = state.usage_offer;
        let mut ids = BTreeSet::new();
        let tiles = state
            .tiles
            .into_iter()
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
            self.next_tile = *ids.last().unwrap_or(&1);
            self.tabs = tiles;
        }
        self.parked_drafts = state
            .parked
            .into_iter()
            .take(32)
            .filter(|tile| {
                tile.key > 0
                    && tile.key < u64::MAX
                    && tile.text.len() <= 64 * 1024
                    && ids.insert(tile.key)
            })
            .collect();
        self.next_tile = *ids.last().unwrap_or(&self.next_tile);
        self.sidebar_width = state
            .sidebar_width
            .clamp(theme::SIDEBAR_MIN, theme::SIDEBAR_MAX);
        self.layout = state.layout;
        self.flipped = state.flipped;
        self.master_ratio = state.master_ratio.clamp(0.15, 0.85);
        self.workspaces = state.workspaces;
    }

    pub(super) fn restore_tile(saved: TileDraft, cx: &mut Context<Self>) -> Tile {
        let mut tile = Tile::new(saved.key, cx);
        tile.title = saved.title;
        tile.stored = saved.stored;
        tile.draft_effort = saved.reasoning;
        tile.draft_model = saved.model;
        if !saved.create_id.is_empty() {
            tile.create_id = saved.create_id;
        }
        tile.recovery = saved.unsettled.map(|text| Recovery {
            text,
            uncertain: true,
        });
        tile.draft.update(cx, |editor, cx| {
            editor.expanded = saved.expanded;
            editor.set_text(saved.text, cx);
        });
        Self::watch_draft(&tile.draft, cx);
        tile
    }

    pub fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.state_store.is_none() {
            return;
        }
        let timer = cx.background_executor().timer(Duration::from_millis(200));
        self.save_task = Some(cx.spawn(async move |app, cx| {
            timer.await;
            let _ = app.update(cx, |app, cx| app.flush_workspace(cx));
        }));
    }

    pub fn flush_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &mut self.state_store else {
            return;
        };
        let state = State {
            active: self.active,
            layout: self.layout,
            flipped: self.flipped,
            sidebar_width: self.sidebar_width,
            master_ratio: self.master_ratio,
            workspaces: self.workspaces.clone(),
            welcome_seen: self.welcome_seen,
            usage_offer: self.chrome.usage_offer,
            tiles: self
                .tabs
                .iter()
                .map(|tile| Self::draft_values(tile, cx))
                .collect(),
            parked: self.parked_drafts.clone(),
        };
        if store.save(state).is_err() {
            self.banner = Some("Native workspace could not be saved".into());
            cx.notify();
        }
    }

    pub(super) fn draft_values(tile: &Tile, cx: &gpui::App) -> TileDraft {
        let editor = tile.draft.read(cx);
        let unsettled = tile
            .sending
            .as_ref()
            .map(|sent| sent.text.clone())
            .or_else(|| tile.recovery.as_ref().map(|recovery| recovery.text.clone()));
        TileDraft {
            key: tile.key,
            create_id: tile.create_id.clone(),
            stored: tile.stored.clone(),
            title: tile.title.clone(),
            text: editor.text.clone(),
            expanded: editor.expanded,
            reasoning: tile.draft_effort,
            model: tile.draft_model.clone(),
            unsettled,
        }
    }

    pub fn save_workspace(&mut self, cx: &mut Context<Self>) {
        let sessions = self
            .tabs
            .iter()
            .filter_map(|tile| tile.stored.clone())
            .collect::<Vec<_>>();
        if sessions.is_empty() {
            return;
        }
        let mut name = "Workspace".to_string();
        let mut suffix = 2;
        while self.workspaces.iter().any(|saved| saved.name == name) {
            name = format!("Workspace {suffix}");
            suffix += 1;
        }
        self.workspaces.push(SavedWorkspace {
            name,
            sessions,
            layout: self.layout,
            flipped: self.flipped,
            master_ratio: self.master_ratio,
        });
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn restore_saved_layout(
        &mut self,
        index: usize,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.workspaces.get(index).cloned() else {
            return;
        };
        self.layout = saved.layout;
        self.flipped = saved.flipped;
        self.master_ratio = saved.master_ratio;
        let mut front = Vec::new();
        for sid in saved.sessions {
            if let Some(tile) = self
                .tabs
                .iter()
                .find(|tile| tile.stored.as_deref() == Some(&sid))
            {
                front.push(tile.key);
            } else if self.tabs.len() < 16 {
                self.next_tile += 1;
                let mut tile = Tile::new(self.next_tile, cx);
                tile.stored = Some(sid);
                Self::watch_draft(&tile.draft, cx);
                front.push(tile.key);
                self.tabs.push(tile);
            }
        }
        self.tabs.sort_by_key(|tile| {
            front
                .iter()
                .position(|key| *key == tile.key)
                .unwrap_or(usize::MAX)
        });
        self.fullscreen = None;
        if let Some(key) = front.first() {
            self.select(*key, window, cx);
        } else {
            self.dismiss(window, cx);
        }
        self.schedule_save(cx);
        cx.notify();
    }
}
