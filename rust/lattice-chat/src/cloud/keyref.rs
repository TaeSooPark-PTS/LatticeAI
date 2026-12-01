use std::path::Path;

use lattice_harness_api::security::ProcessRole;
use lattice_ipc::{secret_ref_from_json, KeychainSecretStore};
use serde_json::{Map, Value};

pub const CLOUD_KEY_REF_FIELD: &str = "api_key_ref";

pub fn resolve(data_dir: &Path, reference: &Value) -> Option<String> {
    let secret = secret_ref_from_json(reference)?;
    KeychainSecretStore::for_data_dir(data_dir)
        .get_blocking(ProcessRole::ModelBackend, &secret)
        .ok()
        .map(|value| value.expose().trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn stored_cloud_key(data_dir: &Path, object: &Map<String, Value>) -> Option<String> {
    resolve(data_dir, object.get(CLOUD_KEY_REF_FIELD)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_complete_reference_is_looked_up() {
        assert!(secret_ref_from_json(&json!({"service": "s", "account": "a"})).is_some());
        assert!(secret_ref_from_json(&json!({"service": "s"})).is_none());
        assert!(secret_ref_from_json(&json!({"service": " ", "account": "a"})).is_none());
        assert!(secret_ref_from_json(&json!("s/a")).is_none());
        let dir = tempfile::tempdir().expect("tempdir");
        let object = json!({"mode": "api_key"});
        assert_eq!(
            stored_cloud_key(dir.path(), object.as_object().unwrap()),
            None
        );
        let missing = json!({"api_key_ref": {"service": "ai.lattice.ltcai.test", "account": "absent-account-for-tests"}});
        assert_eq!(
            stored_cloud_key(dir.path(), missing.as_object().unwrap()),
            None
        );
    }
}
