//! Write a pack once; run it as a WASM component, as a native worker, and in a plain test.
//!
//! ```
//! use lattice_pack_sdk::{Host, Outcome, Pack, PackError, PackResult, Request};
//!
//! #[derive(Default)]
//! struct Shout;
//!
//! impl Pack for Shout {
//!     const MANIFEST: &'static str = include_str!("../../wasm/example-word-count/pack/pack.json");
//!
//!     fn invoke(&mut self, _host: &dyn Host, request: &Request) -> PackResult<Outcome> {
//!         match request.input["text"].as_str() {
//!             Some(text) => Outcome::of(&text.to_uppercase()),
//!             None => Err(PackError::invalid("text is missing").at("/text")),
//!         }
//!     }
//! }
//! ```

pub use protocol::host::{read_all, Host, MAX_BLOB_READ};
pub use protocol::types::*;
pub use protocol::{manifest, schema, types, wire};

#[cfg(target_arch = "wasm32")]
pub mod component;

#[cfg(not(target_arch = "wasm32"))]
pub mod native;

#[cfg(not(target_arch = "wasm32"))]
pub mod testing;

/// A pack.
///
/// A WASM pack starts from `default()` for every invocation. A native pack keeps its value while
/// its process lives, which may be one invocation or many, so nothing that matters belongs in it.
pub trait Pack: Default {
    /// Text of `pack.json`.
    const MANIFEST: &'static str;

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome>;
}

/// Reads the input of an action into a type of the pack.
pub fn input<T: serde::de::DeserializeOwned>(request: &Request) -> PackResult<T> {
    serde_json::from_value(request.input.clone())
        .map_err(|error| PackError::invalid(error.to_string()))
}

/// Makes a [`Pack`] the content of a WASM component. Does nothing for other targets.
#[macro_export]
macro_rules! export_pack {
    ($pack:ty) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            type Exported = $crate::component::Component<$pack>;
            $crate::component::bindings::export!(Exported with_types_in $crate::component::bindings);
        };
    };
}
