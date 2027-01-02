//! The pictures of one of the person's messages. A stored row names each as an `@image:<path>` line
//! around the words (`tui_gateway/session_history.py`); a message still on its way carries the
//! images it was staged with. Both are shown as pictures, never as the path.
use crate::{
    markdown::{self, MdBlock},
    wire::{Attachment, Message},
};

/// The staged images of a message this window sent, in its `display_metadata`.
const STAGED: &str = "composer_images";
/// The store's stand-in for an image the model was given; the reference names the same one.
const PLACEHOLDER: &str = "[screenshot]";

/// The path of a whole-line `@image:` reference, quoted as `format_reference_value` quotes it.
fn reference(line: &str) -> Option<&str> {
    let value = line.trim().strip_prefix("@image:")?;
    let quote = value.chars().next()?;
    if matches!(quote, '`' | '"' | '\'') {
        return value[1..]
            .strip_suffix(quote)
            .filter(|path| !path.is_empty() && !path.contains(quote));
    }
    (!value.contains(char::is_whitespace)).then_some(value)
}

/// The words of a message, and the images referenced on the lines that open or close it. A
/// reference among the words stays there.
pub fn split(text: &str) -> (&str, Vec<&str>) {
    let mut words = text;
    let mut opening = Vec::new();
    loop {
        let (line, rest) = words.split_once('\n').unwrap_or((words, ""));
        let Some(path) = reference(line) else { break };
        opening.push(path);
        words = rest.trim_start_matches(['\r', '\n']);
    }
    let mut closing = Vec::new();
    let mut tail = words;
    loop {
        let (rest, line) = tail.rsplit_once('\n').unwrap_or(("", tail));
        if let Some(path) = reference(line) {
            closing.push(path);
            words = rest.trim_end();
        } else if tail.is_empty() || !(line.trim().is_empty() || line.trim() == PLACEHOLDER) {
            break;
        }
        tail = rest;
    }
    opening.extend(closing.into_iter().rev());
    (words, opening)
}

/// Whether two rows say the same thing. The stored row names its images in its text; the one this
/// window painted when it was sent does not.
pub fn same_message(a: &str, b: &str) -> bool {
    a == b || {
        let (a, b) = (split(a).0.trim(), split(b).0.trim());
        !a.is_empty() && a == b
    }
}

/// Keep the images a message is sent with on its row, until the stored one names them.
pub fn attach(message: &mut Message, images: &[Attachment]) {
    if images.is_empty() {
        return;
    }
    if !message.display_metadata.is_object() {
        message.display_metadata = serde_json::json!({});
    }
    message.display_metadata[STAGED] = images.iter().map(|image| image.path.as_str()).collect();
}

/// The blocks of one of the person's messages: the words, then the pictures.
pub fn blocks(message: &Message) -> Vec<MdBlock> {
    let text = message.text_str();
    let (words, named) = split(&text);
    let staged = message.display_metadata[STAGED].as_array();
    let staged = staged
        .into_iter()
        .flatten()
        .filter_map(|path| path.as_str());
    let mut blocks = markdown::parse(words);
    blocks.extend(named.into_iter().chain(staged).map(|path| MdBlock::Media {
        path: path.to_owned(),
        settled: true,
    }));
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORED: &str =
        "/home/u/.hermes/cache/documents/native-inputs/009ceb84/upload_np35ydf3.png";

    fn pictures(message: &Message) -> Vec<String> {
        blocks(message)
            .into_iter()
            .filter_map(|block| match block {
                MdBlock::Media { path, .. } => Some(path),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_stored_image_is_a_picture_under_the_words() {
        for gap in ["\n", "\n\n"] {
            let row = Message::plain(
                "user",
                format!("Something is wrong with tequila 1.1.0{gap}@image:{STORED}"),
            );
            let blocks = blocks(&row);
            assert!(
                matches!(&blocks[0], MdBlock::Paragraph(p) if p.text == "Something is wrong with tequila 1.1.0")
            );
            assert_eq!(pictures(&row), [STORED]);
            assert_eq!(blocks.len(), 2);
        }
        // A list would otherwise take the reference in as its last item's text.
        let list = Message::plain("user", format!("- a\n- b\n@image:{STORED}"));
        assert_eq!(pictures(&list), [STORED]);
    }

    #[test]
    fn references_are_read_as_the_gateway_writes_them() {
        assert_eq!(
            split("@image:/a.png\n\nlook\n\n@image:`/b c.png`\n@image:\"/d`.png\"\n[screenshot]"),
            ("look", vec!["/a.png", "/b c.png", "/d`.png"])
        );
        assert_eq!(split("@image:/a.png"), ("", vec!["/a.png"]));
        for typed in [
            "see @image:/a.png",
            "@image:/a b.png",
            "@image:",
            "a [screenshot]\n[screenshot]",
            "a\n@image:/a.png\nb\n",
            "",
        ] {
            assert_eq!(split(typed), (typed, vec![]));
        }
    }

    #[test]
    fn a_message_on_its_way_shows_its_images_and_keeps_its_words() {
        let mut row = Message::plain("user", "look".into());
        attach(&mut row, &[]);
        assert!(row.display_metadata.is_null());
        let image = Attachment {
            path: "/cache/a.png".into(),
            mime: "image/png".into(),
        };
        attach(&mut row, &[image]);
        assert_eq!(row.text(), "look");
        assert_eq!(pictures(&row), ["/cache/a.png"]);
    }

    #[test]
    fn a_stored_row_is_the_message_that_was_sent() {
        let stored = format!("look\n@image:{STORED}");
        assert!(same_message(&stored, "look"));
        assert!(!same_message(&stored, "look again"));
        assert!(!same_message("@image:/a.png", "@image:/b.png"));
    }
}
