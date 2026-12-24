use std::path::Path;
use std::sync::Arc;

use lattice_auth::governance::policy::{DefaultPolicyEngine, PolicyConfig};
use lattice_base::runtime::now_ms;
use lattice_harness_api::security::{
    AuditEvent, AuditSink, PolicyEngine, ProcessRole, SecretRef, SecretStore, SecretValue,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

use crate::secrets::authorize_secret_access;

pub struct KeychainSecretStore {
    policy: Arc<dyn PolicyEngine>,
    audit: Option<Arc<dyn AuditSink>>,
}

impl KeychainSecretStore {
    pub fn new(policy: Arc<dyn PolicyEngine>) -> Self {
        Self {
            policy,
            audit: None,
        }
    }

    pub fn with_audit(mut self, audit: Arc<dyn AuditSink>) -> Self {
        self.audit = Some(audit);
        self
    }

    pub fn for_data_dir(data_dir: &Path) -> Self {
        let home = std::env::var("HOME").unwrap_or_default();
        let data = data_dir.to_string_lossy();
        Self::new(Arc::new(DefaultPolicyEngine::new(
            PolicyConfig::single_user_macos(&home, &data, &data),
        )))
    }

    pub fn available() -> bool {
        cfg!(target_os = "macos")
    }

    fn authorize(
        &self,
        requester: ProcessRole,
        secret: &SecretRef,
        operation: &str,
    ) -> HarnessResult<()> {
        let outcome = authorize_secret_access(self.policy.as_ref(), requester, secret);
        if let Some(audit) = &self.audit {
            audit.record(AuditEvent {
                at_ms: now_ms(),
                actor: requester,
                run_id: None,
                action: format!("secret_{operation}"),
                decision: if outcome.is_ok() { "allow" } else { "deny" }.to_string(),
                detail: json!({"service": secret.service, "account": secret.account}),
            });
        }
        outcome
    }
}

pub fn secret_ref_from_json(value: &Value) -> Option<SecretRef> {
    let object = value.as_object()?;
    let field = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    Some(SecretRef {
        service: field("service")?,
        account: field("account")?,
    })
}

impl KeychainSecretStore {
    pub fn get_blocking(
        &self,
        requester: ProcessRole,
        secret: &SecretRef,
    ) -> HarnessResult<SecretValue> {
        self.authorize(requester, secret, "get")?;
        platform::get(secret)
    }

    pub fn put_blocking(
        &self,
        requester: ProcessRole,
        secret: &SecretRef,
        value: &SecretValue,
    ) -> HarnessResult<()> {
        self.authorize(requester, secret, "put")?;
        platform::put(secret, value)
    }

    pub fn delete_blocking(&self, requester: ProcessRole, secret: &SecretRef) -> HarnessResult<()> {
        self.authorize(requester, secret, "delete")?;
        platform::delete(secret)
    }
}

impl SecretStore for KeychainSecretStore {
    fn get<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<SecretValue>> {
        Box::pin(async move {
            self.authorize(requester, secret, "get")?;
            let secret = secret.clone();
            blocking(move || platform::get(&secret)).await
        })
    }

    fn put<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
        value: SecretValue,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            self.authorize(requester, secret, "put")?;
            let secret = secret.clone();
            blocking(move || platform::put(&secret, &value)).await
        })
    }

    fn delete<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            self.authorize(requester, secret, "delete")?;
            let secret = secret.clone();
            blocking(move || platform::delete(&secret)).await
        })
    }
}

async fn blocking<T, F>(work: F) -> HarnessResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> HarnessResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| HarnessError::internal(format!("keychain worker: {error}")))?
}

#[cfg(target_os = "macos")]
mod platform {
    use lattice_harness_api::security::{SecretRef, SecretValue};
    use lattice_harness_api::{HarnessError, HarnessResult};
    use security_framework::base::Error;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const ERR_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_INTERACTION_NOT_ALLOWED: i32 = -25308;
    const ERR_USER_CANCELED: i32 = -128;
    const ERR_AUTH_FAILED: i32 = -25293;

    fn map_error(secret: &SecretRef, error: Error) -> HarnessError {
        let label = format!("secret {}/{}", secret.service, secret.account);
        let message = error.message().unwrap_or_default();
        match error.code() {
            ERR_ITEM_NOT_FOUND => HarnessError::not_found(label),
            ERR_USER_CANCELED | ERR_AUTH_FAILED => HarnessError::denied(
                "secret_access",
                format!("keychain refused {label}: {message}"),
            ),
            ERR_INTERACTION_NOT_ALLOWED => HarnessError::backend(
                "keychain",
                format!("keychain is locked or cannot prompt for {label}: {message}"),
                true,
            ),
            code => HarnessError::backend(
                "keychain",
                format!("{label} failed with OSStatus {code}: {message}"),
                false,
            ),
        }
    }

    pub fn get(secret: &SecretRef) -> HarnessResult<SecretValue> {
        let bytes = get_generic_password(&secret.service, &secret.account)
            .map_err(|error| map_error(secret, error))?;
        String::from_utf8(bytes)
            .map(SecretValue::new)
            .map_err(|_| HarnessError::invalid("keychain item is not valid UTF-8"))
    }

    pub fn put(secret: &SecretRef, value: &SecretValue) -> HarnessResult<()> {
        set_generic_password(&secret.service, &secret.account, value.expose().as_bytes())
            .map_err(|error| map_error(secret, error))
    }

    pub fn delete(secret: &SecretRef) -> HarnessResult<()> {
        match delete_generic_password(&secret.service, &secret.account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERR_ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(map_error(secret, error)),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use lattice_harness_api::security::{SecretRef, SecretValue};
    use lattice_harness_api::{HarnessError, HarnessResult};

    fn unsupported(secret: &SecretRef) -> HarnessError {
        HarnessError::unsupported(format!(
            "macOS Keychain storage for {}/{}",
            secret.service, secret.account
        ))
    }

    pub fn get(secret: &SecretRef) -> HarnessResult<SecretValue> {
        Err(unsupported(secret))
    }

    pub fn put(secret: &SecretRef, _value: &SecretValue) -> HarnessResult<()> {
        Err(unsupported(secret))
    }

    pub fn delete(secret: &SecretRef) -> HarnessResult<()> {
        Err(unsupported(secret))
    }
}
