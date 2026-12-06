use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPath {
    Gateway,
    Direct,
}

impl CallPath {
    pub fn routed(routed: bool) -> Self {
        if routed {
            Self::Gateway
        } else {
            Self::Direct
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gateway => "gateway",
            Self::Direct => "direct",
        }
    }
}

#[derive(Debug, Default)]
pub struct GatewayCoverage {
    gateway: AtomicU64,
    direct: AtomicU64,
}

impl GatewayCoverage {
    pub fn record(&self, path: CallPath) {
        let counter = match path {
            CallPath::Gateway => &self.gateway,
            CallPath::Direct => &self.direct,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> CoverageSnapshot {
        CoverageSnapshot {
            gateway: self.gateway.load(Ordering::Relaxed),
            direct: self.direct.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CoverageSnapshot {
    pub gateway: u64,
    pub direct: u64,
}

impl CoverageSnapshot {
    pub fn total(self) -> u64 {
        self.gateway.saturating_add(self.direct)
    }

    pub fn count(self, path: CallPath) -> u64 {
        match path {
            CallPath::Gateway => self.gateway,
            CallPath::Direct => self.direct,
        }
    }

    pub fn pass_rate(self) -> Option<f64> {
        let total = self.total();
        (total > 0).then(|| self.gateway as f64 / total as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_count_each_path_and_report_the_pass_rate() {
        let coverage = GatewayCoverage::default();
        assert_eq!(coverage.snapshot().pass_rate(), None);
        coverage.record(CallPath::routed(true));
        coverage.record(CallPath::Gateway);
        coverage.record(CallPath::Gateway);
        coverage.record(CallPath::routed(false));
        let snapshot = coverage.snapshot();
        assert_eq!(
            snapshot,
            CoverageSnapshot {
                gateway: 3,
                direct: 1
            }
        );
        assert_eq!(snapshot.total(), 4);
        assert_eq!(snapshot.count(CallPath::Direct), 1);
        assert_eq!(snapshot.pass_rate(), Some(0.75));
        assert_eq!(CallPath::Gateway.label(), "gateway");
        assert_eq!(CallPath::Direct.label(), "direct");
    }

    #[test]
    fn saturated_counters_do_not_overflow_the_total() {
        let snapshot = CoverageSnapshot {
            gateway: u64::MAX,
            direct: 1,
        };
        assert_eq!(snapshot.total(), u64::MAX);
    }
}
