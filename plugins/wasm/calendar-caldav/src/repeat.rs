use chrono::{DateTime, Datelike, Days};
use chrono_tz::Tz;
use std::collections::BTreeSet;

pub fn append(rule: &str, start: DateTime<Tz>, times: &mut BTreeSet<i64>) -> Option<bool> {
    let mut freq = "";
    let mut interval = 1;
    let mut count = usize::MAX;
    let mut until = i64::MAX;
    let mut weekdays = Vec::new();
    for pair in rule.split(';') {
        match pair.split_once('=')? {
            ("FREQ", f) => freq = f,
            ("INTERVAL", v) => interval = v.parse::<i64>().ok()?,
            ("COUNT", v) => count = v.parse().ok()?,
            ("UNTIL", v) => {
                until = super::date("", v)?.timestamp() + if v.len() == 8 { 86399 } else { 0 }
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
    let base = start.naive_local();
    let mut found = 0;
    for offset in 0..=366000 {
        let d = base.checked_add_days(Days::new(offset))?;
        let year = i64::from(d.year() - base.year());
        let period = match freq {
            "DAILY" => offset as i64,
            "WEEKLY" => (offset as i64 + i64::from(base.weekday().num_days_from_monday())) / 7,
            "MONTHLY" => year * 12 + i64::from(d.month()) - i64::from(base.month()),
            _ => year,
        };
        if d.and_utc().timestamp().saturating_sub(86400) > until {
            return Some(false);
        }
        if period % interval != 0 {
            continue;
        }
        if weekdays.is_empty() {
            if match freq {
                "WEEKLY" => d.weekday() != base.weekday(),
                "MONTHLY" => d.day() != base.day(),
                "YEARLY" => d.month() != base.month() || d.day() != base.day(),
                _ => false,
            } {
                continue;
            }
        } else if !weekdays.iter().any(|&(day, n)| {
            if day != d.weekday().num_days_from_monday() {
                return false;
            }
            let idx = if freq == "YEARLY" {
                d.ordinal0()
            } else {
                d.day0()
            };
            match n.cmp(&0) {
                std::cmp::Ordering::Equal => true,
                std::cmp::Ordering::Greater => idx / 7 + 1 == n as u32,
                std::cmp::Ordering::Less => {
                    let same = |weeks: u32| {
                        d.checked_add_days(Days::new(u64::from(weeks) * 7))
                            .is_some_and(|x| {
                                if freq == "YEARLY" {
                                    x.year() == d.year()
                                } else {
                                    x.month() == d.month()
                                }
                            })
                    };
                    same(n.unsigned_abs() - 1) && !same(n.unsigned_abs())
                }
            }
        }) {
            continue;
        }
        let Some(t) = d.and_local_timezone(start.timezone()).single() else {
            continue;
        };
        if t.timestamp() > until {
            return Some(false);
        }
        times.insert(t.timestamp());
        found += 1;
        if found == count {
            return Some(false);
        }
        if times.len() > 1000 {
            return Some(true);
        }
    }
    Some(true)
}
