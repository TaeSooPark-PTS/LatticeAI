//! The shared-memory operations that the lease, the permits and the input ledger rest on.
//!
//! The model checker compiles the same modules against its own versions of these.

pub(crate) use std::sync::{atomic, Arc};
