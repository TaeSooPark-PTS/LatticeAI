//! Local dates with a time, such as `2026-03-02T09:00`, as minutes.

/// Minutes since the first day of 1970.
pub fn minutes(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let form = bytes.len() == 16
        && bytes.iter().enumerate().all(|(place, byte)| match place {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T' || *byte == b' ',
            13 => *byte == b':',
            _ => byte.is_ascii_digit(),
        });
    if !form {
        return None;
    }
    let number = |from: usize, to: usize| text[from..to].parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute) = (number(11, 13)?, number(14, 16)?);
    if hour > 23 || minute > 59 || !(1..=12).contains(&month) {
        return None;
    }
    let days = days(year, month, day);
    (date(days) == (year, month, day)).then_some(days * 1_440 + hour * 60 + minute)
}

/// Days since the first day of 1970. Years begin in March here, so leap days come last.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

fn date(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    (year + era * 400 + i64::from(month <= 2), month, day)
}

pub fn text(minutes: i64) -> String {
    let (year, month, day) = date(minutes.div_euclid(1_440));
    let of_day = minutes.rem_euclid(1_440);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}",
        of_day / 60,
        of_day % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_there_and_back() {
        assert_eq!(minutes("1970-01-01T00:00"), Some(0));
        assert_eq!(minutes("2026-03-02 09:30"), Some(29_540_730));
        for date in ["2024-02-29T23:59", "2100-12-31T00:00", "1999-03-01T12:00"] {
            assert_eq!(minutes(date).map(text).as_deref(), Some(date));
        }
        for wrong in [
            "2026-02-29T00:00",
            "2026-13-01T00:00",
            "2026-01-01T24:00",
            "내일",
            "2026-1-1T00:000",
        ] {
            assert_eq!(minutes(wrong), None, "{wrong}");
        }
    }
}
