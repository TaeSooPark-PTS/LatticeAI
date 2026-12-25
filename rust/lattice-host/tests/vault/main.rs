mod backups;
#[path = "../common/mod.rs"]
mod common;
mod erase;
mod home;
#[cfg(target_os = "linux")]
mod kept_prompts;
#[path = "../common/product_controls.rs"]
mod product_controls;
mod protection;
mod redacted;
#[path = "../../../lattice-auth/tests/common/security_key.rs"]
mod security_key;
mod signing;
