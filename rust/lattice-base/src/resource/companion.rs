//! Admission arithmetic for models and their companions.
//!
//! A release only frees budget for the part an independent measurement
//! confirms; what the owner merely claims stays charged as pending.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lattice_sys::clock::process_started;
use serde::{Deserialize, Serialize};

pub const MIB: u64 = 1024 * 1024;
const SETTLE_AFTER: Duration = Duration::from_secs(15);

/// Memory in each pool a model can occupy, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceVector {
    pub ram: u64,
    pub vram: u64,
    pub pinned: u64,
    pub scratch: u64,
}

impl ResourceVector {
    pub const fn ram(bytes: u64) -> Self {
        Self {
            ram: bytes,
            vram: 0,
            pinned: 0,
            scratch: 0,
        }
    }

    fn zip(self, other: Self, op: fn(u64, u64) -> u64) -> Self {
        Self {
            ram: op(self.ram, other.ram),
            vram: op(self.vram, other.vram),
            pinned: op(self.pinned, other.pinned),
            scratch: op(self.scratch, other.scratch),
        }
    }

    pub fn plus(self, other: Self) -> Self {
        self.zip(other, u64::saturating_add)
    }

    pub fn minus(self, other: Self) -> Self {
        self.zip(other, u64::saturating_sub)
    }

    pub fn at_most(self, other: Self) -> Self {
        self.zip(other, u64::min)
    }

    pub fn is_zero(self) -> bool {
        self == Self::default()
    }

    pub fn total(self) -> u64 {
        self.ram
            .saturating_add(self.vram)
            .saturating_add(self.pinned)
            .saturating_add(self.scratch)
    }
}

/// One process, told apart from a later one that reuses its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub started: u64,
}

impl ProcessIdentity {
    pub fn of(pid: u32) -> Option<Self> {
        process_started(pid).map(|started| Self { pid, started })
    }

    pub fn has_exited(&self) -> bool {
        process_started(self.pid) != Some(self.started)
    }
}

/// What shows that released memory really came back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReclaimEvidence {
    ProcessExit {
        process: ProcessIdentity,
        exclusive: ResourceVector,
    },
    FootprintDelta {
        before: ResourceVector,
        after: ResourceVector,
    },
    DeviceAllocationReleased {
        bytes: u64,
    },
    Unconfirmed,
}

/// A release as its owner claims it and as the evidence supports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReclaimReceipt {
    claimed: ResourceVector,
    confirmed: ResourceVector,
    evidence: ReclaimEvidence,
}

impl ReclaimReceipt {
    pub fn new(claimed: ResourceVector, evidence: ReclaimEvidence) -> Self {
        let shown = match evidence {
            ReclaimEvidence::ProcessExit { process, exclusive } if process.has_exited() => {
                exclusive
            }
            ReclaimEvidence::FootprintDelta { before, after } => before.minus(after),
            ReclaimEvidence::DeviceAllocationReleased { bytes } => ResourceVector {
                vram: bytes,
                ..ResourceVector::default()
            },
            ReclaimEvidence::ProcessExit { .. } | ReclaimEvidence::Unconfirmed => {
                ResourceVector::default()
            }
        };
        Self {
            claimed,
            confirmed: shown.at_most(claimed),
            evidence,
        }
    }

    pub fn claimed(&self) -> ResourceVector {
        self.claimed
    }

    pub fn confirmed(&self) -> ResourceVector {
        self.confirmed
    }

    pub fn evidence(&self) -> ReclaimEvidence {
        self.evidence
    }
}

#[derive(Debug, Clone, Copy)]
struct Release {
    confirmed: ResourceVector,
    since: Instant,
}

#[derive(Debug, Clone, Copy)]
struct Charge {
    granted: ResourceVector,
    release: Option<Release>,
}

impl Charge {
    fn accounted(&self) -> ResourceVector {
        self.release.map_or(self.granted, |release| {
            self.granted.minus(release.confirmed)
        })
    }
}

/// Every pool must hold a request at once, or nothing is charged.
#[derive(Debug, Clone)]
pub struct CompanionBudgetV2<K: Ord> {
    limit: ResourceVector,
    charges: BTreeMap<K, Charge>,
}

impl<K: Ord + Clone> CompanionBudgetV2<K> {
    pub fn new(budget: ResourceVector, emergency_reserve: ResourceVector) -> Self {
        Self {
            limit: budget.minus(emergency_reserve),
            charges: BTreeMap::new(),
        }
    }

    pub fn limit(&self) -> ResourceVector {
        self.limit
    }

    pub fn accounted(&self) -> ResourceVector {
        self.charges
            .values()
            .fold(ResourceVector::default(), |sum, charge| {
                sum.plus(charge.accounted())
            })
    }

    pub fn available(&self) -> ResourceVector {
        self.limit.minus(self.accounted())
    }

    pub fn holds(&self, key: &K) -> bool {
        self.charges.contains_key(key)
    }

    /// Bytes still missing in each pool before `request` fits.
    pub fn shortfall(&self, request: ResourceVector) -> ResourceVector {
        request.minus(self.available())
    }

    /// Charges `request` under `key`, or reports what is missing.
    pub fn admit(&mut self, key: K, request: ResourceVector) -> Result<(), ResourceVector> {
        let missing = self.shortfall(request);
        if !missing.is_zero() {
            return Err(missing);
        }
        self.charges.insert(
            key,
            Charge {
                granted: request,
                release: None,
            },
        );
        Ok(())
    }

    /// Marks a charge as being released. It stays accounted until confirmed.
    pub fn begin_release(&mut self, key: &K, now: Instant) -> Option<ResourceVector> {
        let charge = self.charges.get_mut(key)?;
        charge.release.get_or_insert(Release {
            confirmed: ResourceVector::default(),
            since: now,
        });
        Some(charge.granted)
    }

    /// Frees what the receipt confirms and returns what that newly freed. The
    /// highest confirmation counts, so measuring one release twice frees
    /// nothing extra.
    pub fn confirm(&mut self, key: &K, receipt: &ReclaimReceipt) -> ResourceVector {
        let Some(charge) = self.charges.get_mut(key) else {
            return ResourceVector::default();
        };
        let held = charge.accounted();
        let Some(release) = charge.release.as_mut() else {
            return ResourceVector::default();
        };
        release.confirmed = release
            .confirmed
            .zip(receipt.confirmed(), u64::max)
            .at_most(charge.granted);
        let left = charge.accounted();
        if left.is_zero() {
            self.charges.remove(key);
        }
        held.minus(left)
    }

    /// The owner is in use again, so its whole charge counts.
    pub fn revive(&mut self, key: &K) {
        if let Some(charge) = self.charges.get_mut(key) {
            charge.release = None;
        }
    }

    /// Drops a charge whose memory was never allocated.
    pub fn cancel(&mut self, key: &K) -> bool {
        self.charges.remove(key).is_some()
    }

    pub fn releasing(&self) -> Vec<(K, ResourceVector)> {
        self.charges
            .iter()
            .filter(|(_, charge)| charge.release.is_some())
            .map(|(key, charge)| (key.clone(), charge.granted))
            .collect()
    }

    /// Charges are load estimates. Once most of one was measured as freed and
    /// 15 seconds passed, the rest was estimate and never memory.
    pub fn settle(&mut self, now: Instant) {
        self.charges.retain(|_, charge| {
            !charge.release.is_some_and(|release| {
                release.confirmed.total().saturating_mul(2) >= charge.granted.total()
                    && now.saturating_duration_since(release.since) >= SETTLE_AFTER
            })
        });
    }
}

/// Memory as the operating system reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemorySample {
    pub process_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
}

impl MemorySample {
    /// This baseline after `credited` bytes were counted for another release,
    /// so the same bytes are never counted twice.
    pub fn without(&self, credited: u64) -> Self {
        Self {
            process_bytes: self
                .process_bytes
                .map(|bytes| bytes.saturating_sub(credited)),
            available_bytes: self
                .available_bytes
                .map(|bytes| bytes.saturating_add(credited)),
        }
    }

    /// Bytes that came back since this sample, as a receipt for `claimed`.
    pub fn receipt(&self, after: &Self, claimed: ResourceVector) -> ReclaimReceipt {
        let process = self
            .process_bytes
            .zip(after.process_bytes)
            .map_or(0, |(before, after)| before.saturating_sub(after));
        let host = after
            .available_bytes
            .zip(self.available_bytes)
            .map_or(0, |(after, before)| after.saturating_sub(before));
        let freed = process.max(host);
        if freed == 0 {
            return ReclaimReceipt::new(claimed, ReclaimEvidence::Unconfirmed);
        }
        ReclaimReceipt::new(
            claimed,
            ReclaimEvidence::FootprintDelta {
                before: ResourceVector::ram(freed),
                after: ResourceVector::default(),
            },
        )
    }
}

pub trait MemoryProbe: Send + Sync {
    fn sample(&self) -> MemorySample;
}

/// Reads this process and the host from the operating system.
#[derive(Debug, Clone, Copy, Default)]
pub struct HostMemoryProbe;

impl MemoryProbe for HostMemoryProbe {
    fn sample(&self) -> MemorySample {
        MemorySample {
            process_bytes: lattice_sys::current_process_memory().map(|sample| sample.bytes),
            available_bytes: lattice_sys::memory().available,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mib(value: u64) -> ResourceVector {
        ResourceVector::ram(value * MIB)
    }

    fn delta(freed: u64) -> ReclaimReceipt {
        ReclaimReceipt::new(
            mib(2_048),
            ReclaimEvidence::FootprintDelta {
                before: mib(4_096),
                after: mib(4_096 - freed),
            },
        )
    }

    #[test]
    fn a_32_gib_machine_at_its_limit_admits_only_against_confirmed_bytes() {
        let now = Instant::now();
        let full = || {
            let mut budget = CompanionBudgetV2::new(mib(21_519), mib(512));
            budget.admit("chat", mib(17_920)).expect("chat");
            budget.admit("companion", mib(2_560)).expect("companion");
            budget.begin_release(&"companion", now).expect("release");
            budget
        };
        assert_eq!(full().available(), mib(527));
        assert_eq!(full().shortfall(mib(1_024)), mib(497));

        let mut claimed_only = full();
        claimed_only.confirm(
            &"companion",
            &ReclaimReceipt::new(mib(2_048), ReclaimEvidence::Unconfirmed),
        );
        assert_eq!(claimed_only.admit("next", mib(1_024)), Err(mib(497)));

        let mut short = full();
        short.confirm(&"companion", &delta(496));
        assert_eq!(short.admit("next", mib(1_024)), Err(mib(1)));

        let mut enough = full();
        enough.confirm(&"companion", &delta(497));
        assert_eq!(enough.admit("next", mib(1_024)), Ok(()));
        assert!(enough.available().is_zero());
    }

    #[test]
    fn a_discrete_gpu_request_needs_every_pool_at_once() {
        let limit = ResourceVector {
            ram: 8 * MIB,
            vram: 4 * MIB,
            pinned: MIB,
            scratch: 2 * MIB,
        };
        let mut budget = CompanionBudgetV2::new(limit, ResourceVector::default());
        let request = ResourceVector {
            ram: MIB,
            vram: 5 * MIB,
            pinned: 0,
            scratch: 0,
        };
        let missing = budget.admit(1, request).expect_err("video memory is short");
        assert_eq!((missing.ram, missing.vram), (0, MIB));
        assert!(budget.accounted().is_zero());
        assert_eq!(
            budget.admit(
                1,
                ResourceVector {
                    vram: 4 * MIB,
                    ..request
                }
            ),
            Ok(())
        );
        budget.begin_release(&1, Instant::now());
        budget.confirm(
            &1,
            &ReclaimReceipt::new(
                request,
                ReclaimEvidence::DeviceAllocationReleased { bytes: 3 * MIB },
            ),
        );
        assert_eq!(budget.available().vram, 3 * MIB);
    }

    #[test]
    fn a_receipt_never_exceeds_the_claim_and_repeats_free_nothing() {
        let receipt = ReclaimReceipt::new(
            mib(10),
            ReclaimEvidence::FootprintDelta {
                before: mib(100),
                after: mib(20),
            },
        );
        assert_eq!(receipt.confirmed(), mib(10));
        let mut budget = CompanionBudgetV2::new(mib(100), ResourceVector::default());
        budget.admit("a", mib(60)).expect("a");
        budget.confirm(&"a", &receipt);
        assert_eq!(budget.accounted(), mib(60), "nothing was being released");
        budget.begin_release(&"a", Instant::now());
        budget.confirm(&"a", &receipt);
        budget.confirm(&"a", &receipt);
        assert_eq!(budget.accounted(), mib(50));
        budget.revive(&"a");
        assert_eq!(budget.accounted(), mib(60));
    }

    #[test]
    fn only_a_mostly_confirmed_release_settles_after_the_quiet_period() {
        let start = Instant::now();
        let later = start + SETTLE_AFTER;
        let mut budget = CompanionBudgetV2::new(mib(100), ResourceVector::default());
        budget.admit("measured", mib(20)).expect("measured");
        budget.admit("silent", mib(20)).expect("silent");
        for key in ["measured", "silent"] {
            budget.begin_release(&key, start);
        }
        budget.confirm(&"measured", &delta(12));
        budget.settle(start + Duration::from_secs(1));
        assert_eq!(budget.accounted(), mib(28));
        budget.settle(later);
        assert_eq!(budget.accounted(), mib(20));
        assert!(budget.holds(&"silent"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_counts_as_released_only_after_it_is_gone() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("sleep");
        let process = ProcessIdentity::of(child.id()).expect("identity");
        let evidence = ReclaimEvidence::ProcessExit {
            process,
            exclusive: mib(64),
        };
        assert!(ReclaimReceipt::new(mib(64), evidence).confirmed().is_zero());
        child.kill().expect("kill");
        child.wait().expect("wait");
        assert_eq!(ReclaimReceipt::new(mib(64), evidence).confirmed(), mib(64));
    }

    #[test]
    fn the_host_probe_reads_real_memory() {
        let sample = HostMemoryProbe.sample();
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert!(sample.process_bytes.is_some_and(|bytes| bytes > 0));
            assert!(sample.available_bytes.is_some_and(|bytes| bytes > 0));
        }
        assert!(sample.receipt(&sample, mib(1)).confirmed().is_zero());
    }
}
