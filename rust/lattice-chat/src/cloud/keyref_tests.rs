use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex as StdMutex;

use lattice_harness_api::{BoxFuture, HarnessResult};
use serde_json::json;

use super::*;

#[derive(Default)]
struct FakeSecrets {
    items: StdMutex<HashMap<(String, String), String>>,
    fail_put: AtomicBool,
    fail_delete: AtomicBool,
    corrupt_read: AtomicBool,
}

impl FakeSecrets {
    fn count(&self) -> usize {
        self.items.lock().expect("items").len()
    }

    fn values(&self) -> Vec<String> {
        self.items
            .lock()
            .expect("items")
            .values()
            .cloned()
            .collect()
    }
}

impl SecretStore for FakeSecrets {
    fn get<'a>(
        &'a self,
        _requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<SecretValue>> {
        Box::pin(async move {
            if self.corrupt_read.load(Ordering::SeqCst) {
                return Ok(SecretValue::new("tampered".to_string()));
            }
            self.items
                .lock()
                .expect("items")
                .get(&(secret.service.clone(), secret.account.clone()))
                .cloned()
                .map(SecretValue::new)
                .ok_or_else(|| HarnessError::not_found("secret"))
        })
    }

    fn put<'a>(
        &'a self,
        _requester: ProcessRole,
        secret: &'a SecretRef,
        value: SecretValue,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            if self.fail_put.load(Ordering::SeqCst) {
                return Err(HarnessError::internal("keychain locked"));
            }
            self.items.lock().expect("items").insert(
                (secret.service.clone(), secret.account.clone()),
                value.expose().to_string(),
            );
            Ok(())
        })
    }

    fn delete<'a>(
        &'a self,
        _requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            if self.fail_delete.load(Ordering::SeqCst) {
                return Err(HarnessError::internal("keychain busy"));
            }
            self.items
                .lock()
                .expect("items")
                .remove(&(secret.service.clone(), secret.account.clone()))
                .map(|_| ())
                .ok_or_else(|| HarnessError::not_found("secret"))
        })
    }
}

fn request(provider: &str, key: Option<&str>, base_url: Option<&str>) -> CloudConfigRequest {
    CloudConfigRequest {
        mode: "api_key".into(),
        provider: Some(provider.into()),
        api_key: key.map(str::to_string),
        base_url: base_url.map(str::to_string),
        model: Some("m".into()),
        allow_file_fallback: false,
    }
}

fn keychain() -> (Arc<FakeSecrets>, CloudKeyStore) {
    let fake = Arc::new(FakeSecrets::default());
    let store = CloudKeyStore::with_secret_store(Some(fake.clone() as Arc<dyn SecretStore>));
    (fake, store)
}

fn saved(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join(CLOUD_PROVIDER_FILE)).expect("read"))
        .expect("json")
}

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
async fn validation_rejects_missing_keys_and_bad_urls() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (_, store) = keychain();
    assert!(store
        .save(dir.path(), &request("openai", None, None))
        .await
        .is_err());
    assert!(store
        .save(
            dir.path(),
            &request("openai", Some("sk-x"), Some("ftp://invalid.example"))
        )
        .await
        .is_err());
    assert!(!dir.path().join(CLOUD_PROVIDER_FILE).exists());
}

#[tokio::test]
async fn without_a_keychain_the_file_fallback_must_be_explicit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = CloudKeyStore::with_secret_store(None);
    let refused = store
        .save(dir.path(), &request("openai", Some("sk-file-1"), None))
        .await
        .expect_err("silent file fallback");
    assert!(refused.contains("allow_file_fallback"), "{refused}");
    assert!(!refused.contains("sk-file-1"));
    assert!(!dir.path().join(CLOUD_PROVIDER_FILE).exists());

    let mut explicit = request("openai", Some("sk-file-1"), None);
    explicit.allow_file_fallback = true;
    store.save(dir.path(), &explicit).await.expect("fallback");
    assert_eq!(saved(dir.path())["api_key"], json!("sk-file-1"));
    let status = store.status(dir.path());
    assert_eq!(status.location, KeyLocation::File);
    assert!(!status.keychain_available);
    #[cfg(unix)]
    assert_eq!(status.file_permissions.as_deref(), Some("0600"));
    let rendered = serde_json::to_string(&status).expect("status json");
    assert!(!rendered.contains("sk-file-1"));
}

#[tokio::test]
async fn keychain_saves_verify_read_back_and_keep_the_key_out_of_the_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (fake, store) = keychain();
    store
        .save(
            dir.path(),
            &request(
                "openrouter",
                Some("sk-kc-1"),
                Some("https://openrouter.ai/api/v1/"),
            ),
        )
        .await
        .expect("save");
    let raw = std::fs::read_to_string(dir.path().join(CLOUD_PROVIDER_FILE)).expect("read");
    assert!(!raw.contains("sk-kc-1"), "{raw}");
    let config = saved(dir.path());
    assert_eq!(config["base_url"], json!("https://openrouter.ai/api/v1"));
    assert!(config[CLOUD_KEY_REF_FIELD]["account"]
        .as_str()
        .is_some_and(|account| account.starts_with("cloud_provider:openrouter:")));
    assert_eq!(fake.values(), vec!["sk-kc-1".to_string()]);
    assert_eq!(store.status(dir.path()).location, KeyLocation::Keychain);

    fake.corrupt_read.store(true, Ordering::SeqCst);
    let mismatch = store
        .save(dir.path(), &request("openrouter", Some("sk-kc-2"), None))
        .await
        .expect_err("read-back mismatch");
    assert!(mismatch.contains("different value"), "{mismatch}");
    fake.corrupt_read.store(false, Ordering::SeqCst);
    assert_eq!(fake.values(), vec!["sk-kc-1".to_string()]);
    assert_eq!(
        saved(dir.path()),
        config,
        "a failed save leaves the old config"
    );

    fake.fail_put.store(true, Ordering::SeqCst);
    let mut fallback = request("openrouter", Some("sk-kc-3"), None);
    fallback.allow_file_fallback = true;
    store.save(dir.path(), &fallback).await.expect("fallback");
    assert_eq!(store.status(dir.path()).location, KeyLocation::File);
    assert_eq!(fake.count(), 0, "the replaced keychain key is cleaned up");
}

#[tokio::test]
async fn a_key_is_never_inherited_by_a_new_provider_or_endpoint() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (fake, store) = keychain();
    store
        .save(
            dir.path(),
            &request("openai", Some("sk-a"), Some("https://api.openai.com/v1")),
        )
        .await
        .expect("save");
    let before = saved(dir.path());

    let provider_change = store
        .save(
            dir.path(),
            &request("groq", None, Some("https://api.openai.com/v1")),
        )
        .await;
    assert!(provider_change.is_err());
    let endpoint_change = store
        .save(
            dir.path(),
            &request("openai", None, Some("https://attacker.example/v1")),
        )
        .await;
    assert!(endpoint_change.is_err());
    assert_eq!(saved(dir.path()), before);

    store
        .save(
            dir.path(),
            &request("openai", None, Some("https://api.openai.com/v1/")),
        )
        .await
        .expect("same destination keeps its key");
    assert_eq!(
        saved(dir.path())[CLOUD_KEY_REF_FIELD],
        before[CLOUD_KEY_REF_FIELD]
    );
    store
        .save(dir.path(), &request("openai", None, None))
        .await
        .expect("an omitted base_url means the provider default, which is unchanged");
    assert_eq!(
        saved(dir.path())[CLOUD_KEY_REF_FIELD],
        before[CLOUD_KEY_REF_FIELD]
    );
    assert_eq!(fake.count(), 1);
}

#[tokio::test]
async fn cleanup_failures_are_recorded_and_retried() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (fake, store) = keychain();
    store
        .save(dir.path(), &request("openai", Some("sk-old"), None))
        .await
        .expect("save");
    fake.fail_delete.store(true, Ordering::SeqCst);
    store
        .save(dir.path(), &request("openai", Some("sk-new"), None))
        .await
        .expect("rotation commits even when the old key cannot be removed yet");
    let status = store.status(dir.path());
    assert_eq!(status.location, KeyLocation::Keychain);
    assert_eq!(status.cleanup.state, "pending");
    assert_eq!(status.cleanup.pending, 1);
    assert!(status
        .cleanup
        .last_error
        .as_deref()
        .is_some_and(|e| e.contains("keychain delete failed")));
    assert_eq!(fake.count(), 2);

    store.clear(dir.path()).await.expect("clear");
    let status = store.status(dir.path());
    assert_eq!(status.location, KeyLocation::None);
    assert_eq!(status.cleanup.pending, 2);
    assert_eq!(saved(dir.path())["mode"], json!("none"));

    fake.fail_delete.store(false, Ordering::SeqCst);
    store.clear(dir.path()).await.expect("retry");
    let status = store.status(dir.path());
    assert_eq!(status.cleanup.state, "clean");
    assert_eq!(status.cleanup.last_error, None);
    assert_eq!(fake.count(), 0);
    let rendered = serde_json::to_string(&status).expect("json");
    assert!(!rendered.contains("sk-old") && !rendered.contains("sk-new"));
}

#[tokio::test]
async fn concurrent_saves_are_serialized_and_leave_one_live_key() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (fake, store) = keychain();
    let mut tasks = Vec::new();
    for i in 0..16 {
        let store = store.clone();
        let path = dir.path().to_path_buf();
        tasks.push(tokio::spawn(async move {
            store
                .save(&path, &request("openai", Some(&format!("sk-{i}")), None))
                .await
        }));
    }
    for task in tasks {
        task.await.expect("join").expect("save");
    }
    let config = saved(dir.path());
    let live = secret_ref_from_json(&config[CLOUD_KEY_REF_FIELD]).expect("ref");
    assert_eq!(fake.count(), 1);
    assert!(fake
        .items
        .lock()
        .expect("items")
        .contains_key(&(live.service, live.account)));
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .expect("dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn an_existing_world_readable_config_is_replaced_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(CLOUD_PROVIDER_FILE);
    std::fs::write(&path, "{\"mode\":\"none\"}").expect("seed");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");
    let (_, store) = keychain();
    store
        .save(dir.path(), &request("openai", Some("sk-perm"), None))
        .await
        .expect("save");
    assert_eq!(
        std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_base_url_may_only_be_plain_http_on_loopback() {
    use super::validate_base_url;
    for accepted in [
        "https://api.openai.com/v1/",
        "http://127.0.0.1:11434/v1",
        "http://localhost:1234/v1",
        "http://[::1]:8080",
        "",
    ] {
        assert!(validate_base_url(accepted).is_ok(), "{accepted}");
    }
    assert_eq!(
        validate_base_url(" https://api.openai.com/v1/ ").unwrap(),
        "https://api.openai.com/v1"
    );
    for refused in [
        "http://evil.example/v1",
        "http://10.0.0.5:8000/v1",
        "https://user:pass@api.example/v1",
        "https://token@api.example/v1",
        "https://api.example/v1#x",
        "https://api.example/v 1",
        "https://",
        "ftp://api.example",
        "https://api.example/\u{7}",
    ] {
        assert!(validate_base_url(refused).is_err(), "{refused}");
    }
}
