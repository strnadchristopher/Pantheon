//! Catalog plugins that aren't installed. Installing one hands the job to a background agent
//! session that also ports the plugin's UI, since plugins only appear here once ported.
use super::{Operation, Workspace};
use crate::{
    theme::Palette,
    ui::{button, column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    wire::{ClientIdentity, Create, Method, Submit},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Serialize)]
pub(super) struct PluginCatalog {
    action: &'static str,
}

impl Default for PluginCatalog {
    fn default() -> Self {
        Self {
            action: "onboarding",
        }
    }
}

#[derive(Deserialize)]
pub(super) struct CatalogReply {
    #[serde(default)]
    onboarding: Vec<CatalogPlugin>,
}

#[derive(Clone, Deserialize)]
pub(super) struct CatalogPlugin {
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
}

impl Method for PluginCatalog {
    const NAME: &'static str = "plugins.manage";
    type Reply = CatalogReply;
}

pub(super) enum Install {
    Starting,
    /// The background chat's stored id, so the notice can open it.
    Running(String),
    Failed(String),
}

#[derive(Default)]
pub(crate) struct Installs {
    catalog: Vec<CatalogPlugin>,
    state: BTreeMap<String, Install>,
}

fn prompt(plugin: &CatalogPlugin) -> String {
    format!(
        "Install the Hermes plugin \"{name}\" ({description}) from the plugin catalog and enable it. \
Then port its UI to Pantheon's native GPUI plugin system: plugins only appear in this desktop \
frontend once they are ported. Use the existing ports in apps/desktop-gpui/plugins/ (see \
apps/desktop-gpui/plugins/REFERENCES.md and apps/desktop-gpui/PLUGINS.md) and \
apps/desktop-gpui/src/native_plugins.rs as the examples for the manifest, surfaces and routes. \
When you finish, say what was installed and ported, or exactly what blocked you.",
        name = plugin.name,
        description = if plugin.description.is_empty() {
            plugin.title.as_str()
        } else {
            plugin.description.as_str()
        },
    )
}

impl Workspace {
    pub(super) fn load_plugin_catalog(&mut self, cx: &mut Context<Self>) {
        self.call(Operation::PluginCatalog, PluginCatalog::default(), cx);
    }

    pub(super) fn finish_plugin_catalog(&mut self, reply: Reply, cx: &mut Context<Self>) {
        if let Ok(catalog) = reply.decode::<PluginCatalog>() {
            self.installs.catalog = catalog.onboarding;
            cx.notify();
        }
    }

    /// Starts a background chat. A second click while one is starting or running does nothing.
    fn install_plugin(&mut self, name: String, cx: &mut Context<Self>) {
        if matches!(
            self.installs.state.get(&name),
            Some(Install::Starting | Install::Running(_))
        ) {
            return;
        }
        let client = self
            .runtime
            .as_ref()
            .filter(|runtime| runtime.session_create.allows("client"))
            .map(|_| ClientIdentity {
                name: "hermes-desktop-gpui",
                version: env!("CARGO_PKG_VERSION"),
            });
        self.installs.state.insert(name.clone(), Install::Starting);
        if !self.call(
            Operation::PluginInstallCreate(name.clone()),
            Create {
                source: "gui",
                request_id: Uuid::new_v4().to_string(),
                client,
                reasoning: None,
                model: None,
            },
            cx,
        ) {
            self.installs.state.insert(
                name,
                Install::Failed("Not connected to the backend.".into()),
            );
        }
        cx.notify();
    }

    pub(super) fn finish_plugin_install_create(
        &mut self,
        name: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self
            .installs
            .catalog
            .iter()
            .find(|plugin| plugin.name == name)
            .cloned()
        else {
            return;
        };
        match reply.decode::<Create>() {
            Ok(session) => {
                let stored = session.stored_session_id.clone();
                let sent = self.call(
                    Operation::PluginInstallSubmit(name.clone()),
                    Submit {
                        session_id: session.session_id,
                        input_id: Uuid::new_v4().to_string(),
                        text: prompt(&plugin),
                        typed_style: None,
                        queued: None,
                        attachments: Vec::new(),
                        enhance: None,
                        voice: None,
                    },
                    cx,
                );
                self.installs.state.insert(
                    name,
                    if sent {
                        Install::Running(stored)
                    } else {
                        Install::Failed("Could not send the install request.".into())
                    },
                );
                // The new chat is listed in the sidebar without being opened.
                self.refresh_list(false, cx);
            }
            Err(error) => {
                self.installs.state.insert(name, Install::Failed(error));
            }
        }
        cx.notify();
    }

    pub(super) fn finish_plugin_install_submit(
        &mut self,
        name: String,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = reply.decode::<Submit>() {
            self.installs.state.insert(name, Install::Failed(error));
            cx.notify();
        }
    }

    /// "Available" rows for the Capabilities tab, plus a notice for each running install.
    pub(super) fn available_plugin_rows(
        &self,
        installed: &[String],
        matches: &dyn Fn(&str) -> bool,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for (name, install) in &self.installs.state {
            if let Install::Running(stored) = install {
                let stored = stored.clone();
                let title = format!("Install {name}");
                let installed_now = installed
                    .iter()
                    .any(|plugin| plugin.eq_ignore_ascii_case(name));
                rows.push(
                    row().gap(px(10.)).p(px(10.)).bg(palette.panel)
                        .child(div().flex_1().child(muted(
                            if installed_now {
                                format!("{name} is installed. Its UI port continues in a background chat.")
                            } else {
                                format!("Installing {name} in a background chat.")
                            },
                            palette,
                        )))
                        .child(button(SharedString::from(format!("open-install/{name}")), "Open chat", palette).on_click(
                            cx.listener(move |app, _, window, cx| app.open_stored(stored.clone(), title.clone(), window, cx)),
                        ))
                        .into_any_element(),
                );
            }
        }
        let available: Vec<_> = self
            .installs
            .catalog
            .iter()
            .filter(|plugin| {
                !installed
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&plugin.name))
            })
            .filter(|plugin| {
                matches(&plugin.name) || matches(&plugin.title) || matches(&plugin.description)
            })
            .collect();
        if available.is_empty() {
            return rows;
        }
        rows.push(
            muted("Available plugins", palette)
                .mt(px(10.))
                .into_any_element(),
        );
        for plugin in available {
            let name = plugin.name.clone();
            let state = self.installs.state.get(&name);
            let busy = matches!(state, Some(Install::Starting | Install::Running(_)));
            rows.push(
                row()
                    .gap(px(16.))
                    .p(px(10.))
                    .bg(palette.panel)
                    .child(
                        column()
                            .flex_1()
                            .child(if plugin.title.is_empty() {
                                plugin.name.clone()
                            } else {
                                plugin.title.clone()
                            })
                            .child(muted(plugin.description.clone(), palette))
                            .when_some(
                                match state {
                                    Some(Install::Failed(error)) => Some(error.clone()),
                                    _ => None,
                                },
                                |c, error| {
                                    c.child(
                                        div()
                                            .text_color(palette.brand_ink)
                                            .text_size(crate::theme::scaled(12.))
                                            .child(error),
                                    )
                                },
                            ),
                    )
                    .child(
                        button(
                            SharedString::from(format!("install-plugin/{name}")),
                            if busy { "Installing…" } else { "Install" },
                            palette,
                        )
                        .relative()
                        .children(crate::probe::region(&self.probe, "install-plugin", None))
                        .when(busy, |b| b.opacity(0.5))
                        .when(!busy, |b| {
                            b.on_click(cx.listener(move |app, _, _, cx| {
                                app.install_plugin(name.clone(), cx)
                            }))
                        }),
                    )
                    .into_any_element(),
            );
        }
        rows
    }
}
