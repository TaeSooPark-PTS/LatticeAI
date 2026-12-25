use lattice_base::zone::Zone;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Naive {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub micro: u32,
}

impl Naive {
    pub fn date_iso(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn iso_seconds(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// The day on the wall of a person at this moment in UTC.
    pub fn day_in(&self, zone: Zone) -> String {
        zone.day_of(self.epoch_secs())
    }

    fn epoch_secs(&self) -> i64 {
        days_from_civil(self.year as i64, self.month, self.day) * 86_400
            + self.hour as i64 * 3_600
            + self.minute as i64 * 60
            + self.second as i64
    }

    fn from_epoch_utc(secs: i64, micro: u32) -> Self {
        let days = secs.div_euclid(86_400);
        let rest = secs.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        Self {
            year: year as i32,
            month,
            day,
            hour: (rest / 3_600) as u32,
            minute: ((rest % 3_600) / 60) as u32,
            second: (rest % 60) as u32,
            micro,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub naive: Naive,
    pub offset_secs: Option<i32>,
}

pub fn parse_iso(value: &str) -> Option<Parsed> {
    if value.is_empty() {
        return None;
    }
    fromisoformat(value)
}

pub fn local(parsed: Parsed) -> Naive {
    let Some(offset) = parsed.offset_secs else {
        return parsed.naive;
    };
    let utc = parsed.naive.epoch_secs() - offset as i64;
    let fields = system_local(utc).unwrap_or_else(|| Naive::from_epoch_utc(utc, 0));
    Naive {
        micro: parsed.naive.micro,
        ..fields
    }
}

pub fn moment(value: &str) -> Option<Naive> {
    parse_iso(strip(value).as_str()).map(local)
}

/// The day on the wall of a person at a stored stamp. A stamp without a time is that day.
pub fn day_of(value: &str, zone: Zone) -> Option<String> {
    moment(value).map(|moment| {
        if strip(value).len() == 10 {
            moment.date_iso()
        } else {
            moment.day_in(zone)
        }
    })
}

pub fn strip(text: &str) -> String {
    lattice_base::pytext::strip(text)
}

pub fn parse_day(value: &str, zone: Zone) -> Option<String> {
    let text = strip(value);
    if text.eq_ignore_ascii_case("today") {
        return Some(zone.day_of(lattice_base::pytime::unix_secs_now()));
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() != 10 || chars[4] != '-' || chars[7] != '-' {
        return None;
    }
    let (year, month, day) = date_fields(&chars, true)?;
    check_date(year, month, day)?;
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

pub fn parse_timestamp(value: &str) -> Option<String> {
    let parsed = parse_iso(strip(value).as_str())?;
    Some(local(parsed).iso_seconds())
}

fn fromisoformat(text: &str) -> Option<Parsed> {
    let chars: Vec<char> = text.chars().collect();
    let extended = chars.len() >= 5 && chars[4] == '-';
    let date_len = if extended { 10 } else { 8 };
    if chars.len() < date_len {
        return None;
    }
    let (year, month, day) = date_fields(&chars[..date_len], extended)?;
    check_date(year, month, day)?;
    let rest = &chars[date_len..];
    if rest.is_empty() {
        return Some(Parsed {
            naive: Naive {
                year,
                month,
                day,
                hour: 0,
                minute: 0,
                second: 0,
                micro: 0,
            },
            offset_secs: None,
        });
    }
    let time_text: String = rest[1..].iter().collect();
    if time_text.is_empty() {
        return None;
    }
    let (body, offset_secs) = split_offset(&time_text)?;
    let (hour, minute, second, micro) = clock_fields(&body)?;
    let naive = Naive {
        year,
        month,
        day,
        hour,
        minute,
        second,
        micro,
    };
    if hour != 24 {
        return Some(Parsed { naive, offset_secs });
    }
    if minute != 0 || second != 0 || micro != 0 {
        return None;
    }
    let midnight = Naive { hour: 0, ..naive };
    Some(Parsed {
        naive: Naive::from_epoch_utc(midnight.epoch_secs() + 86_400, 0),
        offset_secs,
    })
}

fn date_fields(chars: &[char], extended: bool) -> Option<(i32, u32, u32)> {
    let digits = |slice: &[char]| -> Option<u32> {
        if slice.iter().any(|c| !c.is_ascii_digit()) {
            return None;
        }
        slice.iter().collect::<String>().parse::<u32>().ok()
    };
    if extended {
        if chars.len() != 10 || chars[4] != '-' || chars[7] != '-' {
            return None;
        }
        Some((
            digits(&chars[0..4])? as i32,
            digits(&chars[5..7])?,
            digits(&chars[8..10])?,
        ))
    } else {
        if chars.len() != 8 {
            return None;
        }
        Some((
            digits(&chars[0..4])? as i32,
            digits(&chars[4..6])?,
            digits(&chars[6..8])?,
        ))
    }
}

fn check_date(year: i32, month: u32, day: u32) -> Option<()> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(())
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn split_offset(time_text: &str) -> Option<(String, Option<i32>)> {
    if let Some(body) = time_text.strip_suffix('Z') {
        return Some((body.to_string(), Some(0)));
    }
    match time_text.find(['+', '-']) {
        None => Some((time_text.to_string(), None)),
        Some(index) => {
            let sign = if time_text[index..].starts_with('+') {
                1
            } else {
                -1
            };
            let offset = offset_seconds(&time_text[index + 1..])?;
            Some((time_text[..index].to_string(), Some(sign * offset)))
        }
    }
}

fn offset_seconds(text: &str) -> Option<i32> {
    let (hour, minute, second, micro) = clock_fields(text)?;
    if micro != 0 {
        return None;
    }
    let total = hour as i32 * 3_600 + minute as i32 * 60 + second as i32;
    (total < 86_400).then_some(total)
}

fn clock_fields(text: &str) -> Option<(u32, u32, u32, u32)> {
    let (clock, micro) = match text.find(['.', ',']) {
        None => (text, 0u32),
        Some(index) => {
            let digits = &text[index + 1..];
            if digits.is_empty() || digits.chars().any(|c| !c.is_ascii_digit()) {
                return None;
            }
            let mut padded: String = digits.chars().take(6).collect();
            while padded.len() < 6 {
                padded.push('0');
            }
            (&text[..index], padded.parse::<u32>().ok()?)
        }
    };
    let fields: Vec<&str> = if clock.contains(':') {
        clock.split(':').collect()
    } else {
        if clock.len() % 2 != 0 || clock.is_empty() || clock.len() > 6 {
            return None;
        }
        clock
            .as_bytes()
            .chunks(2)
            .map(|pair| std::str::from_utf8(pair).unwrap_or(""))
            .collect()
    };
    if fields.is_empty() || fields.len() > 3 {
        return None;
    }
    if micro != 0 && fields.len() != 3 {
        return None;
    }
    let mut parts = [0u32; 3];
    for (slot, field) in parts.iter_mut().zip(fields.iter()) {
        if field.len() != 2 || field.chars().any(|c| !c.is_ascii_digit()) {
            return None;
        }
        *slot = field.parse().ok()?;
    }
    let (hour, minute, second) = (parts[0], parts[1], parts[2]);
    if hour > 24 || minute > 59 || second > 59 {
        return None;
    }
    Some((hour, minute, second, micro))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn system_local(utc_secs: i64) -> Option<Naive> {
    let parts = lattice_graph_store::graph_write::clock::local_wall_parts(utc_secs)?;
    Some(Naive {
        year: parts.year,
        month: parts.month,
        day: parts.day,
        hour: parts.hour,
        minute: parts.minute,
        second: parts.second,
        micro: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(text: &str) -> Naive {
        parse_iso(text).expect("stamp parses").naive
    }

    #[test]
    fn the_stamps_the_store_writes_parse_the_way_python_parses_them() {
        assert_eq!(
            naive("2026-08-11T09:00:00").iso_seconds(),
            "2026-08-11T09:00:00"
        );
        assert_eq!(naive("2026-08-11").date_iso(), "2026-08-11");
        assert_eq!(naive("2026-08-11 09:00:00").hour, 9);
        assert_eq!(naive("20260811T090000").day, 11);
        assert_eq!(naive("2026-08-11T09").minute, 0);
        assert_eq!(naive("2026-08-11T0900").hour, 9);
        assert_eq!(naive("2026-08-11T09:00:00.1234567").micro, 123_456);
        assert_eq!(naive("2026-08-11T09:00:00,123").micro, 123_000);
        assert_eq!(naive("2026-08-11T24").date_iso(), "2026-08-12");
        assert_eq!(
            parse_iso("2026-08-11T09:00:00Z")
                .expect("aware")
                .offset_secs,
            Some(0)
        );
        assert_eq!(
            parse_iso("2026-08-11T09:00:00+09:00:30")
                .expect("aware")
                .offset_secs,
            Some(32_430)
        );
        assert_eq!(
            parse_iso("2026-08-11T09:00:00-05:00")
                .expect("aware")
                .offset_secs,
            Some(-18_000)
        );
    }

    #[test]
    fn every_shape_python_refuses_answers_none() {
        for text in [
            "",
            "not-a-timestamp",
            "2026-08-1",
            "2026-8-11",
            "2026-13-01",
            "2026-02-30",
            "0000-01-01",
            "2026-08-11T",
            "2026-08-11T09:0",
            "2026-08-11T23:60",
            "2026-08-11T09:00:60",
            "2026-08-11T24:00:01",
            "2026-08-11T09:00:00z",
            "2026-08-11T09:00:00.",
            "2026-08-11T09:00.5",
            "2026-08-11T09:00:00+24:00",
            "2026-08-11T09:00:00Z+09:00",
            "2026-08-11T09:00:00+0",
            "+2026-08-11",
            "2026",
        ] {
            assert!(parse_iso(text).is_none(), "{text} must not parse");
        }
    }

    #[test]
    fn an_offset_is_moved_into_the_configured_zone_and_a_naive_stamp_is_not() {
        let naive = parse_iso("2026-08-11T09:00:00").expect("naive");
        assert_eq!(local(naive).iso_seconds(), "2026-08-11T09:00:00");
        let utc = parse_iso("2026-08-11T00:00:00Z").expect("aware");
        let plus_nine = parse_iso("2026-08-11T09:00:00+09:00").expect("aware");
        assert_eq!(local(utc), local(plus_nine));
    }

    #[test]
    fn the_router_gates_normalize_or_refuse() {
        assert_eq!(
            parse_day("2026-08-11", Zone::UTC).expect("real date"),
            "2026-08-11"
        );
        assert_eq!(
            parse_day(" 2026-08-11 ", Zone::UTC).expect("stripped"),
            "2026-08-11"
        );
        let today = parse_day("today", Zone::UTC).expect("today token");
        assert_eq!(
            today,
            Zone::UTC.day_of(lattice_base::pytime::unix_secs_now())
        );
        assert_eq!(parse_day("TODAY", Zone::UTC).expect("case"), today);
        assert_eq!(parse_day(" Today ", Zone::UTC).expect("padded"), today);
        assert_eq!(today.len(), 10);
        assert_eq!(
            parse_day(&today, Zone::UTC).as_deref(),
            Some(today.as_str())
        );
        for bad in [
            "not-a-date",
            "2026-13-45",
            "2026-02-30",
            "20260811",
            "",
            "٢٠٢٦-٠٨-١١",
        ] {
            assert!(parse_day(bad, Zone::UTC).is_none(), "{bad} must be a 422");
        }
        assert_eq!(
            parse_timestamp("2026-08-11T09:00:00.987654").expect("stamp"),
            "2026-08-11T09:00:00"
        );
        assert_eq!(
            parse_timestamp("2020-01-01").expect("date only"),
            "2020-01-01T00:00:00"
        );
        for bad in ["", "   ", "not-a-timestamp"] {
            assert!(parse_timestamp(bad).is_none(), "{bad} must be a 422");
        }
    }

    #[test]
    fn the_day_bucket_is_the_local_calendar_day() {
        assert_eq!(
            day_of("2026-08-11T23:59:59", Zone::UTC).as_deref(),
            Some("2026-08-11")
        );
        assert_eq!(
            day_of("  2026-08-11T00:00:00  ", Zone::UTC).as_deref(),
            Some("2026-08-11")
        );
        assert_eq!(day_of("", Zone::UTC), None);
        assert_eq!(day_of("garbage", Zone::UTC), None);
    }

    #[test]
    fn the_calendar_round_trips_across_eras() {
        for (secs, expected) in [
            (0_i64, "1970-01-01T00:00:00"),
            (-86_400, "1969-12-31T00:00:00"),
            (951_782_400, "2000-02-29T00:00:00"),
            (1_785_999_999, "2026-08-06T07:06:39"),
        ] {
            assert_eq!(Naive::from_epoch_utc(secs, 0).iso_seconds(), expected);
        }
        let stamp = naive("2026-08-11T09:00:00");
        assert_eq!(Naive::from_epoch_utc(stamp.epoch_secs(), 0), stamp);
    }
}
