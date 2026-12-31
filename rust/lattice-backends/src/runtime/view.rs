use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use super::catalog::{self, ENGINE_ORDER};
use super::hf;
use super::providers::detected_cloud_models;
use super::servers::engine_support;
use super::ModelRuntime;

const HARD_PRIMARY_STATUSES: [&str; 4] = [
    "runtime_update_needed",
    "unsupported_format",
    "repair_model",
    "incomplete_download",
];

const CLOUD_PROVIDERS: [&str; 5] = ["openai", "openrouter", "groq", "together", "xai"];

fn with_pulled(models: Vec<Value>, pulled: impl Fn(&Value) -> bool) -> Vec<Value> {
    models
        .into_iter()
        .map(|mut model| {
            let flag = pulled(&model);
            if let Some(map) = model.as_object_mut() {
                map.insert("pulled".into(), json!(flag));
            }
            model
        })
        .collect()
}

fn id_of(model: &Value) -> &str {
    model.get("id").and_then(Value::as_str).unwrap_or_default()
}

fn title(provider: &str) -> String {
    let mut chars = provider.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Null) | None => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|value| value != 0.0),
        Some(_) => true,
    }
}

impl ModelRuntime {
    pub async fn engine_status(&self) -> Vec<Value> {
        let env = self.env();
        let home = &self.config.home;
        let binaries = self.binaries();
        let host = self.host();
        let mlx_ready = self.mlx_ready();
        let cloud = detected_cloud_models(env);
        let ollama_installed = binaries.installed("ollama", false);
        let pulled: BTreeSet<String> = if ollama_installed {
            self.servers.ollama_pulled(env).await.into_iter().collect()
        } else {
            BTreeSet::new()
        };
        let ollama = with_pulled(catalog::engine_models("ollama"), |model| {
            pulled.contains(id_of(model).trim_start_matches("ollama:"))
        });
        let mlx = with_pulled(catalog::engine_models("local_mlx"), |model| {
            hf::model_ready(home, id_of(model), "local_mlx", env)
        });
        let vllm = with_pulled(catalog::engine_models("vllm"), |model| {
            hf::model_ready(home, id_of(model).trim_start_matches("vllm:"), "vllm", env)
        });
        let omlx = with_pulled(catalog::engine_models("omlx"), |model| {
            let repo = model
                .get("hf_repo_id")
                .and_then(Value::as_str)
                .unwrap_or_else(|| id_of(model).trim_start_matches("omlx:"));
            hf::model_ready(home, repo, "omlx", env)
        });
        let llamacpp = with_pulled(catalog::engine_models("llamacpp"), |model| {
            hf::model_ready(
                home,
                id_of(model).trim_start_matches("llamacpp:"),
                "llamacpp",
                env,
            )
        });
        let downloaded = self.servers.lmstudio_models(env, false).await;
        let lmstudio = lmstudio_models(&downloaded);
        let mlx_support = engine_support("local_mlx", host);
        let mut engines = vec![
            json!({
                "id": "local_mlx",
                "name": "MLX",
                "kind": "local",
                "description": "Apple Silicon GPU에서 MLX-VLM 모델을 직접 실행하고, Gemma 4는 필요 시 MLX-LM 텍스트 경로로 재시도합니다.",
                "installed": mlx_ready,
                "supported": mlx_support.0,
                "support_reason": mlx_support.1,
                "installable": mlx_support.0,
                "install_label": "MLX runtime (pip install ltcai[mlx])",
                "install_plan": Value::Null,
                "models": mlx,
            }),
            json!({
                "id": "ollama",
                "name": "Ollama",
                "kind": "local-server",
                "description": "Ollama 로컬 서버를 OpenAI 호환 엔진처럼 사용합니다.",
                "installed": ollama_installed,
                "installable": true,
                "install_label": "Ollama",
                "install_plan": Value::Null,
                "models": ollama,
            }),
        ];
        let specs: [(&str, &str, &str, &str, Vec<Value>); 4] = [
            (
                "omlx",
                "oMLX",
                "Apple Silicon 전용 oMLX 서버(연속 배칭 · RAM/SSD 계층형 KV 캐시)에 연결합니다.",
                "OMLX_BASE_URL",
                omlx,
            ),
            (
                "vllm",
                "vLLM",
                "vLLM OpenAI 호환 서버(예: http://localhost:8000/v1)에 연결합니다.",
                "VLLM_BASE_URL",
                vllm,
            ),
            (
                "lmstudio",
                "LM Studio",
                "LM Studio 로컬 OpenAI 호환 서버에 연결합니다.",
                "LMSTUDIO_BASE_URL",
                lmstudio,
            ),
            (
                "llamacpp",
                "llama.cpp",
                "llama.cpp 서버(OpenAI 호환 /v1)에 연결합니다.",
                "LLAMACPP_BASE_URL",
                llamacpp,
            ),
        ];
        for (id, name, description, requires, models) in specs {
            let (supported, reason) = engine_support(id, host);
            let note = if id == "lmstudio" {
                Some(if downloaded.is_empty() {
                    "LM Studio 설치 후 모델을 선택하면 Local Server 시작, 다운로드, 로드를 자동으로 진행합니다."
                } else {
                    "다운로드된 모델은 자동 감지하고, 선택 시 필요하면 다운로드 후 바로 로드합니다."
                }
                .to_string())
            } else {
                reason.map(str::to_string)
            };
            engines.push(json!({
                "id": id,
                "name": name,
                "kind": "local-server",
                "description": description,
                "installed": binaries.installed(id, false),
                "supported": supported,
                "support_reason": reason,
                "installable": supported,
                "install_label": name,
                "install_plan": Value::Null,
                "requires": requires,
                "models": models,
                "note": note.unwrap_or_else(|| format!("{requires} 설정 시 활성화됩니다.")),
                "server_ready": if id == "lmstudio" { json!(!downloaded.is_empty()) } else { Value::Null },
            }));
        }
        for provider in CLOUD_PROVIDERS {
            let models: Vec<Value> = cloud
                .iter()
                .filter(|model| model.get("provider").and_then(Value::as_str) == Some(provider))
                .cloned()
                .map(|mut model| {
                    if let Some(map) = model.as_object_mut() {
                        map.insert("verified".into(), Value::Null);
                        map.insert("verify_reason".into(), Value::Null);
                    }
                    model
                })
                .collect();
            let requires = models
                .iter()
                .find_map(|model| {
                    model
                        .get("requires")
                        .filter(|value| !value.is_null())
                        .cloned()
                })
                .unwrap_or(Value::Null);
            engines.push(json!({
                "id": provider,
                "name": title(provider),
                "kind": "cloud",
                "description": "OpenAI 호환 Chat Completions API로 cloud LLM을 실행합니다.",
                "installed": true,
                "installable": true,
                "install_label": title(provider),
                "install_plan": Value::Null,
                "requires": requires,
                "models": models,
            }));
        }
        engines
    }

    /// What is loaded and which of it answers. Unlike `models_body` it reads no model file, so it
    /// can be asked before every answer.
    pub fn loaded_body(&self) -> Value {
        let (loaded, external, current) = self.registry.model_snapshot();
        json!({"loaded": loaded, "external_models": external, "current": current})
    }

    pub async fn models_body(&self) -> Value {
        self.models_body_with_discovery(false, None).await
    }

    pub async fn models_body_with_discovery(
        &self,
        rescan: bool,
        include_downloads: Option<bool>,
    ) -> Value {
        let engines = self.engine_status().await;
        let (loaded, external, current) = self.registry.model_snapshot();
        let recommended = recommended_with_options(
            catalog::recommended_local(),
            &engines,
            &loaded,
            current.as_deref(),
            self.mlx_ready(),
        );
        let verified = catalog::verified_models();
        let vision = vision_capability(current.as_deref(), &engines);
        let embedding = catalog::embedding_recommendation();
        let discovery = self.discover_local_models(rescan, include_downloads).await;
        let memory = self.runtime_memory_state().await;
        json!({
            "recommended": recommended,
            "embedding_model": embedding.get("id").cloned().unwrap_or(Value::Null),
            "embedding_recommendation": embedding,
            "download_progress": self.board.latest(),
            "cloud": detected_cloud_models(self.env()),
            "engines": engines,
            "loaded": loaded,
            "external_models":external,
            "current": current,
            "compat_profiles": compat_profiles(&loaded),
            "vision": vision,
            "recoveries": self.recoveries(),
            "local_models": discovery.local_models,
            "local_discovery": {
                "custom_dirs": discovery.custom_dirs,
                "include_downloads": discovery.include_downloads,
                "scanned_roots": discovery.scanned_roots,
                "last_scanned_at": discovery.last_scanned_at,
            },
            "memory": memory,
            "registry": {
                "version": "5.2.0",
                "verified_count": verified.len(),
                "verified": verified.iter().take(12).cloned().collect::<Vec<_>>(),
            },
        })
    }
}

fn lmstudio_models(downloaded: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut keys = BTreeSet::new();
    for item in downloaded {
        let key = item
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if key.is_empty() {
            continue;
        }
        let loaded = item
            .get("loaded_instances")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty());
        out.push(json!({
            "id": format!("lmstudio:{key}"),
            "name": item.get("display_name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("LM Studio · {key}")),
            "family": item.get("architecture").or_else(|| item.get("publisher")).cloned().unwrap_or(json!("LM Studio")),
            "tag": if loaded { "loaded-server-model" } else { "downloaded" },
            "size": item.get("params_string").or_else(|| item.get("format")).cloned().unwrap_or(json!("LM Studio")),
            "pullable": true,
            "pulled": true,
        }));
        keys.insert(key);
    }
    for model in catalog::engine_models("lmstudio") {
        let repo = id_of(&model).trim_start_matches("lmstudio:").to_string();
        if out.is_empty() || !keys.contains(&repo) {
            let mut model = model;
            if let Some(map) = model.as_object_mut() {
                map.insert("pulled".into(), json!(false));
            }
            if !out
                .iter()
                .any(|existing| existing.get("id") == model.get("id"))
            {
                out.push(model);
            }
        }
    }
    out
}

fn compat_profiles(loaded: &[String]) -> Vec<Value> {
    let vision: BTreeSet<&str> = catalog::data()
        .get("vision_models")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    loaded
        .iter()
        .map(|key| {
            let id = key.split("::").next().unwrap_or(key);
            json!({
                "model_id": id,
                "name": id,
                "supports_vision": vision.contains(id),
                "load_status": "loaded",
            })
        })
        .collect()
}

fn vision_capability(current: Option<&str>, engines: &[Value]) -> Value {
    let vision: BTreeSet<&str> = catalog::data()
        .get("vision_models")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let current_vision = current
        .map(|key| key.split("::").next().unwrap_or(key))
        .is_some_and(|id| vision.contains(id));
    let engine_available = engines.iter().any(|engine| {
        matches!(
            engine.get("id").and_then(Value::as_str),
            Some("local_mlx" | "mlx")
        ) && truthy(engine.get("installed"))
    });
    json!({
        "current_model": current,
        "current_supports_vision": current_vision,
        "engine_available": engine_available,
        "enabled": current_vision,
    })
}

fn option_rank(option: &Value) -> (u8, u8, u8, usize) {
    let installed = truthy(option.get("installed"));
    let ready = installed && !truthy(option.get("download_required"));
    let engine = option
        .get("engine")
        .and_then(Value::as_str)
        .unwrap_or("vllm");
    (
        u8::from(!truthy(option.get("runtime_supported"))),
        u8::from(!(truthy(option.get("loaded")) || ready)),
        u8::from(!installed),
        ENGINE_ORDER
            .iter()
            .position(|item| *item == engine)
            .unwrap_or(ENGINE_ORDER.len()),
    )
}

struct Lookups<'a> {
    engines: BTreeMap<&'a str, &'a Value>,
    models: BTreeMap<String, &'a Value>,
    loaded: BTreeSet<&'a str>,
    current: Option<&'a str>,
    mlx_ready: bool,
}

fn option(lookups: &Lookups<'_>, item: &Value, engine: &str, real: &str, load_id: &str) -> Value {
    let engine_info = lookups
        .engines
        .get(engine)
        .copied()
        .cloned()
        .unwrap_or(json!({}));
    let model_info = lookups
        .models
        .get(load_id)
        .or_else(|| lookups.models.get(real))
        .copied()
        .cloned()
        .unwrap_or(json!({}));
    let loaded = lookups.loaded.contains(load_id)
        || lookups.loaded.contains(real)
        || lookups
            .current
            .is_some_and(|current| current == load_id || current == real);
    let compatibility = catalog::runtime_compatibility(load_id, engine, lookups.mlx_ready);
    let engine_supported = engine_info.get("supported") != Some(&Value::Bool(false));
    let supported = compatibility.get("supported") != Some(&Value::Bool(false)) && engine_supported;
    let pulled = truthy(model_info.get("pulled"));
    let pullable = item
        .get("pullable")
        .map(|value| truthy(Some(value)))
        .unwrap_or(true);
    let label = compatibility
        .get("preferred_runtime")
        .filter(|value| truthy(Some(value)))
        .cloned()
        .or_else(|| engine_info.get("name").cloned())
        .unwrap_or(json!(engine));
    json!({
        "engine": engine,
        "model_id": real,
        "load_id": load_id,
        "installed": truthy(engine_info.get("installed")),
        "installable": engine_info.get("installable").map(|value| truthy(Some(value))).unwrap_or(engine_supported),
        "pulled": pulled,
        "loaded": loaded,
        "download_required": pullable && !pulled && !loaded,
        "runtime_compatibility": compatibility,
        "runtime_supported": supported,
        "runtime_label": label,
    })
}

pub fn recommended_with_options(
    items: Vec<Value>,
    engines: &[Value],
    loaded: &[String],
    current: Option<&str>,
    mlx_ready: bool,
) -> Vec<Value> {
    let mut lookups = Lookups {
        engines: BTreeMap::new(),
        models: BTreeMap::new(),
        loaded: loaded.iter().map(String::as_str).collect(),
        current,
        mlx_ready,
    };
    for engine in engines {
        let id = engine.get("id").and_then(Value::as_str).unwrap_or_default();
        lookups.engines.insert(id, engine);
        for model in engine
            .get("models")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            lookups.models.insert(id_of(model).to_string(), model);
        }
    }
    items
        .into_iter()
        .map(|item| {
            let raw_id = id_of(&item).to_string();
            let aliases = catalog::engine_aliases(&raw_id.to_ascii_lowercase());
            let mut options: Vec<Value> = ENGINE_ORDER
                .iter()
                .filter_map(|engine| {
                    let real = aliases.get(*engine)?;
                    let load_id = if *engine == "local_mlx" {
                        real.clone()
                    } else {
                        format!("{engine}:{real}")
                    };
                    Some(option(&lookups, &item, engine, real, &load_id))
                })
                .collect();
            if options.is_empty() {
                options.push(option(&lookups, &item, "local_mlx", &raw_id, &raw_id));
            }
            let primary = &options[0];
            let hard = primary.pointer("/runtime_compatibility/supported")
                == Some(&Value::Bool(false))
                && primary
                    .pointer("/runtime_compatibility/status")
                    .and_then(Value::as_str)
                    .is_some_and(|status| HARD_PRIMARY_STATUSES.contains(&status));
            let selected = if hard {
                primary.clone()
            } else {
                options
                    .iter()
                    .min_by_key(|option| option_rank(option))
                    .cloned()
                    .unwrap_or_else(|| primary.clone())
            };
            compose(&item, &lookups, selected, options)
        })
        .collect()
}

fn compose(item: &Value, lookups: &Lookups<'_>, selected: Value, options: Vec<Value>) -> Value {
    let engine = selected
        .get("engine")
        .and_then(Value::as_str)
        .unwrap_or("local_mlx")
        .to_string();
    let load_id = selected
        .get("load_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let model_info = lookups
        .models
        .get(&load_id)
        .or_else(|| {
            lookups.models.get(
                selected
                    .get("model_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )
        })
        .copied()
        .cloned()
        .unwrap_or(json!({}));
    let pulled = truthy(selected.get("pulled")) || truthy(model_info.get("pulled"));
    let loaded = truthy(selected.get("loaded"));
    let installed = truthy(selected.get("installed"));
    let installable = truthy(selected.get("installable"));
    let pullable = item
        .get("pullable")
        .map(|value| truthy(Some(value)))
        .unwrap_or(true);
    let compatibility = selected
        .get("runtime_compatibility")
        .cloned()
        .unwrap_or(json!({}));
    let supported = truthy(selected.get("runtime_supported"));
    let download_required = truthy(selected.get("download_required")) && pullable && !loaded;
    let (status, reason) = if loaded {
        ("loaded".to_string(), Value::Null)
    } else if !supported {
        (
            compatibility
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unsupported")
                .to_string(),
            compatibility
                .get("user_message")
                .filter(|value| truthy(Some(value)))
                .cloned()
                .unwrap_or(json!(
                    "This model is not supported by the installed runtime."
                )),
        )
    } else if !installed {
        let name = lookups
            .engines
            .get(engine.as_str())
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(&engine);
        (
            "unavailable".to_string(),
            json!(format!("{name} runtime is not installed.")),
        )
    } else if download_required {
        (
            "download_required".to_string(),
            json!("Model files are not present locally. Downloads are opt-in and never start from token/model presence alone."),
        )
    } else {
        ("ready".to_string(), Value::Null)
    };
    let field = |key: &str| item.get(key).cloned().unwrap_or(Value::Null);
    let category = item
        .get("category")
        .filter(|value| truthy(Some(value)))
        .cloned()
        .unwrap_or_else(|| {
            json!(if item.get("task") == Some(&json!("embedding")) {
                "embedding"
            } else {
                "chat"
            })
        });
    let fallback_kind = if item.get("category") == Some(&json!("embedding")) {
        "embedding"
    } else {
        "chat"
    };
    let mut out = Map::new();
    out.insert("id".into(), field("id"));
    out.insert("name".into(), field("name"));
    out.insert(
        "model_name".into(),
        item.get("model_name")
            .filter(|value| truthy(Some(value)))
            .cloned()
            .unwrap_or_else(|| field("name")),
    );
    out.insert("tag".into(), field("tag"));
    out.insert("size".into(), field("size"));
    out.insert(
        "display_name".into(),
        item.get("name")
            .filter(|value| truthy(Some(value)))
            .cloned()
            .unwrap_or_else(|| field("id")),
    );
    out.insert(
        "modality".into(),
        item.get("modality")
            .filter(|value| truthy(Some(value)))
            .cloned()
            .unwrap_or(json!("multimodal")),
    );
    out.insert("category".into(), category);
    out.insert(
        "task".into(),
        item.get("task")
            .filter(|value| truthy(Some(value)))
            .cloned()
            .unwrap_or(json!(fallback_kind)),
    );
    out.insert(
        "role".into(),
        item.get("role")
            .filter(|value| truthy(Some(value)))
            .cloned()
            .unwrap_or(json!(fallback_kind)),
    );
    out.insert("dimensions".into(), field("dimensions"));
    out.insert(
        "hf_repo_id".into(),
        item.get("hf_repo_id")
            .filter(|value| truthy(Some(value)))
            .cloned()
            .unwrap_or_else(|| field("id")),
    );
    for key in [
        "source_country",
        "source_company",
        "execution_method",
        "run_location",
        "internet_requirement",
        "source_display_order",
    ] {
        out.insert(key.into(), field(key));
    }
    out.insert("pulled".into(), json!(pulled));
    out.insert("download_required".into(), json!(download_required));
    out.insert(
        "install_required".into(),
        json!(supported && !installed && installable),
    );
    out.insert(
        "load_available".into(),
        json!(loaded || (supported && installed && !download_required)),
    );
    out.insert("load_status".into(), json!(status));
    out.insert("unavailable_reason".into(), reason);
    out.insert(
        "recovery_guidance".into(),
        compatibility
            .get("recovery_guidance")
            .cloned()
            .unwrap_or(json!([])),
    );
    out.insert(
        "alternative_recommendations".into(),
        compatibility
            .get("alternatives")
            .cloned()
            .unwrap_or(json!([])),
    );
    out.insert("runtime_compatibility".into(), compatibility);
    out.insert(
        "runtime_label".into(),
        selected
            .get("runtime_label")
            .cloned()
            .unwrap_or(Value::Null),
    );
    out.insert("engine_options".into(), json!(options));
    out.insert("recommended_engine".into(), json!(engine));
    out.insert("recommended_load_id".into(), json!(load_id));
    Value::Object(out)
}
