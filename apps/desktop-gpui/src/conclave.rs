//! Wire projection for the two views of the same Home session.
use crate::{
    agent_messages::SENT,
    wire::{Message, Method, PendingAdmission, Submit, SubmitReply},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CAPABILITY: &str = "conclave-v1";

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Conclave,
    #[default]
    #[serde(other)]
    Main,
}

impl View {
    pub fn is_main(&self) -> bool {
        *self == Self::Main
    }

    pub fn offered(capabilities: &[String]) -> bool {
        capabilities.iter().any(|name| name == CAPABILITY)
    }

    pub fn of(row: &Message) -> Self {
        if row.role == "tool" && (has_sent(&row.display_metadata) || !row.recipients.is_empty()) {
            Self::Conclave
        } else {
            row.audience
        }
    }
}

pub fn has_sent(payload: &Value) -> bool {
    payload[SENT]
        .as_array()
        .is_some_and(|sent| !sent.is_empty())
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Main,
    Manager,
    Thread,
    Subagent,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct Header {
    pub role: Role,
    #[serde(default)]
    pub agent_name: String,
    pub project: Option<String>,
    pub thread_title: Option<String>,
    pub session_id: String,
}

impl Header {
    pub fn label(&self) -> String {
        let project = self.project.as_deref().unwrap_or_default();
        let title = self.thread_title.as_deref().unwrap_or_default();
        let name = &self.agent_name;
        let parts: &[&str] = match self.role {
            Role::Main => &[name],
            Role::Manager => &[name, project, "PM"],
            Role::Thread | Role::Subagent => &[project, name, title],
        };
        parts
            .iter()
            .map(|part| part.trim())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Default)]
pub struct Turn {
    pub view: View,
    pub sender: Option<Header>,
    /// The bytes already painted in Conclave before a main-chat steer.
    pub before_steer: String,
    pub steered: bool,
    /// The main-chat messages that moved this turn, and the stored reply it was split in.
    joined: Vec<String>,
    pub split_row: Option<u64>,
}

impl Turn {
    pub fn start(&mut self, payload: &Value) {
        *self = Self {
            view: if payload["audience"] == "conclave" {
                View::Conclave
            } else {
                View::Main
            },
            sender: serde_json::from_value(payload["header"].clone()).ok(),
            ..Self::default()
        };
    }

    pub fn tool_view(&self, kind: &str, payload: &Value) -> View {
        if kind == "tool.complete" && has_sent(payload) {
            View::Conclave
        } else {
            self.view
        }
    }

    pub fn steer_from_main(&mut self, prefix: &str) -> bool {
        if self.view == View::Main {
            return false;
        }
        self.view = View::Main;
        self.before_steer = prefix.into();
        self.steered = true;
        self.sender = None;
        true
    }

    /// Follows the messages that moved this turn. True once every one went back to the queue unread: the turn
    /// never answered the main chat, so it is the Conclave's again.
    pub fn handed_back(&mut self, pending: &[PendingAdmission]) -> bool {
        let back = self.steered
            && !self.joined.is_empty()
            && self.joined.iter().all(|id| {
                pending
                    .iter()
                    .any(|row| row.input_id == *id && !row.steering)
            });
        if back {
            self.view = View::Conclave;
            self.steered = false;
            self.before_steer.clear();
            self.joined.clear();
            return true;
        }
        for row in pending.iter().filter(|row| row.steers_main()) {
            if !self.joined.contains(&row.input_id) {
                self.joined.push(row.input_id.clone());
            }
        }
        false
    }

    pub fn after_steer<'a>(&self, text: &'a str) -> &'a str {
        if self.before_steer.starts_with(text) {
            ""
        } else {
            text.strip_prefix(&self.before_steer).unwrap_or(text)
        }
    }
}

/// A typed extension of prompt.submit; main's bytes remain unchanged.
#[derive(Serialize)]
pub struct SubmitInView<T> {
    #[serde(flatten)]
    pub submit: T,
    #[serde(skip_serializing_if = "View::is_main")]
    pub audience: View,
}

impl<T: Method<Reply = SubmitReply>> Method for SubmitInView<T> {
    const NAME: &'static str = Submit::NAME;
    type Reply = SubmitReply;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{drafts::TileDraft, wire::ReadTranscript};
    use serde_json::{json, to_value};

    #[test]
    fn conclave_labels_follow_role_and_skip_absent_parts() {
        for (role, full, sparse) in [
            ("main", "Kim", "Kim"),
            ("manager", "Kim Foundry PM", "Kim PM"),
            ("thread", "Foundry Kim Wiring", "Kim"),
            ("subagent", "Foundry Kim Wiring", "Kim"),
        ] {
            let read = |fields| serde_json::from_value::<Header>(fields).unwrap();
            let header = read(
                json!({"role": role, "agent_name": "Kim", "project": " Foundry ",
                "thread_title": "Wiring", "session_id": "target"}),
            );
            assert_eq!(header.label(), full);
            assert_eq!(header.session_id, "target");
            assert_eq!(
                read(json!({"role": role, "agent_name": "Kim", "session_id": "target"})).label(),
                sparse
            );
        }
        let unnamed: Header = serde_json::from_value(
            json!({"role":"subagent", "thread_title":"Wiring", "session_id":"target"}),
        )
        .unwrap();
        assert_eq!(unnamed.label(), "Wiring");
    }

    #[test]
    fn conclave_is_opt_in_and_stored_rows_default_to_main() {
        assert!(!View::offered(&[]));
        assert!(!View::offered(&["session-transcript-pages-v1".into()]));
        assert!(View::offered(&[CAPABILITY.into()]));
        let rows: Vec<Message> = serde_json::from_value(json!([
            {"role":"user", "text":"hello"},
            {"role":"assistant", "text":"reply", "audience":"conclave"},
            {"role":"tool", "text":"delivered", "audience":"main", "recipients":[
                {"role":"manager", "agent_name":"Kim", "session_id":"manager"}
            ]},
            {"role":"tool", "text":"ordinary", "audience":"main"}
        ]))
        .unwrap();
        assert_eq!(
            rows.iter().map(View::of).collect::<Vec<_>>(),
            [View::Main, View::Conclave, View::Conclave, View::Main]
        );
        assert!(rows[0].header.is_none());
        assert_eq!(rows[2].recipients[0].session_id, "manager");
    }

    #[test]
    fn conclave_live_turn_and_sent_tool_have_independent_routing() {
        let mut turn = Turn::default();
        turn.start(&json!({}));
        let sent = json!({"agent_messages_sent":[{"session_id":"manager"}]});
        assert_eq!(turn.tool_view("tool.start", &sent), View::Main);
        assert_eq!(
            turn.tool_view("tool.complete", &json!({"agent_messages_sent":[]})),
            View::Main
        );
        assert_eq!(turn.tool_view("tool.complete", &sent), View::Conclave);
        assert_eq!(turn.view, View::Main);
        turn.start(&json!({"audience":"conclave", "header":{
            "role":"manager", "agent_name":"Kim", "session_id":"manager"
        }}));
        assert_eq!(turn.view, View::Conclave);
        assert_eq!(turn.sender.as_ref().unwrap().label(), "Kim PM");
        assert_eq!(turn.tool_view("tool.start", &json!({})), View::Conclave);
        assert!(turn.steer_from_main("Hi 🌱"));
        assert_eq!(turn.view, View::Main);
        assert!(turn.sender.is_none());
        assert_eq!(turn.after_steer("Hi"), "");
        assert_eq!(turn.after_steer("Hi 🌱 and then"), " and then");
        assert!(!turn.steer_from_main("Hi 🌱 and then"));
        assert_eq!(turn.tool_view("tool.complete", &sent), View::Conclave);
        turn.start(&json!({"audience":"conclave"}));
        assert_eq!(turn.after_steer("Hi 🌱 again"), "Hi 🌱 again");
    }

    #[test]
    fn conclave_gets_its_turn_back_only_when_every_joined_message_went_unread() {
        let rows = |rows: &[(&str, bool)]| -> Vec<PendingAdmission> {
            rows.iter()
                .map(|(id, steering)| {
                    serde_json::from_value(json!({
                        "input_id": id, "text": "words", "status": "queued", "steering": steering
                    }))
                    .unwrap()
                })
                .collect()
        };
        let moved = || {
            let mut turn = Turn::default();
            turn.start(&json!({"audience":"conclave"}));
            turn.steer_from_main("Before");
            assert!(!turn.handed_back(&rows(&[("a", true), ("b", true)])));
            turn
        };
        let mut turn = moved();
        assert!(!turn.handed_back(&rows(&[("b", false)])), "a was read");
        assert_eq!(turn.view, View::Main);
        let mut turn = moved();
        assert!(turn.handed_back(&rows(&[("a", false), ("b", false)])));
        assert_eq!(turn.view, View::Conclave);
        assert_eq!(turn.after_steer("Before and after"), "Before and after");
        let next_turn = rows(&[("a", false), ("b", false), ("c", true)]);
        assert!(
            moved().handed_back(&next_turn),
            "c joined the turn after it"
        );
        let mut turn = moved();
        turn.start(&json!({}));
        assert!(!turn.handed_back(&rows(&[("a", false), ("b", false)])));
        assert_eq!(turn.view, View::Main, "the next turn keeps its own view");
    }

    #[test]
    fn conclave_payloads_use_the_same_home_session() {
        let request = |audience| SubmitInView {
            submit: Submit {
                session_id: "home".into(),
                input_id: "input".into(),
                text: "hi".into(),
                typed_style: None,
                queued: None,
                attachments: vec![],
                enhance: None,
                voice: None,
            },
            audience,
        };
        let main = request(View::Main);
        assert_eq!(to_value(&main).unwrap(), to_value(&main.submit).unwrap());
        let other = to_value(request(View::Conclave)).unwrap();
        assert_eq!(other["audience"], "conclave");
        assert_eq!(other["session_id"], "home");
        assert_eq!(SubmitInView::<Submit>::NAME, "prompt.submit");
        let page = |view, cursor: Option<&str>| {
            to_value(ReadTranscript {
                session_id: "home".into(),
                view,
                order: "latest",
                limit: 100,
                cursor: cursor.map(str::to_owned),
                reasoning: None,
            })
            .unwrap()
        };
        assert!(page(None, None).get("view").is_none());
        for (view, scope, cursor) in [(View::Main, "main", "m"), (View::Conclave, "conclave", "c")]
        {
            let page = page(Some(view), Some(cursor));
            assert_eq!(page["view"], scope);
            assert_eq!(page["cursor"], cursor);
        }
    }

    #[test]
    fn conclave_draft_survives_independently_of_main_and_legacy_saves() {
        let mut saved = TileDraft {
            text: "main text".into(),
            conclave_text: "other text".into(),
            ..TileDraft::default()
        };
        let mut wire = to_value(&saved).unwrap();
        assert_eq!(
            serde_json::from_value::<TileDraft>(wire.clone()).unwrap(),
            saved
        );
        wire.as_object_mut().unwrap().remove("conclave_text");
        assert!(
            serde_json::from_value::<TileDraft>(wire)
                .unwrap()
                .conclave_text
                .is_empty()
        );
        saved.text.clear();
        assert!(saved.worth_saving());
    }
}
