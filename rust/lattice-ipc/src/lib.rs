pub mod approvals;
pub mod audit;
pub mod client;
pub mod fsutil;
pub mod keychain;
pub mod migration;
pub mod secrets;
pub mod server;

pub use approvals::ProposalApprovalBroker;
pub use audit::JsonlAuditSink;
pub use client::IpcClient;
pub use keychain::{secret_ref_from_json, KeychainSecretStore};
pub use lattice_harness_api::API_VERSION;
pub use migration::{
    migrate_plaintext_secrets, restore_plaintext_secrets, MigratedSecret, MigrationReport,
    RestoreReport, SecretLocation, MIGRATION_RECORD_FILE, SECRET_SERVICE,
};
pub use secrets::{authorize_secret_access, MemorySecretStore};
pub use server::{IpcServer, IpcServerConfig, IpcServerHandle};

pub fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}
