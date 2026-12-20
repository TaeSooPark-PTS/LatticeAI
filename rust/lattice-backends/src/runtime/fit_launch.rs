use std::path::Path;

use lattice_harness_api::actionable::RecommendedModel;
use lattice_sys::{HardwareProfile, MemoryPressure};
use serde_json::Value;

use crate::runtime::catalog;
use crate::runtime::fit_planner::{
    memory_busy_refusal, CompanionBudget, FitEngine, FitPlan, FitPlanner, FitRefusal, FitRequest,
    UserPreference, WorkloadKind,
};
use lattice_model_manifest::{self as manifest, ModelManifest};

pub fn constrain_to_ram(mut hw: HardwareProfile, ram_gb: f64) -> (HardwareProfile, u64) {
    if ram_gb.is_finite() && ram_gb > 0.0 {
        let requested_bytes = (ram_gb * 1024f64.powi(3)) as u64;
        if requested_bytes > 0 && requested_bytes < hw.memory.total {
            hw.memory.total = requested_bytes;
            let cap = requested_bytes.saturating_mul(3) / 4;
            hw.memory.available = hw.memory.available.map(|avail| avail.min(cap));
            hw.memory.gpu_working_set_limit =
                hw.memory.gpu_working_set_limit.map(|limit| limit.min(cap));
        }
    }
    let budget =
        lattice_base::resource::MemoryBudgetPlan::compute(&hw.memory, 0).model_budget_bytes;
    (hw, budget)
}

pub fn catalog_recommendations(
    engine: &str,
    ram_gb: f64,
    current_model: &str,
) -> Vec<RecommendedModel> {
    let limit = if ram_gb.is_finite() && ram_gb > 0.0 {
        ram_gb
    } else {
        16.0
    };
    let current_lower = current_model.to_ascii_lowercase();
    catalog::engine_models(engine)
        .into_iter()
        .filter_map(|entry| {
            let id = entry.get("id")?.as_str()?.to_string();
            if !current_lower.is_empty() && id.to_ascii_lowercase().contains(&current_lower) {
                return None;
            }
            let min_ram = entry
                .get("hardware")
                .and_then(|hw| hw.get("min_ram_gb"))
                .and_then(Value::as_f64)
                .unwrap_or(8.0);
            if min_ram > limit {
                return None;
            }
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            let license = entry
                .get("license")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(RecommendedModel {
                id,
                name,
                size_hint: format!("min {min_ram:.0} GiB RAM"),
                kind: "local_llm".into(),
                size_bytes: 0,
                license,
            })
        })
        .take(3)
        .collect()
}

pub fn fit_request(
    engine: FitEngine,
    budget: u64,
    recommendations: Vec<RecommendedModel>,
) -> FitRequest {
    FitRequest {
        engine,
        model_budget_bytes: budget,
        workload: WorkloadKind::Agent,
        preference: UserPreference::Balanced,
        p95_prompt_tokens: None,
        pressure_level: 0,
        recommendations,
        min_context: None,
        companions: CompanionBudget::default(),
    }
}

pub fn plan_mlx(
    hw: HardwareProfile,
    model_dir: &Path,
    model: &str,
    ram_gb: f64,
) -> Result<Option<FitPlan>, Box<FitRefusal>> {
    let Ok(artifact) = manifest::safetensors::inspect_directory(model_dir, String::new()) else {
        return Ok(None);
    };
    plan_mlx_manifest(hw, &artifact, model, ram_gb).map(Some)
}

pub fn plan_mlx_manifest(
    hw: HardwareProfile,
    artifact: &ModelManifest,
    model: &str,
    ram_gb: f64,
) -> Result<FitPlan, Box<FitRefusal>> {
    let (hw, budget) = constrain_to_ram(hw, ram_gb);
    let request = fit_request(
        FitEngine::Mlx,
        budget,
        catalog_recommendations("local_mlx", ram_gb, model),
    );
    plan_on_device(&hw, artifact, &request)
}

pub fn plan_on_device(
    hw: &HardwareProfile,
    artifact: &ModelManifest,
    request: &FitRequest,
) -> Result<FitPlan, Box<FitRefusal>> {
    let refusal = match FitPlanner::plan(hw, artifact, request) {
        Ok(plan) => return Ok(plan),
        Err(refusal) => refusal,
    };
    let mut idle = hw.clone();
    idle.memory.available = None;
    let device_budget =
        lattice_base::resource::MemoryBudgetPlan::compute(&idle.memory, 0).model_budget_bytes;
    if device_budget <= request.model_budget_bytes {
        return Err(refusal);
    }
    let device_request = FitRequest {
        model_budget_bytes: device_budget,
        ..request.clone()
    };
    match FitPlanner::plan(&idle, artifact, &device_request) {
        Ok(plan) if hw.memory.pressure == Some(MemoryPressure::Normal) => Ok(plan),
        Ok(_) => Err(Box::new(memory_busy_refusal(artifact, request))),
        Err(device_refusal) => Err(device_refusal),
    }
}

#[cfg(test)]
#[path = "fit_launch_tests.rs"]
mod tests;
