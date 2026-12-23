//! External plugin support: manifest loading, JSON-over-stdio protocol,
//! process launch policy and lifecycle management.
//!
//! This module is deliberately independent of Tauri so it can be exercised by
//! plain `cargo test` integration tests.

pub mod manager;
pub mod manifest;
pub mod protocol;
pub mod sandbox;

pub use manager::{PluginHost, PluginMeta, PluginStatus, QueryOutcome, RejectedPlugin};
