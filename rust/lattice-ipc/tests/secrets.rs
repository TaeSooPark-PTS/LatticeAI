mod common;

use std::sync::Arc;

use common::policy;
use lattice_harness_api::security::{ProcessRole, SecretRef, SecretStore, SecretValue};
use lattice_harness_api::HarnessError;
use lattice_ipc::migration::{CLOUD_KEY_REF_FIELD, USER_KEY_REFS_FIELD};
use lattice_ipc::{
    migrate_plaintext_secrets, restore_plaintext_secrets, KeychainSecretStore, MemorySecretStore,
    SecretLocation, MIGRATION_RECORD_FILE, SECRET_SERVICE,
};
use serde_json::{json, Value};

fn read(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("json")
}

#[tokio::test]
async fn memory_store_enforces_the_secret_policy() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = MemorySecretStore::new(policy(root.path()));
    let secret = SecretRef {
        service: SECRET_SERVICE.into(),
        account: "probe".into(),
    };
    let denied = store
        .put(ProcessRole::Ui, &secret, SecretValue::new("x"))
        .await;
    assert!(matches!(denied, Err(HarnessError::PolicyDenied { .. })));
    store
        .put(ProcessRole::ModelBackend, &secret, SecretValue::new("x"))
        .await
        .expect("model backend may store");
    assert_eq!(
        store
            .get(ProcessRole::ModelBackend, &secret)
            .await
            .expect("get")
            .expose(),
        "x"
    );
    assert!(store.get(ProcessRole::Orchestrator, &secret).await.is_err());
    store
        .delete(ProcessRole::ModelBackend, &secret)
        .await
        .expect("delete");
    assert!(matches!(
        store.get(ProcessRole::ModelBackend, &secret).await,
        Err(HarnessError::NotFound { .. })
    ));
    let blank = SecretRef {
        service: String::new(),
        account: "a".into(),
    };
    assert!(matches!(
        store.get(ProcessRole::ModelBackend, &blank).await,
        Err(HarnessError::InvalidInput { .. })
    ));
}

#[tokio::test]
async fn keychain_store_denies_unauthorised_requesters_before_touching_the_keychain() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = KeychainSecretStore::new(policy(root.path()));
    let secret = SecretRef {
        service: SECRET_SERVICE.into(),
        account: "never-touched".into(),
    };
    for role in [
        ProcessRole::Ui,
        ProcessRole::Orchestrator,
        ProcessRole::ComputerUseAgent,
    ] {
        assert!(matches!(
            store.get(role, &secret).await,
            Err(HarnessError::PolicyDenied { .. })
        ));
        assert!(matches!(
            store.put(role, &secret, SecretValue::new("x")).await,
            Err(HarnessError::PolicyDenied { .. })
        ));
    }
}

#[tokio::test]
#[ignore = "touches the live login keychain and may prompt"]
async fn keychain_store_round_trips_a_live_item() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = KeychainSecretStore::new(policy(root.path()));
    let secret = SecretRef {
        service: format!("{SECRET_SERVICE}.test"),
        account: format!("probe-{}", std::process::id()),
    };
    store
        .put(
            ProcessRole::ModelBackend,
            &secret,
            SecretValue::new("value-1"),
        )
        .await
        .expect("put");
    let value = store
        .get(ProcessRole::ModelBackend, &secret)
        .await
        .expect("get");
    assert_eq!(value.expose(), "value-1");
    store
        .delete(ProcessRole::ModelBackend, &secret)
        .await
        .expect("delete");
    assert!(matches!(
        store.get(ProcessRole::ModelBackend, &secret).await,
        Err(HarnessError::NotFound { .. })
    ));
}

fn seed(dir: &std::path::Path) {
    std::fs::write(
        dir.join("users.json"),
        serde_json::to_string_pretty(&json!({
            "a@example.com": {
                "name": "A",
                "api_keys": {"openai": "sk-user-a", "groq": "  "}
            },
            "b@example.com": {"name": "B"}
        }))
        .expect("encode"),
    )
    .expect("users");
    std::fs::write(
        dir.join("cloud_provider.json"),
        serde_json::to_string_pretty(&json!({
            "mode": "api_key",
            "provider": "openai",
            "model": "gpt-x",
            "api_key": "sk-cloud"
        }))
        .expect("encode"),
    )
    .expect("cloud");
}

#[tokio::test]
async fn migration_moves_plaintext_keys_and_restore_puts_them_back() {
    let root = tempfile::tempdir().expect("tempdir");
    let data = root.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    seed(&data);
    let store = MemorySecretStore::new(policy(root.path()));

    let denied = migrate_plaintext_secrets(&data, &store, ProcessRole::Ui).await;
    assert!(matches!(denied, Err(HarnessError::PolicyDenied { .. })));
    assert_eq!(
        read(&data.join("users.json"))["a@example.com"]["api_keys"]["openai"],
        json!("sk-user-a")
    );

    let report = migrate_plaintext_secrets(&data, &store, ProcessRole::ModelBackend)
        .await
        .expect("migrate");
    assert_eq!(report.migrated.len(), 2);
    assert_eq!(
        report.files_rewritten,
        vec!["users.json", "cloud_provider.json"]
    );
    assert_eq!(store.len(), 2);

    let users_text = std::fs::read_to_string(data.join("users.json")).expect("users");
    let cloud_text = std::fs::read_to_string(data.join("cloud_provider.json")).expect("cloud");
    assert!(!users_text.contains("sk-user-a"));
    assert!(!cloud_text.contains("sk-cloud"));
    let record_text = std::fs::read_to_string(data.join(MIGRATION_RECORD_FILE)).expect("record");
    assert!(!record_text.contains("sk-"));

    let users = read(&data.join("users.json"));
    assert_eq!(users["a@example.com"]["name"], json!("A"));
    assert_eq!(users["a@example.com"]["api_keys"]["groq"], json!("  "));
    let reference = &users["a@example.com"][USER_KEY_REFS_FIELD]["openai"];
    assert_eq!(reference["service"], json!(SECRET_SERVICE));
    let secret = SecretRef {
        service: SECRET_SERVICE.into(),
        account: reference["account"].as_str().expect("account").into(),
    };
    assert_eq!(
        store
            .get(ProcessRole::ModelBackend, &secret)
            .await
            .expect("stored")
            .expose(),
        "sk-user-a"
    );
    let cloud = read(&data.join("cloud_provider.json"));
    assert_eq!(cloud["mode"], json!("api_key"));
    assert_eq!(
        cloud[CLOUD_KEY_REF_FIELD]["account"],
        json!("cloud_provider:openai")
    );
    assert!(report
        .migrated
        .iter()
        .any(|entry| entry.location == SecretLocation::CloudProviderApiKey));

    let again = migrate_plaintext_secrets(&data, &store, ProcessRole::ModelBackend)
        .await
        .expect("idempotent");
    assert!(again.migrated.is_empty());

    let restored = restore_plaintext_secrets(&data, &store, ProcessRole::ModelBackend)
        .await
        .expect("restore");
    assert_eq!(restored.restored.len(), 2);
    let users = read(&data.join("users.json"));
    assert_eq!(
        users["a@example.com"]["api_keys"]["openai"],
        json!("sk-user-a")
    );
    assert!(users["a@example.com"].get(USER_KEY_REFS_FIELD).is_none());
    let cloud = read(&data.join("cloud_provider.json"));
    assert_eq!(cloud["api_key"], json!("sk-cloud"));
    assert!(cloud.get(CLOUD_KEY_REF_FIELD).is_none());
    assert!(!data.join(MIGRATION_RECORD_FILE).exists());
}

#[tokio::test]
async fn migration_without_files_or_with_bad_json_changes_nothing() {
    let root = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(MemorySecretStore::new(policy(root.path())));
    let empty = migrate_plaintext_secrets(root.path(), store.as_ref(), ProcessRole::ModelBackend)
        .await
        .expect("nothing to do");
    assert!(empty.migrated.is_empty());
    std::fs::write(root.path().join("users.json"), b"{not json").expect("bad");
    let bad =
        migrate_plaintext_secrets(root.path(), store.as_ref(), ProcessRole::ModelBackend).await;
    assert!(matches!(bad, Err(HarnessError::InvalidInput { .. })));
    assert!(store.is_empty());
    assert_eq!(
        std::fs::read_to_string(root.path().join("users.json")).expect("kept"),
        "{not json"
    );
}
