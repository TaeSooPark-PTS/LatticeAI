use std::time::{SystemTime, UNIX_EPOCH};

pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u32;
    (year + i64::from(month <= 2), month, day)
}

pub fn iso_seconds_for(secs: i64) -> String {
    let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
    let time_of_day = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        time_of_day / 3600,
        (time_of_day % 3600) / 60,
        time_of_day % 60,
    )
}

pub fn naive_local_secs(utc_secs: i64) -> Option<i64> {
    Some(utc_secs)
}

pub fn local_offset_for_naive_wall(_naive_secs: f64) -> f64 {
    0.0
}

pub fn unix_secs_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn naive_local_secs_now() -> i64 {
    let utc = unix_secs_now();
    naive_local_secs(utc).unwrap_or(utc)
}

pub fn now_iso() -> String {
    iso_seconds_for(naive_local_secs_now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_civil_calendar_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(iso_seconds_for(0), "1970-01-01T00:00:00");
        assert_eq!(iso_seconds_for(1_704_067_199), "2023-12-31T23:59:59");
    }

    #[test]
    fn the_clock_is_utc_canonical() {
        assert_eq!(naive_local_secs(42), Some(42));
        assert_eq!(local_offset_for_naive_wall(1.0), 0.0);
        assert_eq!(now_iso().len(), "1970-01-01T00:00:00".len());
    }
}
