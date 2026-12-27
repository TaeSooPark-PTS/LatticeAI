//! The calendar of the person in front of the app. Records keep UTC. Only what "today" means and
//! the days that people read follow this zone.

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::Timestamp;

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
            Self::System => {
                let known = utc.clamp(Timestamp::MIN.as_second(), Timestamp::MAX.as_second());
                match Timestamp::from_second(known) {
                    Ok(at) if utc.abs_diff(known) <= 2 * DAY as u64 => {
                        i64::from(TimeZone::system().to_offset(at).seconds())
                    }
                    _ => 0,
                }
            }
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
        if Date::strptime("%Y-%m-%d", stamp).is_ok() {
            return Some(format!("{stamp}T00:00:00"));
        }
        let utc = utc_of_stamp(&stamp.replacen(' ', "T", 1))?;
        Some(iso_seconds_for(utc + self.offset_at(utc)))
    }

    /// The day on the wall at a stored stamp.
    pub fn day_of_stamp(self, stamp: &str) -> Option<String> {
        self.wall_stamp(stamp)
            .and_then(|wall| wall.get(..10).map(str::to_string))
    }
}

/// The seconds in UTC of `YYYY-MM-DDTHH:MM:SS` with any fraction, and with `Z`, `+HH:MM` or
/// nothing at the end. Nothing means UTC.
fn utc_of_stamp(stamp: &str) -> Option<i64> {
    let (clock, ahead) = match stamp.strip_suffix(['Z', 'z']) {
        Some(clock) => (clock, Some(0)),
        None => match stamp
            .len()
            .checked_sub(6)
            .and_then(|at| stamp.split_at_checked(at))
            .and_then(|(clock, end)| Some((clock, seconds_ahead(end)?)))
        {
            Some((clock, ahead)) => (clock, Some(ahead)),
            None => (stamp, None),
        },
    };
    let clock = match clock.split_once('.') {
        Some((clock, digits)) => {
            let fraction = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
            fraction.then_some(clock)?
        }
        None => clock,
    };
    if ahead.is_some() && (clock.len() != "YYYY-MM-DDTHH:MM:SS".len() || clock.contains(' ')) {
        return None;
    }
    let clock = match ahead {
        Some(_) => clock.replacen('t', "T", 1),
        None => clock.to_string(),
    };
    let wall = DateTime::strptime("%Y-%m-%dT%H:%M:%S", clock).ok()?;
    let days = wall.date().duration_since(Date::constant(1970, 1, 1));
    let seconds = wall.time().duration_since(Time::midnight());
    Some(days.as_secs() + seconds.as_secs() - ahead.unwrap_or(0))
}

/// The seconds that `+HH:MM` or `-HH:MM` is ahead of UTC.
fn seconds_ahead(end: &str) -> Option<i64> {
    let (sign, clock) = match end.split_at_checked(1)? {
        ("+", clock) => (1, clock),
        ("-", clock) => (-1, clock),
        _ => return None,
    };
    let time = Time::strptime("%H:%M", clock).ok()?;
    Some(sign * (i64::from(time.hour()) * 3_600 + i64::from(time.minute()) * 60))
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

    /// The expected value comes from the version before 16.1.1, which used chrono.
    #[test]
    fn stamps_are_read_as_chrono_read_them() {
        let days = [
            "2026-12-24",
            "2024-02-29",
            "2023-02-29",
            "1969-12-31",
            "2026-1-5",
            "9999-12-31",
        ];
        let clocks = [
            "",
            "T00:00:00",
            " 23:59:60",
            "t08:30:00",
            "T24:00:00",
            "T9:05:07",
            "T08:30",
        ];
        let fractions = ["", ".5", ".123456789012", "."];
        let ends = [
            "",
            "Z",
            "z",
            "+00:00",
            "-00:00",
            "+09:00",
            "-05:30",
            "+23:59",
            "+24:00",
            "+0900",
            "+09",
            " Z",
            "+09:00[Asia/Seoul]",
        ];
        let mut read = 0;
        let mut seen = 0xcbf2_9ce4_8422_2325u64;
        for day in days {
            for clock in clocks {
                for fraction in fractions {
                    for end in ends {
                        let shown = SEOUL.wall_stamp(&format!("{day}{clock}{fraction}{end}"));
                        read += usize::from(shown.is_some());
                        for byte in shown.as_deref().unwrap_or("-").bytes() {
                            seen = (seen ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                        }
                    }
                }
            }
        }
        assert_eq!(
            (read, seen),
            (302, 0x6243_9488_2dad_9ab9),
            "{read} {seen:#x}"
        );
    }
}
