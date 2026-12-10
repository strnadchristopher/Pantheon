//! The MVP shell hides surfaces without deleting them. Build with
//! `--features full-shell` to bring every hidden surface back.
pub const MVP: bool = cfg!(not(feature = "full-shell"));
