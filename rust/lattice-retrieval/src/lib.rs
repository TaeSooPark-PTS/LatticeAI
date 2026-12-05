#![allow(clippy::needless_lifetimes, clippy::result_large_err)]

pub use lattice_retrieval_engine::*;

pub mod brain_api;
pub mod chronicle_api;
pub mod collections_api;
pub mod command_center_api;
pub mod evidence_api;
pub mod garden_api;
pub mod knowledge_graph_api;
pub mod memory_api;
pub mod rag_eval;
pub mod rag_eval_chat;
pub mod rag_eval_dataset;
pub mod rag_eval_grounded;
pub mod routes;
pub mod search_api;

pub use rag_eval::{run_default_rag_evaluation, RagEvalReport};
pub use routes::router;
