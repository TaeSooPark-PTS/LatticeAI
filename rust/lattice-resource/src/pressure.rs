use std::sync::Mutex;
use std::time::{Duration, Instant};

use lattice_base::runtime::lock;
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
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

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
    pub l1_exit_pct: u8,
    pub l2_enter_pct: u8,
    pub l2_exit_pct: u8,
    pub l3_enter_pct: u8,
    pub l3_exit_pct: u8,
    pub l4_enter_pct: u8,
    pub min_dwell: Duration,
}

impl Default for LadderConfig {
    fn default() -> Self {
        Self {
            l1_enter_pct: 80,
            l1_exit_pct: 72,
            l2_enter_pct: 90,
            l2_exit_pct: 82,
            l3_enter_pct: 95,
            l3_exit_pct: 88,
            l4_enter_pct: 98,
            min_dwell: Duration::from_secs(5),
        }
    }
}

struct LadderState {
    level: PressureLevel,
    changed_at: Instant,
    stalled_at_l3: bool,
}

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
        let past = Instant::now()
            .checked_sub(config.min_dwell)
            .unwrap_or_else(Instant::now);
        Self {
            config,
            state: Mutex::new(LadderState {
                level: PressureLevel::L0Normal,
                changed_at: past,
                stalled_at_l3: false,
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
        let raw = self.raw_level(
            utilization_pct,
            os_pressure,
            guard.level,
            guard.stalled_at_l3,
        );

        if raw > guard.level {
            guard.level = raw;
            guard.changed_at = now;
            guard.stalled_at_l3 = false;
            return guard.level;
        }

        if guard.level == PressureLevel::L3Severe && !reclaim_improved {
            if now.saturating_duration_since(guard.changed_at) >= self.config.min_dwell {
                guard.level = PressureLevel::L4Critical;
                guard.changed_at = now;
                guard.stalled_at_l3 = true;
            }
            return guard.level;
        }

        if raw < guard.level
            && now.saturating_duration_since(guard.changed_at) >= self.config.min_dwell
        {
            guard.level = raw;
            guard.changed_at = now;
            guard.stalled_at_l3 = false;
        }
        guard.level
    }

    fn raw_level(
        &self,
        util: u8,
        os: Option<OsMemoryPressure>,
        current: PressureLevel,
        stalled: bool,
    ) -> PressureLevel {
        if util >= self.config.l4_enter_pct
            || (stalled && matches!(os, Some(OsMemoryPressure::Critical)))
        {
            return PressureLevel::L4Critical;
        }
        if matches!(os, Some(OsMemoryPressure::Critical))
            || util >= self.config.l3_enter_pct
            || (current >= PressureLevel::L3Severe && util >= self.config.l3_exit_pct)
        {
            return PressureLevel::L3Severe;
        }
        if util >= self.config.l2_enter_pct
            || (current >= PressureLevel::L2Warning && util >= self.config.l2_exit_pct)
        {
            return PressureLevel::L2Warning;
        }
        if matches!(os, Some(OsMemoryPressure::Warning))
            || util >= self.config.l1_enter_pct
            || (current >= PressureLevel::L1Caution && util >= self.config.l1_exit_pct)
        {
            return PressureLevel::L1Caution;
        }
        PressureLevel::L0Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hysteresis_escalates_immediately_and_waits_before_stepping_down() {
        let ladder = PressureLadder::new(LadderConfig {
            min_dwell: Duration::from_secs(5),
            ..LadderConfig::default()
        });
        let t0 = Instant::now();
        assert_eq!(ladder.evaluate(50, None, true, t0), PressureLevel::L0Normal);
        assert_eq!(
            ladder.evaluate(85, None, true, t0),
            PressureLevel::L1Caution
        );
        assert_eq!(
            ladder.evaluate(75, None, true, t0 + Duration::from_secs(6)),
            PressureLevel::L1Caution
        );
        assert_eq!(
            ladder.evaluate(60, None, true, t0 + Duration::from_secs(2)),
            PressureLevel::L1Caution
        );
        assert_eq!(
            ladder.evaluate(60, None, true, t0 + Duration::from_secs(6)),
            PressureLevel::L0Normal
        );
    }

    #[test]
    fn os_critical_escalates_to_l3_and_unrecovered_escalates_to_l4() {
        let ladder = PressureLadder::default();
        let t0 = Instant::now();
        assert_eq!(
            ladder.evaluate(70, Some(OsMemoryPressure::Critical), true, t0),
            PressureLevel::L3Severe
        );
        assert!(PressureLevel::L3Severe.user_notice().is_some());
        assert_eq!(
            ladder.evaluate(
                96,
                Some(OsMemoryPressure::Critical),
                false,
                t0 + Duration::from_secs(6),
            ),
            PressureLevel::L4Critical
        );
        assert!(PressureLevel::L4Critical.user_notice().is_some());
    }
}
