use std::path::Path;

use lattice_chat_core::cloud::CLOUD_PROVIDER_FILE;
use lattice_harness_api::security::{ProcessRole, SecretRef, SecretStore, SecretValue};
use lattice_ipc::{secret_ref_from_json, KeychainSecretStore};
use serde::Deserialize;
use serde_json::{json, Map, Value};

pub const CLOUD_KEY_REF_FIELD: &str = "api_key_ref";
const CLOUD_KEY_SERVICE: &str = "ai.lattice.ltcai";

#[derive(Debug, Clone, Deserialize)]
pub struct CloudConfigRequest {
    pub mode: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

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

fn validate_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err("base_url must start with https:// or http://".into());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("base_url contains control characters".into());
    }
    Ok(trimmed.to_string())
}

fn atomic_write_private(path: &Path, body: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("create data dir: {error}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).map_err(|error| format!("write temp config: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|error| format!("commit cloud config: {error}"))?;
    Ok(())
}

fn existing_config_object(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// Persists cloud provider settings to `data_dir/cloud_provider.json`, storing API keys in the OS keychain when available.
pub async fn save_cloud_config(
    data_dir: &Path,
    request: &CloudConfigRequest,
) -> Result<(), String> {
    if data_dir.as_os_str().is_empty() {
        return Err("data_dir is not configured".into());
    }
    let mode = request.mode.trim().to_ascii_lowercase();
    let path = data_dir.join(CLOUD_PROVIDER_FILE);
    if mode == "none" || mode.is_empty() {
        return clear_cloud_config(data_dir).await;
    }
    if mode != "api_key" && mode != "cli_oauth" {
        return Err("mode must be one of: api_key, cli_oauth, none".into());
    }
    let existing = existing_config_object(&path);
    let provider = request
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("openai")
        .to_ascii_lowercase();
    let mut next = Map::new();
    next.insert("mode".into(), json!(mode));
    next.insert("provider".into(), json!(provider));
    if let Some(model) = request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        next.insert("model".into(), json!(model));
    }
    if mode == "api_key" {
        if let Some(raw_url) = request.base_url.as_deref() {
            let validated = validate_base_url(raw_url)?;
            if !validated.is_empty() {
                next.insert("base_url".into(), json!(validated));
            }
        }
        let new_key = request
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(key) = new_key {
            let secret_ref = SecretRef {
                service: CLOUD_KEY_SERVICE.to_string(),
                account: format!("cloud_provider:{provider}"),
            };
            let stored_in_keychain = if KeychainSecretStore::available()
                && std::env::var("LATTICEAI_SKIP_KEYCHAIN").as_deref() != Ok("1")
            {
                KeychainSecretStore::for_data_dir(data_dir)
                    .put(
                        ProcessRole::ModelBackend,
                        &secret_ref,
                        SecretValue::new(key.to_string()),
                    )
                    .await
                    .is_ok()
            } else {
                false
            };
            if stored_in_keychain {
                next.insert(
                    CLOUD_KEY_REF_FIELD.into(),
                    json!({"service": secret_ref.service, "account": secret_ref.account}),
                );
            } else {
                next.insert("api_key".into(), json!(key));
            }
        } else if let Some(existing_ref) = existing.get(CLOUD_KEY_REF_FIELD) {
            next.insert(CLOUD_KEY_REF_FIELD.into(), existing_ref.clone());
        } else if let Some(existing_key) = existing
            .get("api_key")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            next.insert("api_key".into(), json!(existing_key));
        } else {
            return Err("api_key is required when mode is api_key".into());
        }
    }
    let mut encoded = serde_json::to_string_pretty(&Value::Object(next))
        .map_err(|error| format!("encode cloud config: {error}"))?;
    encoded.push('\n');
    atomic_write_private(&path, encoded.as_bytes())
}

/// Clears stored cloud provider configuration and removes any referenced OS keychain entry.
pub async fn clear_cloud_config(data_dir: &Path) -> Result<(), String> {
    if data_dir.as_os_str().is_empty() {
        return Err("data_dir is not configured".into());
    }
    let path = data_dir.join(CLOUD_PROVIDER_FILE);
    let existing = existing_config_object(&path);
    if let Some(secret_ref) = existing
        .get(CLOUD_KEY_REF_FIELD)
        .and_then(secret_ref_from_json)
    {
        if KeychainSecretStore::available()
            && std::env::var("LATTICEAI_SKIP_KEYCHAIN").as_deref() != Ok("1")
        {
            let _ = KeychainSecretStore::for_data_dir(data_dir)
                .delete(ProcessRole::ModelBackend, &secret_ref)
                .await;
        }
    }
    atomic_write_private(&path, b"{\n  \"mode\": \"none\"\n}\n")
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

    #[tokio::test]
    async fn save_and_clear_cloud_config_validates_and_persists_safely() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::env::set_var("LATTICEAI_SKIP_KEYCHAIN", "1");
        let err = save_cloud_config(
            dir.path(),
            &CloudConfigRequest {
                mode: "api_key".into(),
                provider: Some("openai".into()),
                api_key: None,
                base_url: None,
                model: None,
            },
        )
        .await;
        assert!(err.is_err());

        let bad_url = save_cloud_config(
            dir.path(),
            &CloudConfigRequest {
                mode: "api_key".into(),
                provider: Some("openai".into()),
                api_key: Some("sk-test-123".into()),
                base_url: Some("ftp://invalid.example".into()),
                model: Some("gpt-4o-mini".into()),
            },
        )
        .await;
        assert!(bad_url.is_err());

        save_cloud_config(
            dir.path(),
            &CloudConfigRequest {
                mode: "api_key".into(),
                provider: Some("openrouter".into()),
                api_key: Some("sk-or-test-123".into()),
                base_url: Some("https://openrouter.ai/api/v1".into()),
                model: Some("openai/gpt-4o-mini".into()),
            },
        )
        .await
        .expect("save cloud config");

        let saved: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(CLOUD_PROVIDER_FILE)).expect("read"),
        )
        .expect("json");
        assert_eq!(saved["mode"], json!("api_key"));
        assert_eq!(saved["provider"], json!("openrouter"));
        assert_eq!(saved["model"], json!("openai/gpt-4o-mini"));

        clear_cloud_config(dir.path()).await.expect("clear");
        let cleared: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(CLOUD_PROVIDER_FILE)).expect("read"),
        )
        .expect("json");
        assert_eq!(cleared["mode"], json!("none"));
    }
}
