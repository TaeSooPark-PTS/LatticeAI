use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub trait Clock: Send + Sync + std::fmt::Debug {
    fn now_iso(&self) -> String;
    fn unix_time(&self) -> f64;
    fn pid(&self) -> u32;
    fn perf_counter(&self) -> f64;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_iso(&self) -> String {
        iso_seconds_for(naive_local_secs_now())
    }

    fn unix_time(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn pid(&self) -> u32 {
        std::process::id()
    }

    fn perf_counter(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_secs_f64())
            .unwrap_or(0.0)
    }
}

#[derive(Debug)]
pub struct FrozenClock {
    now: String,
    times: Mutex<std::collections::VecDeque<f64>>,
    last_time: Mutex<f64>,
    pid: u32,
    perf: f64,
}

impl FrozenClock {
    pub fn new(now: impl Into<String>, times: Vec<f64>, pid: u32, perf: f64) -> Self {
        Self {
            now: now.into(),
            last_time: Mutex::new(times.last().copied().unwrap_or(0.0)),
            times: Mutex::new(times.into_iter().collect()),
            pid,
            perf,
        }
    }
}

impl Clock for FrozenClock {
    fn now_iso(&self) -> String {
        self.now.clone()
    }

    fn unix_time(&self) -> f64 {
        let mut queue = self.times.lock().expect("frozen clock queue poisoned");
        match queue.pop_front() {
            Some(value) => {
                *self.last_time.lock().expect("frozen clock tail poisoned") = value;
                value
            }
            None => *self.last_time.lock().expect("frozen clock tail poisoned"),
        }
    }

    fn pid(&self) -> u32 {
        self.pid
    }

    fn perf_counter(&self) -> f64 {
        self.perf
    }
}

pub fn iso_seconds_for(secs: i64) -> String {
    lattice_pycompat::pytime::iso_seconds_for(secs)
}

fn naive_local_secs_now() -> i64 {
    lattice_pycompat::pytime::naive_local_secs_now()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalWallParts {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub gmtoff: i64,
}

pub fn local_wall_parts(utc_secs: i64) -> Option<LocalWallParts> {
    let (year, month, day) = civil_from_days(utc_secs.div_euclid(86_400));
    let time_of_day = utc_secs.rem_euclid(86_400);
    let year = i32::try_from(year).ok()?;
    Some(LocalWallParts {
        year,
        month,
        day,
        hour: (time_of_day / 3600) as u32,
        minute: ((time_of_day % 3600) / 60) as u32,
        second: (time_of_day % 60) as u32,
        gmtoff: 0,
    })
}

pub fn local_iso_for(utc_secs: i64) -> Option<String> {
    let parts = local_wall_parts(utc_secs)?;
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        parts.year, parts.month, parts.day, parts.hour, parts.minute, parts.second
    ))
}

pub fn rfc3339_utc_for(utc_secs: i64) -> String {
    format!("{}Z", iso_seconds_for(utc_secs))
}

pub fn naive_local_secs(utc_secs: i64) -> Option<i64> {
    lattice_pycompat::pytime::naive_local_secs(utc_secs)
}

pub fn local_offset_for_naive_wall(naive_secs: f64) -> f64 {
    lattice_pycompat::pytime::local_offset_for_naive_wall(naive_secs)
}

pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    lattice_pycompat::pytime::civil_from_days(days)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_seconds_matches_pythons_isoformat() {
        assert_eq!(iso_seconds_for(1_785_542_400), "2026-08-01T00:00:00");
        assert_eq!(iso_seconds_for(1_785_931_200), "2026-08-05T12:00:00");
        assert_eq!(iso_seconds_for(0), "1970-01-01T00:00:00");
    }

    #[test]
    fn frozen_clock_walks_its_recorded_sequence_then_holds() {
        let clock = FrozenClock::new("2026-08-01T12:00:00", vec![1.0, 2.0], 7, 0.0);
        assert_eq!(clock.unix_time(), 1.0);
        assert_eq!(clock.unix_time(), 2.0);
        assert_eq!(clock.unix_time(), 2.0);
        assert_eq!(clock.now_iso(), "2026-08-01T12:00:00");
        assert_eq!(clock.pid(), 7);
        assert_eq!(clock.perf_counter(), 0.0);
    }

    #[test]
    fn the_system_clock_answers_all_four_readings() {
        let clock = SystemClock;
        assert_eq!(clock.now_iso().len(), 19);
        assert!(clock.unix_time() > 1_600_000_000.0);
        assert!(clock.pid() > 0);
        assert!(clock.perf_counter() > 0.0);
    }

    #[test]
    fn system_clock_and_wall_parts_are_utc_canonical() {
        let utc_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_secs() as i64;
        let parts = local_wall_parts(utc_secs).expect("utc parts");
        assert_eq!(parts.gmtoff, 0);
        assert_eq!(local_offset_for_naive_wall(utc_secs as f64), 0.0);
        assert_eq!(naive_local_secs(utc_secs), Some(utc_secs));

        let iso = local_iso_for(utc_secs).expect("utc iso");
        assert_eq!(iso, iso_seconds_for(utc_secs));
        assert_eq!(rfc3339_utc_for(utc_secs), format!("{iso}Z"));

        let now_stamp = SystemClock.now_iso();
        let candidates: Vec<String> = (-2..=2)
            .map(|delta| iso_seconds_for(utc_secs + delta))
            .collect();
        assert!(
            candidates.contains(&now_stamp),
            "expected SystemClock::now_iso() ({now_stamp}) within ±2s of UTC ({iso})"
        );
    }
}
