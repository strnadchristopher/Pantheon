use crate::{
    editor::Editor,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{button, column, muted, row},
    workspace::{Boot, Tile, Workspace},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    machines::{Registry, electron_registry_files},
    remote::{
        Remote,
        auth::{Failure, Session, SharedSession},
    },
};
use std::{collections::BTreeMap, path::PathBuf};

pub struct Machines {
    pub registry: Registry,
    pub url: Entity<Editor>,
    pub directory: Option<PathBuf>,
    pub error: Option<String>,
    pub sign_in_required: bool,
    pub busy: bool,
    sessions: BTreeMap<String, SharedSession>,
}
impl Machines {
    pub fn new(directory: Option<PathBuf>, import: bool, cx: &mut Context<Workspace>) -> Self {
        let result = directory.as_ref().map(|dir| {
            Registry::load(
                dir,
                &if import {
                    electron_registry_files()
                } else {
                    vec![]
                },
            )
        });
        let (registry, error) = match result {
            Some(Ok(registry)) => (registry, None),
            Some(Err(error)) => (Registry::default(), Some(error)),
            None => (Registry::default(), None),
        };
        Self {
            registry,
            error,
            directory,
            sign_in_required: false,
            busy: false,
            url: cx.new(|cx| Editor::new(cx, "https://noah.littleobelisk.com or host:9119", true)),
            sessions: BTreeMap::new(),
        }
    }
    fn save(&mut self) -> bool {
        if let Some(directory) = &self.directory {
            if let Err(error) = self.registry.save(directory) {
                self.error = Some(error);
                return false;
            }
        }
        true
    }
    pub fn remote(&mut self) -> Result<Option<Remote>, String> {
        let Some(base) = self.registry.active().url.clone() else {
            return Ok(None);
        };
        let session = if let Some(session) = self.sessions.get(&base) {
            session.clone()
        } else {
            let session = Session::shared(base.clone()).map_err(|e| e.message().to_owned())?;
            self.sessions.insert(base.clone(), session.clone());
            session
        };
        Ok(Some(Remote {
            base,
            session,
            diagnostics: self
                .directory
                .as_ref()
                .map(|d| d.join("remote-gateway.log")),
        }))
    }
}
impl Workspace {
    pub fn machine_status(&self) -> &'static str {
        if self.machines.sign_in_required {
            "Sign-in required"
        } else {
            match self.boot {
                Boot::Ready | Boot::Welcome | Boot::Setup => "Connected",
                Boot::Connecting | Boot::Reconnecting => "Reconnecting",
                Boot::Offline => "Disconnected",
            }
        }
    }
    pub fn machines_page(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        column().flex_1().min_h_0().child(
            column()
                .flex_1()
                .min_h_0()
                .id("machines-list")
                .overflow_y_scroll()
                .p(px(24.))
                .gap(px(18.))
                .child(div().text_size(crate::theme::scaled(24.)).child("Machines"))
                .child(muted(
                    "Connect to a remote Hermes gateway. Sign in with your system browser.",
                    palette,
                ))
                .children(self.machines.registry.machines.iter().enumerate().map(
                    |(index, machine)| {
                        let active = self.machines.registry.active == machine.id;
                        let id = machine.id.clone();
                        column()
                            .p(px(14.))
                            .gap(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(palette.line)
                            .child(
                                row()
                                    .justify_between()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(machine.label.clone()),
                                    )
                                    .child(muted(
                                        if active {
                                            self.machine_status()
                                        } else {
                                            "Disconnected"
                                        },
                                        palette,
                                    )),
                            )
                            .child(muted(
                                machine
                                    .url
                                    .clone()
                                    .unwrap_or_else(|| "Local Python runtime".into()),
                                palette,
                            ))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(
                                        button(
                                            ("machine-pick", index),
                                            if active { "Reconnect" } else { "Use machine" },
                                            palette,
                                        )
                                        .on_click(
                                            cx.listener(move |app, _, _, cx| {
                                                app.pick_machine(id.clone(), cx)
                                            }),
                                        ),
                                    )
                                    .when(active && machine.url.is_some(), |actions| {
                                        actions
                                            .child(
                                                button(
                                                    ("machine-login", index),
                                                    if self.machines.busy {
                                                        "Signing in…"
                                                    } else {
                                                        "Sign in"
                                                    },
                                                    palette,
                                                )
                                                .on_click(cx.listener(|app, _, _, cx| {
                                                    app.machine_auth(true, cx)
                                                })),
                                            )
                                            .child(
                                                button(
                                                    ("machine-logout", index),
                                                    "Sign out",
                                                    palette,
                                                )
                                                .on_click(cx.listener(|app, _, _, cx| {
                                                    app.machine_auth(false, cx)
                                                })),
                                            )
                                    }),
                            )
                    },
                ))
                .child(
                    column()
                        .gap(px(8.))
                        .child(div().child("Add a machine by URL"))
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(palette.line)
                                .bg(palette.composer)
                                .child(self.machines.url.clone()),
                        )
                        .child(button("add-machine", "Add machine", palette).on_click(
                            cx.listener(|app, _, _, cx| {
                                let raw = app.machines.url.read(cx).text.clone();
                                match app.machines.registry.add(&raw) {
                                    Ok(id) => {
                                        if app.machines.save() {
                                            app.machines.url.update(cx, |editor, cx| {
                                                editor.set_text(String::new(), cx)
                                            });
                                            app.pick_machine(id, cx);
                                        }
                                    }
                                    Err(error) => app.machines.error = Some(error),
                                }
                                cx.notify();
                            }),
                        )),
                )
                .when_some(self.machines.error.clone(), |body, error| {
                    body.child(muted(error, palette).text_color(palette.error))
                })
                .scrollbar(palette),
        )
    }

    fn pick_machine(&mut self, id: String, cx: &mut Context<Self>) {
        if self.machines.busy {
            return;
        }
        if self.machines.registry.active == id {
            self.connect(cx);
            return;
        }
        // Everything saved here belongs to the old machine and profile. Never
        // replay its input IDs, drafts or session IDs on the next gateway.
        self.capture_board_body(cx);
        if self.state_store.is_none()
            && (!self.boards.memory().drafts.is_empty()
                || self
                    .tabs
                    .iter()
                    .any(|tile| Self::draft_worth_saving(tile, cx) || !tile.outbox.is_empty()))
        {
            self.machines.error =
                Some("Reconnect this machine to save its drafts before switching.".into());
            cx.notify();
            return;
        }
        if !self.persist_workspace_now(cx) {
            self.machines.error = Some(
                "Could not save this machine's drafts. Fix the storage error before switching."
                    .into(),
            );
            cx.notify();
            return;
        }
        let previous = self.machines.registry.active.clone();
        self.machines.registry.active = id;
        if !self.machines.save() {
            self.machines.registry.active = previous;
            cx.notify();
            return;
        }
        self.connection += 1;
        self.gateway = None;
        self.backend_update = Default::default();
        self.state_store = None;
        self.boards = super::board::Boards::new();
        self.pantheon.reset_profile();
        self.tiling.fullscreen = None;
        self.routines = super::routine_hub::Hub::new(cx);
        self.results = Default::default();
        self.fleet = Default::default();
        self.artifacts = super::artifacts_ui::ArtifactsPage::new(cx);
        self.avatars = super::avatar_picker_ui::AvatarPicker::new(cx);
        self.screen.disconnect(cx);
        self.screen = Default::default();
        self.system = Default::default();
        self.home = Default::default();
        self.agent_name = None;
        self.save_task = None;
        self.identity = None;
        self.forget_connection();
        self.opened_chat = false;
        self.tabs = vec![Tile::new(1, cx)];
        Self::watch_draft(&self.tabs[0].draft.clone(), cx);
        self.active = 1;
        self.next_tile = 1;
        self.parked_drafts.clear();
        self.closed_chats.clear();
        self.tiling.workspaces.clear();
        self.tiling.workspace_names.clear();
        self.rows.clear();
        self.history.rows.clear();
        self.library = crate::library_ui::Library::new(cx);
        self.landing_model = None;
        self.welcome_seen = false;
        self.newcomer = false;
        self.cursor = None;
        self.history.error = None;
        self.inbox.error = None;
        self.history.cursor = None;
        self.history.query.clear();
        self.inbox.items.clear();
        self.inbox.unread = 0;
        self.page_data = Default::default();
        self.management = super::management::Management::new(cx);
        self.route_back.clear();
        self.route_forward.clear();
        self.machines.sign_in_required = false;
        self.machines.error = None;
        self.connect(cx);
    }

    fn machine_auth(&mut self, sign_in: bool, cx: &mut Context<Self>) {
        if self.machines.busy {
            return;
        }
        let Some(remote) = self.launch.remote.clone() else {
            return;
        };
        self.machines.busy = true;
        self.machines.error = None;
        // Cancel the old socket before deleting credentials or changing login.
        self.screen.disconnect(cx);
        self.screen = Default::default();
        self.disconnected(
            if sign_in {
                "Signing in…"
            } else {
                "Signed out"
            }
            .into(),
            cx,
        );
        self.boot_recovery.reset();
        let task = cx.background_spawn(async move {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| Failure::Network)?;
            runtime.block_on(async {
                let mut session = remote.session.lock().await;
                if sign_in {
                    session
                        .sign_in(|url| webbrowser::open(url).map_err(|_| Failure::Network))
                        .await
                } else {
                    session.sign_out()
                }
            })
        });
        cx.spawn(async move |app, cx| {
            let result = task.await;
            let _ = app.update(cx, |app, cx| {
                app.machines.busy = false;
                match result {
                    Ok(()) if sign_in => {
                        app.machines.sign_in_required = false;
                        app.connect(cx);
                    }
                    Ok(()) => {
                        app.machines.sign_in_required = true;
                    }
                    Err(error) => app.machines.error = Some(error.message().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
