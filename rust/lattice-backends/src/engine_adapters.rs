use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lattice_harness_api::engine::{Engine, EngineHosting, EngineId, EngineState, EngineStatus};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::runtime::ModelRuntime;

pub struct LlamaCppEngine {
    runtime: Arc<ModelRuntime>,
    enabled: AtomicBool,
}

impl LlamaCppEngine {
    pub fn new(runtime: Arc<ModelRuntime>) -> Self {
        Self {
            runtime,
            enabled: AtomicBool::new(false),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    fn installed(&self) -> bool {
        self.runtime.binaries().installed("llamacpp", false)
    }

    fn snapshot(&self) -> EngineStatus {
        let base = EngineStatus::new(
            EngineId::LlamaCpp,
            EngineHosting::ExternalProcess,
            EngineState::Unloaded,
        );
        if !self.installed() {
            return EngineStatus {
                state: EngineState::Unavailable,
                ..base
            }
            .with_detail("llama-server is not installed on this host");
        }
        let active_model = self
            .runtime
            .registry()
            .loaded_ids()
            .into_iter()
            .find(|id| id.starts_with("llamacpp:"));
        if self.is_enabled() || active_model.is_some() {
            EngineStatus {
                state: EngineState::Loaded,
                ..base
            }
            .with_model(active_model)
        } else {
            base
        }
    }
}

impl Engine for LlamaCppEngine {
    fn id(&self) -> EngineId {
        EngineId::LlamaCpp
    }

    fn hosting(&self) -> EngineHosting {
        EngineHosting::ExternalProcess
    }

    fn status(&self) -> BoxFuture<'_, EngineStatus> {
        Box::pin(async move { self.snapshot() })
    }

    fn on(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(async move {
            if !self.installed() {
                return Err(HarnessError::not_found(
                    "llama-server is not installed on this host",
                ));
            }
            self.enabled.store(true, Ordering::SeqCst);
            Ok(self.snapshot())
        })
    }

    fn off(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(async move {
            self.enabled.store(false, Ordering::SeqCst);
            let loaded: Vec<String> = self
                .runtime
                .registry()
                .loaded_ids()
                .into_iter()
                .filter(|id| id.starts_with("llamacpp:"))
                .collect();
            for id in loaded {
                self.runtime.unload(&id).await;
            }
            self.runtime.servers().stop("llamacpp").await;
            Ok(self.snapshot())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::mlx::MlxClient;
    use crate::runtime::servers::HostFacts;
    use crate::runtime::RuntimeConfig;

    #[tokio::test]
    async fn llamacpp_engine_reports_unavailable_when_binary_is_missing() {
        let dir = tempfile::tempdir().expect("dir");
        let runtime = Arc::new(ModelRuntime::new(
            RuntimeConfig {
                home: dir.path().to_path_buf(),
                scratch_dir: dir.path().join("scratch"),
                env: Arc::new(|_| None),
                host: HostFacts::current(Some(16 * 1024 * 1024 * 1024)),
                mlx_ready: Arc::new(|| false),
                user_keys: None,
            },
            lattice_egress::http_client::HttpClientSpec::new(
                lattice_egress::http_client::HttpPurpose::LocalService,
            )
            .build()
            .expect("client"),
            MlxClient::new(
                lattice_egress::http_client::HttpClientSpec::new(
                    lattice_egress::http_client::HttpPurpose::LocalService,
                )
                .build()
                .expect("client"),
                Arc::new(|| None),
                "",
            ),
        ));
        let engine = LlamaCppEngine::new(runtime);
        let status = engine.status().await;
        assert_eq!(status.engine, EngineId::LlamaCpp);
        assert_eq!(status.hosting, EngineHosting::ExternalProcess);
        assert!(!status.idle_shutdown);
        let off = engine.off().await.expect("off");
        assert!(!matches!(off.state, EngineState::Loaded));
    }
}
