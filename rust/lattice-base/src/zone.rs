//! The calendar of the person in front of the app. Records keep UTC. Only what "today" means and
//! the days that people read follow this zone.

use chrono::{DateTime, Local, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone};

use crate::pytime::{civil_from_days, iso_seconds_for};

const DAY: i64 = 86_400;

/// How far the wall clock of a person is ahead of UTC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Zone {
    /// The time zone that the computer is set to, with its summer time.
    #[default]
    System,
    /// Always so many seconds ahead of UTC.
    Fixed(i64),
}

impl Zone {
    pub const UTC: Self = Self::Fixed(0);

    /// Seconds that the wall clock is ahead at a time in UTC.
    pub fn offset_at(self, utc: i64) -> i64 {
        match self {
            Self::Fixed(offset) => offset,
            Self::System => match Local.timestamp_opt(utc, 0) {
                LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => {
                    i64::from(at.offset().fix().local_minus_utc())
                }
                LocalResult::None => 0,
            },
        }
    }

    /// The seconds that the wall clock shows, counted as if it kept UTC.
    pub fn wall_of(self, utc: f64) -> f64 {
        utc + self.offset_at(utc.floor() as i64) as f64
    }

    /// The time in UTC at which the wall clock shows `wall`.
    pub fn utc_of(self, wall: f64) -> f64 {
        let guess = self.offset_at(wall.floor() as i64);
        let nearer = wall - guess as f64;
        wall - self.offset_at(nearer.floor() as i64) as f64
    }

    /// The day on the wall, as `YYYY-MM-DD`, at a time in UTC.
    pub fn day_of(self, utc: i64) -> String {
        let (year, month, day) = civil_from_days((utc + self.offset_at(utc)).div_euclid(DAY));
        format!("{year:04}-{month:02}-{day:02}")
    }

    /// What the wall clock showed at a stored stamp, as `YYYY-MM-DDTHH:MM:SS`. A stamp without a
    /// time names a day and is not moved. `None` when it is not a stamp.
    pub fn wall_stamp(self, stamp: &str) -> Option<String> {
        let stamp = stamp.trim();
        if NaiveDate::parse_from_str(stamp, "%Y-%m-%d").is_ok() {
            return Some(format!("{stamp}T00:00:00"));
        }
        let spelled = stamp.replacen(' ', "T", 1);
        let utc = match DateTime::parse_from_rfc3339(&spelled) {
            Ok(at) => at.timestamp(),
            Err(_) => NaiveDateTime::parse_from_str(&spelled, "%Y-%m-%dT%H:%M:%S%.f")
                .ok()?
                .and_utc()
                .timestamp(),
        };
        Some(iso_seconds_for(utc + self.offset_at(utc)))
    }

    /// The day on the wall at a stored stamp.
    pub fn day_of_stamp(self, stamp: &str) -> Option<String> {
        self.wall_stamp(stamp)
            .and_then(|wall| wall.get(..10).map(str::to_string))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEOUL: Zone = Zone::Fixed(9 * 3_600);
    const NEW_YORK: Zone = Zone::Fixed(-5 * 3_600);

    #[test]
    fn the_day_changes_at_midnight_on_the_wall() {
        let before = 1_798_210_799;
        assert_eq!(iso_seconds_for(before), "2026-12-25T14:59:59");
        assert_eq!(SEOUL.day_of(before), "2026-12-25");
        assert_eq!(SEOUL.day_of(before + 1), "2026-12-26");
        assert_eq!(NEW_YORK.day_of(before), "2026-12-25");
        assert_eq!(Zone::UTC.day_of(before + 1), "2026-12-25");
    }

    #[test]
    fn a_stored_stamp_is_shown_on_the_wall_and_a_day_stays_that_day() {
        let shown = |stamp| SEOUL.wall_stamp(stamp);
        assert_eq!(
            shown("2026-12-24T23:30:00").as_deref(),
            Some("2026-12-25T08:30:00")
        );
        assert_eq!(
            shown("2026-12-24T23:30:00.5Z").as_deref(),
            Some("2026-12-25T08:30:00")
        );
        assert_eq!(
            shown("2026-12-24T23:30:00+00:00").as_deref(),
            Some("2026-12-25T08:30:00")
        );
        assert_eq!(
            shown("2026-12-25T08:30:00+09:00").as_deref(),
            Some("2026-12-25T08:30:00")
        );
        assert_eq!(
            NEW_YORK.day_of_stamp("2026-12-25").as_deref(),
            Some("2026-12-25")
        );
        assert_eq!(shown("어제"), None);
    }

    #[test]
    fn the_zone_of_the_computer_goes_there_and_back() {
        for month in 0..24 {
            let utc = 1_767_225_600.0 + f64::from(month) * 30.5 * 86_400.0;
            let offset = Zone::System.offset_at(utc as i64);
            assert!(offset.abs() <= 14 * 3_600 && offset % 60 == 0, "{offset}");
            assert_eq!(Zone::System.utc_of(Zone::System.wall_of(utc)), utc);
        }
    }
}
