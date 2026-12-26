//! The Wayland desktop behind the control session. The compositor gives away
//! one window that the person picked, and nothing else.

pub mod desk;
pub(crate) mod eis;
pub mod guard;
pub(crate) mod hud;
pub(crate) mod input;
pub(crate) mod moves;
pub mod on_demand;
pub(crate) mod outputs;
pub(crate) mod pipewire;
pub mod port;
pub(crate) mod portal;
pub(crate) mod session;
pub mod tokens;
pub(crate) mod window;
