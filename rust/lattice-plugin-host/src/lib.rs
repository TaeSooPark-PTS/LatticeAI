//! `lattice-pluginhostd`: the separate process that runs WASM packs.
//!
//! The application starts it when a pack runs, over standard input and output, and it ends by
//! itself when nothing runs any more. It has no authority: a component can only call what
//! `plugin.wit` offers, and each of those calls goes back to the application, which decides.
//!
//! `bridge` is a copy of `plugins/tools/pack/src/bridge.rs`, so a pack meets the same rules while
//! it is developed and when it is installed. Change it there first; a test compares both.

pub mod bindings;
pub mod bridge;
pub mod cache;
pub mod engine;
pub mod serve;
