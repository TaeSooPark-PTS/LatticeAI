//! The desktop of an X11 session.
//!
//! X11 keeps no program from any other. Whatever this module refuses, it
//! refuses by itself.

pub mod capture;
mod display;
pub mod guard;
mod hud;
mod input;
mod keymap;
pub mod port;
pub(crate) mod server;
mod shared;
pub mod watch;
mod window;
