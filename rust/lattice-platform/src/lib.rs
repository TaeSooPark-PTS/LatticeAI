#![allow(clippy::result_large_err)]

pub(crate) use lattice_auth::http_reply;

pub mod governance;
pub mod toolsurface;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
