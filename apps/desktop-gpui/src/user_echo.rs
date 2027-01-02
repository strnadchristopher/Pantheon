//! `user-echo-v1`: `message.start` carries the person's prompt that started the turn
//! (`payload.user_message`), so a window that did not send it paints the user bubble before the
//! reply. The window that did send it already shows its own optimistic or queued bubble, so it
//! recognises the echo by its `submission_id` (the `input_id` this window sent) and adds nothing.
//! The echoed row is a plain `user` row: the next `session.resume` replaces the whole transcript
//! with the stored rows, so it is never duplicated there. A backend without the capability sends no
//! `user_message`, so nothing here needs to read the capability.
use crate::wire::{Message, PendingAdmission};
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

/// Adds the prompts a snapshot holds only in `pending` to the rows read with it, and says how many.
/// A turn is announced before its prompt is stored (a new Home thread says `transcript_changed` in
/// between), so a transcript read then would otherwise take the person's message off the screen.
/// `held` are the rows kept above `rows`; `in_flight` is a send this window still paints itself.
/// `view` is the main agent's view on screen: a prompt of its other view stays out of this one.
pub fn keep_opening_prompts(
    held: &[Message],
    rows: &mut Vec<Message>,
    pending: &[PendingAdmission],
    in_flight: Option<&str>,
    view: Option<crate::conclave::View>,
) -> usize {
    let stored = rows.len();
    for prompt in pending.iter().filter(|prompt| {
        prompt.is_opening_prompt() && view.is_none_or(|view| view == prompt.audience)
    }) {
        let shown = || held.iter().chain(rows.iter()).rev();
        let by_id = shown().any(|row| {
            row.role == "user"
                && row.display_metadata["submission_id"].as_str() == Some(&prompt.input_id)
        });
        // A row with no id (a live bubble, an older gateway): the newest thing said is this prompt.
        let by_words = shown().find(|row| row.role == "user").is_some_and(|row| {
            row.display_metadata["submission_id"].is_null()
                && crate::user_images::same_message(&row.text(), &prompt.text)
        });
        if by_id || by_words || in_flight == Some(prompt.text.as_str()) {
            continue;
        }
        let mut row = Message::plain("user", prompt.text.clone());
        row.audience = prompt.audience;
        row.display_metadata = serde_json::json!({ "submission_id": prompt.input_id });
        rows.push(row);
    }
    rows.len() - stored
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pending(id: &str, text: &str, extra: Value) -> PendingAdmission {
        let mut item =
            json!({"input_id": id, "text": text, "status": "started", "automation": false});
        for (key, value) in extra.as_object().unwrap() {
            item[key] = value.clone();
        }
        serde_json::from_value(item).unwrap()
    }

    fn stored(id: &str, text: &str) -> Message {
        let mut row = Message::plain("user", text.into());
        row.display_metadata = json!({"submission_id": id});
        row
    }

    fn texts(rows: &[Message]) -> Vec<String> {
        rows.iter().map(Message::text).collect()
    }

    #[test]
    fn a_read_before_the_prompt_is_stored_keeps_it_and_a_later_read_shows_it_once() {
        let prompt = [pending("new", "handle restarts", json!({}))];
        let mut rows = vec![
            stored("old", "hello"),
            Message::plain("assistant", "hi".into()),
        ];
        assert_eq!(keep_opening_prompts(&[], &mut rows, &prompt, None, None), 1);
        assert_eq!(texts(&rows), ["hello", "hi", "handle restarts"]);
        // The turn stored it (the receipt is still listed) and has answered in part.
        let mut rows = vec![
            stored("new", "handle restarts\n\n@image:/a.png"),
            Message::plain("assistant", "looking".into()),
        ];
        assert_eq!(keep_opening_prompts(&[], &mut rows, &prompt, None, None), 0);
        // The same words said before are another message.
        let mut rows = vec![stored("old", "handle restarts")];
        assert_eq!(keep_opening_prompts(&[], &mut rows, &prompt, None, None), 1);
    }

    #[test]
    fn a_prompt_already_on_screen_is_not_painted_again() {
        let prompt = [pending("new", "handle restarts", json!({}))];
        let mut tail = vec![Message::plain("assistant", "looking".into())];
        let held = [stored("new", "handle restarts")];
        assert_eq!(
            keep_opening_prompts(&held, &mut tail, &prompt, None, None),
            0
        );
        let held = [Message::plain("user", "handle restarts".into())];
        assert_eq!(
            keep_opening_prompts(&held, &mut tail, &prompt, None, None),
            0
        );
        let sending = Some("handle restarts");
        assert_eq!(
            keep_opening_prompts(&[], &mut tail, &prompt, sending, None),
            0
        );
    }

    #[test]
    fn queued_steering_and_machine_inputs_are_not_opening_prompts() {
        for extra in [
            json!({"status": "queued"}),
            json!({"steering": true}),
            json!({"automation": true}),
            json!({"display_kind": "agent_message"}),
            json!({"text": " "}),
        ] {
            let item = [pending("new", "words", extra)];
            assert_eq!(
                keep_opening_prompts(&[], &mut Vec::new(), &item, None, None),
                0
            );
        }
    }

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
    fn an_unstored_prompt_shows_only_in_the_view_it_was_typed_in() {
        use crate::conclave::View;
        let prompt = [pending(
            "c",
            "ask the courier",
            json!({"audience": "conclave"}),
        )];
        let mut rows = Vec::new();
        let main = Some(View::Main);
        assert_eq!(keep_opening_prompts(&[], &mut rows, &prompt, None, main), 0);
        let conclave = Some(View::Conclave);
        assert_eq!(
            keep_opening_prompts(&[], &mut rows, &prompt, None, conclave),
            1
        );
        assert_eq!(View::of(&rows[0]), View::Conclave);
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
