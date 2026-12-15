//! Rust-only remote gateway transport; GPUI remains the reconnect authority.
pub mod auth;
pub(crate) mod transport;
pub use transport::{Remote, launch};
pub(crate) use transport::launch_with_hints;
