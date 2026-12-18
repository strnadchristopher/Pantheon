//! The profile's shared prompt history (`<profile home>/.hermes_history`, the
//! file the CLI and TUI keep), appended through the owner's
//! `prompt.history.add` so a desktop prompt shows up in their Up-arrow recall.
//!
//! The desktop only writes it. It never reads it back to complete a draft: past
//! sentences offered as ghost text were unwanted.
use crate::wire::Method;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
pub struct AddPromptHistory {
    pub text: String,
}
impl Method for AddPromptHistory {
    const NAME: &'static str = "prompt.history.add";
    type Reply = Value;
}
