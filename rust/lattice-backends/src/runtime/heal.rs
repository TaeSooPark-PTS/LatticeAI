//! Brings a model server back after it died, at the next request that needs it.
//!
//! The first restart is immediate. Each further death soon after a restart doubles the pause before
//! the next one, so a model that cannot run does not keep the machine busy. The rest of the host is
//! never involved: only requests for that model wait or are refused.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::providers::endpoint;
use super::registry::LoadedModel;
use super::{ModelRuntime, RuntimeError};
use lattice_base::runtime::lock;

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// A server that lived this long after a restart is taken to be well again.
const SETTLED: Duration = Duration::from_secs(120);
const EXIT_CHECK: Duration = Duration::from_millis(50);
const EXIT_CHECKS: u32 = 6;

/// What it takes to start a model's server again.
#[derive(Debug, Clone)]
pub(super) struct Recipe {
    pub provider: String,
    pub model: String,
    pub path: Option<PathBuf>,
}

/// How often a model's server died and came back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Recovery {
    pub model: String,
    pub restarts: u32,
    pub last_error: Option<String>,
}

#[derive(Default)]
struct Pulse {
    failures: u32,
    restarts: u32,
    last_attempt: Option<Instant>,
    last_error: Option<String>,
}

impl Pulse {
    /// Counts one more death and says how long to wait before the next start, if at all.
    fn pause(&self, now: Instant) -> Option<Duration> {
        let last = self.last_attempt?;
        let since = now.saturating_duration_since(last);
        if since >= SETTLED || self.failures == 0 {
            return None;
        }
        let doublings = (self.failures - 1).min(16);
        let pause = FIRST_PAUSE
            .saturating_mul(1 << doublings)
            .min(LONGEST_PAUSE);
        pause.checked_sub(since).filter(|left| !left.is_zero())
    }

    fn attempt(&mut self, now: Instant) {
        let settled = self
            .last_attempt
            .is_some_and(|last| now.saturating_duration_since(last) >= SETTLED);
        if settled {
            self.failures = 0;
        }
        self.failures += 1;
        self.last_attempt = Some(now);
    }
}

#[derive(Default)]
pub(super) struct Healer {
    recipes: Mutex<BTreeMap<String, Recipe>>,
    pulses: Mutex<BTreeMap<String, Pulse>>,
    one_at_a_time: tokio::sync::Mutex<()>,
}

impl Healer {
    pub fn remember(&self, key: &str, recipe: Recipe) {
        lock(&self.recipes).insert(key.to_string(), recipe);
    }

    pub fn forget(&self, key: &str) {
        lock(&self.recipes).remove(key);
        lock(&self.pulses).remove(key);
    }

    pub fn forget_all(&self) {
        lock(&self.recipes).clear();
        lock(&self.pulses).clear();
    }

    fn recoveries(&self) -> Vec<Recovery> {
        lock(&self.pulses)
            .iter()
            .map(|(model, pulse)| Recovery {
                model: model.clone(),
                restarts: pulse.restarts,
                last_error: pulse.last_error.clone(),
            })
            .collect()
    }
}

impl ModelRuntime {
    pub(super) async fn replacement(
        &self,
        provider: &str,
    ) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        let i = super::SINGLE_MODEL_SERVERS
            .iter()
            .position(|p| *p == provider)?;
        Some(self.replacements[i].lock().await)
    }

    pub(super) fn retire_server(&self, provider: &str, next: Option<&str>) {
        for key in self.registry.loaded_ids() {
            if let Ok(Some((
                _,
                LoadedModel::Remote {
                    provider: old,
                    model,
                    ..
                },
            ))) = self.registry.resolve(Some(&key))
            {
                if old == provider && Some(model.as_str()) != next {
                    self.registry.remove(&key);
                    self.healer.forget(&key);
                    lock(&self.model_metadata).remove(&key);
                }
            }
        }
    }

    /// The model servers that died while loaded, and how often each was started again.
    pub fn recoveries(&self) -> Vec<Recovery> {
        self.healer.recoveries()
    }

    /// Whether the process behind this loaded model is gone.
    async fn has_died(&self, model: &LoadedModel) -> bool {
        match model {
            #[cfg(unix)]
            LoadedModel::Native(engine) => !engine.active(),
            LoadedModel::Remote { provider, .. } => self.servers.running(provider).await.is_none(),
            LoadedModel::Mlx { .. } => false,
        }
    }

    /// Whether a request for this model just failed because its server went away.
    ///
    /// A connection can break a moment before the process is seen to have exited.
    pub(crate) async fn lost(&self, requested: Option<&str>) -> bool {
        let Ok(Some((key, model))) = self.registry.resolve(requested) else {
            return false;
        };
        if !lock(&self.healer.recipes).contains_key(&key) {
            return false;
        }
        for _ in 0..EXIT_CHECKS {
            if self.has_died(&model).await {
                return true;
            }
            tokio::time::sleep(EXIT_CHECK).await;
        }
        false
    }

    /// Starts the server of the requested model again if this host started it and it died.
    pub(crate) async fn heal(&self, requested: Option<&str>) -> Result<(), RuntimeError> {
        let Ok(Some((key, model))) = self.registry.resolve(requested) else {
            return Ok(());
        };
        let Some(recipe) = lock(&self.healer.recipes).get(&key).cloned() else {
            return Ok(());
        };
        if !self.has_died(&model).await {
            return Ok(());
        }
        let _replacement = self.replacement(&recipe.provider).await;
        let _turn = self.healer.one_at_a_time.lock().await;
        let Some(recipe) = lock(&self.healer.recipes).get(&key).cloned() else {
            return Ok(());
        };
        let Ok(Some((_, model))) = self.registry.resolve(Some(&key)) else {
            return Ok(());
        };
        if !self.has_died(&model).await {
            return Ok(());
        }
        {
            let mut pulses = lock(&self.healer.pulses);
            let pulse = pulses.entry(key.clone()).or_default();
            let now = Instant::now();
            if let Some(left) = pulse.pause(now) {
                return Err(RuntimeError::new(
                    503,
                    format!(
                        "모델 서버가 잇따라 종료됐습니다. {}초 뒤에 다시 시작합니다.",
                        left.as_secs().max(1)
                    ),
                ));
            }
            pulse.attempt(now);
        }
        let outcome = self.start_again(&recipe).await;
        let mut pulses = lock(&self.healer.pulses);
        let pulse = pulses.entry(key.clone()).or_default();
        pulse.last_attempt = Some(Instant::now());
        match outcome {
            Ok(model) => {
                pulse.restarts += 1;
                pulse.last_error = None;
                self.registry.replace(&key, model);
                Ok(())
            }
            Err(error) => {
                pulse.last_error = Some(error.message());
                Err(error)
            }
        }
    }

    async fn start_again(&self, recipe: &Recipe) -> Result<LoadedModel, RuntimeError> {
        let binaries = self.binaries();
        let served = |error: super::servers::ServerError| match error.structured {
            Some(payload) => RuntimeError::structured(error.status, payload),
            None => RuntimeError::new(error.status, error.detail),
        };
        let missing = || RuntimeError::new(400, "missing model file");
        match recipe.provider.as_str() {
            #[cfg(unix)]
            "lattice-engine" => {
                let binary = binaries
                    .native_engine()
                    .ok_or_else(|| RuntimeError::new(400, "missing lattice-engine"))?;
                let engine = self
                    .servers
                    .start_native(
                        &binary,
                        recipe.path.as_deref().ok_or_else(missing)?,
                        self.engine_ledger.get().map(AsRef::as_ref),
                        self.host().ram_gb,
                        self.env(),
                    )
                    .await
                    .map_err(super::delegate::decode_error)?;
                return Ok(LoadedModel::Native(std::sync::Arc::new(engine)));
            }
            "llamacpp" => {
                self.servers
                    .ensure_llamacpp(
                        &binaries,
                        &recipe.model,
                        recipe.path.as_deref().ok_or_else(missing)?,
                        self.host().ram_gb,
                    )
                    .await
                    .map_err(served)?;
            }
            _ => {
                self.servers
                    .ensure_vllm(&binaries, &recipe.model, recipe.path.as_deref())
                    .await
                    .map_err(served)?;
            }
        }
        let target = endpoint(&recipe.provider, self.env(), None)
            .ok_or_else(|| RuntimeError::new(500, "the restarted model server has no address"))?;
        Ok(LoadedModel::Remote {
            provider: recipe.provider.clone(),
            model: recipe.model.clone(),
            endpoint: target,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pause_doubles_until_the_server_settles() {
        let start = Instant::now();
        let mut pulse = Pulse::default();
        assert_eq!(pulse.pause(start), None, "the first restart is immediate");
        let mut pauses = Vec::new();
        for _ in 0..8 {
            pulse.attempt(start);
            pauses.push(pulse.pause(start).map(|pause| pause.as_secs()));
        }
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60].map(Some), "{pauses:?}");
        assert_eq!(pulse.pause(start + Duration::from_secs(60)), None);
        pulse.attempt(start + SETTLED);
        assert_eq!(pulse.failures, 1, "a server that lived on starts afresh");
    }

    #[cfg(unix)]
    async fn serving(dir: &std::path::Path) -> std::sync::Arc<ModelRuntime> {
        let bin = super::super::servers::tests::fake_llama_server(dir, false);
        let models = dir.join("model");
        std::fs::create_dir_all(&models).expect("models");
        std::fs::write(models.join("tiny-Q4_K_M.gguf"), b"gguf").expect("gguf");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let runtime =
            super::super::tests::runtime_with(BTreeMap::from([("PATH", path)]), &dir.join("home"));
        let runtime = std::sync::Arc::new(runtime);
        let recipe = Recipe {
            provider: "llamacpp".into(),
            model: "tiny".into(),
            path: Some(models),
        };
        let model = runtime.start_again(&recipe).await.expect("first start");
        runtime.registry().insert(KEY, model);
        runtime.healer.remember(KEY, recipe);
        runtime
    }

    #[cfg(unix)]
    const KEY: &str = "llamacpp:tiny";

    #[cfg(unix)]
    fn asking(message: &str) -> lattice_harness_api::model::GenerationRequest {
        use lattice_harness_api::ids::ModelId;
        use lattice_harness_api::model::{ChatMessage, GenerationRequest, Role};
        GenerationRequest::new(
            ModelId::new(KEY),
            vec![ChatMessage::text(Role::User, message)],
        )
    }

    #[cfg(unix)]
    #[derive(Default)]
    struct Heard(Mutex<String>);

    #[cfg(unix)]
    impl lattice_harness_api::model::TokenSink for Heard {
        fn on_text(&self, delta: &str) {
            lock(&self.0).push_str(delta);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_dead_model_server_comes_back_and_a_hopeless_one_is_left_to_rest() {
        use lattice_harness_api::model::ModelBackend;
        let dir = tempfile::tempdir().expect("dir");
        let runtime = serving(dir.path()).await;
        let backend =
            super::super::delegate::RuntimeModelBackend::new(std::sync::Arc::downgrade(&runtime));

        let text = backend
            .generate(asking("crash once"), None)
            .await
            .expect("the same request is answered by the restarted server")
            .text;
        assert!(text.starts_with("answer from "), "{text}");
        assert_eq!(runtime.recoveries()[0].restarts, 1);

        let heard = std::sync::Arc::new(Heard::default());
        let cut = backend
            .generate(asking("crash midway"), Some(heard.clone()))
            .await;
        assert_eq!(
            *lock(&heard.0),
            "half ",
            "shown text is not repeated: {cut:?}"
        );
        assert_eq!(runtime.recoveries()[0].restarts, 1);

        let resting = backend
            .generate(asking("hello"), None)
            .await
            .expect_err("the next start waits its turn")
            .to_string();
        assert!(resting.contains("다시 시작합니다"), "{resting}");
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let text = backend
            .generate(asking("hello"), None)
            .await
            .expect("started again after the pause")
            .text;
        assert!(text.starts_with("answer from "), "{text}");
        assert_eq!(runtime.recoveries()[0].restarts, 2);

        runtime.unload(KEY).await;
        assert!(runtime.recoveries().is_empty());
        runtime.shutdown().await;
    }
}
