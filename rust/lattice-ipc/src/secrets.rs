use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use lattice_harness::runtime::lock;
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, PolicyDecision, PolicyEngine, ProcessRole, SecretRef,
    SecretStore, SecretValue,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

pub fn authorize_secret_access(
    policy: &dyn PolicyEngine,
    requester: ProcessRole,
    secret: &SecretRef,
) -> HarnessResult<()> {
    if secret.service.trim().is_empty() || secret.account.trim().is_empty() {
        return Err(HarnessError::invalid(
            "secret reference needs a service and an account",
        ));
    }
    let request = ActionRequest::new(
        requester,
        AutonomyMode::Strict,
        ActionKind::SecretAccess {
            secret: secret.clone(),
        },
    );
    match policy.evaluate(&request) {
        PolicyDecision::Allow => Ok(()),
        PolicyDecision::Deny { rule, reason } => Err(HarnessError::denied(
            "secret_access",
            format!("{rule}: {reason}"),
        )),
        PolicyDecision::RequireApproval { rule, reason } => Err(HarnessError::denied(
            "secret_access",
            format!("{rule}: {reason} (secret access is never approved interactively)"),
        )),
    }
}

pub struct MemorySecretStore {
    policy: Arc<dyn PolicyEngine>,
    values: Mutex<BTreeMap<(String, String), String>>,
}

impl MemorySecretStore {
    pub fn new(policy: Arc<dyn PolicyEngine>) -> Self {
        Self {
            policy,
            values: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn len(&self) -> usize {
        lock(&self.values).len()
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.values).is_empty()
    }

    fn key(secret: &SecretRef) -> (String, String) {
        (secret.service.clone(), secret.account.clone())
    }
}

impl SecretStore for MemorySecretStore {
    fn get<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<SecretValue>> {
        Box::pin(async move {
            authorize_secret_access(self.policy.as_ref(), requester, secret)?;
            lock(&self.values)
                .get(&Self::key(secret))
                .map(|value| SecretValue::new(value.clone()))
                .ok_or_else(|| {
                    HarnessError::not_found(format!("secret {}/{}", secret.service, secret.account))
                })
        })
    }

    fn put<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
        value: SecretValue,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            authorize_secret_access(self.policy.as_ref(), requester, secret)?;
            lock(&self.values).insert(Self::key(secret), value.expose().to_string());
            Ok(())
        })
    }

    fn delete<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            authorize_secret_access(self.policy.as_ref(), requester, secret)?;
            lock(&self.values).remove(&Self::key(secret));
            Ok(())
        })
    }
}
