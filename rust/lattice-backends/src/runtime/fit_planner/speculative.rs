use std::path::Path;

use lattice_model_manifest::{ArchSpec, KvDtype, ModelManifest, SwaCells};
use serde::{Deserialize, Serialize};

use super::{FitEngine, FitRequest, SpeculativeChoice, WorkloadKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrafterBudget {
    pub weights_bytes: u64,
    pub arch: ArchSpec,
}

impl DrafterBudget {
    pub fn resident_bytes(&self, context: u32, kv_k: KvDtype, kv_v: KvDtype, swa: SwaCells) -> u64 {
        self.weights_bytes
            .saturating_add(self.arch.kv_bytes(context, kv_k, kv_v, swa))
            .saturating_add(self.arch.recurrent_state_bytes())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionBudget {
    #[serde(default)]
    pub drafter: Option<DrafterBudget>,
    #[serde(default)]
    pub mmproj_bytes: u64,
}

impl CompanionBudget {
    pub fn from_artifacts(drafter: Option<&Path>, mmproj: Option<&Path>) -> Self {
        let drafter = drafter.and_then(|path| {
            let manifest = lattice_model_manifest::inspect_artifact(path, "").ok()?;
            Some(DrafterBudget {
                weights_bytes: manifest.bytes.total_weight_bytes,
                arch: manifest.arch,
            })
        });
        let mmproj_bytes = mmproj
            .and_then(|path| std::fs::metadata(path).ok())
            .map_or(0, |meta| meta.len());
        Self {
            drafter,
            mmproj_bytes,
        }
    }

    pub fn drafter_bytes(&self, context: u32, kv_k: KvDtype, kv_v: KvDtype, swa: SwaCells) -> u64 {
        self.drafter.as_ref().map_or(0, |drafter| {
            drafter.resident_bytes(context, kv_k, kv_v, swa)
        })
    }

    pub(super) fn resident_bytes(
        &self,
        mode: SpecMode,
        context: u32,
        kv_k: KvDtype,
        kv_v: KvDtype,
        swa: SwaCells,
    ) -> u64 {
        let drafter = match mode {
            SpecMode::DFlash2 => self.drafter_bytes(context, kv_k, kv_v, swa),
            SpecMode::Standard => 0,
        };
        self.mmproj_bytes.saturating_add(drafter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SpecMode {
    DFlash2,
    Standard,
}

pub(super) fn dflash_eligible(request: &FitRequest) -> bool {
    request.engine == FitEngine::LlamaCpp
        && request.workload != WorkloadKind::Batch
        && request.companions.drafter.is_some()
}

pub(super) fn select_speculative(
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
