use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

pub const RETUNE_DEGRADATION_RATIO: f32 = 0.70;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineCandidate {
    pub engine: String,
    pub engine_build: String,
    pub artifact_format: String,
    pub prefill_tps: f32,
    pub decode_tps: f32,
    pub ttft_ms: u32,
    pub peak_memory_bytes: u64,
    pub within_budget: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArbiterObjective {
    InteractiveDecode,
    LongPrefill,
    LowMemory,
}

pub struct EngineArbiter;

impl EngineArbiter {
    pub fn select(
        candidates: &[EngineCandidate],
        objective: ArbiterObjective,
    ) -> Option<&EngineCandidate> {
        candidates
            .iter()
            .filter(|c| c.within_budget && c.decode_tps > 0.0)
            .max_by(|a, b| match objective {
                ArbiterObjective::InteractiveDecode => a
                    .decode_tps
                    .partial_cmp(&b.decode_tps)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| b.ttft_ms.cmp(&a.ttft_ms)),
                ArbiterObjective::LongPrefill => a
                    .prefill_tps
                    .partial_cmp(&b.prefill_tps)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| {
                        a.decode_tps
                            .partial_cmp(&b.decode_tps)
                            .unwrap_or(Ordering::Equal)
                    }),
                ArbiterObjective::LowMemory => {
                    b.peak_memory_bytes.cmp(&a.peak_memory_bytes).then_with(|| {
                        a.decode_tps
                            .partial_cmp(&b.decode_tps)
                            .unwrap_or(Ordering::Equal)
                    })
                }
            })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TuneTrial {
    pub threads: u32,
    pub n_batch: u32,
    pub n_ubatch: u32,
    pub flash_attn: bool,
    pub kv_format: String,
    pub spec_mode: String,
    pub cpu_moe_layers: u16,
    pub prefill_tps: f32,
    pub decode_tps: f32,
    pub ttft_ms: u32,
    pub peak_memory_bytes: u64,
}

pub struct AutoTuner;

impl AutoTuner {
    pub fn select_best(trials: &[TuneTrial], memory_budget_bytes: u64) -> Option<&TuneTrial> {
        trials
            .iter()
            .filter(|t| t.peak_memory_bytes <= memory_budget_bytes && t.decode_tps > 0.0)
            .max_by(|a, b| {
                a.decode_tps
                    .partial_cmp(&b.decode_tps)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| b.ttft_ms.cmp(&a.ttft_ms))
                    .then_with(|| b.peak_memory_bytes.cmp(&a.peak_memory_bytes))
            })
    }

    pub fn needs_retune(observed_decode_tps: f32, planned_decode_tps: f32) -> bool {
        planned_decode_tps > 0.0
            && observed_decode_tps < planned_decode_tps * RETUNE_DEGRADATION_RATIO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbiter_picks_measured_winner_without_hardcoded_engine_preference() {
        let mlx = EngineCandidate {
            engine: "mlx".into(),
            engine_build: "0.31.3".into(),
            artifact_format: "safetensors".into(),
            prefill_tps: 820.0,
            decode_tps: 28.0,
            ttft_ms: 140,
            peak_memory_bytes: 10_000_000_000,
            within_budget: true,
        };
        let llama = EngineCandidate {
            engine: "llamacpp".into(),
            engine_build: "9270".into(),
            artifact_format: "gguf".into(),
            prefill_tps: 600.0,
            decode_tps: 34.0,
            ttft_ms: 180,
            peak_memory_bytes: 9_000_000_000,
            within_budget: true,
        };
        let list = [mlx, llama];
        assert_eq!(
            EngineArbiter::select(&list, ArbiterObjective::InteractiveDecode)
                .expect("decode")
                .engine,
            "llamacpp"
        );
        assert_eq!(
            EngineArbiter::select(&list, ArbiterObjective::LongPrefill)
                .expect("prefill")
                .engine,
            "mlx"
        );
        assert!(AutoTuner::needs_retune(18.0, 30.0));
        assert!(!AutoTuner::needs_retune(25.0, 30.0));
    }
}
