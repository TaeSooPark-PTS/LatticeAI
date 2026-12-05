use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lattice_harness_api::model::SamplingParams;
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CAPABILITY_STORE_FILE: &str = "capability_store.json";
pub const LEGACY_AGENT_PROBE_FILE: &str = "agent_profile_probe.json";
pub const LEGACY_BACKEND_PROBE_FILE: &str = "backend_profile_probe.json";
pub const CAPABILITY_STORE_SCHEMA: &str = "lattice.capability-store.v1";

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CapabilityKey {
    pub model_id: String,
    #[serde(default)]
    pub model_digest: String,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub engine_build: String,
    #[serde(default)]
    pub template_hash: String,
    #[serde(default)]
    pub hardware_fingerprint: String,
    #[serde(default)]
    pub probe_version: String,
}

impl CapabilityKey {
    pub fn storage_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}",
            self.model_id,
            self.model_digest,
            self.engine,
            self.engine_build,
            self.template_hash,
            self.hardware_fingerprint,
            self.probe_version
        )
    }

    pub fn legacy(model_id: impl Into<String>, engine_build: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            model_digest: String::new(),
            engine: "legacy".into(),
            engine_build: engine_build.into(),
            template_hash: String::new(),
            hardware_fingerprint: String::new(),
            probe_version: "1".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct AreaScore {
    pub score: f32,
    pub samples: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CapabilityVector {
    pub areas: [AreaScore; 8],
    pub stability: f32,
    pub long_context_ok_at: u32,
    pub constraint_gain: f32,
    pub native_tools_gain: f32,
    pub reasoning_gain_per_second: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelExecutionProfile {
    pub key: CapabilityKey,
    pub agent_profile: String,
    pub reliability: f32,
    #[serde(default)]
    pub grounding_ok: bool,
    #[serde(default)]
    pub reasoning_framed: bool,
    #[serde(default)]
    pub menu_ok: bool,
    #[serde(default)]
    pub capabilities: Option<CapabilityVector>,
    #[serde(default)]
    pub plan_hash: String,
    #[serde(default)]
    pub measured_prefill_tps: Option<f32>,
    #[serde(default)]
    pub measured_decode_tps: Option<f32>,
    #[serde(default)]
    pub recommended_sampling: Option<SamplingParams>,
    #[serde(default)]
    pub measured_at_ms: u64,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoreDocument {
    schema: String,
    entries: BTreeMap<String, ModelExecutionProfile>,
}

impl Default for StoreDocument {
    fn default() -> Self {
        Self {
            schema: CAPABILITY_STORE_SCHEMA.to_string(),
            entries: BTreeMap::new(),
        }
    }
}

pub struct CapabilityStore {
    cache_dir: PathBuf,
}

impl CapabilityStore {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: cache_dir.into(),
        }
    }

    pub fn path(&self) -> PathBuf {
        self.cache_dir.join(CAPABILITY_STORE_FILE)
    }

    pub fn load_all(&self) -> HarnessResult<BTreeMap<String, ModelExecutionProfile>> {
        let mut entries = BTreeMap::new();
        self.import_legacy_agent_probe(&mut entries);
        self.import_legacy_backend_probe(&mut entries);
        let path = self.path();
        if path.is_file() {
            let text = fs::read_to_string(&path).map_err(|err| {
                HarnessError::internal(format!("cannot read {}: {err}", path.display()))
            })?;
            let doc: StoreDocument = serde_json::from_str(&text).map_err(|err| {
                HarnessError::invalid(format!(
                    "invalid capability store {}: {err}",
                    path.display()
                ))
            })?;
            for (k, v) in doc.entries {
                entries.insert(k, v);
            }
        }
        Ok(entries)
    }

    pub fn get(&self, key: &CapabilityKey) -> HarnessResult<Option<ModelExecutionProfile>> {
        let entries = self.load_all()?;
        Ok(entries.get(&key.storage_key()).cloned())
    }

    pub fn get_by_model(&self, model_id: &str) -> HarnessResult<Option<ModelExecutionProfile>> {
        let entries = self.load_all()?;
        Ok(entries
            .values()
            .filter(|entry| entry.key.model_id == model_id)
            .max_by_key(|entry| entry.measured_at_ms)
            .cloned())
    }

    pub fn put(&self, profile: ModelExecutionProfile) -> HarnessResult<()> {
        let mut entries = self.load_all()?;
        entries.insert(profile.key.storage_key(), profile);
        self.write_entries(entries)
    }

    pub fn migrate_legacy(&self) -> HarnessResult<usize> {
        let entries = self.load_all()?;
        let count = entries.len();
        if count > 0 {
            self.write_entries(entries)?;
        }
        Ok(count)
    }

    fn write_entries(&self, entries: BTreeMap<String, ModelExecutionProfile>) -> HarnessResult<()> {
        fs::create_dir_all(&self.cache_dir).map_err(|err| {
            HarnessError::internal(format!(
                "cannot create cache dir {}: {err}",
                self.cache_dir.display()
            ))
        })?;
        let doc = StoreDocument {
            schema: CAPABILITY_STORE_SCHEMA.to_string(),
            entries,
        };
        let encoded = serde_json::to_string_pretty(&doc)
            .map_err(|err| HarnessError::internal(format!("serialize capability store: {err}")))?;
        let target = self.path();
        let tmp = target.with_extension("json.tmp");
        fs::write(&tmp, encoded).map_err(|err| {
            HarnessError::internal(format!("write temp store {}: {err}", tmp.display()))
        })?;
        fs::rename(&tmp, &target).map_err(|err| {
            HarnessError::internal(format!("replace store {}: {err}", target.display()))
        })?;
        Ok(())
    }

    fn import_legacy_agent_probe(&self, out: &mut BTreeMap<String, ModelExecutionProfile>) {
        let path = self.cache_dir.join(LEGACY_AGENT_PROBE_FILE);
        let Ok(doc) = read_json_object(&path) else {
            return;
        };
        let Some(verdicts) = doc.get("verdicts").and_then(Value::as_object) else {
            return;
        };
        for (compound_key, entry) in verdicts {
            let (harness, model_id) = match compound_key.split_once('|') {
                Some((h, m)) => (h.to_string(), m.to_string()),
                None => (String::new(), compound_key.clone()),
            };
            let Some(profile_name) = entry.get("profile").and_then(Value::as_str) else {
                continue;
            };
            let reliability = match entry.get("action").and_then(Value::as_str) {
                Some("clean") => 1.0,
                Some("repaired") => 0.5,
                _ => 0.0,
            };
            let key = CapabilityKey::legacy(model_id, harness);
            out.insert(
                key.storage_key(),
                ModelExecutionProfile {
                    key,
                    agent_profile: profile_name.to_string(),
                    reliability,
                    grounding_ok: entry
                        .get("grounding_ok")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    reasoning_framed: entry
                        .get("reasoning_framed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    menu_ok: entry
                        .get("menu_ok")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    capabilities: None,
                    plan_hash: String::new(),
                    measured_prefill_tps: None,
                    measured_decode_tps: None,
                    recommended_sampling: None,
                    measured_at_ms: 0,
                    source: "migrated:agent_profile_probe".into(),
                },
            );
        }
    }

    fn import_legacy_backend_probe(&self, out: &mut BTreeMap<String, ModelExecutionProfile>) {
        let path = self.cache_dir.join(LEGACY_BACKEND_PROBE_FILE);
        let Ok(doc) = read_json_object(&path) else {
            return;
        };
        let Some(records) = doc.get("records").and_then(Value::as_object) else {
            return;
        };
        for (_compound_key, entry) in records {
            let Some(model_id) = entry.get("model_id").and_then(Value::as_str) else {
                continue;
            };
            let harness_version = entry
                .get("harness_version")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let agent_profile = entry
                .get("agent_profile")
                .and_then(Value::as_str)
                .unwrap_or("guided");
            let reliability = entry
                .get("reliability")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(0.0);
            let measured_at_ms = entry
                .get("measured_at_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let key = CapabilityKey::legacy(model_id, harness_version);
            out.insert(
                key.storage_key(),
                ModelExecutionProfile {
                    key,
                    agent_profile: agent_profile.to_string(),
                    reliability,
                    grounding_ok: false,
                    reasoning_framed: false,
                    menu_ok: entry
                        .get("choice_clean")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        > 0,
                    capabilities: None,
                    plan_hash: String::new(),
                    measured_prefill_tps: None,
                    measured_decode_tps: None,
                    recommended_sampling: None,
                    measured_at_ms,
                    source: "migrated:backend_profile_probe".into(),
                },
            );
        }
    }
}

fn read_json_object(path: &Path) -> Result<Value, ()> {
    let text = fs::read_to_string(path).map_err(|_| ())?;
    serde_json::from_str(&text).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn migrates_both_legacy_probe_caches_and_isolates_by_hardware_key() {
        let unique = format!(
            "lattice-cap-store-{}-{}",
            std::process::id(),
            lattice_base::runtime::now_ms()
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(
            dir.join(LEGACY_AGENT_PROBE_FILE),
            json!({
                "verdicts": {
                    "15.4.0|qwen-9b": {
                        "profile": "standard",
                        "action": "clean",
                        "menu_ok": true,
                        "grounding_ok": true,
                        "reasoning_framed": false
                    }
                }
            })
            .to_string(),
        )
        .expect("write agent probe");
        fs::write(
            dir.join(LEGACY_BACKEND_PROBE_FILE),
            json!({
                "records": {
                    "15.4.0|gemma-4b": {
                        "model_id": "gemma-4b",
                        "harness_version": "15.4.0",
                        "reliability": 0.75,
                        "agent_profile": "compact",
                        "choice_clean": 2,
                        "measured_at_ms": 1234
                    }
                }
            })
            .to_string(),
        )
        .expect("write backend probe");

        let store = CapabilityStore::new(&dir);
        let migrated = store.migrate_legacy().expect("migrate");
        assert_eq!(migrated, 2);
        assert!(store.path().is_file());
        assert_eq!(
            store
                .get_by_model("qwen-9b")
                .expect("get")
                .expect("found")
                .agent_profile,
            "standard"
        );
        assert_eq!(
            store
                .get_by_model("gemma-4b")
                .expect("get")
                .expect("found")
                .agent_profile,
            "compact"
        );

        let key_hw1 = CapabilityKey {
            model_id: "qwen-9b".into(),
            model_digest: "abc".into(),
            engine: "llamacpp".into(),
            engine_build: "9270".into(),
            template_hash: "t1".into(),
            hardware_fingerprint: "hw1".into(),
            probe_version: "2".into(),
        };
        let key_hw2 = CapabilityKey {
            hardware_fingerprint: "hw2".into(),
            ..key_hw1.clone()
        };
        store
            .put(ModelExecutionProfile {
                key: key_hw1.clone(),
                agent_profile: "standard".into(),
                reliability: 1.0,
                grounding_ok: true,
                reasoning_framed: false,
                menu_ok: true,
                capabilities: None,
                plan_hash: "p1".into(),
                measured_prefill_tps: Some(450.0),
                measured_decode_tps: Some(25.0),
                recommended_sampling: None,
                measured_at_ms: 9999,
                source: "measured".into(),
            })
            .expect("put");
        assert!(store.get(&key_hw1).expect("hw1").is_some());
        assert!(store.get(&key_hw2).expect("hw2").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
