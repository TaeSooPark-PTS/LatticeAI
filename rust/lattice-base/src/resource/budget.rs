use lattice_sys::MemoryFacts;
use serde::{Deserialize, Serialize};

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
const MIN_OS_RESERVE_BYTES: u64 = 2_560 * MIB;
const MIN_NON_MODEL_CACHE_BYTES: u64 = 256 * MIB;
const MAX_NON_MODEL_CACHE_BYTES: u64 = 2 * GIB;
const DEFAULT_APP_BASELINE_BYTES: u64 = 256 * MIB;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryBudgetPlan {
    pub total_bytes: u64,
    pub os_reserve_bytes: u64,
    pub app_baseline_bytes: u64,
    pub non_model_cache_bytes: u64,
    pub model_budget_bytes: u64,
    pub bm25_cache_bytes: u64,
    pub vector_cache_bytes: u64,
    pub sqlite_cache_bytes: u64,
}

impl MemoryBudgetPlan {
    pub fn compute(facts: &MemoryFacts, our_resident_bytes: u64) -> Self {
        let total = facts.budget_ceiling().max(GIB);
        let pct_reserve = total / 5;
        let base_os_reserve = pct_reserve.max(MIN_OS_RESERVE_BYTES);
        let other_apps = facts
            .available
            .map(|avail| {
                total
                    .saturating_sub(avail)
                    .saturating_sub(our_resident_bytes)
            })
            .unwrap_or(0);
        let os_reserve = base_os_reserve
            .max(other_apps)
            .min(total.saturating_mul(3) / 4);
        let app_baseline = DEFAULT_APP_BASELINE_BYTES.min(total / 8);
        let non_model_cache =
            (total / 10).clamp(MIN_NON_MODEL_CACHE_BYTES, MAX_NON_MODEL_CACHE_BYTES);
        let usable = total
            .saturating_sub(os_reserve)
            .saturating_sub(app_baseline);
        let clamped_cache = non_model_cache.min(usable / 3);
        let model_budget = usable.saturating_sub(clamped_cache);

        let bm25_cache = (clamped_cache / 4).max(32 * MIB);
        let vector_cache = (clamped_cache / 2).max(64 * MIB);
        let sqlite_cache = clamped_cache
            .saturating_sub(bm25_cache)
            .saturating_sub(vector_cache)
            .max(16 * MIB);

        Self {
            total_bytes: total,
            os_reserve_bytes: os_reserve,
            app_baseline_bytes: app_baseline,
            non_model_cache_bytes: clamped_cache,
            model_budget_bytes: model_budget,
            bm25_cache_bytes: bm25_cache,
            vector_cache_bytes: vector_cache,
            sqlite_cache_bytes: sqlite_cache,
        }
    }

    pub fn from_host() -> Self {
        let facts = lattice_sys::memory();
        Self::compute(&facts, 0)
    }

    pub fn system_reserve_mb(&self) -> u64 {
        self.os_reserve_bytes
            .saturating_add(self.app_baseline_bytes)
            .saturating_add(self.non_model_cache_bytes)
            / MIB
    }

    pub fn total_mb(&self) -> u64 {
        self.total_bytes / MIB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_scales_dynamically_with_ram_and_respects_container_limit() {
        let facts_8g = MemoryFacts {
            total: 8 * GIB,
            available: Some(5 * GIB),
            ..MemoryFacts::default()
        };
        let plan_8g = MemoryBudgetPlan::compute(&facts_8g, 200 * MIB);
        assert!(plan_8g.os_reserve_bytes >= MIN_OS_RESERVE_BYTES);
        assert!(plan_8g.bm25_cache_bytes <= 256 * MIB);
        assert!(plan_8g.model_budget_bytes > 3 * GIB);

        let facts_32g_container = MemoryFacts {
            total: 32 * GIB,
            container_limit: Some(12 * GIB),
            available: Some(8 * GIB),
            ..MemoryFacts::default()
        };
        let plan_c = MemoryBudgetPlan::compute(&facts_32g_container, 0);
        assert_eq!(plan_c.total_bytes, 12 * GIB);
        assert!(plan_c.model_budget_bytes < 10 * GIB);
    }
}
