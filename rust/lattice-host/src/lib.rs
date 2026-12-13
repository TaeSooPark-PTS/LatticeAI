#![warn(clippy::all)]

pub mod gateway;
pub mod logging;
pub mod supervisor;

pub use gateway::{
    bind_loopback, build_router, serve_gateway, GatewayError, GatewayState, StatusProvider,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
