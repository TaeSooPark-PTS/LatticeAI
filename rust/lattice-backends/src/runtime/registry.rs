use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::providers::Endpoint;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadedModel {
    #[cfg(unix)]
    Native(std::sync::Arc<super::servers::native::NativeEngine>),
    Remote {
        provider: String,
        model: String,
        endpoint: Endpoint,
    },
    Mlx {
        model_id: String,
        loader_kind: String,
    },
}

impl LoadedModel {
    pub fn is_local(&self) -> bool {
        !matches!(self, LoadedModel::Remote { .. })
    }

    /// Whether what it is asked stays on this device.
    pub fn answers_here(&self) -> bool {
        match self {
            LoadedModel::Remote {
                provider,
                model,
                endpoint,
            } => {
                endpoint.is_on_this_machine()
                    && (provider != "ollama"
                        || !lattice_egress::llm_http::ollama::cloud_name(model))
            }
            _ => true,
        }
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Default)]
struct State {
    entries: Vec<(String, LoadedModel)>,
    current: Option<String>,
    last_used: BTreeMap<String, Instant>,
    last_used_epoch: BTreeMap<String, u64>,
}

pub struct ModelRegistry {
    state: Mutex<State>,
    max_local: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotLoaded(pub String);

impl std::fmt::Display for NotLoaded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Model '{}' is not loaded. Load it first via /models/load.",
            self.0
        )
    }
}

impl ModelRegistry {
    pub fn new(max_local: usize) -> Self {
        Self {
            state: Mutex::new(State::default()),
            max_local: max_local.max(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn max_local(&self) -> usize {
        self.max_local
    }

    pub fn current(&self) -> Option<String> {
        self.lock().current.clone()
    }

    pub fn loaded_ids(&self) -> Vec<String> {
        self.lock()
            .entries
            .iter()
            .map(|(key, _)| key.clone())
            .collect()
    }

    pub(super) fn model_snapshot(&self) -> (Vec<String>, Vec<String>, Option<String>) {
        let state = self.lock();
        let mut loaded = Vec::with_capacity(state.entries.len());
        let mut external = Vec::new();
        for (key, model) in &state.entries {
            loaded.push(key.clone());
            if !model.answers_here() {
                external.push(key.clone());
            }
        }
        (loaded, external, state.current.clone())
    }

    pub fn contains(&self, key: &str) -> bool {
        self.lock()
            .entries
            .iter()
            .any(|(existing, _)| existing == key)
    }

    pub fn insert(&self, key: &str, model: LoadedModel) {
        let mut state = self.lock();
        match state
            .entries
            .iter_mut()
            .find(|(existing, _)| existing == key)
        {
            Some((_, slot)) => *slot = model,
            None => state.entries.push((key.to_string(), model)),
        }
        state.current = Some(key.to_string());
        state.last_used.insert(key.to_string(), Instant::now());
        state
            .last_used_epoch
            .insert(key.to_string(), now_unix_secs());
    }

    /// Swaps the model behind a loaded key without changing which one is current.
    pub fn replace(&self, key: &str, model: LoadedModel) -> bool {
        let mut state = self.lock();
        match state
            .entries
            .iter_mut()
            .find(|(existing, _)| existing == key)
        {
            Some((_, slot)) => {
                *slot = model;
                true
            }
            None => false,
        }
    }

    pub fn touch_current(&self, key: &str) -> bool {
        let mut state = self.lock();
        if !state.entries.iter().any(|(existing, _)| existing == key) {
            return false;
        }
        state.current = Some(key.to_string());
        state.last_used.insert(key.to_string(), Instant::now());
        state
            .last_used_epoch
            .insert(key.to_string(), now_unix_secs());
        true
    }

    pub fn remove(&self, key: &str) -> Option<LoadedModel> {
        let mut state = self.lock();
        let position = state
            .entries
            .iter()
            .position(|(existing, _)| existing == key)?;
        let (_, removed) = state.entries.remove(position);
        state.last_used.remove(key);
        state.last_used_epoch.remove(key);
        if state.current.as_deref() == Some(key) {
            state.current = state.entries.first().map(|(first, _)| first.clone());
        }
        Some(removed)
    }

    pub fn clear(&self) -> Vec<(String, LoadedModel)> {
        let mut state = self.lock();
        state.current = None;
        state.last_used.clear();
        state.last_used_epoch.clear();
        std::mem::take(&mut state.entries)
    }

    pub fn eviction_victims(&self, incoming: &str) -> Vec<String> {
        let state = self.lock();
        let mut local: Vec<(Instant, String)> = state
            .entries
            .iter()
            .filter(|(key, model)| model.is_local() && key != incoming)
            .map(|(key, _)| {
                (
                    state
                        .last_used
                        .get(key)
                        .copied()
                        .unwrap_or_else(Instant::now),
                    key.clone(),
                )
            })
            .collect();
        local.sort();
        let keep = self.max_local.saturating_sub(1);
        let excess = local.len().saturating_sub(keep);
        local.into_iter().take(excess).map(|(_, key)| key).collect()
    }

    pub fn local_eviction_victims(&self, incoming: &str) -> Vec<String> {
        let local = self.local_lru_order(incoming);
        let keep = self.max_local.saturating_sub(1);
        let excess = local.len().saturating_sub(keep);
        local.into_iter().take(excess).collect()
    }

    pub fn local_lru_order(&self, incoming: &str) -> Vec<String> {
        let state = self.lock();
        let incoming_plain = incoming.split_once("::").map_or(incoming, |(p, _)| p);
        let mut local: Vec<(Instant, String)> = state
            .entries
            .iter()
            .filter(|(key, model)| {
                let key_plain = key.split_once("::").map_or(key.as_str(), |(p, _)| p);
                model.answers_here() && key != incoming && key_plain != incoming_plain
            })
            .map(|(key, _)| {
                (
                    state
                        .last_used
                        .get(key)
                        .copied()
                        .unwrap_or_else(Instant::now),
                    key.clone(),
                )
            })
            .collect();
        local.sort();
        local.into_iter().map(|(_, key)| key).collect()
    }

    pub fn local_entries(&self) -> Vec<(String, LoadedModel, u64)> {
        let state = self.lock();
        state
            .entries
            .iter()
            .filter(|(_, model)| model.answers_here())
            .map(|(key, model)| {
                let last_used = state.last_used_epoch.get(key).copied().unwrap_or(0);
                (key.clone(), model.clone(), last_used)
            })
            .collect()
    }

    pub fn resolve(
        &self,
        requested: Option<&str>,
    ) -> Result<Option<(String, LoadedModel)>, NotLoaded> {
        let mut state = self.lock();
        let Some(selected) = requested
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_string)
            .or_else(|| state.current.clone())
        else {
            return Ok(None);
        };
        let scoped = format!("{selected}::");
        let found = state
            .entries
            .iter()
            .find(|(key, _)| *key == selected)
            .or_else(|| {
                state
                    .entries
                    .iter()
                    .find(|(key, _)| key.starts_with(&scoped))
            })
            .cloned();
        match found {
            Some((key, model)) => {
                state.last_used.insert(key.clone(), Instant::now());
                state.last_used_epoch.insert(key.clone(), now_unix_secs());
                Ok(Some((key, model)))
            }
            None => Err(NotLoaded(selected)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mlx(id: &str) -> LoadedModel {
        LoadedModel::Mlx {
            model_id: id.into(),
            loader_kind: "mlx_vlm".into(),
        }
    }

    fn remote() -> LoadedModel {
        LoadedModel::Remote {
            provider: "openai".into(),
            model: "gpt".into(),
            endpoint: Endpoint {
                provider: "openai".into(),
                base_url: "https://api.openai.com/v1".into(),
                api_key: None,
                local_server: false,
            },
        }
    }

    #[test]
    fn the_current_model_follows_loads_and_unloads() {
        let registry = ModelRegistry::new(1);
        assert_eq!(registry.resolve(None), Ok(None));
        registry.insert("a", mlx("a"));
        registry.insert("openai:gpt::global", remote());
        assert_eq!(registry.current().as_deref(), Some("openai:gpt::global"));
        let (key, _) = registry
            .resolve(Some("openai:gpt"))
            .expect("scoped")
            .expect("found");
        assert_eq!(key, "openai:gpt::global");
        registry.remove("openai:gpt::global");
        assert_eq!(registry.current().as_deref(), Some("a"));
        assert_eq!(
            registry
                .resolve(Some("missing"))
                .expect_err("missing")
                .to_string(),
            "Model 'missing' is not loaded. Load it first via /models/load."
        );
    }

    #[test]
    fn only_local_models_count_toward_the_memory_policy() {
        let registry = ModelRegistry::new(1);
        registry.insert("a", mlx("a"));
        registry.insert("cloud::global", remote());
        assert_eq!(registry.eviction_victims("b"), vec!["a".to_string()]);
        assert!(registry.eviction_victims("a").is_empty());
        let roomy = ModelRegistry::new(2);
        roomy.insert("a", mlx("a"));
        assert!(roomy.eviction_victims("b").is_empty());
        assert_eq!(roomy.clear().len(), 1);
        assert_eq!(roomy.current(), None);
    }
}
