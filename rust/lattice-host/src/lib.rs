#![warn(clippy::all)]

pub mod egress;
pub mod gateway;
pub mod harness_support;
pub mod logging;
pub mod supervisor;
pub mod worker_gateway;

pub use gateway::{
    bind_loopback, build_router, serve_gateway, GatewayError, GatewayState, StatusProvider,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
