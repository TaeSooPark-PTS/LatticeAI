use super::unix;
use jiff::tz::TimeZone;
use jiff::ZonedDateTime;
use std::collections::BTreeSet;

pub fn append(rule: &str, start: &ZonedDateTime, times: &mut BTreeSet<i64>) -> Option<bool> {
    let mut freq = "";
    let mut interval = 1;
    let mut count = usize::MAX;
    let mut until = i64::MAX;
    let mut week_start = 0u32;
    let mut monthdays = vec![];
    let mut months = vec![];
    let mut positions = vec![];
    let parse = |v: &str, max: i32| {
        v.split(',')
            .map(|s| {
                s.parse::<i32>()
                    .ok()
                    .filter(|n| *n != 0 && n.unsigned_abs() <= max as u32)
            })
            .collect::<Option<Vec<_>>>()
    };
    let mut weekdays = Vec::new();
    for pair in rule.split(';') {
        match pair.split_once('=')? {
            ("BYMONTH", v) => {
                months = parse(v, 12)?;
                if months.iter().any(|m| *m < 0) {
                    return None;
                }
            }
            ("BYMONTHDAY", v) => monthdays = parse(v, 31)?,
            ("BYSETPOS", v) => positions = parse(v, 366)?,
            ("WKST", v) => {
                week_start = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
                    .iter()
                    .position(|s| *s == v)? as u32
            }
            ("FREQ", f) => freq = f,
            ("INTERVAL", v) => interval = v.parse::<i64>().ok()?,
            ("COUNT", v) => count = v.parse().ok()?,
            ("UNTIL", v) => {
                until = unix(&super::date("", v)?) + if v.len() == 8 { 86399 } else { 0 }
            }
            ("BYDAY", v) => {
                for day in v.split(',') {
                    let (n, code) = day.split_at_checked(day.len().checked_sub(2)?)?;
                    let index = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"]
                        .iter()
                        .position(|&s| s == code)?;
                    let nth = if n.is_empty() {
                        0
                    } else {
                        n.parse::<i32>().ok()?
                    };
                    weekdays.push((index as u32, nth));
                }
            }
            _ => return None,
        }
    }
    if count == 0 || interval < 1 || !matches!(freq, "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY") {
        return None;
    }
    let base = start.datetime();
    let mut found = 0;
    let mut group = vec![];
    let mut previous = 0;
    let flush = |group: &mut Vec<i64>, times: &mut BTreeSet<i64>, found: &mut usize| {
        let len = group.len() as i32;
        for (i, t) in group.drain(..).enumerate() {
            if *found < count
                && (positions.is_empty()
                    || positions.contains(&(i as i32 + 1))
                    || positions.contains(&(i as i32 - len)))
                && t <= until
            {
                times.insert(t);
                *found += 1
            }
        }
    };
    let mut day = base.date();
    for offset in 0..=366_000i64 {
        if offset > 0 {
            let Ok(next) = day.tomorrow() else {
                break;
            };
            day = next;
        }
        let d = day.to_datetime(base.time());
        let shown = unix(&d.to_zoned_datetime(TimeZone::UTC).ok()?);
        let year = i64::from(d.year() - base.year());
        let period = match freq {
            "DAILY" => offset,
            "WEEKLY" => (offset + i64::from((monday_based(base) + 7 - week_start) % 7)) / 7,
            "MONTHLY" => year * 12 + i64::from(d.month()) - i64::from(base.month()),
            _ => year,
        };
        if period != previous {
            flush(&mut group, times, &mut found);
            previous = period;
            if found >= count || shown.saturating_sub(86400) > until {
                return Some(false);
            }
            if times.len() > 1000 {
                return Some(true);
            }
        }
        if shown.saturating_sub(86400) > until && positions.is_empty() {
            flush(&mut group, times, &mut found);
            return Some(false);
        }
        if period % interval != 0 {
            continue;
        }
        if !months.is_empty() && !months.contains(&i32::from(d.month())) {
            continue;
        }
        if !monthdays.is_empty() {
            let today = i32::from(d.day());
            if !monthdays.contains(&today)
                && !monthdays.contains(&(today - i32::from(d.days_in_month()) - 1))
            {
                continue;
            }
        }
        if weekdays.is_empty() && monthdays.is_empty() {
            if match freq {
                "WEEKLY" => d.weekday() != base.weekday(),
                "MONTHLY" => d.day() != base.day(),
                "YEARLY" => months.is_empty() && d.month() != base.month() || d.day() != base.day(),
                _ => false,
            } {
                continue;
            }
        } else if !weekdays.is_empty()
            && !weekdays.iter().any(|&(day, n)| {
                if day != monday_based(d) {
                    return false;
                }
                let (day, days) = if freq == "YEARLY" && months.is_empty() {
                    (d.day_of_year(), d.days_in_year())
                } else {
                    (i16::from(d.day()), i16::from(d.days_in_month()))
                };
                let weeks = i32::from(day - 1) / 7;
                let left = i32::from(days - day) / 7;
                match n.cmp(&0) {
                    std::cmp::Ordering::Equal => true,
                    std::cmp::Ordering::Greater => weeks + 1 == n,
                    std::cmp::Ordering::Less => -1 - left == n,
                }
            })
        {
            continue;
        }
        let Some(t) = super::only(d, start.time_zone().clone()) else {
            continue;
        };
        group.push(unix(&t));
    }
    flush(&mut group, times, &mut found);
    Some(true)
}
fn monday_based(day: jiff::civil::DateTime) -> u32 {
    day.weekday().to_monday_zero_offset() as u32
}
#[test]
fn filters() {
    let start = super::date("", "20270101T090000Z").unwrap();
    for (rule, end) in [
        ("FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=2", "20270228T090000Z"),
        (
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=2",
            "20270226T090000Z",
        ),
        (
            "FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=1;WKST=SU;COUNT=1",
            "20270301T090000Z",
        ),
    ] {
        let mut out = BTreeSet::new();
        assert_eq!(append(rule, &start, &mut out), Some(false));
        assert_eq!(out.last(), Some(&unix(&super::date("", end).unwrap())))
    }
}
