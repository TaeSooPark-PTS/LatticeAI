use std::path::Path;

use lattice_base::runtime::now_ms;
use lattice_harness_api::security::{ProcessRole, SecretRef, SecretStore, SecretValue};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use lattice_ipc_proto::fsutil::{atomic_write, storage};

pub const SECRET_SERVICE: &str = "ai.lattice.ltcai";
pub const MIGRATION_RECORD_FILE: &str = "secret_migration.json";
pub const USERS_FILE: &str = "users.json";
pub const CLOUD_PROVIDER_FILE: &str = "cloud_provider.json";
pub const USER_KEY_REFS_FIELD: &str = "api_key_refs";
pub const CLOUD_KEY_REF_FIELD: &str = "api_key_ref";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SecretLocation {
    UserApiKey { email: String, provider: String },
    CloudProviderApiKey,
}

impl SecretLocation {
    pub fn file(&self) -> &'static str {
        match self {
            SecretLocation::UserApiKey { .. } => USERS_FILE,
            SecretLocation::CloudProviderApiKey => CLOUD_PROVIDER_FILE,
        }
    }

    pub fn secret_ref(&self, provider_hint: &str) -> SecretRef {
        let account = match self {
            SecretLocation::UserApiKey { email, provider } => format!("user:{email}:{provider}"),
            SecretLocation::CloudProviderApiKey => format!("cloud_provider:{provider_hint}"),
        };
        SecretRef {
            service: SECRET_SERVICE.to_string(),
            account,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigratedSecret {
    pub location: SecretLocation,
    pub secret: SecretRef,
    pub migrated_at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationReport {
    pub migrated: Vec<MigratedSecret>,
    pub files_rewritten: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreReport {
    pub restored: Vec<MigratedSecret>,
    pub files_rewritten: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MigrationRecord {
    entries: Vec<MigratedSecret>,
}

fn read_json(path: &Path) -> HarnessResult<Option<Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(storage(&format!("read {}", path.display()), error)),
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        HarnessError::invalid(format!("{} is not valid JSON: {error}", path.display()))
    })?;
    if !value.is_object() {
        return Err(HarnessError::invalid(format!(
            "{} is not a JSON object",
            path.display()
        )));
    }
    Ok(Some(value))
}

fn write_json(path: &Path, value: &Value) -> HarnessResult<()> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|error| HarnessError::internal(format!("encode {}: {error}", path.display())))?;
    text.push('\n');
    atomic_write(path, text.as_bytes())
}

fn secret_ref_json(secret: &SecretRef) -> Value {
    json!({"service": secret.service, "account": secret.account})
}

fn plaintext(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn user_candidates(users: &Value) -> Vec<(SecretLocation, String)> {
    let mut found = Vec::new();
    let Some(records) = users.as_object() else {
        return found;
    };
    for (email, record) in records {
        let Some(keys) = record.get("api_keys").and_then(Value::as_object) else {
            continue;
        };
        for (provider, value) in keys {
            if let Some(key) = plaintext(Some(value)) {
                found.push((
                    SecretLocation::UserApiKey {
                        email: email.clone(),
                        provider: provider.clone(),
                    },
                    key,
                ));
            }
        }
    }
    found
}

fn cloud_provider_name(cloud: &Value) -> String {
    cloud
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("default")
        .to_string()
}

fn strip_user_key(users: &mut Value, email: &str, provider: &str, secret: &SecretRef) {
    let Some(record) = users.get_mut(email).and_then(Value::as_object_mut) else {
        return;
    };
    if let Some(keys) = record.get_mut("api_keys").and_then(Value::as_object_mut) {
        keys.remove(provider);
    }
    let refs = record
        .entry(USER_KEY_REFS_FIELD)
        .or_insert_with(|| Value::Object(Map::new()));
    if !refs.is_object() {
        let _ = std::mem::replace(refs, Value::Object(Map::new()));
    }
    if let Some(refs) = refs.as_object_mut() {
        refs.insert(provider.to_string(), secret_ref_json(secret));
    }
}

fn restore_user_key(users: &mut Value, email: &str, provider: &str, key: &str) -> bool {
    let Some(record) = users.get_mut(email).and_then(Value::as_object_mut) else {
        return false;
    };
    let keys = record
        .entry("api_keys")
        .or_insert_with(|| Value::Object(Map::new()));
    if !keys.is_object() {
        let _ = std::mem::replace(keys, Value::Object(Map::new()));
    }
    if let Some(keys) = keys.as_object_mut() {
        keys.insert(provider.to_string(), json!(key));
    }
    let mut empty = false;
    if let Some(refs) = record
        .get_mut(USER_KEY_REFS_FIELD)
        .and_then(Value::as_object_mut)
    {
        refs.remove(provider);
        empty = refs.is_empty();
    }
    if empty {
        record.remove(USER_KEY_REFS_FIELD);
    }
    true
}

fn load_record(data_dir: &Path) -> HarnessResult<MigrationRecord> {
    match read_json(&data_dir.join(MIGRATION_RECORD_FILE))? {
        Some(value) => serde_json::from_value(value).map_err(|error| {
            HarnessError::invalid(format!("{MIGRATION_RECORD_FILE} is malformed: {error}"))
        }),
        None => Ok(MigrationRecord::default()),
    }
}

fn save_record(data_dir: &Path, record: &MigrationRecord) -> HarnessResult<()> {
    let path = data_dir.join(MIGRATION_RECORD_FILE);
    if record.entries.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(storage(&format!("remove {}", path.display()), error)),
        };
    }
    let value = serde_json::to_value(record)
        .map_err(|error| HarnessError::internal(format!("encode migration record: {error}")))?;
    write_json(&path, &value)
}

pub async fn migrate_plaintext_secrets(
    data_dir: &Path,
    store: &dyn SecretStore,
    requester: ProcessRole,
) -> HarnessResult<MigrationReport> {
    let users_path = data_dir.join(USERS_FILE);
    let cloud_path = data_dir.join(CLOUD_PROVIDER_FILE);
    let mut users = read_json(&users_path)?;
    let mut cloud = read_json(&cloud_path)?;
    let mut candidates: Vec<(SecretLocation, SecretRef, String)> = Vec::new();
    if let Some(users) = &users {
        for (location, key) in user_candidates(users) {
            let secret = location.secret_ref("");
            candidates.push((location, secret, key));
        }
    }
    if let Some(cloud) = &cloud {
        if let Some(key) = plaintext(cloud.get("api_key")) {
            let location = SecretLocation::CloudProviderApiKey;
            let secret = location.secret_ref(&cloud_provider_name(cloud));
            candidates.push((location, secret, key));
        }
    }
    let mut report = MigrationReport::default();
    if candidates.is_empty() {
        return Ok(report);
    }
    for (_, secret, key) in &candidates {
        store
            .put(requester, secret, SecretValue::new(key.clone()))
            .await?;
        let stored = store.get(requester, secret).await?;
        if stored.expose() != key {
            return Err(HarnessError::Storage {
                detail: format!(
                    "secret store read-back for {}/{} did not match; plaintext left in place",
                    secret.service, secret.account
                ),
            });
        }
    }
    let at = now_ms();
    let mut record = load_record(data_dir)?;
    for (location, secret, _) in &candidates {
        let entry = MigratedSecret {
            location: location.clone(),
            secret: secret.clone(),
            migrated_at_ms: at,
        };
        record
            .entries
            .retain(|existing| existing.location != entry.location);
        record.entries.push(entry.clone());
        report.migrated.push(entry);
    }
    save_record(data_dir, &record)?;
    let mut users_changed = false;
    let mut cloud_changed = false;
    for (location, secret, _) in &candidates {
        match location {
            SecretLocation::UserApiKey { email, provider } => {
                if let Some(users) = users.as_mut() {
                    strip_user_key(users, email, provider, secret);
                    users_changed = true;
                }
            }
            SecretLocation::CloudProviderApiKey => {
                if let Some(object) = cloud.as_mut().and_then(Value::as_object_mut) {
                    object.remove("api_key");
                    object.insert(CLOUD_KEY_REF_FIELD.into(), secret_ref_json(secret));
                    cloud_changed = true;
                }
            }
        }
    }
    if let (true, Some(users)) = (users_changed, &users) {
        write_json(&users_path, users)?;
        report.files_rewritten.push(USERS_FILE.to_string());
    }
    if let (true, Some(cloud)) = (cloud_changed, &cloud) {
        write_json(&cloud_path, cloud)?;
        report.files_rewritten.push(CLOUD_PROVIDER_FILE.to_string());
    }
    Ok(report)
}

pub async fn restore_plaintext_secrets(
    data_dir: &Path,
    store: &dyn SecretStore,
    requester: ProcessRole,
) -> HarnessResult<RestoreReport> {
    let mut record = load_record(data_dir)?;
    let mut report = RestoreReport::default();
    if record.entries.is_empty() {
        return Ok(report);
    }
    let users_path = data_dir.join(USERS_FILE);
    let cloud_path = data_dir.join(CLOUD_PROVIDER_FILE);
    let mut users = read_json(&users_path)?;
    let mut cloud = read_json(&cloud_path)?;
    let mut values = Vec::new();
    for entry in &record.entries {
        let value = store.get(requester, &entry.secret).await?;
        values.push((entry.clone(), value));
    }
    let mut users_changed = false;
    let mut cloud_changed = false;
    let mut remaining = Vec::new();
    for (entry, value) in values {
        let restored = match &entry.location {
            SecretLocation::UserApiKey { email, provider } => users
                .as_mut()
                .is_some_and(|users| restore_user_key(users, email, provider, value.expose())),
            SecretLocation::CloudProviderApiKey => {
                match cloud.as_mut().and_then(Value::as_object_mut) {
                    Some(object) => {
                        object.insert("api_key".into(), json!(value.expose()));
                        object.remove(CLOUD_KEY_REF_FIELD);
                        true
                    }
                    None => false,
                }
            }
        };
        if restored {
            match entry.location {
                SecretLocation::UserApiKey { .. } => users_changed = true,
                SecretLocation::CloudProviderApiKey => cloud_changed = true,
            }
            report.restored.push(entry);
        } else {
            remaining.push(entry);
        }
    }
    if let (true, Some(users)) = (users_changed, &users) {
        write_json(&users_path, users)?;
        report.files_rewritten.push(USERS_FILE.to_string());
    }
    if let (true, Some(cloud)) = (cloud_changed, &cloud) {
        write_json(&cloud_path, cloud)?;
        report.files_rewritten.push(CLOUD_PROVIDER_FILE.to_string());
    }
    record.entries = remaining;
    save_record(data_dir, &record)?;
    Ok(report)
}
