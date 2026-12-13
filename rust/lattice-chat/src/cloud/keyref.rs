use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lattice_chat_core::cloud::{CLOUD_PROVIDER_FILE, DEFAULT_CLOUD_BASE_URL};
use lattice_harness_api::security::{ProcessRole, SecretRef, SecretStore, SecretValue};
use lattice_harness_api::HarnessError;
use lattice_inference::llm_http::Provider;
use lattice_ipc::{secret_ref_from_json, KeychainSecretStore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;

pub const CLOUD_KEY_REF_FIELD: &str = "api_key_ref";
const INLINE_KEY_FIELD: &str = "api_key";
const PENDING_CLEANUP_FIELD: &str = "pending_key_cleanup";
const CLEANUP_ERROR_FIELD: &str = "key_cleanup_error";
const CLOUD_KEY_SERVICE: &str = "ai.lattice.ltcai";
const SKIP_KEYCHAIN_ENV: &str = "LATTICEAI_SKIP_KEYCHAIN";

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
    #[serde(default)]
    pub allow_file_fallback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyLocation {
    Keychain,
    File,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyCleanupStatus {
    pub state: &'static str,
    pub pending: usize,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyStorageStatus {
    pub location: KeyLocation,
    pub keychain_available: bool,
    pub file_permissions: Option<String>,
    pub cleanup: KeyCleanupStatus,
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

pub(crate) fn validate_base_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err("base_url must start with https:// or http://".into());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("base_url contains control or whitespace characters".into());
    }
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|error| format!("base_url is not a URL: {error}"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("base_url must not embed credentials".into());
    }
    if parsed.fragment().is_some() {
        return Err("base_url must not carry a fragment".into());
    }
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| "base_url has no host".to_string())?;
    if parsed.scheme() == "http" && !host_is_loopback(host) {
        return Err(
            "base_url must use https:// unless it names a loopback server \
             (http:// would send prompts and the API key in clear text)"
                .into(),
        );
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

fn host_is_loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

fn effective_endpoint(provider: &str, base_url: &str) -> String {
    let chosen = if base_url.trim().is_empty() {
        Provider::default_base_url(provider).unwrap_or(DEFAULT_CLOUD_BASE_URL)
    } else {
        base_url
    };
    chosen.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn unique_suffix() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!(
        "{}-{nanos:x}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(unix)]
fn permission_bits(path: &Path) -> Result<u32, String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|meta| meta.permissions().mode() & 0o777)
        .map_err(|error| format!("inspect cloud config permissions: {error}"))
}

#[cfg(unix)]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(unix)]
fn ensure_owner_only(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("restrict cloud config permissions: {error}"))?;
    match permission_bits(path)? {
        0o600 => Ok(()),
        bits => Err(format!(
            "cloud config permissions are {bits:04o}, not 0600; refusing to store the key"
        )),
    }
}

#[cfg(not(unix))]
fn ensure_owner_only(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn atomic_write_private(path: &Path, body: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "cloud config path has no parent directory".to_string())?;
    std::fs::create_dir_all(parent).map_err(|error| format!("create data dir: {error}"))?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| CLOUD_PROVIDER_FILE.to_string());
    let tmp = parent.join(format!(".{name}.{}.tmp", unique_suffix()));
    let written = (|| {
        let mut file =
            open_private(&tmp).map_err(|error| format!("create temp config: {error}"))?;
        ensure_owner_only(&tmp)?;
        file.write_all(body)
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("write temp config: {error}"))?;
        std::fs::rename(&tmp, path).map_err(|error| format!("commit cloud config: {error}"))?;
        ensure_owner_only(path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn existing_config_object(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn write_config(path: &Path, object: Map<String, Value>) -> Result<(), String> {
    let mut encoded = serde_json::to_string_pretty(&Value::Object(object))
        .map_err(|error| format!("encode cloud config: {error}"))?;
    encoded.push('\n');
    atomic_write_private(path, encoded.as_bytes())
}

fn ref_value(secret: &SecretRef) -> Value {
    json!({"service": secret.service, "account": secret.account})
}

fn pending_refs(object: &Map<String, Value>) -> Vec<SecretRef> {
    object
        .get(PENDING_CLEANUP_FIELD)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(secret_ref_from_json).collect())
        .unwrap_or_default()
}

fn text_field<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn location_of(object: &Map<String, Value>) -> KeyLocation {
    if object
        .get(CLOUD_KEY_REF_FIELD)
        .and_then(secret_ref_from_json)
        .is_some()
    {
        KeyLocation::Keychain
    } else if text_field(object, INLINE_KEY_FIELD).is_some() {
        KeyLocation::File
    } else {
        KeyLocation::None
    }
}

#[derive(Clone)]
pub struct CloudKeyStore {
    secrets: Option<Arc<dyn SecretStore>>,
    lock: Arc<Mutex<()>>,
}

impl std::fmt::Debug for CloudKeyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudKeyStore")
            .field("keychain", &self.secrets.is_some())
            .finish()
    }
}

impl CloudKeyStore {
    pub fn os_default(data_dir: &Path) -> Self {
        let enabled = KeychainSecretStore::available()
            && std::env::var(SKIP_KEYCHAIN_ENV).as_deref() != Ok("1");
        let secrets: Option<Arc<dyn SecretStore>> =
            enabled.then(|| Arc::new(KeychainSecretStore::for_data_dir(data_dir)) as _);
        Self::with_secret_store(secrets)
    }

    pub fn with_secret_store(secrets: Option<Arc<dyn SecretStore>>) -> Self {
        Self {
            secrets,
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn keychain_available(&self) -> bool {
        self.secrets.is_some()
    }

    pub fn status(&self, data_dir: &Path) -> KeyStorageStatus {
        let path = data_dir.join(CLOUD_PROVIDER_FILE);
        let object = existing_config_object(&path);
        let location = location_of(&object);
        let file_permissions = if path.exists() {
            Some(file_permission_label(&path))
        } else {
            None
        };
        let pending = pending_refs(&object).len();
        KeyStorageStatus {
            location,
            keychain_available: self.keychain_available(),
            file_permissions,
            cleanup: KeyCleanupStatus {
                state: if pending == 0 { "clean" } else { "pending" },
                pending,
                last_error: text_field(&object, CLEANUP_ERROR_FIELD).map(str::to_string),
            },
        }
    }

    async fn store_in_keychain(
        &self,
        secrets: &Arc<dyn SecretStore>,
        provider: &str,
        key: &str,
    ) -> Result<SecretRef, (String, Option<SecretRef>)> {
        let secret_ref = SecretRef {
            service: CLOUD_KEY_SERVICE.to_string(),
            account: format!("cloud_provider:{provider}:{}", unique_suffix()),
        };
        secrets
            .put(
                ProcessRole::ModelBackend,
                &secret_ref,
                SecretValue::new(key.to_string()),
            )
            .await
            .map_err(|error| (format!("keychain write failed: {error}"), None))?;
        let read_back = secrets
            .get(ProcessRole::ModelBackend, &secret_ref)
            .await
            .map_err(|error| error.to_string());
        match read_back {
            Ok(value) if value.expose() == key => Ok(secret_ref),
            Ok(_) => Err((
                "keychain returned a different value than was written".into(),
                Some(secret_ref),
            )),
            Err(error) => Err((
                format!("keychain read-back failed: {error}"),
                Some(secret_ref),
            )),
        }
    }

    async fn delete_refs(&self, refs: Vec<SecretRef>) -> (Vec<SecretRef>, Option<String>) {
        if refs.is_empty() {
            return (refs, None);
        }
        let Some(secrets) = self.secrets.as_ref() else {
            return (
                refs,
                Some("the OS keychain is unavailable, so old keys could not be removed".into()),
            );
        };
        let mut remaining = Vec::new();
        let mut last_error = None;
        for secret in refs {
            match secrets.delete(ProcessRole::ModelBackend, &secret).await {
                Ok(()) | Err(HarnessError::NotFound { .. }) => {}
                Err(error) => {
                    last_error = Some(format!("keychain delete failed: {error}"));
                    remaining.push(secret);
                }
            }
        }
        (remaining, last_error)
    }

    fn record_cleanup(
        object: &mut Map<String, Value>,
        remaining: &[SecretRef],
        error: Option<String>,
    ) {
        object.remove(PENDING_CLEANUP_FIELD);
        object.remove(CLEANUP_ERROR_FIELD);
        if !remaining.is_empty() {
            object.insert(
                PENDING_CLEANUP_FIELD.into(),
                Value::Array(remaining.iter().map(ref_value).collect()),
            );
            if let Some(error) = error {
                object.insert(CLEANUP_ERROR_FIELD.into(), json!(error));
            }
        }
    }

    async fn finish_cleanup(
        &self,
        path: &Path,
        mut committed: Map<String, Value>,
        refs: Vec<SecretRef>,
    ) -> Result<(), String> {
        if refs.is_empty() {
            return Ok(());
        }
        let (remaining, error) = self.delete_refs(refs).await;
        Self::record_cleanup(&mut committed, &remaining, error);
        write_config(path, committed)
    }

    pub async fn save(&self, data_dir: &Path, request: &CloudConfigRequest) -> Result<(), String> {
        if data_dir.as_os_str().is_empty() {
            return Err("data_dir is not configured".into());
        }
        let mode = request.mode.trim().to_ascii_lowercase();
        if mode == "none" || mode.is_empty() {
            return self.clear(data_dir).await;
        }
        if mode != "api_key" && mode != "cli_oauth" {
            return Err("mode must be one of: api_key, cli_oauth, none".into());
        }
        let _guard = self.lock.lock().await;
        let path = data_dir.join(CLOUD_PROVIDER_FILE);
        let existing = existing_config_object(&path);
        let provider = request
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("openai")
            .to_ascii_lowercase();
        let base_url = match request.base_url.as_deref() {
            Some(raw) => validate_base_url(raw)?,
            None => String::new(),
        };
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
        let mut cleanup = pending_refs(&existing);
        let old_ref = existing
            .get(CLOUD_KEY_REF_FIELD)
            .and_then(secret_ref_from_json);
        let mut new_ref = None;
        if mode == "api_key" {
            if !base_url.is_empty() {
                next.insert("base_url".into(), json!(base_url));
            }
            let new_key = request
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            match new_key {
                Some(key) => {
                    let stored = match self.secrets.as_ref() {
                        Some(secrets) => self.store_in_keychain(secrets, &provider, key).await,
                        None => Err((
                            "the OS keychain is unavailable on this system".to_string(),
                            None,
                        )),
                    };
                    match stored {
                        Ok(secret_ref) => {
                            next.insert(CLOUD_KEY_REF_FIELD.into(), ref_value(&secret_ref));
                            new_ref = Some(secret_ref);
                        }
                        Err((reason, orphan)) => {
                            cleanup.extend(orphan);
                            if !request.allow_file_fallback {
                                let (remaining, error) =
                                    self.delete_refs(std::mem::take(&mut cleanup)).await;
                                if !remaining.is_empty()
                                    || existing.contains_key(PENDING_CLEANUP_FIELD)
                                {
                                    let mut kept = existing.clone();
                                    Self::record_cleanup(&mut kept, &remaining, error);
                                    write_config(&path, kept)?;
                                }
                                return Err(format!(
                                    "{reason}; the key was not saved. Resend with \
                                     allow_file_fallback=true to keep it in an owner-only \
                                     file instead"
                                ));
                            }
                            next.insert(INLINE_KEY_FIELD.into(), json!(key));
                        }
                    }
                }
                None => {
                    let same_provider = text_field(&existing, "provider") == Some(&provider);
                    let same_endpoint = effective_endpoint(
                        &provider,
                        text_field(&existing, "base_url").unwrap_or(""),
                    ) == effective_endpoint(&provider, &base_url);
                    let inherited = existing
                        .get(CLOUD_KEY_REF_FIELD)
                        .filter(|value| secret_ref_from_json(value).is_some())
                        .map(|value| (CLOUD_KEY_REF_FIELD, value.clone()))
                        .or_else(|| {
                            text_field(&existing, INLINE_KEY_FIELD)
                                .map(|key| (INLINE_KEY_FIELD, json!(key)))
                        });
                    match inherited {
                        Some((field, value)) if same_provider && same_endpoint => {
                            next.insert(field.into(), value);
                            new_ref = old_ref.clone();
                        }
                        Some(_) => {
                            return Err("api_key is required when the provider or endpoint \
                                        changes; the previous key is never reused for a \
                                        different destination"
                                .into())
                        }
                        None => return Err("api_key is required when mode is api_key".into()),
                    }
                }
            }
        }
        if let Some(old) = old_ref {
            if new_ref.as_ref() != Some(&old) {
                cleanup.push(old);
            }
        }
        cleanup.sort_by(|a, b| (&a.service, &a.account).cmp(&(&b.service, &b.account)));
        cleanup.dedup();
        Self::record_cleanup(&mut next, &cleanup, None);
        if let Err(error) = write_config(&path, next.clone()) {
            if let Some(fresh) = new_ref.filter(|fresh| {
                existing
                    .get(CLOUD_KEY_REF_FIELD)
                    .and_then(secret_ref_from_json)
                    .as_ref()
                    != Some(fresh)
            }) {
                let _ = self.delete_refs(vec![fresh]).await;
            }
            return Err(error);
        }
        self.finish_cleanup(&path, next, cleanup).await
    }

    pub async fn clear(&self, data_dir: &Path) -> Result<(), String> {
        if data_dir.as_os_str().is_empty() {
            return Err("data_dir is not configured".into());
        }
        let _guard = self.lock.lock().await;
        let path = data_dir.join(CLOUD_PROVIDER_FILE);
        let existing = existing_config_object(&path);
        let mut refs = pending_refs(&existing);
        refs.extend(
            existing
                .get(CLOUD_KEY_REF_FIELD)
                .and_then(secret_ref_from_json),
        );
        refs.sort_by(|a, b| (&a.service, &a.account).cmp(&(&b.service, &b.account)));
        refs.dedup();
        let mut next = Map::new();
        next.insert("mode".into(), json!("none"));
        Self::record_cleanup(&mut next, &refs, None);
        write_config(&path, next.clone())?;
        self.finish_cleanup(&path, next, refs).await
    }
}

#[cfg(unix)]
fn file_permission_label(path: &Path) -> String {
    match permission_bits(path) {
        Ok(bits) => format!("{bits:04o}"),
        Err(_) => "unknown".into(),
    }
}

#[cfg(not(unix))]
fn file_permission_label(_path: &Path) -> String {
    "unverified".into()
}

#[cfg(test)]
#[path = "keyref_tests.rs"]
mod tests;
