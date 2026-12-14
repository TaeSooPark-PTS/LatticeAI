use std::path::Path;
use std::sync::Arc;

use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
use lattice_harness_api::security::PolicyEngine;

pub fn policy(root: &Path) -> Arc<dyn PolicyEngine> {
    let home = root.to_string_lossy().into_owned();
    let data = root.join("data").to_string_lossy().into_owned();
    let work = root.join("work").to_string_lossy().into_owned();
    Arc::new(DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
        &home, &data, &work,
    )))
}
