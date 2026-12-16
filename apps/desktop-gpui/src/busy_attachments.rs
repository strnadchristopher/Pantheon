//! A message typed while a turn runs (steer or queue) may carry the composer's attachments.
//! `prompt.submit` (queue) takes them on every owner; `session.steer` only on an owner that lists
//! `steer-attachments-v1`, which steers the text and queues the text with the attachments as the next
//! prompt. Without it the composer keeps today's refusal and the draft, so nothing is dropped.
use crate::wire::Attachment;

/// Today's refusal on an owner without `steer-attachments-v1`.
pub const STEER_REFUSAL: &str = "Send attachments after this turn finishes";
pub const NOT_READY: &str =
    "Attachments are still uploading · wait, or retry or remove a failed one";
/// Shown when the owner steered the text and queued the attachments behind the running turn.
pub const QUEUED_NOTICE: &str = "Attachments will be sent when this turn finishes";

/// One composer chip: a staged image (`image.attach_bytes`) or a file's text reference (`file.attach`).
pub struct Chip<'a> {
    pub staged: Option<&'a Attachment>,
    pub reference: Option<&'a str>,
}

/// The text and attachments a busy-time send carries, as `submit_text` builds a normal prompt's: the
/// typed text followed by each file reference, and the staged images.
pub fn busy_payload(
    text: &str,
    chips: &[Chip],
    steer: bool,
    steer_attachments: bool,
) -> Result<(String, Vec<Attachment>), &'static str> {
    if chips.is_empty() {
        return Ok((text.to_owned(), Vec::new()));
    }
    if steer && !steer_attachments {
        return Err(STEER_REFUSAL);
    }
    if chips
        .iter()
        .any(|chip| chip.staged.is_none() && chip.reference.is_none())
    {
        return Err(NOT_READY);
    }
    let text = std::iter::once(text)
        .chain(chips.iter().filter_map(|chip| chip.reference))
        .collect::<Vec<_>>()
        .join("\n\n");
    let attachments = chips
        .iter()
        .filter_map(|chip| chip.staged.cloned())
        .collect();
    Ok((text, attachments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Attachment {
        Attachment {
            path: "/cache/a.png".into(),
            mime: "image/png".into(),
        }
    }

    #[test]
    fn no_chips_sends_the_text_alone_everywhere() {
        assert_eq!(
            busy_payload("hi", &[], true, false),
            Ok(("hi".into(), Vec::new()))
        );
    }

    #[test]
    fn an_owner_without_the_capability_keeps_the_steer_refusal() {
        let staged = image();
        let chips = [Chip {
            staged: Some(&staged),
            reference: None,
        }];
        assert_eq!(busy_payload("hi", &chips, true, false), Err(STEER_REFUSAL));
        // A queued send is prompt.submit, which takes attachments on every owner.
        assert!(busy_payload("hi", &chips, false, false).is_ok());
    }

    #[test]
    fn a_capable_steer_carries_images_and_file_references_like_a_prompt() {
        let staged = image();
        let chips = [
            Chip {
                staged: Some(&staged),
                reference: None,
            },
            Chip {
                staged: None,
                reference: Some("@file:`/w/notes.md`"),
            },
        ];
        assert_eq!(
            busy_payload("look", &chips, true, true),
            Ok(("look\n\n@file:`/w/notes.md`".into(), vec![image()]))
        );
    }

    #[test]
    fn an_unstaged_chip_holds_the_send() {
        let chips = [Chip {
            staged: None,
            reference: None,
        }];
        assert_eq!(busy_payload("hi", &chips, true, true), Err(NOT_READY));
    }
}
