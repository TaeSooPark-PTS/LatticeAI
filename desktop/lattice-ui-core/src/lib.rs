//! What the desktop application knows and decides, without a window, a GPU or a microphone.
//!
//! The crate that draws holds no rule of its own: how a request is signed in, when a key belongs
//! to the input method and where a window may return to are all decided and tested here.

pub mod chat;
pub mod discovery;
pub mod follow;
pub mod gateway;
pub mod handoff;
pub mod i18n;
pub mod ime;
pub mod light;
pub mod prefs;
pub mod routes;
pub mod sse;
pub mod voice;
pub mod window;
