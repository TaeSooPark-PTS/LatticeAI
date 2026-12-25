//! A small language model of the Llama family on the processor, for the experiments beside it.
//!
//! It reads the files that such models come in, answers with a cache that can hold a tree of
//! drafts, runs any range of its layers, and trains itself or an adapter on it.

pub mod adapter;
pub mod base;
pub mod config;
pub mod files;
pub mod linear;
pub mod math;
pub mod meter;
pub mod model;
pub mod talk;
pub mod train;
pub mod wear;
pub mod words;

pub use adapter::{Adapter, Method};
pub use config::Config;
pub use model::{Cache, Model, Step};
pub use words::Words;
