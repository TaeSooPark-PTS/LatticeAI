#![allow(clippy::needless_lifetimes, clippy::result_large_err)]

pub use lattice_retrieval_engine::*;

pub mod collections_api;
pub mod knowledge_graph_api;
pub mod routes;
pub mod search_api;

pub use routes::router;
