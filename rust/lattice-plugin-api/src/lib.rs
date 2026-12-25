//! What the application needs to work with packs, without the engine that runs them.
//!
//! `types`, `host`, `manifest`, `schema`, `wire`, `plugin.wit` and `pack.schema.json` are copies of
//! the contract in `plugins/protocol`. Change them there first; a test compares both.
//!
//! `daemon` and [`client`] start `lattice-pluginhostd` and talk to it.
//!
//! [`bundle`], [`signature`] and [`transparency`] decide whether a pack or a skill may be
//! installed. [`store`] installs it, and [`registry`] is what the application reads at start.

pub mod bundle;
pub mod checksum;
pub mod client;
pub mod daemon;
pub mod host;
pub mod manifest;
pub mod offline;
pub mod registry;
pub mod schema;
pub mod signature;
pub mod store;
pub mod transparency;
pub mod types;
pub mod wire;

/// Interface of a WASM pack, as text.
pub const PLUGIN_WIT: &str = include_str!("../wit/plugin.wit");

/// JSON Schema of `pack.json`, as text.
pub const PACK_SCHEMA: &str = include_str!("../schema/pack.schema.json");
