use super::{Operation, Overlay, Workspace, page_ui, routine_ask_ui};
use crate::{
    editor::Editor,
    pages::Page,
    probe,
    scrollbar::Scrolls,
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    routines::{Lifetime, Notify},
    wire::{Method, ProfileRow, Profiles},
    workflow_reads::CreateRoutine,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    Plugins,
    Skills,
    Connections,
    ConnectionCatalog,
    Agents,
    Agent,
    Save(Page),
}

#[derive(Serialize)]
pub(super) struct Plugins {
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable: Option<bool>,
}

impl Method for Plugins {
    const NAME: &'static str = "plugins.manage";
    type Reply = PluginInventory;
}

#[derive(Deserialize)]
pub(super) struct PluginInventory {
    #[serde(default)]
    plugins: Vec<Plugin>,
}

#[derive(Deserialize)]
struct Plugin {
    name: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Serialize)]
struct Skills {
    action: &'static str,
}

impl Method for Skills {
    const NAME: &'static str = "skills.manage";
    type Reply = SkillInventory;
}

#[derive(Deserialize)]
struct SkillInventory {
    skills: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize)]
struct Connections {}

impl Method for Connections {
    const NAME: &'static str = "mcp.servers.list";
    type Reply = ConnectionInventory;
}

#[derive(Deserialize)]
struct ConnectionInventory {
    servers: Vec<Connection>,
}

#[derive(Deserialize)]
struct Connection {
    name: String,
    transport: String,
    url: Option<String>,
    enabled: bool,
}

#[derive(Serialize)]
struct ConnectionCatalog {}

impl Method for ConnectionCatalog {
    const NAME: &'static str = "mcp.catalog";
    type Reply = Catalog;
}

#[derive(Deserialize)]
struct Catalog {
    servers: Vec<Preset>,
}

#[derive(Deserialize)]
struct Preset {
    name: String,
    description: String,
    installed: bool,
    requires: Vec<String>,
}

#[derive(Serialize)]
struct ConnectPreset {
    name: String,
    preset: String,
}

impl Method for ConnectPreset {
    const NAME: &'static str = "mcp.servers.add";
    type Reply = Value;
}

#[derive(Serialize)]
struct AddConnection {
    name: String,
    config: ConnectionConfig,
}

#[derive(Serialize)]
struct ConnectionConfig {
    url: String,
}

impl Method for AddConnection {
    const NAME: &'static str = "mcp.servers.add";
    type Reply = Value;
}

#[derive(Serialize)]
struct RemoveConnection {
    name: String,
}

impl Method for RemoveConnection {
    const NAME: &'static str = "mcp.servers.remove";
    type Reply = Value;
}

#[derive(Serialize)]
struct CreateAgent {
    name: String,
    description: String,
    soul: String,
}

impl Method for CreateAgent {
    const NAME: &'static str = "profiles.create";
    type Reply = Value;
}

#[derive(Serialize)]
struct DescribeAgent {
    name: String,
}

impl Method for DescribeAgent {
    const NAME: &'static str = "profiles.describe";
    type Reply = Agent;
}

#[derive(Deserialize)]
struct Agent {
    #[serde(default)]
    description: String,
    #[serde(default)]
    soul: String,
}

#[derive(Serialize)]
struct ConfigureAgent {
    name: String,
    description: String,
    soul: String,
}

impl Method for ConfigureAgent {
    const NAME: &'static str = "profiles.configure";
    type Reply = Value;
}

#[derive(Clone, PartialEq)]
enum Form {
    NewAgent,
    EditAgent(String),
    Connection,
    RemoveConnection(String),
    Routine,
}

pub struct Management {
    pub(super) revision: u64,
    pub(super) busy: bool,
    pub(super) error: Option<String>,
    pub loaded: bool,
    plugins: Vec<Plugin>,
    skills: BTreeMap<String, Vec<String>>,
    connections: Vec<Connection>,
    connection_catalog: Vec<Preset>,
    agents: Vec<ProfileRow>,
    selected: Option<String>,
    agent: Option<Agent>,
    show_skills: bool,
    form: Option<Form>,
    search: Entity<Editor>,
    name: Entity<Editor>,
    detail: Entity<Editor>,
    instructions: Entity<Editor>,
    routine_script: Entity<Editor>,
    routine_script_only: bool,
    routine_origin: Option<String>,
}

impl Management {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let search = cx.new(|cx| Editor::new(cx, "Search inventory", true));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            revision: 0,
            busy: false,
            error: None,
            loaded: false,
            plugins: Vec::new(),
            skills: BTreeMap::new(),
            connections: Vec::new(),
            connection_catalog: Vec::new(),
            agents: Vec::new(),
            selected: None,
            agent: None,
            show_skills: false,
            form: None,
            search,
            name: cx.new(|cx| Editor::new(cx, "", true)),
            detail: cx.new(|cx| Editor::new(cx, "", true)),
            instructions: cx.new(|cx| Editor::new(cx, "", false)),
            routine_script: cx.new(|cx| Editor::new(cx, "", true)),
            routine_script_only: false,
            routine_origin: None,
        }
    }
}

impl Workspace {
    pub(super) fn open_management(&mut self, page: Page, cx: &mut Context<Self>) {
        self.management.form = None;
        self.management.error = None;
        self.management.busy = false;
        self.management.show_skills = false;
        self.management
            .search
            .update(cx, |editor, cx| editor.set_text(String::new(), cx));
        self.refresh_management(page, cx);
    }

    fn refresh_management(&mut self, page: Page, cx: &mut Context<Self>) {
        self.management.revision += 1;
        self.management.loaded = false;
        let revision = self.management.revision;
        let requested = match page {
            Page::Capabilities => {
                self.call(
                    Operation::Manage(revision, Request::Skills),
                    Skills { action: "list" },
                    cx,
                );
                self.call(
                    Operation::Manage(revision, Request::Plugins),
                    Plugins {
                        action: "list",
                        key: None,
                        enable: None,
                    },
                    cx,
                )
            }
            Page::Connections => {
                self.call(
                    Operation::Manage(revision, Request::ConnectionCatalog),
                    ConnectionCatalog {},
                    cx,
                );
                self.call(
                    Operation::Manage(revision, Request::Connections),
                    Connections {},
                    cx,
                )
            }
            Page::Agents => self.call(
                Operation::Manage(revision, Request::Agents),
                Profiles {
                    include_sessions: false,
                },
                cx,
            ),
            Page::Routines => {
                self.open_routines(cx);
                return;
            }
            Page::Artifacts => {
                self.open_artifacts(cx);
                return;
            }
            Page::Results => {
                self.open_results(cx);
                return;
            }
            Page::Fleet => {
                self.open_fleet(cx);
                return;
            }
            Page::Library => unreachable!(),
            Page::Machines => return,
        };
        if !requested {
            self.management.error = Some("Gateway unavailable".into());
        }
    }

    pub(super) fn finish_management(
        &mut self,
        revision: u64,
        request: Request,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        if revision != self.management.revision {
            return;
        }
        let page = match request {
            Request::Plugins | Request::Skills => Page::Capabilities,
            Request::Connections | Request::ConnectionCatalog => Page::Connections,
            Request::Agents | Request::Agent => Page::Agents,
            Request::Save(page) => page,
        };
        if self.visible_page() != Some(page) {
            return;
        }
        let result = match request {
            Request::Plugins => reply
                .decode::<Plugins>()
                .map(|reply| self.management.plugins = reply.plugins),
            Request::Skills => reply
                .decode::<Skills>()
                .map(|reply| self.management.skills = reply.skills),
            Request::Connections => reply
                .decode::<Connections>()
                .map(|reply| self.management.connections = reply.servers),
            Request::ConnectionCatalog => reply
                .decode::<ConnectionCatalog>()
                .map(|catalog| self.management.connection_catalog = catalog.servers),
            Request::Agents => reply.decode::<Profiles>().map(|reply| {
                self.management.agents = reply.profiles;
                let name = self
                    .management
                    .selected
                    .as_ref()
                    .and_then(|current| {
                        self.management
                            .agents
                            .iter()
                            .find(|agent| &agent.name == current)
                    })
                    .or_else(|| self.management.agents.first())
                    .map(|agent| agent.name.clone());
                if let Some(name) = name {
                    self.select_agent(name, cx);
                }
            }),
            Request::Agent => reply
                .decode::<DescribeAgent>()
                .map(|agent| self.management.agent = Some(agent)),
            Request::Save(_) => {
                self.management.busy = false;
                let result = match reply {
                    Reply::Result(value)
                        if value.get("ok").and_then(Value::as_bool) != Some(false) =>
                    {
                        Ok(())
                    }
                    Reply::Result(_) => Err("The gateway rejected the change".into()),
                    Reply::Refused(message) => Err(message),
                    Reply::HydratedSnapshot(_) => Err("Unexpected gateway response".into()),
                };
                if result.is_ok() {
                    self.management.form = None;
                    if page == Page::Capabilities {
                        self.reload_native_inventory(cx);
                    }
                    self.refresh_management(page, cx);
                    return;
                }
                result
            }
        };
        if let Err(message) = result {
            self.management.error = Some(message);
        } else if matches!(
            request,
            Request::Plugins | Request::Connections | Request::Agents
        ) {
            self.management.loaded = true;
        }
    }

    fn select_agent(&mut self, name: String, cx: &mut Context<Self>) {
        self.management.revision += 1;
        self.management.selected = Some(name.clone());
        self.management.agent = None;
        self.call(
            Operation::Manage(self.management.revision, Request::Agent),
            DescribeAgent { name },
            cx,
        );
    }

    pub(super) fn start_routine_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.routines.can_start() {
            return;
        }
        let origin = self.tile().stored.clone();
        if self.visible_page() != Some(Page::Routines) {
            self.show(Overlay::Page(Page::Routines), window, cx);
        }
        self.management.routine_origin = origin;
        self.management.routine_script_only =
            self.routines.snapshot.is_some() && !self.routines.unsupported;
        self.management
            .routine_script
            .update(cx, |editor, cx| editor.set_text(String::new(), cx));
        self.start_form(Form::Routine, window, cx);
    }

    pub(super) fn management_form_closed(&self) -> bool {
        self.management.form.is_none()
    }

    pub(super) fn close_routine_form(&mut self) {
        if self.management.form == Some(Form::Routine) {
            self.management.form = None;
            self.management.error = None;
        }
    }

    fn submit_routine_form(
        &mut self,
        name: String,
        schedule: String,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let script = self
            .management
            .routine_script
            .read(cx)
            .text
            .trim()
            .to_owned();
        let script_only = self.management.routine_script_only;
        if schedule.is_empty()
            || (script_only && script.is_empty())
            || (!script_only && prompt.is_empty())
        {
            self.management.error = Some("Enter a schedule and a prompt or script path.".into());
            cx.notify();
            return;
        }
        let modern = self.routines.snapshot.is_some() && !self.routines.unsupported;
        self.create_routine(
            CreateRoutine {
                name: (!name.is_empty()).then_some(name),
                schedule,
                prompt: if script_only { String::new() } else { prompt },
                deliver: "local",
                routine_lifetime: modern.then_some(Lifetime::Review),
                routine_notify: modern.then_some(Notify::Changes),
                origin_session_id: modern
                    .then(|| self.management.routine_origin.clone())
                    .flatten(),
                no_agent: (!script.is_empty()).then_some(script_only),
                script: (!script.is_empty()).then_some(script),
            },
            cx,
        );
    }

    fn start_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        self.management.error = None;
        let (detail, instructions) = match (&form, &self.management.agent) {
            (Form::EditAgent(_), Some(agent)) => (agent.description.clone(), agent.soul.clone()),
            _ => (String::new(), String::new()),
        };
        for (input, value) in [
            (&self.management.name, String::new()),
            (&self.management.detail, detail),
            (&self.management.instructions, instructions),
        ] {
            input.update(cx, |editor, cx| editor.set_text(value, cx));
        }
        let focus = if matches!(form, Form::EditAgent(_)) {
            &self.management.detail
        } else {
            &self.management.name
        };
        let focus = focus.read(cx).focus.clone();
        window.on_next_frame(move |window, _| focus.focus(window));
        self.management.form = Some(form);
        cx.notify();
    }

    fn submit_management(&mut self, cx: &mut Context<Self>) {
        if self.management.busy {
            return;
        }
        let Some(form) = self.management.form.clone() else {
            return;
        };
        let read = |input: &Entity<Editor>| input.read(cx).text.trim().to_owned();
        let name = read(&self.management.name);
        let detail = read(&self.management.detail);
        let instructions = read(&self.management.instructions);
        match form {
            Form::NewAgent if !name.is_empty() => self.write_management(
                Page::Agents,
                CreateAgent {
                    name,
                    description: detail,
                    soul: instructions,
                },
                cx,
            ),
            Form::EditAgent(name) => self.write_management(
                Page::Agents,
                ConfigureAgent {
                    name,
                    description: detail,
                    soul: instructions,
                },
                cx,
            ),
            Form::Connection
                if !name.is_empty()
                    && (detail.starts_with("https://") || detail.starts_with("http://")) =>
            {
                self.write_management(
                    Page::Connections,
                    AddConnection {
                        name,
                        config: ConnectionConfig { url: detail },
                    },
                    cx,
                )
            }
            Form::RemoveConnection(name) => {
                self.write_management(Page::Connections, RemoveConnection { name }, cx)
            }
            Form::Routine => self.submit_routine_form(name, detail, instructions, cx),
            _ => {
                self.management.error = Some(
                    match form {
                        Form::Connection => "Enter a name and an HTTP or HTTPS URL.",
                        _ => "Enter an agent name.",
                    }
                    .into(),
                );
                cx.notify();
            }
        }
    }

    fn write_management<M: Method>(&mut self, page: Page, params: M, cx: &mut Context<Self>) {
        if self.management.busy {
            return;
        }
        self.management.error = None;
        self.management.busy = self.call(
            Operation::Manage(self.management.revision, Request::Save(page)),
            params,
            cx,
        );
        if !self.management.busy {
            self.management.error = Some("Gateway unavailable".into());
        }
        cx.notify();
    }

    fn management_button(
        &self,
        id: &'static str,
        label: &'static str,
        form: Form,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        button(id, label, palette)
            .relative()
            .children(probe::region(&self.probe, id, None))
            .on_click(
                cx.listener(move |app, _, window, cx| app.start_form(form.clone(), window, cx)),
            )
    }

    pub fn management_observation(&self, cx: &App) -> Value {
        let state = &self.management;
        serde_json::json!({
            "skillsSelected": state.show_skills,
            "inventorySearch": state.search.read(cx).text,
            "connectedNames": state.connections.iter().map(|server| &server.name).collect::<Vec<_>>(),
            "agentNames": state.agents.iter().map(|agent| &agent.name).collect::<Vec<_>>(),
            "managementEditor": state.form.is_some(),
            "managementError": state.error,
            "managementBusy": state.busy,
            "managementFields": ([&state.name, &state.detail, &state.instructions].map(|field| field.read(cx).text.as_str())),
        })
    }

    pub fn management_page(
        &self,
        page: Page,
        width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        if page == Page::Machines {
            return self.machines_page(palette, cx);
        }
        let error = self.management.error.as_ref();
        let body = match page {
            Page::Capabilities => self.capability_inventory(palette, cx),
            Page::Connections => self.connection_inventory(palette, cx),
            Page::Agents => self.agent_inventory(palette, cx),
            Page::Routines => self.routines_panel(width, palette, cx),
            Page::Artifacts => self.artifacts_panel(width, palette, cx),
            Page::Results => self.results_panel(width, palette, cx),
            Page::Fleet => self.fleet_panel(width, palette, cx),
            Page::Library | Page::Machines => unreachable!(),
        };
        column()
            .flex_1()
            .min_h_0()
            .when_some(error, |body, error| {
                body.child(
                    muted(error.clone(), palette)
                        .px(px(24.))
                        .py(px(8.))
                        .text_color(palette.error),
                )
            })
            .child(if let Some(form) = &self.management.form {
                self.management_form(form, palette, cx)
            } else {
                body
            })
    }

    fn capability_inventory(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.management;
        let query = state.search.read(cx).text.trim().to_lowercase();
        let matches = |text: &str| text.to_lowercase().contains(&query);
        let search = div()
            .relative()
            .flex_1()
            .max_w(px(270.))
            .px(px(10.))
            .bg(palette.composer)
            .children(probe::region(&self.probe, "inventory-search", None))
            .child(state.search.clone());
        let mut body = column()
            .gap(px(10.))
            .child(
                div()
                    .font_family("Oswald")
                    .text_size(crate::theme::scaled(36.))
                    .child("Capabilities"),
            )
            .child(muted(
                "Everything Hermes can use. Change per-agent access in Agent settings.",
                palette,
            ))
            .child(
                row()
                    .gap(px(16.))
                    .children(
                        [
                            ("Plugins", state.plugins.len(), false),
                            ("Skills", state.skills.values().map(Vec::len).sum(), true),
                        ]
                        .map(|(label, count, skills)| {
                            button(label, format!("{label} {count}"), palette)
                                .relative()
                                .children(probe::region(
                                    &self.probe,
                                    if skills {
                                        "inventory-skills"
                                    } else {
                                        "inventory-plugins"
                                    },
                                    None,
                                ))
                                .when(state.show_skills == skills, |button| {
                                    button.border_b_1().border_color(palette.brand_ink)
                                })
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.management.show_skills = skills;
                                    cx.notify();
                                }))
                        }),
                    )
                    .child(div().flex_1())
                    .child(search)
                    .child(
                        button("inventory-agent-settings", "Agent settings", palette).on_click(
                            cx.listener(|app, _, window, cx| {
                                app.show(Overlay::Page(Page::Agents), window, cx)
                            }),
                        ),
                    ),
            );
        if state.show_skills {
            body = body.children(state.skills.iter().filter_map(|(category, skills)| {
                let filtered = skills
                    .iter()
                    .filter(|skill| matches(skill) || matches(category))
                    .cloned()
                    .collect::<Vec<_>>();
                (!filtered.is_empty()).then(|| {
                    column()
                        .p(px(10.))
                        .gap(px(5.))
                        .child(muted(category.clone(), palette))
                        .children(filtered)
                })
            }));
        } else {
            body = body.child(muted("Installed plugins", palette)).children(
                state
                    .plugins
                    .iter()
                    .filter(|plugin| matches(&plugin.name) || matches(&plugin.description))
                    .map(|plugin| {
                        let key = if plugin.key.is_empty() {
                            plugin.name.clone()
                        } else {
                            plugin.key.clone()
                        };
                        let enable =
                            !(plugin.enabled || plugin.status.as_deref() == Some("enabled"));
                        row()
                            .gap(px(16.))
                            .p(px(10.))
                            .bg(palette.panel)
                            .child(
                                column()
                                    .flex_1()
                                    .child(plugin.name.clone())
                                    .child(muted(plugin.description.clone(), palette)),
                            )
                            .child(
                                button(
                                    SharedString::from(format!("toggle-plugin/{key}")),
                                    if enable { "Enable" } else { "Disable" },
                                    palette,
                                )
                                .on_click(cx.listener(
                                    move |app, _, _, cx| {
                                        app.write_management(
                                            Page::Capabilities,
                                            Plugins {
                                                action: "toggle",
                                                key: Some(key.clone()),
                                                enable: Some(enable),
                                            },
                                            cx,
                                        )
                                    },
                                )),
                            )
                    }),
            );
            let installed: Vec<String> = state
                .plugins
                .iter()
                .flat_map(|plugin| [plugin.name.clone(), plugin.key.clone()])
                .collect();
            body = body.children(self.available_plugin_rows(&installed, &matches, palette, cx));
        }
        self.management_scroll(body, "capability-inventory", palette)
    }

    fn connection_inventory(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.management;
        let query = state.search.read(cx).text.trim().to_lowercase();
        let body = column()
            .gap(px(14.))
            .child(
                div()
                    .font_family("Oswald")
                    .text_size(crate::theme::scaled(36.))
                    .child("Connections"),
            )
            .child(muted(
                "Connect the apps you already use. Choose agent access in Agent settings.",
                palette,
            ))
            .child(
                row()
                    .gap(px(12.))
                    .child(div().child(format!("Connections {}", state.connections.len())))
                    .child(div().flex_1())
                    .child(
                        div()
                            .w(px(320.))
                            .px(px(8.))
                            .bg(palette.composer)
                            .child(state.search.clone()),
                    )
                    .child(self.management_button(
                        "add-mcp",
                        "+ Add MCP server",
                        Form::Connection,
                        palette,
                        cx,
                    )),
            )
            .when(state.connections.is_empty(), |body| {
                body.child(muted(
                    if state.loaded {
                        "No MCP servers connected"
                    } else {
                        "Loading connections…"
                    },
                    palette,
                ))
            })
            .children(
                state
                    .connections
                    .iter()
                    .filter(|server| server.name.to_lowercase().contains(&query))
                    .map(|server| {
                        let name = server.name.clone();
                        row()
                            .p(px(12.))
                            .gap(px(10.))
                            .bg(palette.panel)
                            .child(
                                column().flex_1().child(name.clone()).child(muted(
                                    server
                                        .url
                                        .clone()
                                        .unwrap_or_else(|| server.transport.clone()),
                                    palette,
                                )),
                            )
                            .child(muted(
                                if server.enabled {
                                    "Enabled"
                                } else {
                                    "Disabled"
                                },
                                palette,
                            ))
                            .child(
                                button(
                                    SharedString::from(format!("remove-server/{name}")),
                                    "Remove",
                                    palette,
                                )
                                .on_click(cx.listener(
                                    move |app, _, window, cx| {
                                        app.start_form(
                                            Form::RemoveConnection(name.clone()),
                                            window,
                                            cx,
                                        )
                                    },
                                )),
                            )
                    }),
            );
        let suggestions = state
            .connection_catalog
            .iter()
            .filter(|preset| {
                !preset.installed
                    && !state
                        .connections
                        .iter()
                        .any(|connection| connection.name == preset.name)
            })
            .filter(|preset| {
                preset.name.to_lowercase().contains(&query)
                    || preset.description.to_lowercase().contains(&query)
            })
            .collect::<Vec<_>>();
        let body = body.when(!suggestions.is_empty(), |body| {
            body.child(div().child("Suggested for you"))
                .children(suggestions.into_iter().map(|preset| {
                    let name = preset.name.clone();
                    row()
                        .gap(px(10.))
                        .p(px(12.))
                        .bg(palette.panel)
                        .child(
                            column()
                                .flex_1()
                                .child(name.clone())
                                .child(muted(preset.description.clone(), palette)),
                        )
                        .child(if preset.requires.is_empty() {
                            button(
                                SharedString::from(format!("connect/{name}")),
                                "Connect",
                                palette,
                            )
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.write_management(
                                    Page::Connections,
                                    ConnectPreset {
                                        name: name.clone(),
                                        preset: name.clone(),
                                    },
                                    cx,
                                )
                            }))
                            .into_any_element()
                        } else {
                            muted(format!("Requires {}", preset.requires.join(", ")), palette)
                                .into_any_element()
                        })
                }))
        });
        self.management_scroll(body, "connection-inventory", palette)
    }

    fn agent_inventory(&self, palette: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.management;
        let roster = column()
            .w(px(340.))
            .max_w(relative(0.4))
            .p(px(20.))
            .gap(px(16.))
            .bg(palette.panel)
            .child(
                div()
                    .font_family("Oswald")
                    .text_size(crate::theme::scaled(32.))
                    .child("Agents"),
            )
            .child(self.management_button("new-agent", "+ New agent", Form::NewAgent, palette, cx))
            .children(state.agents.iter().map(|agent| {
                let name = agent.name.clone();
                button(
                    SharedString::from(format!("manage-agent/{name}")),
                    agent.display_name.clone().unwrap_or_else(|| name.clone()),
                    palette,
                )
                .when(state.selected.as_ref() == Some(&name), |button| {
                    button.bg(palette.selected)
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.select_agent(name.clone(), cx);
                    cx.notify();
                }))
            }));
        let mut detail = column().flex_1().gap(px(14.));
        if let Some(agent) = state
            .agents
            .iter()
            .find(|agent| state.selected.as_ref() == Some(&agent.name))
        {
            detail = detail
                .child(
                    div()
                        .font_family("Oswald")
                        .text_size(crate::theme::scaled(36.))
                        .child(
                            agent
                                .display_name
                                .clone()
                                .unwrap_or_else(|| agent.name.clone()),
                        ),
                )
                .child(muted(agent.path.clone().unwrap_or_default(), palette))
                .child(
                    row()
                        .gap(px(8.))
                        .when(agent.name == "default", |actions| {
                            actions.child(button("agent-open-chat", "Open chat", palette).on_click(
                                cx.listener(|app, _, window, cx| {
                                    app.dismiss(window, cx);
                                    app.focus_draft(window, cx);
                                }),
                            ))
                        })
                        .child(self.management_button(
                            "edit-agent",
                            "Settings",
                            Form::EditAgent(agent.name.clone()),
                            palette,
                            cx,
                        )),
                )
                .child(div().child("Instructions"))
                .child(muted(
                    state
                        .agent
                        .as_ref()
                        .map(|agent| agent.soul.clone())
                        .unwrap_or_default(),
                    palette,
                ))
                .child(div().child("Behavior"))
                .child(muted(
                    format!("Model · {}", agent.model.as_deref().unwrap_or("Default")),
                    palette,
                ));
        }
        row()
            .flex_1()
            .min_h_0()
            .items_start()
            .child(roster.h_full())
            .child(self.management_scroll(detail, "agent-details", palette))
    }

    fn management_scroll(&self, body: Div, id: &'static str, palette: Palette) -> Div {
        column().flex_1().min_w_0().min_h_0().child(
            column()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .items_center()
                .child(body.w_full().max_w(px(980.)).px(px(24.)).py(px(16.)))
                .scrollbar(palette),
        )
    }

    fn management_form(&self, form: &Form, palette: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.management;
        let routine = *form == Form::Routine;
        let busy = state.busy || routine && self.routines.creating();
        let field = |label: &'static str, key: &'static str, input: &Entity<Editor>| {
            column().gap(px(5.)).child(muted(label, palette)).child(
                div()
                    .relative()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(5.))
                    .bg(palette.composer)
                    // On the sessions' surface the composer's fill all but disappears.
                    .when(routine, |field| {
                        field
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(palette.ink.opacity(if palette.dark { 0.08 } else { 0.05 }))
                    })
                    .children(probe::region(&self.probe, key, None))
                    .child(input.clone()),
            )
        };
        let (title, fields) = match form {
            Form::NewAgent => (
                "New agent",
                vec![
                    field("Name", "management-name", &state.name),
                    field("Description", "management-detail", &state.detail),
                    field(
                        "Instructions",
                        "management-instructions",
                        &state.instructions,
                    ),
                ],
            ),
            Form::EditAgent(_) => (
                "Agent settings",
                vec![
                    field("Description", "management-detail", &state.detail),
                    field(
                        "Instructions",
                        "management-instructions",
                        &state.instructions,
                    ),
                ],
            ),
            Form::Connection => (
                "Add MCP server",
                vec![
                    field("Name", "management-name", &state.name),
                    field("Server URL", "management-detail", &state.detail),
                ],
            ),
            Form::RemoveConnection(_) => ("Remove MCP server", Vec::new()),
            Form::Routine => {
                let mut fields = vec![
                    field("Name", "management-name", &state.name),
                    field("Schedule", "management-detail", &state.detail),
                ];
                if !state.routine_script_only {
                    fields.push(field(
                        "Prompt",
                        "management-instructions",
                        &state.instructions,
                    ));
                }
                fields.push(field(
                    if state.routine_script_only {
                        "Script path"
                    } else {
                        "Script path for gating (optional)"
                    },
                    "management-routine-script",
                    &state.routine_script,
                ));
                ("New job", fields)
            }
        };
        let body = column()
            .max_w(px(600.))
            .gap(px(16.))
            .when(!routine, |body| {
                body.child(
                    div()
                        .text_size(crate::theme::scaled(32.))
                        .font_family("Oswald")
                        .child(title),
                )
            })
            .children(fields)
            .when(routine, |body| {
                body.child(
                    div().mx(px(-page_ui::SWITCH_INSET)).child(
                        crate::shell_widgets::switch(
                            "management-script-only",
                            "Script only · No model calls",
                            state.routine_script_only,
                            palette,
                        )
                        .probe(probe::region(&self.probe, "management-script-only", None))
                        .on_toggle(self.act(cx, |app, _, cx| {
                            app.management.routine_script_only =
                                !app.management.routine_script_only;
                            cx.notify();
                        })),
                    ),
                )
                .children(
                    self.routines
                        .error
                        .and_then(|_| self.routine_status(palette, cx)),
                )
            })
            .when_some(
                if let Form::RemoveConnection(name) = form {
                    Some(name.clone())
                } else {
                    None
                },
                |body, name| {
                    body.child(muted(
                        format!("Remove {name} from this agent’s configured servers?"),
                        palette,
                    ))
                },
            )
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        if routine {
                            super::board_ui::secondary("cancel-management", "Cancel", palette)
                        } else {
                            button("cancel-management", "Cancel", palette)
                        }
                        .on_click(cx.listener(
                            move |app, _, window, cx| {
                                if !app.management.busy && !(routine && app.routines.creating()) {
                                    app.management.form = None;
                                    app.management.error = None;
                                    app.overlay_focus.focus(window);
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(if routine {
                        self.hub_button(
                            "management-save",
                            if busy { "Saving…" } else { "Save" },
                            self.routines.can_create(),
                            palette,
                            |app, _, cx| app.submit_management(cx),
                            cx,
                        )
                        .when(!busy && self.routines.can_create(), |button| {
                            routine_ask_ui::lead(button, palette)
                        })
                    } else {
                        button(
                            "save-management",
                            if busy {
                                "Saving…"
                            } else if matches!(form, Form::RemoveConnection(_)) {
                                "Remove"
                            } else {
                                "Save"
                            },
                            palette,
                        )
                        .relative()
                        .children(probe::region(&self.probe, "management-save", None))
                        .bg(palette.brand)
                        .text_color(palette.on_brand)
                        .on_click(cx.listener(|app, _, _, cx| app.submit_management(cx)))
                    }),
            );
        if routine {
            return column()
                .flex_1()
                .min_h_0()
                .child(page_ui::page_header(
                    row().child(page_ui::page_title(title)),
                ))
                .child(
                    page_ui::page_scroll("routine-editor", column().child(body)).scrollbar(palette),
                );
        }
        self.management_scroll(body, "management-editor", palette)
    }
}
