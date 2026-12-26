//! Adapts background work to the battery, the temperature and what the person is doing.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Once, OnceLock};
use std::time::Duration;

use lattice_sys::{PowerFacts, SystemEvents};
use serde::Serialize;
use tokio::sync::watch;

use crate::resource::class::WorkClass;
use crate::resource::cpu::CpuGovernor;
use crate::resource::pressure::PressureLevel;
use crate::resource::tasks::{self, TaskRegistry};
use crate::resource::timers::grid_wait;

/// How long nobody may have asked for anything before upkeep starts.
pub const IDLE_BEFORE_MAINTENANCE: Duration = Duration::from_secs(300);
const RECHECK: Duration = Duration::from_secs(30);
const DRAFT_SPEEDUP_ON_MAINS: f64 = 1.15;
const DRAFT_ENERGY_GAIN_ON_BATTERY: f64 = 1.10;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EcoState {
    #[default]
    Performance,
    Balanced,
    Battery,
    LowPower,
    ThermalSerious,
    ThermalCritical,
}

/// What each state allows. A rate of 0 pauses the stream, and a time of 0 unloads as soon as the
/// work ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EcoProfile {
    pub ambient_fps: u32,
    pub region_fps: u32,
    pub scene_fps: u32,
    #[serde(rename = "worker_idle_seconds", serialize_with = "whole_seconds")]
    pub worker_idle: Duration,
    #[serde(rename = "onnx_idle_seconds", serialize_with = "whole_seconds")]
    pub onnx_idle: Duration,
}

fn whole_seconds<S: serde::Serializer>(
    duration: &Duration,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_u64(duration.as_secs())
}

impl EcoState {
    /// Heat outranks the energy saver, which outranks the power source. A source or a temperature
    /// that the system does not report counts as mains power and cool.
    pub fn decide(facts: &PowerFacts) -> Self {
        match facts.thermal_state.as_deref() {
            Some("critical") => Self::ThermalCritical,
            Some("serious") => Self::ThermalSerious,
            _ if facts.low_power_mode == Some(true) => Self::LowPower,
            _ if facts.on_ac == Some(false) => Self::Battery,
            Some("fair") => Self::Balanced,
            _ => Self::Performance,
        }
    }

    pub fn profile(self) -> EcoProfile {
        let (ambient_fps, region_fps, scene_fps, worker, onnx) = match self {
            Self::Performance => (5, 30, 60, 30, 60),
            Self::Balanced => (2, 30, 30, 30, 60),
            Self::Battery => (0, 15, 15, 10, 20),
            Self::LowPower => (0, 10, 10, 0, 0),
            Self::ThermalSerious => (0, 5, 0, 0, 0),
            Self::ThermalCritical => (0, 0, 0, 0, 0),
        };
        EcoProfile {
            ambient_fps,
            region_fps,
            scene_fps,
            worker_idle: Duration::from_secs(worker),
            onnx_idle: Duration::from_secs(onnx),
        }
    }

    /// Whether fewer things should run at the same time.
    pub fn saves_energy(self) -> bool {
        self >= Self::Battery
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "performance",
            Self::Balanced => "balanced",
            Self::Battery => "battery",
            Self::LowPower => "low_power",
            Self::ThermalSerious => "thermal_serious",
            Self::ThermalCritical => "thermal_critical",
        }
    }
}

/// Measured effect of drafting on one model, against the same model without a draft.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DraftGain {
    pub speedup: Option<f64>,
    /// Energy per token without a draft divided by energy per token with it.
    pub energy: Option<f64>,
}

#[derive(Debug)]
pub struct EcoScheduler {
    state: watch::Sender<EcoState>,
    pressure: AtomicU8,
    memory: watch::Sender<u64>,
}

impl Default for EcoScheduler {
    fn default() -> Self {
        Self {
            state: watch::Sender::new(EcoState::default()),
            pressure: AtomicU8::new(PressureLevel::L0Normal as u8),
            memory: watch::Sender::new(0),
        }
    }
}

impl EcoScheduler {
    pub fn process() -> &'static EcoScheduler {
        static PROCESS: OnceLock<EcoScheduler> = OnceLock::new();
        PROCESS.get_or_init(Self::default)
    }

    pub fn state(&self) -> EcoState {
        *self.state.borrow()
    }

    pub fn profile(&self) -> EcoProfile {
        self.state().profile()
    }

    /// Follows changes of the state.
    pub fn subscribe(&self) -> watch::Receiver<EcoState> {
        self.state.subscribe()
    }

    /// Takes in a new reading and tells whether the state changed.
    pub fn observe(&self, facts: &PowerFacts, governor: &CpuGovernor) -> bool {
        let next = EcoState::decide(facts);
        governor.set_saving(next.saves_energy());
        self.state.send_if_modified(|state| {
            let changed = *state != next;
            *state = next;
            changed
        })
    }

    /// Reads the power source and the temperature now.
    pub fn refresh(&self) -> bool {
        self.observe(&lattice_sys::power(), CpuGovernor::process())
    }

    /// Changes whenever the system reports that memory ran short or recovered.
    pub fn memory_notices(&self) -> watch::Receiver<u64> {
        self.memory.subscribe()
    }

    /// Starts listening to the system once per process. Where the system sends no notices, the
    /// state follows [`EcoScheduler::refresh`] alone.
    pub fn follow_system(&'static self) {
        static STARTED: Once = Once::new();
        STARTED.call_once(|| {
            let follow = move || {
                self.refresh();
                let Some(mut events) = SystemEvents::open() else {
                    return;
                };
                while let Some(change) = events.wait() {
                    if change.power {
                        self.refresh();
                    }
                    if change.memory {
                        self.memory
                            .send_modify(|count| *count = count.wrapping_add(1));
                    }
                }
            };
            let _detached = tasks::spawn_thread("system_events", WorkClass::Realtime, follow);
        });
    }

    pub fn observe_pressure(&self, level: PressureLevel) {
        self.pressure.store(level as u8, Ordering::Release);
    }

    fn under_pressure(&self, level: PressureLevel) -> bool {
        self.pressure.load(Ordering::Acquire) >= level as u8
    }

    /// Whether upkeep may run after nobody asked for anything during `quiet`.
    pub fn maintenance_ok(&self, quiet: Duration) -> bool {
        self.state() == EcoState::Performance
            && quiet >= IDLE_BEFORE_MAINTENANCE
            && !self.under_pressure(PressureLevel::L1Caution)
    }

    /// Whether work that may turn out to be unneeded is allowed.
    pub fn speculation_ok(&self) -> bool {
        !self.state().saves_energy() && !self.under_pressure(PressureLevel::L1Caution)
    }

    /// Returns once upkeep may run.
    pub async fn maintenance_window(&self) {
        while !self.maintenance_ok(TaskRegistry::process().quiet_for()) {
            grid_wait(RECHECK).await;
        }
    }

    /// Returns once speculative work may run.
    pub async fn speculation_window(&self) {
        while !self.speculation_ok() {
            grid_wait(RECHECK).await;
        }
    }

    /// Whether to generate with a draft model.
    ///
    /// On mains power a draft that has not been measured yet may run, because that is how it gets
    /// measured. On battery only a measured saving counts.
    pub fn draft_ok(&self, gain: DraftGain) -> bool {
        if self.under_pressure(PressureLevel::L2Warning) {
            return false;
        }
        if self.state().saves_energy() {
            gain.energy
                .is_some_and(|gain| gain >= DRAFT_ENERGY_GAIN_ON_BATTERY)
        } else {
            gain.speedup
                .is_none_or(|speedup| speedup >= DRAFT_SPEEDUP_ON_MAINS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(on_ac: Option<bool>, saver: Option<bool>, thermal: Option<&str>) -> PowerFacts {
        PowerFacts {
            on_ac,
            low_power_mode: saver,
            thermal_state: thermal.map(str::to_owned),
        }
    }

    fn governor() -> CpuGovernor {
        CpuGovernor::from_topology(lattice_sys::CpuTopology {
            performance_cores: 8,
            efficiency_cores: 4,
            logical: 12,
        })
    }

    #[test]
    fn heat_outranks_the_saver_and_the_saver_outranks_the_source() {
        for (reading, expected) in [
            (facts(None, None, None), EcoState::Performance),
            (
                facts(Some(true), Some(false), Some("nominal")),
                EcoState::Performance,
            ),
            (
                facts(Some(true), Some(false), Some("fair")),
                EcoState::Balanced,
            ),
            (facts(Some(false), None, Some("fair")), EcoState::Battery),
            (facts(Some(true), Some(true), None), EcoState::LowPower),
            (
                facts(Some(true), Some(true), Some("serious")),
                EcoState::ThermalSerious,
            ),
            (
                facts(Some(false), None, Some("critical")),
                EcoState::ThermalCritical,
            ),
        ] {
            assert_eq!(EcoState::decide(&reading), expected, "{reading:?}");
        }
    }

    #[test]
    fn every_state_has_its_own_rates_and_times() {
        let states = [
            EcoState::Performance,
            EcoState::Balanced,
            EcoState::Battery,
            EcoState::LowPower,
            EcoState::ThermalSerious,
            EcoState::ThermalCritical,
        ];
        let profiles = states.map(EcoState::profile);
        assert_eq!(
            profiles.map(|profile| profile.ambient_fps),
            [5, 2, 0, 0, 0, 0]
        );
        assert_eq!(
            profiles.map(|profile| profile.region_fps),
            [30, 30, 15, 10, 5, 0]
        );
        assert_eq!(
            profiles.map(|profile| profile.scene_fps),
            [60, 30, 15, 10, 0, 0]
        );
        assert_eq!(
            profiles.map(|profile| profile.worker_idle.as_secs()),
            [30, 30, 10, 0, 0, 0]
        );
        assert_eq!(
            profiles.map(|profile| profile.onnx_idle.as_secs()),
            [60, 60, 20, 0, 0, 0]
        );
    }

    #[test]
    fn a_change_reaches_followers_once() {
        let eco = EcoScheduler::default();
        let governor = governor();
        let mut states = eco.subscribe();
        assert!(!eco.observe(&facts(Some(true), None, None), &governor));
        assert!(!states.has_changed().unwrap());
        assert!(eco.observe(&facts(Some(false), None, None), &governor));
        assert_eq!(*states.borrow_and_update(), EcoState::Battery);
        assert!(!eco.observe(&facts(Some(false), None, None), &governor));
        assert!(!states.has_changed().unwrap());
    }

    #[test]
    fn upkeep_needs_mains_power_quiet_a_cool_machine_and_free_memory() {
        let eco = EcoScheduler::default();
        let governor = governor();
        assert!(eco.maintenance_ok(IDLE_BEFORE_MAINTENANCE));
        assert!(!eco.maintenance_ok(IDLE_BEFORE_MAINTENANCE - Duration::from_secs(1)));
        eco.observe_pressure(PressureLevel::L1Caution);
        assert!(!eco.maintenance_ok(IDLE_BEFORE_MAINTENANCE));
        assert!(!eco.speculation_ok());
        eco.observe_pressure(PressureLevel::L0Normal);
        for reading in [
            facts(Some(false), None, None),
            facts(Some(true), None, Some("fair")),
        ] {
            eco.observe(&reading, &governor);
            assert!(!eco.maintenance_ok(IDLE_BEFORE_MAINTENANCE));
        }
    }

    #[test]
    fn a_draft_must_earn_its_place() {
        let eco = EcoScheduler::default();
        let governor = governor();
        let gain = |speedup, energy| DraftGain { speedup, energy };
        assert!(eco.draft_ok(DraftGain::default()));
        assert!(eco.draft_ok(gain(Some(1.15), None)));
        assert!(!eco.draft_ok(gain(Some(1.14), Some(2.0))));
        eco.observe(&facts(Some(false), None, None), &governor);
        assert!(!eco.draft_ok(DraftGain::default()));
        assert!(!eco.draft_ok(gain(Some(2.0), Some(1.09))));
        assert!(eco.draft_ok(gain(None, Some(1.10))));
        eco.observe_pressure(PressureLevel::L2Warning);
        assert!(!eco.draft_ok(gain(Some(2.0), Some(2.0))));
    }
}
