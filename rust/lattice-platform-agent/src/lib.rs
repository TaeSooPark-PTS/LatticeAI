#![allow(clippy::result_large_err)]

pub mod governance;
mod isolated;
pub mod toolsurface;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
