use serde::{Deserialize, Serialize};

pub const QUALITY_MODE_MIN_TPS: f32 = 1.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchStreamConfig {
    pub model_weight_bytes: u64,
    pub layer_count: u16,
    pub kv_bytes_per_seq: u64,
    pub ram_budget_bytes: u64,
    pub ssd_seq_read_gbps: f32,
    pub max_batch_size: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchStreamPlan {
    pub batch_size: usize,
    pub layer_read_bytes: u64,
    pub estimated_pass_seconds: f32,
    pub estimated_aggregate_tps: f32,
}

pub struct BatchLayerStreamer;

impl BatchLayerStreamer {
    pub fn plan(cfg: &BatchStreamConfig) -> Option<BatchStreamPlan> {
        if cfg.layer_count == 0 || cfg.model_weight_bytes == 0 || cfg.ssd_seq_read_gbps <= 0.0 {
            return None;
        }
        let layer_bytes = cfg.model_weight_bytes / u64::from(cfg.layer_count);
        let overhead = layer_bytes.saturating_mul(2);
        if overhead >= cfg.ram_budget_bytes {
            return None;
        }
        let kv_budget = cfg.ram_budget_bytes.saturating_sub(overhead);
        let max_by_ram = kv_budget
            .checked_div(cfg.kv_bytes_per_seq)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(cfg.max_batch_size);
        let batch_size = max_by_ram.clamp(1, cfg.max_batch_size.max(1));
        let gib = (1024u64 * 1024 * 1024) as f32;
        let pass_seconds = (cfg.model_weight_bytes as f32) / (cfg.ssd_seq_read_gbps * gib);
        let aggregate_tps = (batch_size as f32) / pass_seconds.max(1e-3);
        Some(BatchStreamPlan {
            batch_size,
            layer_read_bytes: layer_bytes,
            estimated_pass_seconds: pass_seconds,
            estimated_aggregate_tps: aggregate_tps,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpecTreeObservation {
    pub tree_size: u16,
    pub accepted_tokens_per_pass: f32,
    pub pass_seconds: f32,
}

impl SpecTreeObservation {
    pub fn effective_tps(self) -> f32 {
        if self.pass_seconds <= 0.0 {
            0.0
        } else {
            self.accepted_tokens_per_pass / self.pass_seconds
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum QualityModeDecision {
    Enabled { effective_tps: f32 },
    DisabledBelowFloor { effective_tps: f32, floor_tps: f32 },
}

pub fn evaluate_quality_mode_gate(obs: SpecTreeObservation) -> QualityModeDecision {
    let tps = obs.effective_tps();
    if tps >= QUALITY_MODE_MIN_TPS {
        QualityModeDecision::Enabled { effective_tps: tps }
    } else {
        QualityModeDecision::DisabledBelowFloor {
            effective_tps: tps,
            floor_tps: QUALITY_MODE_MIN_TPS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_layer_streamer_scales_aggregate_throughput_with_batch_size() {
        let gib = 1024 * 1024 * 1024u64;
        let mib = 1024 * 1024u64;
        let plan = BatchLayerStreamer::plan(&BatchStreamConfig {
            model_weight_bytes: 40 * gib,
            layer_count: 80,
            kv_bytes_per_seq: 128 * mib,
            ram_budget_bytes: 16 * gib,
            ssd_seq_read_gbps: 4.0,
            max_batch_size: 32,
        })
        .expect("plan");
        assert_eq!(plan.batch_size, 32);
        assert!(plan.estimated_aggregate_tps > 3.0);
    }

    #[test]
    fn quality_mode_gate_disables_specexec_below_1_tps() {
        let slow = evaluate_quality_mode_gate(SpecTreeObservation {
            tree_size: 128,
            accepted_tokens_per_pass: 3.0,
            pass_seconds: 5.0,
        });
        assert!(matches!(
            slow,
            QualityModeDecision::DisabledBelowFloor { .. }
        ));

        let viable = evaluate_quality_mode_gate(SpecTreeObservation {
            tree_size: 128,
            accepted_tokens_per_pass: 6.0,
            pass_seconds: 4.0,
        });
        assert!(matches!(viable, QualityModeDecision::Enabled { .. }));
    }
}
