pub mod branching;
pub mod breaker;
pub mod compaction;
pub mod computer;
pub mod context;
pub mod engines;
pub mod gates;
pub mod guided;
pub mod ipc;
pub mod mock;
pub mod orchestrator;
pub mod policy;
pub mod repair;
pub mod router;
pub mod runtime;
pub mod sandbox;
pub mod scheduler;
pub mod slots;
pub mod strategy;
pub mod subagent;
pub mod task;

pub use lattice_harness_api as api;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
