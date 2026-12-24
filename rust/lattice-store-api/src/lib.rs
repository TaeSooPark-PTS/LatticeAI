//! What the graph store promises, with no storage engine behind it.
//!
//! Crates that only describe or carry graph data depend on this one. `lattice-graph-store`
//! implements [`mutation::GraphWritePort`] and is the only owner of the graph's SQL.

pub mod answers;
pub mod epoch;
pub mod extraction;
pub mod graph;
pub mod lifecycle;
pub mod mutation;
pub mod task_spec;
