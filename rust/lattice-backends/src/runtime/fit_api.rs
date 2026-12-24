use std::path::PathBuf;

use lattice_harness_api::actionable::{ActionCode, ActionableError};
use lattice_model_manifest::{ModelManifest, SwaCells};
use serde::Deserialize;
use serde_json::{json, Value};

use super::catalog;
use super::fit_launch::{catalog_recommendations, constrain_to_ram, fit_request, plan_on_device};
use super::fit_planner::{
    FitEngine, FitPlan, FitRequest, SpeculativeChoice, UserPreference, WorkloadKind,
};
use super::hf;
use super::hf_gguf::{installed_llamacpp_dir, GgufSelection};
use super::servers::llama_mmproj::{MmprojCompatCache, MultimodalStatus};
use super::servers::{drafting_pays, llama_bundle, EngineFacts, LaunchEngine};
use super::{ModelRuntime, RuntimeError, SharedEnv};

const LLAMACPP: &str = "llamacpp";
const LOCAL_MLX: &str = "local_mlx";
const MAX_MIN_CONTEXT_TOKENS: u32 = 4 * 1_048_576;
const MAX_PRESSURE_LEVEL: u8 = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct FitApiRequest {
    pub model_id: String,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub workload: Option<WorkloadKind>,
    #[serde(default)]
    pub preference: Option<UserPreference>,
    #[serde(default)]
    pub min_context_tokens: Option<u32>,
    #[serde(default)]
    pub pressure_level: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitTarget {
    pub engine: FitEngine,
    pub repo: String,
}

fn invalid(detail: impl Into<String>) -> RuntimeError {
    let error = ActionableError::new(ActionCode::InvalidRequest).with_detail(detail.into());
    RuntimeError::structured(400, serde_json::to_value(&error).unwrap_or_default())
}

fn not_installed(model_id: &str) -> RuntimeError {
    RuntimeError::structured(
        404,
        json!({
            "code": "model_not_installed",
            "model_id": model_id,
            "detail": "The model is not installed locally; /models/fit never downloads.",
        }),
    )
}

pub fn parse_target(request: &FitApiRequest) -> Result<FitTarget, RuntimeError> {
    let model_id = request.model_id.trim();
    if model_id.is_empty() {
        return Err(invalid("model_id is required"));
    }
    if request
        .pressure_level
        .is_some_and(|level| level > MAX_PRESSURE_LEVEL)
    {
        return Err(invalid(format!(
            "pressure_level must be between 0 and {MAX_PRESSURE_LEVEL}"
        )));
    }
    if request
        .min_context_tokens
        .is_some_and(|tokens| tokens == 0 || tokens > MAX_MIN_CONTEXT_TOKENS)
    {
        return Err(invalid(format!(
            "min_context_tokens must be between 1 and {MAX_MIN_CONTEXT_TOKENS}"
        )));
    }
    let (prefix, repo) = match model_id.split_once(':') {
        Some((prefix, rest)) if [LLAMACPP, LOCAL_MLX].contains(&prefix) => (Some(prefix), rest),
        _ => (None, model_id),
    };
    let engine_name = request
        .engine
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or(prefix)
        .unwrap_or(LLAMACPP);
    let engine = match engine_name {
        "llamacpp" | "llama_cpp" | "llama.cpp" => FitEngine::LlamaCpp,
        "local_mlx" | "mlx" => FitEngine::Mlx,
        other => return Err(invalid(format!("engine {other:?} cannot be fitted"))),
    };
    let repo = repo.trim();
    if repo.is_empty() || repo.split(['/', '\\']).any(|part| part == "..") {
        return Err(invalid("model_id must name an installed model"));
    }
    Ok(FitTarget {
        engine,
        repo: repo.to_string(),
    })
}

fn apply_overrides(request: &mut FitRequest, body: &FitApiRequest) {
    if let Some(workload) = body.workload {
        request.workload = workload;
    }
    if let Some(preference) = body.preference {
        request.preference = preference;
    }
    if let Some(level) = body.pressure_level {
        request.pressure_level = level;
    }
    request.min_context = body.min_context_tokens;
}

struct FitOutcome {
    found: GgufSelection,
    used: GgufSelection,
    multimodal: MultimodalStatus,
    artifact: ModelManifest,
    request: FitRequest,
    plan: FitPlan,
}

fn engine_json(engine: FitEngine, facts: Option<&EngineFacts>) -> Value {
    match (engine, facts) {
        (FitEngine::Mlx, _) => json!({
            "kind": "mlx", "version": null, "build": null, "supports_dflash2": false,
        }),
        (FitEngine::LlamaCpp, Some(facts)) => json!(facts),
        (FitEngine::LlamaCpp, None) => json!({
            "kind": "none", "version": null, "build": null, "supports_dflash2": false,
        }),
    }
}

fn fit_response(
    target: &FitTarget,
    outcome: &FitOutcome,
    budget: u64,
    facts: Option<&EngineFacts>,
) -> Value {
    let FitOutcome {
        found,
        used,
        multimodal,
        artifact,
        request,
        plan,
    } = outcome;
    let catalog_engine = match target.engine {
        FitEngine::LlamaCpp => LLAMACPP,
        FitEngine::Mlx => LOCAL_MLX,
    };
    let model_id = format!("{catalog_engine}:{}", target.repo);
    let entry = catalog::engine_entry(catalog_engine, &model_id)
        .or_else(|| catalog::engine_entry(catalog_engine, &target.repo));
    let field = |key: &str| entry.as_ref().and_then(|entry| entry.get(key)).cloned();
    let (ctx, kv_k, kv_v) = (plan.context_tokens, plan.kv_k, plan.kv_v);
    let slots = u64::from(plan.slots);
    let swa = SwaCells::Window {
        ubatch: plan.n_ubatch,
    };
    let kv_bytes = artifact
        .arch
        .kv_bytes(ctx, kv_k, kv_v, swa)
        .saturating_add(artifact.arch.recurrent_state_bytes())
        .saturating_mul(slots);
    let drafter_bytes = match plan.speculative {
        SpeculativeChoice::DFlash2 => request.companions.drafter_bytes(ctx, kv_k, kv_v, swa),
        _ => 0,
    };
    let mut multimodal_json = json!(multimodal);
    multimodal_json["mmproj"] = json!(found.mmproj);
    json!({
        "plan": plan,
        "selection": {
            "model_id": model_id,
            "recommended_default": field("recommended_default").unwrap_or(Value::Bool(false)),
            "context_cap_tokens": field("context_cap_tokens")
                .unwrap_or_else(|| json!(artifact.arch.trained_context)),
            "primary": found.primary,
            "mmproj": found.mmproj,
            "dflash": found.dflash,
            "lora": used.lora,
        },
        "speculative": {
            "choice": plan.speculative,
            "drafter": used.dflash.as_ref().filter(|_| plan.speculative == SpeculativeChoice::DFlash2),
            "drafter_available": found.dflash.is_some(),
            "engine_supports_dflash2": facts.is_some_and(|facts| facts.supports_dflash2),
            "catalog_preferred": field("speculative").and_then(|spec| spec.get("preferred").cloned()),
        },
        "multimodal": multimodal_json,
        "memory": {
            "model_budget_bytes": budget,
            "estimated_memory_bytes": plan.estimated_memory_bytes,
            "weights_bytes": artifact.bytes.total_weight_bytes,
            "drafter_bytes": drafter_bytes,
            "mmproj_bytes": request.companions.mmproj_bytes,
            "kv_bytes": kv_bytes,
            "headroom_bytes": budget.saturating_sub(plan.estimated_memory_bytes),
        },
        "engine": engine_json(target.engine, facts),
    })
}

struct FitJob {
    target: FitTarget,
    body: FitApiRequest,
    dir: PathBuf,
    hw: lattice_sys::HardwareProfile,
    ram_gb: f64,
    env: SharedEnv,
    facts: Option<EngineFacts>,
    cache: Option<MmprojCompatCache>,
}

fn refusal_error(refusal: &super::fit_planner::FitRefusal) -> RuntimeError {
    RuntimeError::structured(422, refusal.detail())
}

fn unreadable(path: &std::path::Path) -> RuntimeError {
    let error = ActionableError::new(ActionCode::InvalidRequest).with_detail(format!(
        "{} has no readable model header, so no fit can be planned",
        path.display()
    ));
    let mut detail = serde_json::to_value(&error).unwrap_or_default();
    if let Value::Object(map) = &mut detail {
        map.insert("status".into(), "unavailable".into());
        map.insert("capability".into(), "model_fit".into());
    }
    RuntimeError::structured(422, detail)
}

fn run_fit(job: FitJob) -> Result<Value, RuntimeError> {
    let (hw, budget) = constrain_to_ram(job.hw, job.ram_gb);
    let env = job.env.as_ref();
    let outcome = match job.target.engine {
        FitEngine::LlamaCpp => {
            let engine = LaunchEngine {
                supports_dflash2: drafting_pays()
                    && job.facts.as_ref().is_some_and(|f| f.supports_dflash2),
                build: job.facts.as_ref().map_or("", |f| f.build.as_str()),
                mmproj_cache: job.cache.as_ref(),
            };
            let bundle = llama_bundle(&job.dir, &job.target.repo, job.ram_gb, budget, &engine, env)
                .ok_or_else(|| not_installed(&job.body.model_id))?;
            let artifact = bundle
                .artifact
                .ok_or_else(|| unreadable(&bundle.selection.primary))?;
            let mut request = bundle.request;
            apply_overrides(&mut request, &job.body);
            let plan = plan_on_device(&hw, &artifact, &request).map_err(|r| refusal_error(&r))?;
            FitOutcome {
                found: bundle.found,
                used: bundle.selection,
                multimodal: bundle.multimodal,
                artifact,
                request,
                plan,
            }
        }
        FitEngine::Mlx => {
            let artifact =
                lattice_model_manifest::safetensors::inspect_directory(&job.dir, String::new())
                    .map_err(|_| unreadable(&job.dir))?;
            let mut request = fit_request(
                FitEngine::Mlx,
                budget,
                catalog_recommendations(LOCAL_MLX, job.ram_gb, &job.target.repo),
            );
            apply_overrides(&mut request, &job.body);
            let plan = plan_on_device(&hw, &artifact, &request).map_err(|r| refusal_error(&r))?;
            let selection = GgufSelection {
                primary: job.dir.clone(),
                mmproj: None,
                dflash: None,
                lora: None,
            };
            FitOutcome {
                found: selection.clone(),
                used: selection,
                multimodal: MultimodalStatus::Absent,
                artifact,
                request,
                plan,
            }
        }
    };
    Ok(fit_response(
        &job.target,
        &outcome,
        budget,
        job.facts.as_ref(),
    ))
}

impl ModelRuntime {
    pub async fn fit_model(&self, body: FitApiRequest) -> Result<Value, RuntimeError> {
        let target = parse_target(&body)?;
        let env = self.env();
        let dir = match target.engine {
            FitEngine::LlamaCpp => installed_llamacpp_dir(&self.config.home, &target.repo, env),
            FitEngine::Mlx => {
                hf::resolve_local_model(&self.config.home, &target.repo, LOCAL_MLX, env)
            }
        }
        .ok_or_else(|| not_installed(&body.model_id))?;
        let facts = match target.engine {
            FitEngine::LlamaCpp => {
                self.servers()
                    .probe_llama_engine_facts(&self.binaries())
                    .await
            }
            FitEngine::Mlx => None,
        };
        let job = FitJob {
            hw: self.servers().hardware_profile(&dir).await,
            target,
            body,
            dir,
            ram_gb: self.host().ram_gb,
            env: std::sync::Arc::clone(&self.config.env),
            facts,
            cache: self.servers().mmproj_cache(),
        };
        lattice_base::resource::tasks::spawn_cpu(
            "runtime.models_fit",
            lattice_base::resource::WorkClass::Interactive,
            move || run_fit(job),
        )
        .await
        .map_err(|error| RuntimeError::new(500, error.to_string()))?
    }
}

#[cfg(test)]
#[path = "fit_api_tests.rs"]
mod tests;
