#![allow(clippy::result_large_err)]

pub use lattice_chat_core::{boundary, contracts, inference, pyvalue, redact, sse, stream, worker};

pub mod cloud;
pub mod documents;
pub mod filegen;
pub mod graph;
pub mod helpers;
pub mod history;
pub mod intents;
pub mod pipeline;
pub mod routes;
pub mod state;
pub mod turn;

pub use cloud::{CloudProvider, CloudStatus, EgressAudit, OpenAiCompatibleAdapter, ReviewSink};
pub use contracts::ChatRequest;
pub use inference::{ChatCaller, ChatGate, ChatInference};
pub use routes::{router, MOUNTED};
pub use state::{AuditSink, ChatConfig, ChatState};
pub use turn::{write_chat_turn, RecordedTurn};
pub use worker::{ChatWorker, ModelSnapshot};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
