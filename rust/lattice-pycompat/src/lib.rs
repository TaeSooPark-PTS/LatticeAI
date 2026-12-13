//! Python-compatible text, JSON, and time helpers shared by every crate that
//! must reproduce a byte-identical legacy payload.

pub mod pyjson;
pub mod pystr;
pub mod pytime;
pub mod pyutil;
