use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use lattice_auth::{BackendDescriptor, ExecutionLocation};
use lattice_backends::{ApiKey, HttpBackendConfig, OpenAiCompatBackend};
use lattice_base::resource::slots::UnifiedMemorySlots;
use lattice_egress::policy::Reach;
use lattice_egress::Url;
use lattice_harness::router::{CascadeRouter, RouterConfig};
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    BackendKind, ModelBackend, ModelCapabilityProfile, ModelLocality, ModelRouter, ModelTier,
    PromptCaching,
};
use lattice_harness_api::security::{
    PolicyEngine, ProcessRole, SecretRef, SecretStore, SecretValue,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::Value;

use lattice_agent::surface::worker::{DIRECT_ENDPOINT_ENV, DIRECT_KEY_ENV, DIRECT_MODEL_ENV};
use lattice_chat::cloud::{
    CLOUD_API_KEY_ENV, CLOUD_BASE_URL_ENV, CLOUD_MODEL_ENV, CLOUD_PROVIDER_FILE,
    DEFAULT_CLOUD_BASE_URL, DEFAULT_CLOUD_MODEL,
};
use lattice_ipc::{authorize_secret_access, SECRET_SERVICE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    Plain(String),
    Stored(SecretRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelLane {
    pub label: String,
    pub model: String,
    pub base_url: String,
    pub location: ExecutionLocation,
    pub key: Option<KeySource>,
}

impl ModelLane {
    pub fn secret_ref(&self) -> Option<SecretRef> {
        match &self.key {
            Some(KeySource::Plain(_)) => Some(SecretRef {
                service: SECRET_SERVICE.to_string(),
                account: format!("harness_lane:{}", self.label),
            }),
            Some(KeySource::Stored(secret)) => Some(secret.clone()),
            None => None,
        }
    }

    pub fn host(&self) -> Option<String> {
        let url = Url::parse(&self.base_url).ok()?;
        let host = url.host_str()?.trim_matches(['[', ']']);
        Some(host.to_string()).filter(|host| !host.is_empty())
    }

    pub fn locality(&self) -> ModelLocality {
        if self.location.is_local() {
            ModelLocality::Local
        } else {
            ModelLocality::Cloud
        }
    }

    pub fn descriptor(&self) -> BackendDescriptor {
        BackendDescriptor::new(self.model.clone(), self.location)
    }
}

/// Where requests to an endpoint go, judged on the address the HTTP client uses.
pub fn endpoint_location(base_url: &str) -> ExecutionLocation {
    match Url::parse(base_url).map(|url| Reach::of_url(&url)) {
        Ok(Reach::Loopback) => ExecutionLocation::LocalOnly,
        Ok(Reach::LocalNetwork) => ExecutionLocation::LanMesh,
        Ok(Reach::Internet) | Err(_) => ExecutionLocation::CloudEgress,
    }
}

fn trimmed(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn text_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    trimmed(object.get(key).and_then(Value::as_str).map(str::to_string))
}

fn stored_ref(object: &serde_json::Map<String, Value>) -> Option<SecretRef> {
    let reference = object.get("api_key_ref")?.as_object()?;
    let service = text_field(reference, "service")?;
    let account = text_field(reference, "account")?;
    Some(SecretRef { service, account })
}

fn cloud_file_lane(data_dir: &Path) -> Option<ModelLane> {
    let raw = std::fs::read_to_string(data_dir.join(CLOUD_PROVIDER_FILE)).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let object = value.as_object()?;
    let mode = text_field(object, "mode")?;
    if !matches!(mode.as_str(), "api_key" | "apikey" | "key") {
        return None;
    }
    let key = text_field(object, "api_key")
        .map(KeySource::Plain)
        .or_else(|| stored_ref(object).map(KeySource::Stored))?;
    let base_url =
        text_field(object, "base_url").unwrap_or_else(|| DEFAULT_CLOUD_BASE_URL.to_string());
    let model = text_field(object, "model").unwrap_or_else(|| DEFAULT_CLOUD_MODEL.to_string());
    Some(ModelLane {
        label: "cloud_provider".into(),
        location: endpoint_location(&base_url),
        model,
        base_url,
        key: Some(key),
    })
}

pub fn configured_lanes(data_dir: &Path, env: &dyn Fn(&str) -> Option<String>) -> Vec<ModelLane> {
    let mut lanes = Vec::new();
    if let (Some(endpoint), Some(model)) = (
        trimmed(env(DIRECT_ENDPOINT_ENV)),
        trimmed(env(DIRECT_MODEL_ENV)),
    ) {
        lanes.push(ModelLane {
            label: "agent_llm".into(),
            location: endpoint_location(&endpoint),
            model,
            base_url: endpoint,
            key: trimmed(env(DIRECT_KEY_ENV)).map(KeySource::Plain),
        });
    }
    if let Some(lane) = cloud_file_lane(data_dir) {
        lanes.push(lane);
    } else if let Some(key) = trimmed(env(CLOUD_API_KEY_ENV)) {
        let base_url =
            trimmed(env(CLOUD_BASE_URL_ENV)).unwrap_or_else(|| DEFAULT_CLOUD_BASE_URL.to_string());
        lanes.push(ModelLane {
            label: "cloud_env".into(),
            location: endpoint_location(&base_url),
            model: trimmed(env(CLOUD_MODEL_ENV)).unwrap_or_else(|| DEFAULT_CLOUD_MODEL.to_string()),
            base_url,
            key: Some(KeySource::Plain(key)),
        });
    }
    let mut seen = std::collections::BTreeSet::new();
    lanes.retain(|lane| seen.insert(lane.model.clone()));
    lanes
}

pub fn lane_profile(lane: &ModelLane) -> ModelCapabilityProfile {
    let local = lane.location.is_local();
    ModelCapabilityProfile {
        model_id: ModelId::new(lane.model.clone()),
        backend: BackendKind::OpenAiCompatible,
        tier: if local {
            ModelTier::Slm
        } else {
            ModelTier::Mid
        },
        locality: lane.locality(),
        context_window: 32_768,
        max_output_tokens: 2_048,
        native_tool_calling: true,
        parallel_tool_calls: false,
        grammars: Vec::new(),
        json_mode: true,
        vision: false,
        supports_prefill: false,
        tool_role: true,
        prompt_caching: PromptCaching::None,
        measured_json_reliability: 0.8,
        resident_memory_mb: if local { 4_096 } else { 0 },
        tokens_per_second: 20.0,
        cost_per_mtok_in: 0.0,
        cost_per_mtok_out: 0.0,
        image_caption: false,
        image_generation: false,
    }
}

pub struct LaneSecrets {
    policy: Arc<dyn PolicyEngine>,
    values: BTreeMap<(String, String), String>,
    fallback: Arc<dyn SecretStore>,
}

impl LaneSecrets {
    pub fn new(policy: Arc<dyn PolicyEngine>, fallback: Arc<dyn SecretStore>) -> Self {
        Self {
            policy,
            values: BTreeMap::new(),
            fallback,
        }
    }

    pub fn remember(&mut self, secret: &SecretRef, value: &str) {
        self.values.insert(
            (secret.service.clone(), secret.account.clone()),
            value.to_string(),
        );
    }

    fn held(&self, secret: &SecretRef) -> Option<SecretValue> {
        self.values
            .get(&(secret.service.clone(), secret.account.clone()))
            .map(|value| SecretValue::new(value.clone()))
    }
}

impl SecretStore for LaneSecrets {
    fn get<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<SecretValue>> {
        Box::pin(async move {
            authorize_secret_access(self.policy.as_ref(), requester, secret)?;
            match self.held(secret) {
                Some(value) => Ok(value),
                None => self.fallback.get(requester, secret).await,
            }
        })
    }

    fn put<'a>(
        &'a self,
        _requester: ProcessRole,
        secret: &'a SecretRef,
        _value: SecretValue,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            Err(HarnessError::unsupported(format!(
                "writing {}/{} through the configured lane secrets",
                secret.service, secret.account
            )))
        })
    }

    fn delete<'a>(
        &'a self,
        _requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            Err(HarnessError::unsupported(format!(
                "deleting {}/{} through the configured lane secrets",
                secret.service, secret.account
            )))
        })
    }
}

pub fn router_for_lanes(
    lanes: &[ModelLane],
    policy: Arc<dyn PolicyEngine>,
    keychain: Arc<dyn SecretStore>,
    slots: Option<&UnifiedMemorySlots>,
) -> Option<Arc<dyn ModelRouter>> {
    let mut secrets = LaneSecrets::new(policy, keychain);
    for lane in lanes {
        if let (Some(KeySource::Plain(key)), Some(secret)) = (&lane.key, lane.secret_ref()) {
            secrets.remember(&secret, key);
        }
    }
    let secrets: Arc<dyn SecretStore> = Arc::new(secrets);
    let mut router = CascadeRouter::new(RouterConfig::default());
    let mut registered = 0usize;
    for lane in lanes {
        let mut config = HttpBackendConfig::new(lane.base_url.clone(), lane_profile(lane))
            .with_wire_model(lane.model.clone());
        if let Some(secret) = lane.secret_ref() {
            config = config.with_api_key(ApiKey::new(Arc::clone(&secrets), secret));
        }
        match OpenAiCompatBackend::new(config) {
            Ok(backend) => {
                let backend: Arc<dyn ModelBackend> = Arc::new(backend);
                if let Some(slots) = slots {
                    slots.register(Arc::clone(&backend));
                }
                router.register(backend);
                registered += 1;
            }
            Err(error) => tracing::warn!("harness lane {} is unusable: {error}", lane.label),
        }
    }
    (registered > 0).then(|| Arc::new(router) as Arc<dyn ModelRouter>)
}

pub fn cloud_hosts(data_dir: &Path) -> Vec<String> {
    configured_lanes(data_dir, &|name| std::env::var(name).ok())
        .iter()
        .filter(|lane| !lane.location.is_local())
        .filter_map(ModelLane::host)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_string())
        }
    }

    #[test]
    fn the_agent_endpoint_and_cloud_file_become_lanes_without_plaintext_on_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join(CLOUD_PROVIDER_FILE),
            r#"{"mode":"api_key","model":"cloud-m","base_url":"https://api.example.com/v1","api_key_ref":{"service":"ai.lattice.ltcai","account":"cloud_provider:x"}}"#,
        )
        .expect("write");
        let env = env_of(&[
            (DIRECT_ENDPOINT_ENV, "http://127.0.0.1:11434/v1"),
            (DIRECT_MODEL_ENV, "local-m"),
        ]);
        let lanes = configured_lanes(dir.path(), &env);
        assert_eq!(lanes.len(), 2);
        assert_eq!(lanes[0].locality(), ModelLocality::Local);
        assert_eq!(lanes[0].key, None);
        assert_eq!(lanes[1].locality(), ModelLocality::Cloud);
        assert_eq!(lanes[1].host().as_deref(), Some("api.example.com"));
        assert!(
            matches!(&lanes[1].key, Some(KeySource::Stored(secret)) if secret.account == "cloud_provider:x")
        );
    }

    #[test]
    fn an_endpoint_is_judged_on_the_host_it_really_names() {
        for (url, expected) in [
            ("http://127.0.0.1:11434/v1", ExecutionLocation::LocalOnly),
            ("http://[::1]:8080/v1", ExecutionLocation::LocalOnly),
            ("http://192.168.0.7:8080/v1", ExecutionLocation::LanMesh),
            (
                "http://127.0.0.1:80@evil.example/v1",
                ExecutionLocation::CloudEgress,
            ),
            (
                "https://127.0.0.1.evil.example/v1",
                ExecutionLocation::CloudEgress,
            ),
            (
                "https://127.evil.example/v1",
                ExecutionLocation::CloudEgress,
            ),
            ("onnx", ExecutionLocation::CloudEgress),
        ] {
            assert_eq!(endpoint_location(url), expected, "{url}");
        }
    }

    #[test]
    fn no_configuration_means_no_router() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lanes = configured_lanes(dir.path(), &|_| None);
        assert!(lanes.is_empty());
        let policy: Arc<dyn PolicyEngine> = Arc::new(lattice_harness::mock::AllowAllPolicy);
        let store: Arc<dyn SecretStore> =
            Arc::new(lattice_ipc::MemorySecretStore::new(policy.clone()));
        assert!(router_for_lanes(&lanes, policy, store, None).is_none());
    }

    #[tokio::test]
    async fn plaintext_keys_stay_in_memory_and_resolve_through_the_secret_store() {
        let lane = ModelLane {
            label: "cloud_env".into(),
            model: "m".into(),
            base_url: "https://api.example.com".into(),
            location: ExecutionLocation::CloudEgress,
            key: Some(KeySource::Plain("sk-test".into())),
        };
        let policy: Arc<dyn PolicyEngine> = Arc::new(lattice_harness::mock::AllowAllPolicy);
        let fallback: Arc<dyn SecretStore> =
            Arc::new(lattice_ipc::MemorySecretStore::new(policy.clone()));
        let mut secrets = LaneSecrets::new(policy, fallback);
        let secret = lane.secret_ref().expect("ref");
        secrets.remember(&secret, "sk-test");
        let value = secrets
            .get(ProcessRole::ModelBackend, &secret)
            .await
            .expect("value");
        assert_eq!(value.expose(), "sk-test");
        assert!(secrets
            .put(ProcessRole::ModelBackend, &secret, SecretValue::new("x"))
            .await
            .is_err());
        assert!(secrets
            .delete(ProcessRole::ModelBackend, &secret)
            .await
            .is_err());
        let missing = SecretRef {
            service: "s".into(),
            account: "a".into(),
        };
        assert!(secrets
            .get(ProcessRole::ModelBackend, &missing)
            .await
            .is_err());
    }
}
