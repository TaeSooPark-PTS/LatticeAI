use std::path::PathBuf;

use lattice_harness_api::actionable::{
    ActionCode, ActionableError, LocalizedText, RecommendedModel,
};
use lattice_harness_api::model::DecisionCode;
use lattice_sys::HardwareProfile;
use serde::{Deserialize, Serialize};

use super::hf::GGUF_QUANT_PREFERENCE;
use super::hf_gguf::GgufSelection;
use super::llama_server::args::{FlashAttention, GpuLayers, LlamaServerPlan, Speculative};
use lattice_model_manifest::{KvDtype, ModelManifest, SwaCells};

const ENGINE_OVERHEAD_BYTES: u64 = 512 * 1024 * 1024;
const CONTEXT_LADDER: [u32; 6] = [4_096, 8_192, 16_384, 32_768, 65_536, 131_072];
const INTERACTIVE_MIN_DECODE_TPS: f32 = 8.0;
const INTERACTIVE_MAX_TTFT_4K_MS: f32 = 2_000.0;
const LONG_CONTEXT_THRESHOLD: u32 = 131_072;
const BALANCED_LONG_CONTEXT_CAP: u32 = 32_768;

mod speculative;
use speculative::{dflash_eligible, select_speculative, SpecMode};
pub use speculative::{CompanionBudget, DrafterBudget};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitEngine {
    #[default]
    LlamaCpp,
    Mlx,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FitRequest {
    pub engine: FitEngine,
    pub model_budget_bytes: u64,
    pub workload: WorkloadKind,
    pub preference: UserPreference,
    pub p95_prompt_tokens: Option<u32>,
    pub pressure_level: u8,
    pub recommendations: Vec<RecommendedModel>,
    #[serde(default)]
    pub min_context: Option<u32>,
    #[serde(default)]
    pub companions: CompanionBudget,
}

impl FitRequest {
    pub fn min_context_tokens(&self) -> u32 {
        if let Some(explicit) = self.min_context.filter(|&tokens| tokens > 0) {
            return explicit.max(512);
        }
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
    #[serde(rename = "dflash2")]
    DFlash2,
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
    pub explanation: LocalizedText,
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
            SpeculativeChoice::None | SpeculativeChoice::DFlash2 => None,
            SpeculativeChoice::NgramSimple => Some(Speculative::NgramSimple),
            SpeculativeChoice::Mtp => Some(Speculative::Mtp),
        };
        let alias = alias.into();
        let lazy_engram_cpu = super::llama_server::args::is_qwen4_engram_model(&model_file, &alias);
        LlamaServerPlan {
            model_file,
            alias,
            port,
            ctx_tokens: self.context_tokens,
            gpu_layers,
            flash_attention: FlashAttention::On,
            cache_type_k: Some(self.kv_k.into()),
            cache_type_v: Some(self.kv_v.into()),
            mmproj,
            n_cpu_moe,
            parallel: Some(self.slots),
            speculative,
            lazy_engram_cpu,
            lora: None,
            slot_folder: None,
        }
    }
}

impl FitPlan {
    pub fn to_llama_server_bundle(
        &self,
        selection: &GgufSelection,
        alias: impl Into<String>,
        port: u16,
    ) -> LlamaServerPlan {
        let mut plan = self.to_llama_server_plan(
            selection.primary.clone(),
            alias,
            port,
            selection.mmproj.clone(),
        );
        if self.speculative == SpeculativeChoice::DFlash2 {
            plan.speculative = selection
                .dflash
                .clone()
                .map(|model| Speculative::DFlash2 { model });
        }
        plan.lora = selection.lora.clone();
        plan
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitRefusal {
    pub error: ActionableError,
    pub explanation: LocalizedText,
}

impl FitRefusal {
    pub fn status(&self) -> u16 {
        match self.error.code {
            ActionCode::ModelTooLarge => 422,
            _ => self.error.status_code(),
        }
    }

    pub fn detail(&self) -> serde_json::Value {
        let mut detail = serde_json::to_value(&self.error).unwrap_or_default();
        if let serde_json::Value::Object(map) = &mut detail {
            map.insert("status".into(), "unavailable".into());
            map.insert("capability".into(), "model_fit".into());
            map.insert("reason".into(), self.explanation.en.clone().into());
        }
        detail
    }
}

pub struct FitPlanner;

struct SearchSpace<'a> {
    hw: &'a HardwareProfile,
    manifest: &'a ModelManifest,
    request: &'a FitRequest,
    ceiling: u64,
    gpu_limit: u64,
    min_ctx: u32,
    contexts: Vec<u32>,
    placements: Vec<WeightPlacement>,
    kv_pairs: Vec<(KvDtype, KvDtype)>,
    slots_list: &'static [u32],
    threads: u16,
    n_batch: u32,
    n_ubatch: u32,
    compute_buffer: u64,
}

impl<'a> SearchSpace<'a> {
    fn new(hw: &'a HardwareProfile, manifest: &'a ModelManifest, request: &'a FitRequest) -> Self {
        let ceiling = request.model_budget_bytes.saturating_mul(9) / 10;
        let gpu_limit = effective_gpu_limit(hw, ceiling);
        let min_ctx = request
            .min_context_tokens()
            .min(manifest.arch.trained_context.max(512));
        let contexts =
            candidate_contexts(manifest.arch.trained_context, min_ctx, request.preference);
        let (placements, kv_pairs, slots_list): (_, _, &'static [u32]) = match request.engine {
            FitEngine::Mlx => (
                vec![WeightPlacement::AllGpu],
                vec![(KvDtype::F16, KvDtype::F16)],
                &[1],
            ),
            FitEngine::LlamaCpp => (
                candidate_placements(manifest, ceiling, gpu_limit),
                candidate_kv_pairs(manifest, request.pressure_level),
                match request.workload {
                    WorkloadKind::Batch => &[2, 4, 1],
                    WorkloadKind::Chat | WorkloadKind::Agent => &[1, 2],
                },
            ),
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
        Self {
            hw,
            manifest,
            request,
            ceiling,
            gpu_limit,
            min_ctx,
            contexts,
            placements,
            kv_pairs,
            slots_list,
            threads,
            n_batch,
            n_ubatch,
            compute_buffer,
        }
    }

    fn search(&self, mode: SpecMode) -> Option<(CandidateScore, FitPlan)> {
        let (hw, manifest, request) = (self.hw, self.manifest, self.request);
        let slots_list: &[u32] = match mode {
            SpecMode::DFlash2 => &[1],
            SpecMode::Standard => self.slots_list,
        };
        let swa = SwaCells::Window {
            ubatch: self.n_ubatch,
        };
        let mut best: Option<(CandidateScore, FitPlan)> = None;
        for &placement in &self.placements {
            let (resident_weights, gpu_weights, ssd_active_bytes, ram_active_bytes) =
                placement_memory(manifest, placement);
            if gpu_weights > self.gpu_limit && !matches!(placement, WeightPlacement::AllCpu) {
                continue;
            }
            for &context in &self.contexts {
                for &(kv_k, kv_v) in &self.kv_pairs {
                    let kv_per_slot = manifest.arch.kv_bytes(context, kv_k, kv_v, swa);
                    let rec_per_slot = manifest.arch.recurrent_state_bytes();
                    let companions = request
                        .companions
                        .resident_bytes(mode, context, kv_k, kv_v, swa);
                    for &slots in slots_list {
                        let kv_total = kv_per_slot.saturating_mul(u64::from(slots));
                        let rec_total = rec_per_slot.saturating_mul(u64::from(slots));
                        let total_mem = resident_weights
                            .saturating_add(kv_total)
                            .saturating_add(rec_total)
                            .saturating_add(companions)
                            .saturating_add(self.compute_buffer)
                            .saturating_add(ENGINE_OVERHEAD_BYTES);
                        if total_mem > self.ceiling {
                            continue;
                        }
                        let gpu_mem = gpu_weights
                            .saturating_add(kv_total)
                            .saturating_add(rec_total)
                            .saturating_add(companions)
                            .saturating_add(self.compute_buffer);
                        if !matches!(placement, WeightPlacement::AllCpu) && gpu_mem > self.gpu_limit
                        {
                            continue;
                        }
                        let spec = match (mode, request.engine) {
                            (SpecMode::DFlash2, _) => SpeculativeChoice::DFlash2,
                            (SpecMode::Standard, FitEngine::Mlx) => SpeculativeChoice::None,
                            (SpecMode::Standard, FitEngine::LlamaCpp) => {
                                select_speculative(manifest, request.workload, slots)
                            }
                        };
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
                        let quality = quality_score(manifest, kv_k, kv_v, context, self.min_ctx);
                        let score = CandidateScore {
                            meets_min_ctx: context >= self.min_ctx,
                            interactive,
                            quality_q: (quality * 1000.0) as i32,
                            decode_q: (decode_tps * 100.0) as i32,
                            neg_mem: i64::MAX - i64::try_from(total_mem).unwrap_or(i64::MAX),
                        };
                        let better = match &best {
                            Some((cur, _)) => score.is_better_than(cur, request.preference),
                            None => true,
                        };
                        if !better {
                            continue;
                        }
                        let mut decisions = Vec::new();
                        if context < request.min_context_tokens() {
                            decisions.push(DecisionCode::CtxClampedByBudget);
                        }
                        if kv_v != KvDtype::F16 {
                            decisions.push(DecisionCode::KvQuantizedV);
                        }
                        if matches!(
                            placement,
                            WeightPlacement::CpuMoe { .. } | WeightPlacement::ExpertCacheSsd { .. }
                        ) {
                            decisions.push(DecisionCode::ExpertsStreamed);
                        }
                        best = Some((
                            score,
                            FitPlan {
                                placement,
                                context_tokens: context,
                                kv_k,
                                kv_v,
                                slots,
                                speculative: spec,
                                n_batch: self.n_batch,
                                n_ubatch: self.n_ubatch,
                                threads: self.threads,
                                estimated_memory_bytes: total_mem,
                                predicted_decode_tps: decode_tps,
                                predicted_ttft_4k_ms: ttft_4k_ms,
                                interactive_capable: interactive,
                                decisions,
                                explanation: build_explanation(placement, context, kv_k, kv_v),
                            },
                        ));
                    }
                }
            }
        }
        best
    }
}

impl FitPlanner {
    pub fn plan(
        hw: &HardwareProfile,
        manifest: &ModelManifest,
        request: &FitRequest,
    ) -> Result<FitPlan, Box<FitRefusal>> {
        let space = SearchSpace::new(hw, manifest, request);
        if dflash_eligible(request) {
            if let Some((score, plan)) = space.search(SpecMode::DFlash2) {
                if score.meets_min_ctx {
                    return Ok(plan);
                }
            }
        }
        match space.search(SpecMode::Standard) {
            Some((_, plan)) => Ok(plan),
            None => Err(Box::new(build_refusal(manifest, request, space.ceiling))),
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

fn candidate_contexts(trained: u32, min_ctx: u32, preference: UserPreference) -> Vec<u32> {
    let trained = trained.max(512);
    let balanced_cap = (preference == UserPreference::Balanced && trained > LONG_CONTEXT_THRESHOLD)
        .then_some(BALANCED_LONG_CONTEXT_CAP.max(min_ctx));
    let mut out: Vec<u32> = CONTEXT_LADDER
        .iter()
        .copied()
        .filter(|&c| c <= trained && balanced_cap.is_none_or(|cap| c <= cap))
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

fn placement_memory(manifest: &ModelManifest, placement: WeightPlacement) -> (u64, u64, u64, u64) {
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
) -> LocalizedText {
    match placement {
        WeightPlacement::AllGpu => LocalizedText {
            key: "fit.all_gpu".into(),
            en: format!(
                "Fits completely in GPU memory with {context}-token context ({kv_k:?}/{kv_v:?} KV)."
            ),
            ko: format!(
                "모델 전체를 GPU 메모리에 올려 {context} 토큰 문맥({kv_k:?}/{kv_v:?} KV)으로 실행합니다."
            ),
        },
        WeightPlacement::CpuMoe { cpu_moe_layers } => LocalizedText {
            key: "fit.cpu_moe".into(),
            en: format!(
                "Keeps shared layers on GPU and offloads {cpu_moe_layers} MoE expert layers to RAM ({context}-token context)."
            ),
            ko: format!(
                "공유 층은 GPU에 두고 MoE 전문가 {cpu_moe_layers}개 층을 RAM에 배치해 {context} 토큰 문맥으로 실행합니다."
            ),
        },
        WeightPlacement::ExpertCacheSsd { .. } => LocalizedText {
            key: "fit.expert_cache_ssd".into(),
            en: format!(
                "This model is larger than device memory, so hot experts stay in RAM and cold experts stream from SSD ({context}-token context)."
            ),
            ko: format!(
                "이 모델은 기기 메모리보다 커서 자주 쓰는 전문가만 메모리에 두고 나머지는 SSD에서 읽습니다({context} 토큰 문맥)."
            ),
        },
        WeightPlacement::AllCpu => LocalizedText {
            key: "fit.all_cpu".into(),
            en: format!("Runs on CPU memory with {context}-token context."),
            ko: format!("CPU 메모리에서 {context} 토큰 문맥으로 실행합니다."),
        },
    }
}

fn build_refusal(manifest: &ModelManifest, request: &FitRequest, ceiling: u64) -> FitRefusal {
    let model_gib = manifest.bytes.total_weight_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let budget_gib = ceiling as f64 / (1024.0 * 1024.0 * 1024.0);
    let explanation = LocalizedText {
        key: "fit.refused.too_large".into(),
        en: format!(
            "Model requires ~{model_gib:.1} GiB which exceeds the safe memory budget ({budget_gib:.1} GiB). Choose a smaller or MoE model instead."
        ),
        ko: format!(
            "이 모델은 약 {model_gib:.1} GiB가 필요해 안전한 메모리 예산({budget_gib:.1} GiB)을 넘습니다. 더 작거나 이 기기에 맞는 MoE 모델을 선택해 주세요."
        ),
    };
    let mut error = ActionableError::new(ActionCode::ModelTooLarge)
        .with_detail(explanation.en.clone())
        .with_explanation(explanation.clone());
    if !request.recommendations.is_empty() {
        error = error.with_models(request.recommendations.clone());
    }
    FitRefusal { error, explanation }
}

pub fn memory_busy_refusal(manifest: &ModelManifest, request: &FitRequest) -> FitRefusal {
    let model_gib = manifest.bytes.total_weight_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let budget_gib = request.model_budget_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let explanation = LocalizedText {
        key: "fit.refused.memory_busy".into(),
        en: format!(
            "Other apps are using memory right now, so only {budget_gib:.1} GiB is free for a model that needs ~{model_gib:.1} GiB. Close some apps and try again, or choose a smaller model."
        ),
        ko: format!(
            "지금 다른 앱이 메모리를 쓰고 있어 약 {model_gib:.1} GiB가 필요한 모델에 {budget_gib:.1} GiB만 쓸 수 있습니다. 열린 앱을 닫고 다시 시도하거나 더 작은 모델을 선택해 주세요."
        ),
    };
    let mut error = ActionableError::new(ActionCode::InsufficientMemory)
        .with_detail(explanation.en.clone())
        .with_explanation(explanation.clone())
        .with_retryable(true);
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

const QUALITY_LADDER: [(&str, u32); 12] = [
    ("q8_0", 100),
    ("q6_k", 92),
    ("q5_k_m", 86),
    ("q5_k_s", 82),
    ("q4_k_m", 78),
    ("mxfp4", 76),
    ("q4_k_s", 72),
    ("iq4_xs", 70),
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
#[path = "fit_planner_tests.rs"]
mod tests;
