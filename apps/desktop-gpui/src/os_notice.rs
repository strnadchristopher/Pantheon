//! The operating system's own notifications: show one, take it back, hear what the person did.
//!
//! It decides nothing. `Workspace` hands it the title, text and buttons the server's notification
//! event carried, and reads back [`Heard`]. Linux speaks `org.freedesktop.Notifications` on the
//! session bus; Windows raises a toast under the app ID the Start menu shortcut carries. Other
//! platforms answer [`Heard::Unshown`], and the window shows its own toast instead.
use std::sync::mpsc::{Receiver, Sender, channel};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// The server's id for the event. Showing the same id again replaces it in place.
    pub id: String,
    pub title: String,
    pub body: String,
    pub buttons: Vec<Button>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// The notification itself was clicked.
    Open(String),
    Chose {
        id: String,
        button: String,
    },
    /// The person closed it without choosing anything.
    Dismissed(String),
    /// It could not be shown (no notification service, or the platform has none here).
    Unshown {
        id: String,
        reason: String,
    },
}

enum Command {
    Show(Notice),
    Clear(String),
}

/// A handle to the thread that talks to the system. Dropping it ends the thread.
pub struct OsNotices {
    commands: Sender<Command>,
}

impl OsNotices {
    pub fn start() -> (Self, async_channel::Receiver<Heard>) {
        let (commands, inbox) = channel();
        let (heard, events) = async_channel::unbounded();
        let spawned = std::thread::Builder::new()
            .name("pantheon-notices".into())
            .spawn(move || run(inbox, heard));
        if let Err(error) = spawned {
            eprintln!("Could not start desktop notifications: {error}");
        }
        (Self { commands }, events)
    }

    pub fn show(&self, notice: Notice) {
        let _ = self.commands.send(Command::Show(notice));
    }

    pub fn clear(&self, id: &str) {
        let _ = self.commands.send(Command::Clear(id.to_owned()));
    }
}

fn run(inbox: Receiver<Command>, heard: async_channel::Sender<Heard>) {
    let mut system = platform::System::new(heard.clone());
    for command in inbox {
        match command {
            Command::Show(notice) => {
                let id = notice.id.clone();
                if let Err(reason) = system.show(notice) {
                    let _ = heard.send_blocking(Heard::Unshown { id, reason });
                }
            }
            Command::Clear(id) => system.clear(&id),
        }
    }
}

/// Session names and asks are plain text, but both systems read markup.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML 1.0 refuses the other control characters, and one would lose the whole toast.
            c if c.is_control() && !matches!(c, '\n' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
const OPEN: &str = "default";
/// Keeps a choice the server happens to call "default" apart from a click on the notification.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
const CHOICE: &str = "choice:";

#[cfg(any(target_os = "linux", target_os = "windows", test))]
fn heard_as(id: String, action: &str) -> Option<Heard> {
    match action.strip_prefix(CHOICE) {
        Some(button) => Some(Heard::Chose {
            id,
            button: button.to_owned(),
        }),
        // Windows reports a click on the body with the toast's `launch` text, which is OPEN.
        None => (action == OPEN).then_some(Heard::Open(id)),
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{CHOICE, Heard, Notice, OPEN, escaped, heard_as};
    use crate::windows_identity::APP_USER_MODEL_ID as APP_ID;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, PoisonError};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::Value;

    const NAME: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    /// The server's number for each notification still up, and the event it shows.
    type Shown = Arc<Mutex<HashMap<u32, String>>>;

    struct Service {
        proxy: Proxy<'static>,
        buttons: bool,
        markup: bool,
    }

    pub(super) struct System {
        heard: async_channel::Sender<Heard>,
        service: Option<Service>,
        shown: Shown,
    }

    impl System {
        pub(super) fn new(heard: async_channel::Sender<Heard>) -> Self {
            Self {
                heard,
                service: None,
                shown: Shown::default(),
            }
        }

        fn connect(&self) -> zbus::Result<Service> {
            let connection = Connection::session()?;
            let proxy = Proxy::new(&connection, NAME, PATH, NAME)?;
            let able: Vec<String> = proxy.call("GetCapabilities", &())?;
            let can = |name: &str| able.iter().any(|item| item == name);
            // Subscribed before the first Notify, so a quick click is never missed.
            let signals = proxy.receive_all_signals()?;
            let (shown, heard) = (self.shown.clone(), self.heard.clone());
            std::thread::Builder::new()
                .name("pantheon-notice-signals".into())
                .spawn(move || {
                    for signal in signals {
                        listen(&signal, &shown, &heard);
                    }
                })
                .map_err(|error| zbus::Error::InputOutput(Arc::new(error)))?;
            Ok(Service {
                buttons: can("actions"),
                markup: can("body-markup"),
                proxy,
            })
        }

        pub(super) fn show(&mut self, notice: Notice) -> Result<(), String> {
            if self.service.is_none() {
                self.service = Some(self.connect().map_err(|error| error.to_string())?);
            }
            let Some(service) = &self.service else {
                return Err("no notification service".into());
            };
            let mut actions = Vec::new();
            if service.buttons {
                actions.extend([OPEN.to_owned(), "Open".to_owned()]);
                for button in &notice.buttons {
                    actions.extend([format!("{CHOICE}{}", button.id), button.label.clone()]);
                }
            }
            let body = if service.markup {
                escaped(&notice.body)
            } else {
                notice.body.clone()
            };
            let hints = HashMap::from([
                ("desktop-entry", Value::from(APP_ID)),
                ("urgency", Value::from(1_u8)),
            ]);
            // Held over the call: a click can arrive before the reply that names the number.
            let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            let replaces = number_of(&shown, &notice.id).unwrap_or(0);
            let reply: zbus::Result<u32> = service.proxy.call(
                "Notify",
                &(
                    "Pantheon",
                    replaces,
                    APP_ID,
                    notice.title.as_str(),
                    body.as_str(),
                    actions,
                    hints,
                    // How long it stays is the person's own notification setting.
                    -1_i32,
                ),
            );
            match reply {
                Ok(number) => {
                    shown.retain(|_, id| *id != notice.id);
                    shown.insert(number, notice.id);
                    Ok(())
                }
                Err(error) => {
                    drop(shown);
                    // The next one connects afresh, in case the bus itself went away.
                    self.service = None;
                    Err(error.to_string())
                }
            }
        }

        pub(super) fn clear(&mut self, id: &str) {
            let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(number) = number_of(&shown, id) else {
                return;
            };
            shown.remove(&number);
            drop(shown);
            if let Some(service) = &self.service {
                let _: zbus::Result<()> = service.proxy.call("CloseNotification", &(number,));
            }
        }
    }

    fn number_of(shown: &HashMap<u32, String>, id: &str) -> Option<u32> {
        shown
            .iter()
            .find_map(|(number, held)| (held == id).then_some(*number))
    }

    fn listen(signal: &zbus::Message, shown: &Shown, heard: &async_channel::Sender<Heard>) {
        let header = signal.header();
        let body = signal.body();
        let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
        match header.member().map(|member| member.as_str()) {
            Some("ActionInvoked") => {
                let Ok((number, action)) = body.deserialize::<(u32, String)>() else {
                    return;
                };
                // Taken out, so one notification is acted on once. A number that is not ours
                // belongs to another app: every client hears every signal.
                if let Some(event) = shown.remove(&number).and_then(|id| heard_as(id, &action)) {
                    let _ = heard.send_blocking(event);
                }
            }
            // 1 is "expired": swaync and others keep it in their centre, still clickable. 2 is
            // the person closing it; an action took its number out above, so that is not one.
            Some("NotificationClosed") => {
                if let Ok((number, why)) = body.deserialize::<(u32, u32)>()
                    && why != 1
                    && let Some(id) = shown.remove(&number)
                    && why == 2
                {
                    let _ = heard.send_blocking(Heard::Dismissed(id));
                }
            }
            _ => {}
        }
    }
}

/// The toast Windows draws. `activationType="foreground"` answers this running process.
#[cfg(any(target_os = "windows", test))]
fn toast_xml(notice: &Notice) -> String {
    use std::fmt::Write as _;
    let mut buttons = String::new();
    for button in &notice.buttons {
        let _ = write!(
            buttons,
            r#"<action content="{}" arguments="{CHOICE}{}" activationType="foreground"/>"#,
            escaped(&button.label),
            escaped(&button.id),
        );
    }
    format!(
        r#"<toast launch="{OPEN}"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><actions>{buttons}</actions><audio silent="true"/></toast>"#,
        escaped(&notice.title),
        escaped(&notice.body),
    )
}

/// Windows tags hold 64 characters at most; an event id may be longer.
#[cfg(any(target_os = "windows", test))]
fn tag(id: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    Sha256::digest(id.as_bytes())
        .iter()
        .take(16)
        .fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{Heard, Notice, heard_as, tag, toast_xml};
    use crate::windows_identity::APP_USER_MODEL_ID as APP_ID;
    use std::collections::HashMap;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs,
        ToastFailedEventArgs, ToastNotification, ToastNotificationManager,
    };
    use windows::core::{HSTRING, IInspectable, Interface, Result};

    const GROUP: &str = "pantheon";

    pub(super) struct System {
        heard: async_channel::Sender<Heard>,
        /// Kept alive: a dropped toast stops reporting clicks.
        shown: HashMap<String, ToastNotification>,
    }

    impl System {
        pub(super) fn new(heard: async_channel::Sender<Heard>) -> Self {
            // Buttons left over from an earlier run have nobody to answer them.
            let _ = ToastNotificationManager::History()
                .and_then(|history| history.ClearWithId(&HSTRING::from(APP_ID)));
            Self {
                heard,
                shown: HashMap::new(),
            }
        }

        pub(super) fn show(&mut self, notice: Notice) -> std::result::Result<(), String> {
            let toast = self.raise(&notice).map_err(|error| error.to_string())?;
            self.shown.insert(notice.id, toast);
            Ok(())
        }

        fn raise(&self, notice: &Notice) -> Result<ToastNotification> {
            let document = XmlDocument::new()?;
            document.LoadXml(&HSTRING::from(toast_xml(notice)))?;
            let toast = ToastNotification::CreateToastNotification(&document)?;
            toast.SetTag(&HSTRING::from(tag(&notice.id)))?;
            toast.SetGroup(&HSTRING::from(GROUP))?;
            let (heard, id) = (self.heard.clone(), notice.id.clone());
            toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, args| {
                    if let Some(args) = args.as_ref() {
                        let action = args.cast::<ToastActivatedEventArgs>()?.Arguments()?;
                        if let Some(event) = heard_as(id.clone(), &action.to_string()) {
                            let _ = heard.send_blocking(event);
                        }
                    }
                    Ok(())
                },
            ))?;
            let (heard, id) = (self.heard.clone(), notice.id.clone());
            toast.Dismissed(&TypedEventHandler::<
                ToastNotification,
                ToastDismissedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref()
                    && args.Reason()? == ToastDismissalReason::UserCanceled
                {
                    let _ = heard.send_blocking(Heard::Dismissed(id.clone()));
                }
                Ok(())
            }))?;
            let (heard, id) = (self.heard.clone(), notice.id.clone());
            toast.Failed(
                &TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(
                    move |_, args| {
                        let reason = args
                            .as_ref()
                            .and_then(|args| args.ErrorCode().ok())
                            .map_or_else(String::new, |code| code.message());
                        let _ = heard.send_blocking(Heard::Unshown {
                            id: id.clone(),
                            reason,
                        });
                        Ok(())
                    },
                ),
            )?;
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?
                .Show(&toast)?;
            Ok(toast)
        }

        pub(super) fn clear(&mut self, id: &str) {
            if self.shown.remove(id).is_none() {
                return;
            }
            // Off the screen and out of the notification centre.
            let _ = ToastNotificationManager::History().and_then(|history| {
                history.RemoveGroupedTagWithId(
                    &HSTRING::from(tag(id)),
                    &HSTRING::from(GROUP),
                    &HSTRING::from(APP_ID),
                )
            });
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use super::{Heard, Notice};

    pub(super) struct System;

    impl System {
        pub(super) fn new(_: async_channel::Sender<Heard>) -> Self {
            Self
        }

        pub(super) fn show(&mut self, _: Notice) -> Result<(), String> {
            Err("desktop notifications are not built for this platform".into())
        }

        pub(super) fn clear(&mut self, _: &str) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_named_default_is_not_a_click_on_the_notification() {
        assert_eq!(
            heard_as("n".into(), "default"),
            Some(Heard::Open("n".into()))
        );
        assert_eq!(
            heard_as("n".into(), "choice:default"),
            Some(Heard::Chose {
                id: "n".into(),
                button: "default".into()
            })
        );
        assert_eq!(heard_as("n".into(), "something-else"), None);
    }

    #[test]
    fn a_session_name_cannot_break_or_add_to_the_toast() {
        let xml = toast_xml(&Notice {
            id: "n".into(),
            title: "Needs You: <b>R&D</b>\u{7}".into(),
            body: "Merge \"it\"?".into(),
            buttons: vec![Button {
                id: "yes\"/><action".into(),
                label: "Yes".into(),
            }],
        });
        assert!(xml.contains("<text>Needs You: &lt;b&gt;R&amp;D&lt;/b&gt;</text>"));
        assert!(xml.contains("<text>Merge &quot;it&quot;?</text>"));
        assert_eq!(xml.matches("<action ").count(), 1);
    }

    #[test]
    fn a_long_event_id_still_makes_a_tag_windows_takes() {
        let (one, two) = (tag(&"a".repeat(300)), tag(&"b".repeat(300)));
        assert_eq!(one.len(), 32);
        assert_ne!(one, two);
    }
}
