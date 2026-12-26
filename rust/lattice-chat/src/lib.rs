#![allow(clippy::result_large_err)]

pub mod boundary;
pub mod cloud;
pub mod contracts;
pub mod documents;
pub mod filegen;
pub mod graph;
pub mod helpers;
pub mod history;
pub mod inference;
pub mod intents;
pub mod noticed;
pub mod pipeline;
pub mod publication;
pub mod pyvalue;
pub mod redact;
pub mod routes;
pub mod sse;
pub mod state;
pub mod stream;
mod sync;
pub mod turn;
pub mod worker;

pub use inference::{ChatCaller, ChatGate, ChatInference, ChatRoute};
pub use noticed::{NoticedText, NoticedTexts};
pub use publication::{ContextDeps, PublicationGate, PublicationMode};
pub use routes::{router, MOUNTED};
pub use state::{AuditSink, ChatConfig, ChatState};
pub use turn::{write_chat_turn, RecordedTurn};
pub use worker::{ChatLayout, ChatWorker, LocalEndpoint, ModelSnapshot};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
