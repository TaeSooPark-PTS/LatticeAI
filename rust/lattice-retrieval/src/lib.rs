#![allow(clippy::needless_lifetimes, clippy::result_large_err)]

pub mod answer_cache;
pub mod brain_api;
pub mod canvas_api;
pub mod chronicle_api;
pub mod collections_api;
pub mod command_center_api;
pub mod document_parts_api;
pub mod evidence_api;
pub mod garden_api;
pub mod knowledge_graph_api;
pub mod memory_api;
pub mod references_api;
pub mod routes;
pub mod search_api;

pub use routes::router;
