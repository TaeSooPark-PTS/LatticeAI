//! The contract between Lattice AI and its packs.
//!
//! `wit/plugin.wit` is the interface of a WASM pack. The Rust types here carry the same data for
//! native packs, for tests and for the manifest. This crate never depends on the application.

pub mod host;
pub mod manifest;
pub mod schema;
pub mod types;
pub mod wire;

/// Interface of a WASM pack, as text.
pub const PLUGIN_WIT: &str = include_str!("../wit/plugin.wit");

/// JSON Schema of `pack.json`, as text.
pub const PACK_SCHEMA: &str = include_str!("../schema/pack.schema.json");
