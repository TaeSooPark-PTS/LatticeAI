pub mod actionable;
pub mod adapter;
pub mod cancel;
pub mod code;
pub mod computer;
pub mod context;
pub mod contract;
pub mod coverage;
pub mod engine;
pub mod error;
pub mod eval;
pub mod exec;
pub mod ids;
pub mod measurement;
pub mod memory;
pub mod modality;
pub mod model;
pub mod model_kv;
pub mod perception;
pub mod retrieval;
pub mod sandbox;
pub mod security;
pub mod swarm;
pub mod tool;

use std::future::Future;
use std::pin::Pin;

pub use actionable::{ActionCode, ActionableError, RecommendedModel, RemediationAction};
pub use error::{ErrorClass, HarnessError, HarnessResult};

pub const API_VERSION: u32 = contract::IPC.current.major;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
