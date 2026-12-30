//! Settings → Approvals → "Control this computer": lets the chats of a gateway on another machine
//! act on this desktop (`hermes_desktop_gpui::user_device` decides and runs), and the shortcut that
//! stops it. Windows only for now: elsewhere there is no desktop-wide stop shortcut to offer.
use super::{Operation, Workspace};
use crate::{
    probe,
    shell_widgets::{section, switch},
    theme::{Palette, scaled},
    ui::muted,
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    user_device::{Facts, STOP_KEYS, UserDevice},
    wire::DeclareDevice,
};
use std::sync::Arc;

pub(super) struct State {
    /// Set where control can be offered.
    device: Option<Arc<UserDevice>>,
    /// The connected gateway understands `device`.
    bridged: bool,
    problem: Option<String>,
    #[cfg(windows)]
    stop_key: Option<hermes_desktop_gpui::user_device::StopKey>,
}

impl State {
    pub(super) fn new(state_dir: Option<&std::path::Path>) -> Self {
        Self {
            device: cfg!(windows).then(|| Arc::new(UserDevice::new(state_dir, Facts::detect()))),
            bridged: false,
            problem: None,
            #[cfg(windows)]
            stop_key: None,
        }
    }
}

impl Workspace {
    /// This computer and the gateway on another machine this connection goes to. Read from the
    /// connection each time: switching machines must never carry one gateway's permission to another.
    fn user_device(&self) -> Option<(Arc<UserDevice>, String)> {
        let device = self.user_device.device.clone()?;
        Some((device, self.launch.remote.as_ref()?.base.clone()))
    }

    /// The handshake's answer: a gateway without the device bridge would refuse the declaration.
    pub(super) fn user_device_connected(
        &mut self,
        gateway: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        self.user_device.bridged = gateway["device_bridge"] == true;
        let on = self
            .user_device()
            .is_some_and(|(device, gateway)| device.allowed(&gateway));
        if on && self.user_device.bridged {
            self.set_user_device(true, cx);
        }
    }

    pub(super) fn user_device_refused(&mut self, reason: String, cx: &mut Context<Self>) {
        self.user_device.problem = Some(format!("The gateway refused this computer: {reason}"));
        cx.notify();
    }

    pub(super) fn answer_device_request(
        &self,
        id: String,
        method: String,
        params: serde_json::Value,
    ) {
        let Some(gateway) = &self.gateway else { return };
        let Some((device, from)) = self.user_device() else {
            let _ = gateway.unsupported_request(&id);
            return;
        };
        let responder = gateway.responder();
        // A command can run for minutes: each request gets its own thread.
        std::thread::spawn(move || responder.answer(&id, device.answer(&from, &method, &params)));
    }

    /// On only once the stop shortcut is held; off ends everything the gateway started here.
    fn set_user_device(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some((device, gateway)) = self.user_device() else {
            return;
        };
        let done = if on {
            self.hold_stop_key(&device, cx)
                .and_then(|()| device.allow(&gateway))
        } else {
            device.stop(&gateway)
        };
        self.user_device.problem = done.err();
        if !device.any_allowed() {
            #[cfg(windows)]
            {
                self.user_device.stop_key = None;
            }
        }
        self.declare_user_device(cx);
        cx.notify();
    }

    fn declare_user_device(&mut self, cx: &mut Context<Self>) {
        if !self.user_device.bridged {
            return;
        }
        if let Some((device, gateway)) = self.user_device() {
            let device = device.declaration(&gateway);
            self.call(Operation::DeclareDevice, DeclareDevice { device }, cx);
        }
    }

    #[cfg(windows)]
    fn hold_stop_key(
        &mut self,
        device: &Arc<UserDevice>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.user_device.stop_key.is_some() {
            return Ok(());
        }
        let (stopped, stops) = async_channel::unbounded();
        let held = device.clone();
        // Stops on the shortcut's own thread, so a busy window cannot delay it.
        let key = hermes_desktop_gpui::user_device::StopKey::register(move || {
            let _ = stopped.try_send(held.stop_all());
        })
        .map_err(|error| {
            let _ = device.stop_all();
            format!(
                "{STOP_KEYS} is taken by another program, so there is no way to stop it: {error}"
            )
        })?;
        self.user_device.stop_key = Some(key);
        cx.spawn(async move |app, cx| {
            while let Ok(saved) = stops.recv().await {
                let shown = app.update(cx, |app, cx| {
                    app.user_device.stop_key = None;
                    app.user_device.problem = saved.err();
                    app.declare_user_device(cx);
                    app.report_error(
                        "Stopped controlling this computer. Turn it back on in Settings → Approvals."
                            .into(),
                    );
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        })
        .detach();
        Ok(())
    }

    #[cfg(not(windows))]
    fn hold_stop_key(&mut self, _: &Arc<UserDevice>, _: &mut Context<Self>) -> Result<(), String> {
        Err(format!("{STOP_KEYS} isn't available on this system."))
    }

    pub(crate) fn user_device_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let state = &self.user_device;
        let Some((device, gateway)) = self.user_device() else {
            return Vec::new();
        };
        let on = device.allowed(&gateway);
        let line = if state.bridged || on {
            format!(
                "Chats on {gateway} can run commands and use the mouse and keyboard here. {STOP_KEYS} stops it."
            )
        } else {
            "This gateway can't control other computers yet. Update it first.".to_owned()
        };
        let mut rows = vec![
            section("This computer", palette).into_any_element(),
            switch("setting-user-device", "Control this computer", on, palette)
                .description(line)
                .disabled(!state.bridged && !on)
                .probe(probe::region(&self.probe, "setting-user-device", None))
                .on_toggle(self.act(cx, move |app, _, cx| app.set_user_device(!on, cx)))
                .into_any_element(),
        ];
        let notes = [
            state.problem.clone(),
            device.facts().missing().map(str::to_owned),
        ];
        rows.extend(notes.into_iter().flatten().map(|note| {
            muted(note, palette)
                .px(px(10.))
                .text_size(scaled(12.))
                .into_any_element()
        }));
        rows
    }
}
