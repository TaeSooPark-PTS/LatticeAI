use std::path::PathBuf;

use lattice_harness_api::actionable::{ActionCode, ActionableError, RecommendedModel};
use lattice_harness_api::model::DecisionCode;
use lattice_sys::HardwareProfile;
use serde::{Deserialize, Serialize};

use super::hf::GGUF_QUANT_PREFERENCE;
use super::llama_server::args::{FlashAttention, GpuLayers, LlamaServerPlan, Speculative};
use super::manifest::{KvDtype, ModelManifest};

const ENGINE_OVERHEAD_BYTES: u64 = 512 * 1024 * 1024;
const CONTEXT_LADDER: [u32; 6] = [4_096, 8_192, 16_384, 32_768, 65_536, 131_072];
const INTERACTIVE_MIN_DECODE_TPS: f32 = 8.0;
const INTERACTIVE_MAX_TTFT_4K_MS: f32 = 2_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadKind {
    Chat,
    Agent,
    Batch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserPreference {
    Speed,
    Balanced,
    Quality,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FitRequest {
    pub model_budget_bytes: u64,
    pub workload: WorkloadKind,
    pub preference: UserPreference,
    pub p95_prompt_tokens: Option<u32>,
    pub pressure_level: u8,
    pub recommendations: Vec<RecommendedModel>,
}

impl FitRequest {
    pub fn min_context_tokens(&self) -> u32 {
        let floor = match self.workload {
            WorkloadKind::Agent => 8_192,
            WorkloadKind::Chat | WorkloadKind::Batch => 4_096,
        };
        match self.p95_prompt_tokens {
            Some(p95) if p95 > 0 => {
                let target = p95.saturating_mul(5) / 4;
                let pow2 = target.checked_next_power_of_two().unwrap_or(131_072);
                pow2.max(floor)
            }
            _ => match self.workload {
                WorkloadKind::Agent => 16_384,
                WorkloadKind::Chat | WorkloadKind::Batch => 8_192,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum WeightPlacement {
    AllGpu,
    CpuMoe {
        cpu_moe_layers: u32,
    },
    ExpertCacheSsd {
        resident_expert_bytes: u64,
        cpu_moe_layers: u32,
    },
    AllCpu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpeculativeChoice {
    None,
    NgramSimple,
    Mtp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanExplanation {
    pub key: String,
    pub en: String,
    pub ko: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FitPlan {
    pub placement: WeightPlacement,
    pub context_tokens: u32,
    pub kv_k: KvDtype,
    pub kv_v: KvDtype,
    pub slots: u32,
    pub speculative: SpeculativeChoice,
    pub n_batch: u32,
    pub n_ubatch: u32,
    pub threads: u16,
    pub estimated_memory_bytes: u64,
    pub predicted_decode_tps: f32,
    pub predicted_ttft_4k_ms: f32,
    pub interactive_capable: bool,
    pub decisions: Vec<DecisionCode>,
    pub explanation: PlanExplanation,
}

impl FitPlan {
    pub fn to_llama_server_plan(
        &self,
        model_file: PathBuf,
        alias: impl Into<String>,
        port: u16,
        mmproj: Option<PathBuf>,
    ) -> LlamaServerPlan {
        let (gpu_layers, n_cpu_moe) = match self.placement {
            WeightPlacement::AllGpu => (GpuLayers::All, None),
            WeightPlacement::CpuMoe { cpu_moe_layers } => (GpuLayers::All, Some(cpu_moe_layers)),
            WeightPlacement::ExpertCacheSsd { cpu_moe_layers, .. } => {
                (GpuLayers::All, Some(cpu_moe_layers))
            }
            WeightPlacement::AllCpu => (GpuLayers::Count(0), None),
        };
        let speculative = match &self.speculative {
            SpeculativeChoice::None => None,
            SpeculativeChoice::NgramSimple => Some(Speculative::NgramSimple),
            SpeculativeChoice::Mtp => Some(Speculative::Mtp),
        };
        LlamaServerPlan {
            model_file,
            alias: alias.into(),
            port,
            ctx_tokens: self.context_tokens,
            gpu_layers,
            flash_attention: FlashAttention::On,
            cache_type_k: Some(self.kv_k.to_llama_cache_type()),
            cache_type_v: Some(self.kv_v.to_llama_cache_type()),
            mmproj,
            n_cpu_moe,
            parallel: Some(self.slots),
            speculative,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitRefusal {
    pub error: ActionableError,
    pub explanation: PlanExplanation,
}

pub struct FitPlanner;

impl FitPlanner {
    pub fn plan(
        hw: &HardwareProfile,
        manifest: &ModelManifest,
        request: &FitRequest,
    ) -> Result<FitPlan, Box<FitRefusal>> {
        let ceiling = request.model_budget_bytes.saturating_mul(9) / 10;
        let gpu_limit = effective_gpu_limit(hw, ceiling);
        let min_ctx = request
            .min_context_tokens()
            .min(manifest.arch.trained_context.max(512));
        let contexts = candidate_contexts(manifest.arch.trained_context, min_ctx);
        let placements = candidate_placements(manifest, ceiling, gpu_limit);
        let kv_pairs = candidate_kv_pairs(manifest, request.pressure_level);
        let slots_list: &[u32] = match request.workload {
            WorkloadKind::Batch => &[2, 4, 1],
            WorkloadKind::Chat | WorkloadKind::Agent => &[1, 2],
        };
        let threads = hw.cpu.performance_cores.max(hw.cpu.logical).max(1);
        let (n_batch, n_ubatch) = if ceiling >= 12 * 1024 * 1024 * 1024 {
            (1024, 512)
        } else {
            (512, 256)
        };
        let compute_buffer = u64::from(n_ubatch)
            .saturating_mul(u64::from(manifest.arch.hidden))
            .saturating_mul(16)
            .max(128 * 1024 * 1024);

        let mut best: Option<(CandidateScore, FitPlan)> = None;

        for &placement in &placements {
            let (resident_weights, gpu_weights, ssd_active_bytes, ram_active_bytes) =
                placement_memory(manifest, placement, ceiling, gpu_limit);
            if gpu_weights > gpu_limit && !matches!(placement, WeightPlacement::AllCpu) {
                continue;
            }
            for &context in &contexts {
                for &(kv_k, kv_v) in &kv_pairs {
                    let kv_per_slot = manifest.arch.kv_bytes(context, kv_k, kv_v, false);
                    let rec_per_slot = manifest.arch.recurrent_state_bytes();
                    for &slots in slots_list {
                        let kv_total = kv_per_slot.saturating_mul(u64::from(slots));
                        let rec_total = rec_per_slot.saturating_mul(u64::from(slots));
                        let total_mem = resident_weights
                            .saturating_add(kv_total)
                            .saturating_add(rec_total)
                            .saturating_add(compute_buffer)
                            .saturating_add(ENGINE_OVERHEAD_BYTES);
                        if total_mem > ceiling {
                            continue;
                        }
                        let gpu_mem = gpu_weights
                            .saturating_add(kv_total)
                            .saturating_add(rec_total)
                            .saturating_add(compute_buffer);
                        if !matches!(placement, WeightPlacement::AllCpu) && gpu_mem > gpu_limit {
                            continue;
                        }

                        let spec = select_speculative(manifest, request.workload, slots);
                        let (decode_tps, ttft_4k_ms) = predict_speed(
                            hw,
                            manifest,
                            placement,
                            kv_per_slot,
                            ram_active_bytes,
                            ssd_active_bytes,
                        );
                        let interactive = decode_tps >= INTERACTIVE_MIN_DECODE_TPS
                            && ttft_4k_ms <= INTERACTIVE_MAX_TTFT_4K_MS;
                        if matches!(placement, WeightPlacement::ExpertCacheSsd { .. })
                            && decode_tps < 2.0
                        {
                            continue;
                        }
                        let quality = quality_score(manifest, kv_k, kv_v, context, min_ctx);
                        let score = CandidateScore {
                            meets_min_ctx: context >= min_ctx,
                            interactive,
                            quality_q: (quality * 1000.0) as i32,
                            decode_q: (decode_tps * 100.0) as i32,
                            neg_mem: i64::MAX - i64::try_from(total_mem).unwrap_or(i64::MAX),
                        };

                        let better = match &best {
                            Some((cur, _)) => score.is_better_than(cur, request.preference),
                            None => true,
                        };
                        if better {
                            let mut decisions = Vec::new();
                            if context < request.min_context_tokens() {
                                decisions.push(DecisionCode::CtxClampedByBudget);
                            }
                            if kv_v != KvDtype::F16 {
                                decisions.push(DecisionCode::KvQuantizedV);
                            }
                            if matches!(
                                placement,
                                WeightPlacement::CpuMoe { .. }
                                    | WeightPlacement::ExpertCacheSsd { .. }
                            ) {
                                decisions.push(DecisionCode::ExpertsStreamed);
                            }
                            let explanation = build_explanation(placement, context, kv_k, kv_v);
                            best = Some((
                                score,
                                FitPlan {
                                    placement,
                                    context_tokens: context,
                                    kv_k,
                                    kv_v,
                                    slots,
                                    speculative: spec,
                                    n_batch,
                                    n_ubatch,
                                    threads,
                                    estimated_memory_bytes: total_mem,
                                    predicted_decode_tps: decode_tps,
                                    predicted_ttft_4k_ms: ttft_4k_ms,
                                    interactive_capable: interactive,
                                    decisions,
                                    explanation,
                                },
                            ));
                        }
                    }
                }
            }
        }

        match best {
            Some((_, plan)) => Ok(plan),
            None => Err(Box::new(build_refusal(manifest, request, ceiling))),
        }
    }
}

#[derive(Clone, Copy)]
struct CandidateScore {
    meets_min_ctx: bool,
    interactive: bool,
    quality_q: i32,
    decode_q: i32,
    neg_mem: i64,
}

impl CandidateScore {
    fn is_better_than(&self, other: &Self, pref: UserPreference) -> bool {
        if self.meets_min_ctx != other.meets_min_ctx {
            return self.meets_min_ctx;
        }
        if self.interactive != other.interactive {
            return self.interactive;
        }
        match pref {
            UserPreference::Speed => {
                (self.decode_q, self.quality_q, self.neg_mem)
                    > (other.decode_q, other.quality_q, other.neg_mem)
            }
            UserPreference::Quality | UserPreference::Balanced => {
                (self.quality_q, self.decode_q, self.neg_mem)
                    > (other.quality_q, other.decode_q, other.neg_mem)
            }
        }
    }
}

fn effective_gpu_limit(hw: &HardwareProfile, ceiling: u64) -> u64 {
    if let Some(limit) = hw.memory.gpu_working_set_limit.filter(|&v| v > 0) {
        return limit.min(ceiling);
    }
    if let Some(vram) = hw
        .gpus
        .iter()
        .filter_map(|g| g.dedicated_bytes)
        .max()
        .filter(|&v| v > 0)
    {
        return vram;
    }
    ceiling
}

fn candidate_contexts(trained: u32, min_ctx: u32) -> Vec<u32> {
    let trained = trained.max(512);
    let mut out: Vec<u32> = CONTEXT_LADDER
        .iter()
        .copied()
        .filter(|&c| c <= trained)
        .collect();
    if out.is_empty() || !out.contains(&min_ctx) && min_ctx <= trained {
        out.push(min_ctx.min(trained));
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn candidate_placements(
    manifest: &ModelManifest,
    ceiling: u64,
    gpu_limit: u64,
) -> Vec<WeightPlacement> {
    let mut out = vec![WeightPlacement::AllGpu];
    if manifest.arch.moe.is_some() && manifest.bytes.expert_bytes > 0 {
        let layers = manifest.arch.layer_count().max(1);
        for frac in [4u32, 2, 1] {
            let cpu_layers = (layers / frac).max(1).min(layers);
            out.push(WeightPlacement::CpuMoe {
                cpu_moe_layers: cpu_layers,
            });
        }
        let three_quarters = (layers.saturating_mul(3) / 4).max(1).min(layers);
        out.push(WeightPlacement::CpuMoe {
            cpu_moe_layers: three_quarters,
        });
        let non_expert = manifest.bytes.non_expert_bytes();
        if ceiling > non_expert.saturating_add(ENGINE_OVERHEAD_BYTES)
            && manifest.bytes.total_weight_bytes > ceiling.min(gpu_limit)
        {
            let cache_bytes = ceiling
                .saturating_sub(non_expert)
                .saturating_sub(ENGINE_OVERHEAD_BYTES)
                .saturating_mul(2)
                / 3;
            if cache_bytes >= 256 * 1024 * 1024 {
                out.push(WeightPlacement::ExpertCacheSsd {
                    resident_expert_bytes: cache_bytes.min(manifest.bytes.expert_bytes),
                    cpu_moe_layers: layers,
                });
            }
        }
    }
    if manifest.bytes.total_weight_bytes <= ceiling {
        out.push(WeightPlacement::AllCpu);
    }
    out
}

fn candidate_kv_pairs(manifest: &ModelManifest, pressure_level: u8) -> Vec<(KvDtype, KvDtype)> {
    let mut pairs = vec![(KvDtype::F16, KvDtype::Q8_0), (KvDtype::F16, KvDtype::F16)];
    if manifest.bytes.total_weight_bytes >= 4_500_000_000 {
        pairs.push((KvDtype::Q8_0, KvDtype::Q8_0));
    }
    if pressure_level >= 2 {
        pairs.push((KvDtype::Q4_0, KvDtype::Q4_0));
    }
    pairs
}

fn placement_memory(
    manifest: &ModelManifest,
    placement: WeightPlacement,
    _ceiling: u64,
    _gpu_limit: u64,
) -> (u64, u64, u64, u64) {
    let total = manifest.bytes.total_weight_bytes;
    let non_expert = manifest.bytes.non_expert_bytes();
    let experts = manifest.bytes.expert_bytes;
    let layers = manifest.arch.layer_count().max(1);
    let active_total = manifest
        .bytes
        .active_token_weight_bytes(manifest.arch.moe, layers);
    let active_experts = active_total.saturating_sub(non_expert);

    match placement {
        WeightPlacement::AllGpu => (total, total, 0, 0),
        WeightPlacement::CpuMoe { cpu_moe_layers } => {
            let cpu_frac_num = u64::from(cpu_moe_layers.min(layers));
            let cpu_exp = experts.saturating_mul(cpu_frac_num) / u64::from(layers);
            let gpu_w = total.saturating_sub(cpu_exp);
            let ram_active = active_experts.saturating_mul(cpu_frac_num) / u64::from(layers);
            (total, gpu_w, 0, ram_active)
        }
        WeightPlacement::ExpertCacheSsd {
            resident_expert_bytes,
            ..
        } => {
            let resident = non_expert.saturating_add(resident_expert_bytes);
            let hit_ratio_pct = match resident_expert_bytes
                .saturating_mul(100)
                .checked_div(experts)
            {
                Some(raw) => (raw.saturating_mul(3) / 2).clamp(25, 90),
                None => 100,
            };
            let ssd_active = active_experts.saturating_mul(100 - hit_ratio_pct) / 100;
            let ram_active = active_experts.saturating_sub(ssd_active);
            (resident, non_expert, ssd_active, ram_active)
        }
        WeightPlacement::AllCpu => (total, 0, 0, active_total),
    }
}

fn select_speculative(
    manifest: &ModelManifest,
    workload: WorkloadKind,
    slots: u32,
) -> SpeculativeChoice {
    if matches!(workload, WorkloadKind::Batch) {
        return SpeculativeChoice::None;
    }
    if manifest.speculative_assets.has_mtp_tensors && slots == 1 {
        return SpeculativeChoice::Mtp;
    }
    if manifest.arch.moe.is_none() {
        return SpeculativeChoice::NgramSimple;
    }
    SpeculativeChoice::None
}

fn predict_speed(
    hw: &HardwareProfile,
    manifest: &ModelManifest,
    placement: WeightPlacement,
    kv_per_slot: u64,
    ram_active_bytes: u64,
    ssd_active_bytes: u64,
) -> (f32, f32) {
    let bw_device_gbps = hw
        .bandwidth
        .device_effective_gbps
        .or(hw.bandwidth.cpu_triad_gbps)
        .unwrap_or(if hw.memory.unified { 100.0 } else { 200.0 })
        .max(15.0);
    let bw_cpu_gbps = hw.bandwidth.cpu_triad_gbps.unwrap_or(50.0).max(15.0);
    let bw_ssd_gbps = hw
        .storage
        .block_read_gbps
        .or(hw.storage.seq_read_gbps)
        .unwrap_or(3.0)
        .max(0.5);

    let active_weights = manifest
        .bytes
        .active_token_weight_bytes(manifest.arch.moe, manifest.arch.layer_count().max(1));
    let gpu_active = active_weights
        .saturating_sub(ram_active_bytes)
        .saturating_sub(ssd_active_bytes);
    let kv_read = kv_per_slot / 2;

    let t_gpu = (gpu_active.saturating_add(kv_read) as f64) / (bw_device_gbps as f64 * 1e9);
    let t_ram = (ram_active_bytes as f64) / (bw_cpu_gbps as f64 * 1e9);
    let t_ssd = (ssd_active_bytes as f64) / (bw_ssd_gbps as f64 * 1e9);
    let t_token = (t_gpu + t_ram + t_ssd + 0.002).max(1e-4);
    let decode_tps = (1.0 / t_token) as f32;

    let prefill_mult = match placement {
        WeightPlacement::AllCpu => 4.0,
        WeightPlacement::ExpertCacheSsd { .. } => 8.0,
        _ => 18.0,
    };
    let prefill_tps = (decode_tps * prefill_mult).max(20.0);
    let ttft_4k_ms = (4096.0 / prefill_tps) * 1000.0;
    (decode_tps, ttft_4k_ms)
}

fn quality_score(
    manifest: &ModelManifest,
    kv_k: KvDtype,
    kv_v: KvDtype,
    context: u32,
    min_ctx: u32,
) -> f32 {
    let quant_bonus = (manifest.quant_bits_per_weight / 8.0).clamp(0.2, 1.0);
    let kv_pen = kv_k.quality_penalty() * 1.5 + kv_v.quality_penalty();
    let ctx_bonus = if context >= min_ctx {
        ((context as f32 / min_ctx.max(1) as f32).log2().max(0.0) * 0.02).min(0.08)
    } else {
        -0.25
    };
    (quant_bonus - kv_pen + ctx_bonus).clamp(0.0, 1.5)
}

fn build_explanation(
    placement: WeightPlacement,
    context: u32,
    kv_k: KvDtype,
    kv_v: KvDtype,
) -> PlanExplanation {
    match placement {
        WeightPlacement::AllGpu => PlanExplanation {
            key: "fit.all_gpu".into(),
            en: format!(
                "Fits completely in GPU memory with {context}-token context ({kv_k:?}/{kv_v:?} KV)."
            ),
            ko: format!(
                "모델 전체를 GPU 메모리에 올려 {context} 토큰 문맥({kv_k:?}/{kv_v:?} KV)으로 실행합니다."
            ),
        },
        WeightPlacement::CpuMoe { cpu_moe_layers } => PlanExplanation {
            key: "fit.cpu_moe".into(),
            en: format!(
                "Keeps shared layers on GPU and offloads {cpu_moe_layers} MoE expert layers to RAM ({context}-token context)."
            ),
            ko: format!(
                "공유 층은 GPU에 두고 MoE 전문가 {cpu_moe_layers}개 층을 RAM에 배치해 {context} 토큰 문맥으로 실행합니다."
            ),
        },
        WeightPlacement::ExpertCacheSsd { .. } => PlanExplanation {
            key: "fit.expert_cache_ssd".into(),
            en: format!(
                "This model is larger than device memory, so hot experts stay in RAM and cold experts stream from SSD ({context}-token context)."
            ),
            ko: format!(
                "이 모델은 기기 메모리보다 커서 자주 쓰는 전문가만 메모리에 두고 나머지는 SSD에서 읽습니다({context} 토큰 문맥)."
            ),
        },
        WeightPlacement::AllCpu => PlanExplanation {
            key: "fit.all_cpu".into(),
            en: format!("Runs on CPU memory with {context}-token context."),
            ko: format!("CPU 메모리에서 {context} 토큰 문맥으로 실행합니다."),
        },
    }
}

fn build_refusal(manifest: &ModelManifest, request: &FitRequest, ceiling: u64) -> FitRefusal {
    let model_gib = manifest.bytes.total_weight_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let budget_gib = ceiling as f64 / (1024.0 * 1024.0 * 1024.0);
    let explanation = PlanExplanation {
        key: "fit.refused.too_large".into(),
        en: format!(
            "Model requires ~{model_gib:.1} GiB which exceeds the safe memory budget ({budget_gib:.1} GiB). Choose a smaller or MoE model instead."
        ),
        ko: format!(
            "이 모델은 약 {model_gib:.1} GiB가 필요해 안전한 메모리 예산({budget_gib:.1} GiB)을 넘습니다. 더 작거나 이 기기에 맞는 MoE 모델을 선택해 주세요."
        ),
    };
    let mut error =
        ActionableError::new(ActionCode::ModelTooLarge).with_detail(explanation.en.clone());
    if !request.recommendations.is_empty() {
        error = error.with_models(request.recommendations.clone());
    }
    FitRefusal { error, explanation }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GgufCandidate {
    pub filename: String,
    pub size_bytes: Option<u64>,
}

const QUALITY_LADDER: [(&str, u32); 11] = [
    ("q8_0", 100),
    ("q6_k", 92),
    ("q5_k_m", 86),
    ("q5_k_s", 82),
    ("q4_k_m", 78),
    ("mxfp4", 76),
    ("q4_k_s", 72),
    ("q4_0", 68),
    ("q3_k_m", 55),
    ("q3_k_s", 48),
    ("q2_k", 35),
];

fn quant_quality_rank(filename: &str) -> u32 {
    let lower = filename.to_ascii_lowercase();
    for (tag, rank) in QUALITY_LADDER {
        if lower.contains(tag) {
            return rank;
        }
    }
    50
}

pub fn select_gguf_for_budget(
    candidates: &[GgufCandidate],
    budget_bytes: u64,
) -> Option<&GgufCandidate> {
    if candidates.is_empty() {
        return None;
    }
    let safe_weight_budget = budget_bytes.saturating_mul(85) / 100;
    let has_sizes = candidates.iter().any(|c| c.size_bytes.is_some());
    if has_sizes && safe_weight_budget > 0 {
        let fitting: Vec<&GgufCandidate> = candidates
            .iter()
            .filter(|c| {
                c.size_bytes
                    .is_some_and(|sz| sz > 0 && sz <= safe_weight_budget)
            })
            .collect();
        if !fitting.is_empty() {
            return fitting
                .into_iter()
                .max_by_key(|c| (quant_quality_rank(&c.filename), c.size_bytes.unwrap_or(0)));
        }
        return candidates
            .iter()
            .filter(|c| c.size_bytes.is_some())
            .min_by_key(|c| c.size_bytes.unwrap_or(u64::MAX));
    }

    for tag in GGUF_QUANT_PREFERENCE {
        if let Some(found) = candidates
            .iter()
            .find(|c| c.filename.to_ascii_lowercase().contains(tag))
        {
            return Some(found);
        }
    }
    candidates.first()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::manifest::{
        ArchSpec, ArtifactFormat, BytesByClass, LayerKind, ModalityAssets, MoeSpec,
        SpeculativeAssets, TokenizerFacts,
    };
    use lattice_sys::{
        BandwidthFacts, CpuTopology, GpuDevice, IsaFeatures, MemoryFacts, OsInfo, PowerFacts,
        StorageFacts,
    };

    fn fake_hw(ram_gib: u64, unified: bool, gpu_limit_gib: Option<u64>) -> HardwareProfile {
        HardwareProfile {
            version: 1,
            fingerprint: "test-hw".into(),
            os: OsInfo {
                family: "macos".into(),
                version: "15.0".into(),
                arch: "aarch64".into(),
            },
            chip: "Apple M5".into(),
            memory: MemoryFacts {
                total: ram_gib * 1024 * 1024 * 1024,
                available: Some((ram_gib * 3 / 4) * 1024 * 1024 * 1024),
                compressed: Some(0),
                unified,
                gpu_working_set_limit: gpu_limit_gib.map(|g| g * 1024 * 1024 * 1024),
                container_limit: None,
                pressure: None,
            },
            gpus: vec![GpuDevice {
                name: "Apple M5".into(),
                unified,
                dedicated_bytes: None,
            }],
            cpu: CpuTopology {
                performance_cores: 4,
                efficiency_cores: 6,
                logical: 10,
            },
            isa: IsaFeatures::default(),
            storage: StorageFacts {
                device: Some("disk0".into()),
                seq_read_gbps: Some(4.0),
                block_read_gbps: Some(3.2),
            },
            bandwidth: BandwidthFacts {
                cpu_triad_gbps: Some(110.0),
                device_effective_gbps: Some(110.0),
            },
            power: PowerFacts::default(),
        }
    }

    fn dense_manifest(weight_gib: u64, layers: usize, has_mtp: bool) -> ModelManifest {
        ModelManifest {
            digest: "dense".into(),
            format: ArtifactFormat::Gguf,
            arch: ArchSpec {
                architecture: "qwen3".into(),
                layers: vec![
                    LayerKind::FullAttention {
                        kv_heads: 8,
                        head_dim: 128,
                    };
                    layers
                ],
                hidden: 4096,
                vocab: 151_936,
                trained_context: 32_768,
                moe: None,
                known: true,
            },
            bytes: BytesByClass {
                total_weight_bytes: weight_gib * 1024 * 1024 * 1024,
                shared_bytes: weight_gib * 1024 * 1024 * 1024,
                ..BytesByClass::default()
            },
            tokenizer: TokenizerFacts::default(),
            template: None,
            recommended_sampling: None,
            speculative_assets: SpeculativeAssets {
                has_mtp_tensors: has_mtp,
                ..SpeculativeAssets::default()
            },
            modality: ModalityAssets::default(),
            quant_bits_per_weight: 4.8,
        }
    }

    fn moe_manifest(shared_gib: u64, expert_gib: u64) -> ModelManifest {
        let total = (shared_gib + expert_gib) * 1024 * 1024 * 1024;
        ModelManifest {
            digest: "moe35b".into(),
            format: ArtifactFormat::Gguf,
            arch: ArchSpec {
                architecture: "qwen3moe".into(),
                layers: vec![
                    LayerKind::FullAttention {
                        kv_heads: 4,
                        head_dim: 128,
                    };
                    48
                ],
                hidden: 2048,
                vocab: 151_936,
                trained_context: 131_072,
                moe: Some(MoeSpec {
                    experts: 128,
                    active: 8,
                    shared: 0,
                    expert_bytes: 2_650_000,
                }),
                known: true,
            },
            bytes: BytesByClass {
                total_weight_bytes: total,
                shared_bytes: shared_gib * 1024 * 1024 * 1024,
                expert_bytes: expert_gib * 1024 * 1024 * 1024,
                ..BytesByClass::default()
            },
            tokenizer: TokenizerFacts::default(),
            template: None,
            recommended_sampling: None,
            speculative_assets: SpeculativeAssets::default(),
            modality: ModalityAssets::default(),
            quant_bits_per_weight: 4.8,
        }
    }

    #[test]
    fn dense_9b_fits_on_32gb_all_gpu_with_mtp_and_compiles_to_llama_plan() {
        let hw = fake_hw(32, true, Some(24));
        let manifest = dense_manifest(6, 36, true);
        let req = FitRequest {
            model_budget_bytes: 22 * 1024 * 1024 * 1024,
            workload: WorkloadKind::Agent,
            preference: UserPreference::Balanced,
            p95_prompt_tokens: None,
            pressure_level: 0,
            recommendations: Vec::new(),
        };
        let plan = FitPlanner::plan(&hw, &manifest, &req).expect("plan");
        assert_eq!(plan.placement, WeightPlacement::AllGpu);
        assert!(plan.context_tokens >= 16_384);
        assert_eq!(plan.speculative, SpeculativeChoice::Mtp);
        assert!(!plan.explanation.en.is_empty());
        assert!(!plan.explanation.ko.is_empty());
        let llama = plan.to_llama_server_plan(PathBuf::from("m.gguf"), "qwen9b", 9000, None);
        assert_eq!(llama.ctx_tokens, plan.context_tokens);
        assert_eq!(llama.speculative, Some(Speculative::Mtp));
    }

    #[test]
    fn moe_35b_uses_expert_tiering_on_16gb_device() {
        let hw = fake_hw(16, true, Some(10));
        let manifest = moe_manifest(1, 16);
        let req = FitRequest {
            model_budget_bytes: 11 * 1024 * 1024 * 1024,
            workload: WorkloadKind::Chat,
            preference: UserPreference::Balanced,
            p95_prompt_tokens: None,
            pressure_level: 0,
            recommendations: Vec::new(),
        };
        let plan = FitPlanner::plan(&hw, &manifest, &req).expect("moe plan");
        assert!(matches!(
            plan.placement,
            WeightPlacement::ExpertCacheSsd { .. }
        ));
        assert!(plan.decisions.contains(&DecisionCode::ExpertsStreamed));
        assert!(plan.explanation.ko.contains("SSD"));
        assert_eq!(plan.speculative, SpeculativeChoice::None);
    }

    #[test]
    fn measured_ngram_simple_speculation_is_the_dense_default_except_in_batch_mode() {
        let hw = fake_hw(32, true, Some(24));
        let manifest = dense_manifest(6, 36, false);
        let request = |workload| FitRequest {
            model_budget_bytes: 22 * 1024 * 1024 * 1024,
            workload,
            preference: UserPreference::Balanced,
            p95_prompt_tokens: None,
            pressure_level: 0,
            recommendations: Vec::new(),
        };
        for workload in [WorkloadKind::Agent, WorkloadKind::Chat] {
            let plan = FitPlanner::plan(&hw, &manifest, &request(workload)).expect("plan");
            assert_eq!(plan.speculative, SpeculativeChoice::NgramSimple);
            let llama = plan.to_llama_server_plan(PathBuf::from("m.gguf"), "qwen9b", 9000, None);
            assert_eq!(llama.speculative, Some(Speculative::NgramSimple));
        }
        let batch = FitPlanner::plan(&hw, &manifest, &request(WorkloadKind::Batch)).expect("plan");
        assert_eq!(batch.speculative, SpeculativeChoice::None);
    }

    #[test]
    fn oversized_dense_model_refuses_with_actionable_error_and_recommendations() {
        let hw = fake_hw(16, true, Some(10));
        let manifest = dense_manifest(40, 80, false);
        let rec = RecommendedModel {
            id: "qwen3.6-35b-a3b".into(),
            name: "Qwen 3.6 35B-A3B".into(),
            size_hint: "18 GB MoE".into(),
            kind: "chat".into(),
            size_bytes: 18 * 1024 * 1024 * 1024,
            license: "Apache-2.0".into(),
        };
        let req = FitRequest {
            model_budget_bytes: 10 * 1024 * 1024 * 1024,
            workload: WorkloadKind::Chat,
            preference: UserPreference::Balanced,
            p95_prompt_tokens: None,
            pressure_level: 0,
            recommendations: vec![rec.clone()],
        };
        let refusal = FitPlanner::plan(&hw, &manifest, &req).expect_err("must refuse");
        assert_eq!(refusal.error.code, ActionCode::ModelTooLarge);
        assert_eq!(refusal.error.recommended_models, vec![rec]);
        assert!(refusal.explanation.ko.contains("메모리 예산"));
    }

    #[test]
    fn budget_aware_gguf_selector_prefers_highest_fitting_quant_and_falls_back() {
        let files = vec![
            GgufCandidate {
                filename: "model-Q8_0.gguf".into(),
                size_bytes: Some(10 * 1024 * 1024 * 1024),
            },
            GgufCandidate {
                filename: "model-Q5_K_M.gguf".into(),
                size_bytes: Some(7 * 1024 * 1024 * 1024),
            },
            GgufCandidate {
                filename: "model-Q4_K_M.gguf".into(),
                size_bytes: Some(5 * 1024 * 1024 * 1024),
            },
        ];
        assert_eq!(
            select_gguf_for_budget(&files, 16 * 1024 * 1024 * 1024)
                .expect("16g")
                .filename,
            "model-Q8_0.gguf"
        );
        assert_eq!(
            select_gguf_for_budget(&files, 9 * 1024 * 1024 * 1024)
                .expect("9g")
                .filename,
            "model-Q5_K_M.gguf"
        );
        assert_eq!(
            select_gguf_for_budget(&files, 6 * 1024 * 1024 * 1024)
                .expect("6g")
                .filename,
            "model-Q4_K_M.gguf"
        );

        let no_sizes = vec![
            GgufCandidate {
                filename: "model-Q2_K.gguf".into(),
                size_bytes: None,
            },
            GgufCandidate {
                filename: "model-Q4_K_M.gguf".into(),
                size_bytes: None,
            },
        ];
        assert_eq!(
            select_gguf_for_budget(&no_sizes, 8 * 1024 * 1024 * 1024)
                .expect("fallback")
                .filename,
            "model-Q4_K_M.gguf"
        );
    }
}
