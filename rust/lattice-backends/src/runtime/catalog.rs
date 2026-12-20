use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

const RAW: &str = include_str!("../../data/model_catalog.json");

pub const ENGINE_ORDER: [&str; 6] = [
    "local_mlx",
    "omlx",
    "ollama",
    "lmstudio",
    "llamacpp",
    "vllm",
];
pub const LOCAL_SERVER_PROVIDERS: [&str; 4] = ["ollama", "vllm", "lmstudio", "llamacpp"];

pub fn data() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(RAW).unwrap_or(Value::Null))
}

fn object(key: &str) -> Option<&'static Map<String, Value>> {
    data().get(key).and_then(Value::as_object)
}

pub fn engine_models(engine: &str) -> Vec<Value> {
    object("engine_model_catalog")
        .and_then(|catalog| catalog.get(engine))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn engine_entry(engine: &str, id: &str) -> Option<Value> {
    engine_models(engine).into_iter().find(|entry| {
        entry
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case(id))
    })
}

pub fn recommended_local() -> Vec<Value> {
    data()
        .get("recommended_local_mlx")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn engine_aliases(short_id: &str) -> BTreeMap<String, String> {
    object("model_engine_aliases")
        .and_then(|aliases| aliases.get(&short_id.to_ascii_lowercase()))
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(engine, real)| Some((engine.clone(), real.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

pub fn providers() -> &'static Map<String, Value> {
    static EMPTY: OnceLock<Map<String, Value>> = OnceLock::new();
    object("openai_compatible_providers").unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

pub fn provider_models(provider: &str) -> Vec<Value> {
    object("provider_model_catalog")
        .and_then(|catalog| catalog.get(provider))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn embedding_recommendation() -> Value {
    data()
        .get("embedding_recommendation")
        .cloned()
        .unwrap_or(Value::Null)
}

pub fn verified_models() -> Vec<Value> {
    data()
        .get("verified_models")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn runtime_compatibility(load_id: &str, engine: &str, mlx_runtime_ready: bool) -> Value {
    let stored = object("runtime_compatibility")
        .and_then(|rows| rows.get(&format!("{engine}|{load_id}")))
        .cloned();
    let mut row = stored.unwrap_or_else(|| {
        serde_json::json!({
            "model_id": load_id,
            "engine": engine,
            "status": "supported",
            "supported": true,
            "checked": false,
            "runtime": null,
            "preferred_runtime": null,
            "runtime_candidates": [],
            "missing_components": [],
            "user_message": null,
            "recovery_guidance": [],
            "alternatives": [],
        })
    });
    if mlx_runtime_ready
        && engine == "local_mlx"
        && row.get("status").and_then(Value::as_str) == Some("runtime_not_installed")
    {
        if let Some(map) = row.as_object_mut() {
            map.insert("status".into(), Value::from("supported"));
            map.insert("supported".into(), Value::Bool(true));
            map.insert("user_message".into(), Value::Null);
            map.insert("missing_components".into(), Value::Array(Vec::new()));
            map.insert("recovery_guidance".into(), Value::Array(Vec::new()));
        }
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_catalog_is_complete() {
        assert_eq!(data()["schema"], "lattice-model-catalog/v1");
        for engine in ENGINE_ORDER {
            assert!(!engine_models(engine).is_empty(), "{engine}");
        }
        let recommended = recommended_local();
        assert!(recommended.len() >= 5);
        assert!(recommended
            .iter()
            .any(|item| item["recommended_default"] == true));
        assert!(providers().contains_key("openai") && providers().contains_key("ollama"));
        assert_eq!(embedding_recommendation()["runtime"], "onnx");
    }

    #[test]
    fn muse_glimmer_is_pinned_opt_in_and_prefers_dflash2() {
        let repo = "meta-models/Muse-Glimmer-1.5-30B-GGUF";
        let entry = engine_entry("llamacpp", &format!("llamacpp:{repo}")).expect("muse");
        assert_eq!(entry["recommended_default"], false);
        assert_eq!(entry["license"], "apache-2.0");
        assert_eq!(entry["architecture"], "muse-glimmer");
        assert_eq!(entry["context_cap_tokens"], 1_048_576);
        assert_eq!(entry["speculative"]["preferred"], "dflash2");
        assert_eq!(entry["hardware"]["min_ram_gb"], 24.0);
        assert_eq!(entry["hardware"]["recommended_ram_gb"], 32.0);
        assert_eq!(entry["source_company"], "Meta Superintelligence Labs");
        let revision = data()["hf_pinned_revisions"][repo].as_str().expect("rev");
        assert_eq!(entry["hf_revision"], revision);
        assert_eq!(revision.len(), 40);
        let digests = data()["hf_pinned_sha256"].as_object().expect("digests");
        for file in [
            "Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf",
            "dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf",
            "mmproj-Muse-Glimmer-1.5-30B-INT4.gguf",
        ] {
            let digest = digests[&format!("{repo}/{file}")].as_str().expect(file);
            assert_eq!(digest.len(), 64);
            assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert!(digests
            .keys()
            .all(|key| key.starts_with(&format!("{repo}/"))));
    }

    #[test]
    fn compatibility_rows_upgrade_once_the_mlx_runtime_exists() {
        let gemma = "mlx-community/gemma-4-e4b-it-4bit";
        let missing = runtime_compatibility(gemma, "local_mlx", false);
        assert_eq!(missing["status"], "runtime_not_installed");
        let ready = runtime_compatibility(gemma, "local_mlx", true);
        assert_eq!(ready["status"], "supported");
        let unknown = runtime_compatibility("someone/new-model", "ollama", false);
        assert_eq!(unknown["supported"], true);
        assert_eq!(unknown["checked"], false);
    }
}
