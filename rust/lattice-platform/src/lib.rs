#![allow(clippy::result_large_err)]

pub(crate) use lattice_platform_core::http_reply;
pub use lattice_platform_core::{adminops, knowledge, modelops, shell, workspaceos};

pub mod governance;
pub mod toolsurface;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
