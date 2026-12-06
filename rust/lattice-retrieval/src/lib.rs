#![allow(clippy::needless_lifetimes, clippy::result_large_err)]

pub mod collections_api;
pub mod knowledge_graph_api;
pub mod routes;
pub mod search_api;

pub use routes::router;
