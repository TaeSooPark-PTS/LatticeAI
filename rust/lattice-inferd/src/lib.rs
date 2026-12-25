//! Speech on this computer: hearing when somebody talks, stopping at once when they do,
//! and the models behind both. Nothing here opens a network connection.

pub mod asr;
pub mod audio;
pub mod barge;
pub mod command;
pub mod daemon;
pub mod meeting;
pub mod models;
pub mod runtime;
pub mod tasks;
pub mod tts;
pub mod vad;
