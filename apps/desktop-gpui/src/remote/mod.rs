//! Rust-only remote gateway transport; GPUI remains the reconnect authority.
pub mod auth;
mod transport;
pub use transport::{Remote, launch};
