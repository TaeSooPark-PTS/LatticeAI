//! Checks, builds and creates packs. `cargo pack` runs it.

pub mod bindings;
pub mod bridge;
pub mod build;
pub mod check;
pub mod create;
pub mod run;
pub mod workspace;

/// Every failure here is a message for the person who writes a pack.
pub type Result<T> = std::result::Result<T, String>;
