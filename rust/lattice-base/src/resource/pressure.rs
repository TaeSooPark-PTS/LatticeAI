use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::runtime::lock;
use lattice_sys::MemoryPressure as OsMemoryPressure;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PressureLevel {
    L0Normal = 0,
    L1Caution = 1,
    L2Warning = 2,
    L3Severe = 3,
    L4Critical = 4,
}

impl PressureLevel {
    pub fn user_notice(self) -> Option<PressureNotice> {
        match self {
            Self::L3Severe => Some(PressureNotice {
                key: "memory.pressure.l3",
                en: "Memory is low, so background jobs have been paused.",
                ko: "메모리가 부족해 백그라운드 작업을 잠시 멈췄어요.",
            }),
            Self::L4Critical => Some(PressureNotice {
                key: "memory.pressure.l4",
                en: "Cannot start a large task right now. Close open apps or choose a smaller model.",
                ko: "지금은 큰 작업을 시작할 수 없어요. 열린 앱을 닫거나 작은 모델을 써 주세요.",
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PressureNotice {
    pub key: &'static str,
    pub en: &'static str,
    pub ko: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct LadderConfig {
    pub l1_enter_pct: u8,
    pub l2_enter_pct: u8,
    pub l3_enter_pct: u8,
    /// How far below a boundary usage must fall before its level is left.
    pub exit_margin_pct: u8,
    /// How long usage must stay there before the level is left.
    pub healthy_for: Duration,
}

impl Default for LadderConfig {
    fn default() -> Self {
        Self {
            l1_enter_pct: 85,
            l2_enter_pct: 96,
            l3_enter_pct: 99,
            exit_margin_pct: 8,
            healthy_for: Duration::from_secs(15),
        }
    }
}

struct LadderState {
    level: PressureLevel,
    changed_at: Instant,
    healthy_since: Option<Instant>,
}

/// Raises the pressure level at once and lowers it only after a quiet period.
pub struct PressureLadder {
    config: LadderConfig,
    state: Mutex<LadderState>,
}

impl Default for PressureLadder {
    fn default() -> Self {
        Self::new(LadderConfig::default())
    }
}

impl PressureLadder {
    pub fn new(config: LadderConfig) -> Self {
        Self {
            config,
            state: Mutex::new(LadderState {
                level: PressureLevel::L0Normal,
                changed_at: Instant::now(),
                healthy_since: None,
            }),
        }
    }

    pub fn level(&self) -> PressureLevel {
        lock(&self.state).level
    }

    pub fn evaluate(
        &self,
        utilization_pct: u8,
        os_pressure: Option<OsMemoryPressure>,
        reclaim_improved: bool,
        now: Instant,
    ) -> PressureLevel {
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let entered = self.level_for(utilization_pct, os_pressure);
        let stalled = state.level == PressureLevel::L3Severe
            && entered == PressureLevel::L3Severe
            && !reclaim_improved
            && now.saturating_duration_since(state.changed_at) >= self.config.healthy_for;
        let raised = if stalled {
            PressureLevel::L4Critical
        } else {
            entered
        };
        if raised > state.level {
            state.level = raised;
            state.changed_at = now;
            state.healthy_since = None;
            return state.level;
        }
        let settled = self.level_for(
            utilization_pct.saturating_add(self.config.exit_margin_pct),
            os_pressure,
        );
        if settled >= state.level {
            state.healthy_since = None;
            return state.level;
        }
        let since = *state.healthy_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= self.config.healthy_for {
            state.level = settled;
            state.changed_at = now;
            state.healthy_since = None;
        }
        state.level
    }

    fn level_for(&self, utilization_pct: u8, os: Option<OsMemoryPressure>) -> PressureLevel {
        let by_use = if utilization_pct >= self.config.l3_enter_pct {
            PressureLevel::L3Severe
        } else if utilization_pct >= self.config.l2_enter_pct {
            PressureLevel::L2Warning
        } else if utilization_pct >= self.config.l1_enter_pct {
            PressureLevel::L1Caution
        } else {
            PressureLevel::L0Normal
        };
        let by_os = match os {
            Some(OsMemoryPressure::Critical) => PressureLevel::L4Critical,
            Some(OsMemoryPressure::Warning) => PressureLevel::L2Warning,
            _ => PressureLevel::L0Normal,
        };
        by_use.max(by_os)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Duration = Duration::from_secs(15);

    fn at(ladder: &PressureLadder, pct: u8, now: Instant) -> PressureLevel {
        ladder.evaluate(pct, None, true, now)
    }

    #[test]
    fn each_boundary_raises_the_level_at_once() {
        let now = Instant::now();
        for (pct, level) in [
            (84, PressureLevel::L0Normal),
            (85, PressureLevel::L1Caution),
            (95, PressureLevel::L1Caution),
            (96, PressureLevel::L2Warning),
            (98, PressureLevel::L2Warning),
            (99, PressureLevel::L3Severe),
        ] {
            assert_eq!(at(&PressureLadder::default(), pct, now), level, "{pct}");
        }
    }

    #[test]
    fn the_level_falls_only_after_15_quiet_seconds_below_the_margin() {
        let ladder = PressureLadder::default();
        let t0 = Instant::now();
        assert_eq!(at(&ladder, 96, t0), PressureLevel::L2Warning);
        let long_after = t0 + QUIET * 4;
        assert_eq!(at(&ladder, 88, long_after), PressureLevel::L2Warning);
        assert_eq!(at(&ladder, 87, long_after), PressureLevel::L2Warning);
        let nearly = long_after + QUIET - Duration::from_millis(1);
        assert_eq!(at(&ladder, 87, nearly), PressureLevel::L2Warning);
        assert_eq!(at(&ladder, 90, nearly), PressureLevel::L2Warning);
        let again = nearly + Duration::from_secs(1);
        assert_eq!(at(&ladder, 76, again), PressureLevel::L2Warning);
        assert_eq!(at(&ladder, 76, again + QUIET), PressureLevel::L0Normal);
    }

    #[test]
    fn the_system_warning_reclaims_and_its_critical_state_is_an_emergency() {
        let ladder = PressureLadder::default();
        let t0 = Instant::now();
        assert_eq!(
            ladder.evaluate(10, Some(OsMemoryPressure::Warning), true, t0),
            PressureLevel::L2Warning
        );
        assert_eq!(
            ladder.evaluate(10, Some(OsMemoryPressure::Critical), true, t0),
            PressureLevel::L4Critical
        );
        assert!(PressureLevel::L3Severe.user_notice().is_some());
        assert!(PressureLevel::L4Critical.user_notice().is_some());
    }

    #[test]
    fn severe_pressure_that_reclaiming_does_not_ease_becomes_an_emergency() {
        let ladder = PressureLadder::default();
        let t0 = Instant::now();
        assert_eq!(at(&ladder, 99, t0), PressureLevel::L3Severe);
        assert_eq!(
            ladder.evaluate(99, None, false, t0 + QUIET / 2),
            PressureLevel::L3Severe
        );
        assert_eq!(
            ladder.evaluate(99, None, false, t0 + QUIET),
            PressureLevel::L4Critical
        );
    }
}
