//! The one ONNX Runtime environment of this process, and its threads.

mod env;
mod threads;

pub use env::{engine_error, open_realtime, open_shared, shared_threads};
pub use threads::{spawn_realtime, spawn_worker};
