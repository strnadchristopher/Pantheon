//! `user-echo-v1`: `message.start` carries the person's prompt that started the turn
//! (`payload.user_message`), so a window that did not send it paints the user bubble before the
//! reply. The window that did send it already shows its own optimistic or queued bubble, so it
//! recognises the echo by its `submission_id` (the `input_id` this window sent) and adds nothing.
//! The echoed row is a plain `user` row: the next `session.resume` replaces the whole transcript
//! with the stored rows, so it is never duplicated there. A backend without the capability sends no
//! `user_message`, so nothing here needs to read the capability.
use crate::wire::Message;
use serde_json::Value;
use std::collections::VecDeque;

/// The `input_id`s this window submitted, newest last. Bounded: an echo arrives when its turn
/// starts, which for a queued prompt is a few turns later, never hundreds.
#[derive(Default, Debug)]
pub struct OwnInputs(VecDeque<String>);

impl OwnInputs {
    const LIMIT: usize = 256;

    pub fn note(&mut self, id: &str) {
        if id.is_empty() || self.contains(id) {
            return;
        }
        if self.0.len() == Self::LIMIT {
            self.0.pop_front();
        }
        self.0.push_back(id.to_owned());
    }

    pub fn contains(&self, id: &str) -> bool {
        self.0.iter().any(|own| own == id)
    }
}

/// The user row a `message.start` adds to the thread, if any. `awaiting_own` is true while this
/// window has a send of its own in flight: an echo with no `submission_id` (a gateway that has
/// none) is then taken to be that send and adds nothing.
pub fn echoed_message(payload: &Value, own: &OwnInputs, awaiting_own: bool) -> Option<Message> {
    let echo = payload
        .get("user_message")
        .filter(|echo| echo.is_object())?;
    match echo.get("submission_id").and_then(Value::as_str) {
        Some(id) if own.contains(id) => return None,
        None if awaiting_own => return None,
        _ => {}
    }
    let mut text = echo
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    // The transcript's projection of a stored user image row: the caption, a blank line, one ref
    // per attachment (`tui_gateway/session_history.py::_user_image_display_text`).
    let refs: Vec<&str> = echo
        .get("attachments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|file| file.get("ref").and_then(Value::as_str))
        .filter(|reference| !text.contains(reference))
        .collect();
    if !refs.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&refs.join("\n"));
    }
    if text.trim().is_empty() {
        return None;
    }
    let mut message = Message::plain("user", text);
    // Another project agent wrote it: the live row carries what the stored one will.
    if let Some(sender) = echo.get("agent_sender").filter(|sender| sender.is_object()) {
        message.display_kind = Some(crate::agent_messages::KIND.to_owned());
        message.display_metadata = serde_json::json!({ crate::agent_messages::KIND: sender });
    }
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn start(submission_id: Value) -> Value {
        json!({"turn_id": "t", "user_message": {
            "text": "look at this", "submission_id": submission_id, "message_uid": null,
            "attachments": [{"name": "a.png", "mime": "image/png", "kind": "image",
                             "path": "/x/a.png", "ref": "@image:/x/a.png"}],
            "session_refs": []}})
    }

    #[test]
    fn another_clients_prompt_becomes_a_user_row_with_its_attachment_refs() {
        let message = echoed_message(&start(json!("phone-1")), &OwnInputs::default(), true)
            .expect("foreign echo");
        assert_eq!(message.role, "user");
        assert_eq!(message.text(), "look at this\n\n@image:/x/a.png");
        assert_eq!(message.display_kind, None);
    }

    #[test]
    fn an_agents_message_arrives_live_with_its_sender() {
        let mut payload = start(json!("agent-message:1"));
        payload["user_message"]["agent_sender"] = json!({"agent_name": "Ada", "session_id": "s1"});
        let message = echoed_message(&payload, &OwnInputs::default(), false).expect("echo");
        let (sender, _) = crate::agent_messages::agent_message(&message).expect("sender");
        assert_eq!(
            (sender.name.as_str(), sender.session.as_str()),
            ("Ada", "s1")
        );
    }

    #[test]
    fn this_windows_own_submission_is_never_painted_twice() {
        let mut own = OwnInputs::default();
        own.note("desk-1");
        assert!(echoed_message(&start(json!("desk-1")), &own, false).is_none());
        // Still recognised after its receipt cleared the pending send (a queued prompt starting later).
        assert!(echoed_message(&start(json!("desk-1")), &own, false).is_none());
        assert!(echoed_message(&start(json!("desk-2")), &own, false).is_some());
    }

    #[test]
    fn an_echo_without_submission_id_defers_to_a_send_in_flight() {
        let own = OwnInputs::default();
        assert!(echoed_message(&start(Value::Null), &own, true).is_none());
        assert!(echoed_message(&start(Value::Null), &own, false).is_some());
    }

    #[test]
    fn machine_turns_and_old_backends_add_nothing() {
        let own = OwnInputs::default();
        assert!(echoed_message(&json!({}), &own, false).is_none());
        assert!(
            echoed_message(
                &json!({"display_kind": "process_complete", "text": "done"}),
                &own,
                false
            )
            .is_none()
        );
    }

    #[test]
    fn own_inputs_stay_bounded_and_forget_the_oldest() {
        let mut own = OwnInputs::default();
        for n in 0..300 {
            own.note(&format!("id-{n}"));
        }
        assert!(!own.contains("id-0"));
        assert!(own.contains("id-299"));
        assert_eq!(own.0.len(), OwnInputs::LIMIT);
    }
}
