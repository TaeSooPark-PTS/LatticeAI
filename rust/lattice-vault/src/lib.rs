//! The keys that protect one data folder.
//!
//! A random master key opens the sealed key ring. The master key itself is never written: the key
//! file holds one wrapped copy for every way in (this device, the recovery code, a passkey).
//! The key ring holds one data key for the databases and one key for each scope, such as a
//! workspace, so that a scope can be made unreadable by forgetting one key.

pub mod device;
mod error;
pub mod files;
mod keyfile;
mod keyring;
pub mod recovery;
pub mod registry;
pub mod sealed;
mod secret;
mod vault;

pub use error::VaultError;
pub use keyfile::{Intent, KEY_FILE, KEY_FOLDER};
pub use keyring::{Passkey, RevokedScope};
pub use secret::Key;
pub use vault::{Opened, Vault, WayIn};
