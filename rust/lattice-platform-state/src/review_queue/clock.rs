use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format_unix_naive(secs)
}

fn format_unix_naive(secs: u64) -> String {
    let days = secs / 86400;
    let rem = secs % 86400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let (year, month, day) = civil_from_days(days as i64);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}")
}

fn civil_from_days(mut days: i64) -> (i32, u32, u32) {
    days += 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let doe = (days - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

pub struct ParsedIso {
    pub utc_secs: i64,
}

pub fn parse_iso(value: &str) -> Option<ParsedIso> {
    if value.is_empty() {
        return None;
    }
    let (core, offset, _aware) = split_offset(value);
    let (date, time) = core.split_once('T').or_else(|| core.split_once(' '))?;
    let mut d = date.split('-');
    let year: i32 = d.next()?.parse().ok()?;
    let month: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let mut t = time.split(':');
    let hour: u32 = t.next()?.parse().ok()?;
    let min: u32 = t.next()?.parse().ok()?;
    let sec_s = t.next().unwrap_or("0");
    let sec: u32 = sec_s.split('.').next().unwrap_or("0").parse().ok()?;
    let naive_secs = ymd_hms_to_secs(year, month, day, hour, min, sec);
    Some(ParsedIso {
        utc_secs: naive_secs - offset,
    })
}

fn split_offset(value: &str) -> (&str, i64, bool) {
    if let Some(core) = value.strip_suffix('Z').or_else(|| value.strip_suffix('z')) {
        return (core, 0, true);
    }
    let sign_at = value
        .rfind('+')
        .map(|idx| (idx, 1i64))
        .or_else(|| value.rfind('-').filter(|idx| *idx > 9).map(|idx| (idx, -1)));
    let Some((idx, sign)) = sign_at else {
        return (value, 0, false);
    };
    let (core, raw) = value.split_at(idx);
    let digits: String = raw[1..].chars().filter(char::is_ascii_digit).collect();
    let part =
        |range: std::ops::Range<usize>| digits.get(range).and_then(|text| text.parse::<i64>().ok());
    let offset = match digits.len() {
        1 | 2 => digits.parse::<i64>().ok().map(|hours| hours * 3600),
        4 | 6 => match (part(0..2), part(2..4)) {
            (Some(hours), Some(minutes)) => {
                Some(hours * 3600 + minutes * 60 + part(4..6).unwrap_or(0))
            }
            _ => None,
        },
        _ => None,
    };
    (core, sign * offset.unwrap_or(0), offset.is_some())
}

fn ymd_hms_to_secs(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> i64 {
    let days = days_from_civil(year, month, day);
    days * 86400 + i64::from(hour) * 3600 + i64::from(min) * 60 + i64::from(sec)
}

fn days_from_civil(mut year: i32, month: u32, day: u32) -> i64 {
    if month <= 2 {
        year -= 1;
    }
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = (year - era * 400) as u32;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    i64::from(era) * 146_097 + i64::from(doe) - 719_468
}

pub fn naive_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn json_hash(value: &Value) -> String {
    let payload = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
    lattice_base::runtime::sha256_text(&payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> ParsedIso {
        parse_iso(text).unwrap_or_else(|| panic!("{text} must parse"))
    }

    fn offset_secs(text: &str) -> i64 {
        split_offset(text).1
    }

    fn aware(text: &str) -> bool {
        split_offset(text).2
    }

    #[test]
    fn a_naive_stamp_reads_as_itself_in_both_readings() {
        let value = parsed("2099-01-01T00:00:00");
        assert!(!aware("2099-01-01T00:00:00"));
        assert_eq!(offset_secs("2099-01-01T00:00:00"), 0);
        assert_eq!(value.utc_secs, 4_070_908_800);
        assert_eq!(parsed("2099-01-01 00:00:00.500").utc_secs, 4_070_908_800);
        assert_eq!(parsed("2099-01-01T00:00").utc_secs, 4_070_908_800);
    }

    #[test]
    fn an_offset_is_removed_from_the_wall_clock_to_give_the_instant() {
        let utc = parsed("2099-01-01T00:00:00+00:00");
        assert!(aware("2099-01-01T00:00:00+00:00"));
        assert_eq!(utc.utc_secs, 4_070_908_800);
        assert_eq!(offset_secs("2099-01-01T00:00:00+00:00"), 0);

        for text in [
            "2099-01-01T09:00:00+09:00",
            "2099-01-01T09:00:00+0900",
            "2098-12-31T19:00:00-05:00",
        ] {
            let value = parsed(text);
            assert!(aware(text), "{text}");
            assert_eq!(value.utc_secs, 4_070_908_800, "{text}");
            assert_ne!(offset_secs(text), 0, "{text}");
        }

        for text in ["2099-01-01T00:00:00Z", "2099-01-01T00:00:00z"] {
            let value = parsed(text);
            assert!(aware(text), "{text}");
            assert_eq!(value.utc_secs, 4_070_908_800, "{text}");
        }
        assert_eq!(parsed("2099-01-01T00:00:30+000030").utc_secs, 4_070_908_800);
        assert_eq!(parsed("2099-01-01T09:00:00+09").utc_secs, 4_070_908_800);
    }

    #[test]
    fn an_unreadable_offset_leaves_the_wall_clock_alone_and_junk_does_not_parse() {
        assert_eq!(parsed("2099-01-01T00:00:00+09000").utc_secs, 4_070_908_800);
        assert_eq!(offset_secs("2099-01-01T00:00:00+09000"), 0);
        assert!(!aware("2099-01-01T00:00:00+09000"));
        assert!(parse_iso("").is_none());
        assert!(parse_iso("next tuesday").is_none());
        assert!(parse_iso("2099-01-01").is_none());
        assert!(parse_iso("2099-13-XXT00:00:00").is_none());
    }
}
