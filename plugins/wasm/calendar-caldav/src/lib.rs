mod repeat;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::ZonedDateTime;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Event {
    pub uid: String,
    pub summary: String,
    pub starts: i64,
    pub ends: i64,
    pub all_day: bool,
    pub people: BTreeSet<String>,
}
pub type Cache = BTreeMap<String, Event>;
#[derive(Default)]
pub struct Report {
    pub events: Cache,
    pub warnings: Vec<String>,
}
pub fn read_ics(data: &str) -> Option<Cache> {
    Some(parse_ics(data).events)
}
pub fn parse_ics(data: &str) -> Report {
    let mut report = Report::default();
    let mut overrides = vec![];
    let unfolded = data
        .replace("\r\n", "\n")
        .replace("\n ", "")
        .replace("\n\t", "");
    for block in unfolded.split("BEGIN:VEVENT").skip(1) {
        let id = block
            .lines()
            .find_map(|l| l.strip_prefix("UID:"))
            .unwrap_or("missing UID");
        let Some((events, original, limited)) = block
            .split_once("END:VEVENT")
            .and_then(|(s, _)| expand(s.trim()))
        else {
            report
                .warnings
                .push(format!("Skipped invalid or unsupported event {id}"));
            continue;
        };
        if limited {
            report
                .warnings
                .push(format!("Limited {id} to 1000 occurrences"))
        }
        if let Some(t) = original {
            overrides.push((id, t, events));
            continue;
        }
        for e in events {
            if report.events.contains_key(&e.uid) {
                report.warnings.push(format!("Duplicate {}", e.uid));
                continue;
            }
            report.events.insert(e.uid.clone(), e);
        }
    }
    for (id, t, events) in overrides {
        let key = if report.events.get(id).is_some_and(|e| e.starts == t) {
            id.to_owned()
        } else {
            format!("{id}#{t}")
        };
        report.events.remove(&key);
        if let Some(mut e) = events.into_iter().next() {
            e.uid = key.clone();
            report.events.insert(key, e);
        }
    }
    report
}
fn date(k: &str, v: &str) -> Option<ZonedDateTime> {
    let zone = match k.split(';').find_map(|p| p.strip_prefix("TZID=")) {
        Some(z) => TimeZone::get(z)
            .ok()
            .filter(|zone| zone.iana_name() == Some(z))?,
        None => TimeZone::UTC,
    };
    let local = if v.len() == 8 {
        Date::strptime("%Y%m%d", v).ok()?.at(0, 0, 0, 0)
    } else {
        DateTime::strptime("%Y%m%dT%H%M%S", v.trim_end_matches('Z')).ok()?
    };
    only(local, zone)
}
/// The time at which a clock in the zone shows `local`, if it shows that exactly once.
fn only(local: DateTime, zone: TimeZone) -> Option<ZonedDateTime> {
    zone.into_ambiguous_zoned_datetime(local).unambiguous().ok()
}
fn unix(at: &ZonedDateTime) -> i64 {
    at.timestamp().as_second()
}
fn seconds(v: &str) -> Option<i64> {
    let mut rest = v.strip_prefix('P')?;
    let mut total = 0i64;
    while !rest.is_empty() {
        rest = rest.strip_prefix('T').unwrap_or(rest);
        let i = rest.find(|c: char| !c.is_ascii_digit())?;
        let n = rest[..i].parse::<i64>().ok()?;
        let unit = match rest.as_bytes()[i] {
            b'W' => 604800,
            b'D' => 86400,
            b'H' => 3600,
            b'M' => 60,
            b'S' => 1,
            _ => return None,
        };
        total = total.checked_add(n.checked_mul(unit)?)?;
        rest = &rest[i + 1..];
    }
    (total > 0).then_some(total)
}
fn expand(block: &str) -> Option<(Vec<Event>, Option<i64>, bool)> {
    let mut event = Event::default();
    let (mut start, mut end, mut duration, mut original) = (None, None, None, None);
    let mut rules = vec![];
    let mut extra = BTreeSet::new();
    let mut excluded = BTreeSet::new();
    let mut cancelled = false;
    for line in block.lines() {
        let (k, v) = line.split_once(':')?;
        match k.split(';').next()? {
            "UID" => event.uid = v.into(),
            "SUMMARY" => event.summary = v.into(),
            "ATTENDEE" => {
                event
                    .people
                    .insert(v.to_lowercase().trim_start_matches("mailto:").into());
            }
            "DTSTART" => {
                start = Some(date(k, v)?);
                event.all_day = v.len() == 8;
            }
            "DTEND" => end = Some(unix(&date(k, v)?)),
            "DURATION" => duration = Some(seconds(v)?),
            "RECURRENCE-ID" => original = Some(unix(&date(k, v)?)),
            "STATUS" => cancelled = v == "CANCELLED",
            "RRULE" => rules.push(v),
            "RDATE" | "EXDATE" => {
                for raw in v.split(',') {
                    let t = unix(&date(k, raw)?);
                    if k.starts_with('R') {
                        extra.insert(t);
                    } else {
                        excluded.insert(t);
                    }
                }
            }
            _ => (),
        }
    }
    if event.uid.is_empty() {
        return None;
    }
    if cancelled {
        return Some((vec![], original, false));
    }
    let start = start?;
    let first = unix(&start);
    let span = match (end, duration) {
        (Some(t), None) if t > first => t - first,
        (None, Some(t)) => t,
        (None, None) => {
            if event.all_day {
                86400
            } else {
                0
            }
        }
        _ => return None,
    };
    let mut limited = false;
    extra.insert(first);
    for rule in rules {
        limited |= repeat::append(rule, &start, &mut extra)?;
    }
    extra.retain(|t| !excluded.contains(t));
    limited |= extra.len() > 1000;
    let mut events = vec![];
    for t in extra.into_iter().take(1000) {
        let mut e = event.clone();
        e.starts = t;
        e.ends = t.checked_add(span)?;
        if t != first {
            e.uid = format!("{}#{t}", e.uid)
        }
        events.push(e);
    }
    Some((events, original, limited))
}
pub fn caldav(xml: &str) -> Option<Cache> {
    Some(caldav_report(xml)?.events)
}
pub fn caldav_report(xml: &str) -> Option<Report> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let data = doc
        .descendants()
        .filter(|n| n.has_tag_name("calendar-data"))
        .filter_map(|n| n.text())
        .collect::<Vec<_>>()
        .join("\n");
    Some(parse_ics(&data))
}
pub struct Context {
    pub name: String,
    pub minutes: Vec<String>,
    pub pending: Vec<String>,
}
pub fn briefs<'a>(
    cache: &'a Cache,
    kg: &'a BTreeMap<String, Context>,
    now: i64,
    already: &BTreeSet<String>,
) -> Vec<(&'a Event, Vec<&'a Context>)> {
    cache
        .values()
        .filter(|e| {
            !already.contains(&e.uid)
                && e.starts
                    .checked_sub(now)
                    .is_some_and(|t| (1..=900).contains(&t))
        })
        .map(|e| (e, e.people.iter().filter_map(|p| kg.get(p)).collect()))
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let c=caldav("<calendar-data>BEGIN:VEVENT\nUID:1\nSUMMARY:Meet\n ing\nDTSTART:19700101T001500Z\nATTENDEE:mailto:a@b\nEND:VEVENT</calendar-data>").unwrap();
        assert_eq!(c["1"].summary, "Meeting");
        assert_eq!(briefs(&c, &BTreeMap::new(), 0, &BTreeSet::new()).len(), 1);
        assert!(briefs(&c, &BTreeMap::new(), -1, &BTreeSet::new()).is_empty());
    }
}
#[test]
fn daylight() {
    let c=read_ics("BEGIN:VEVENT\nUID:event\nDTSTART;TZID=America/New_York:20260307T090000\nRRULE:FREQ=DAILY;COUNT=2\nEND:VEVENT").unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(
        c.values().last().unwrap().starts - c["event"].starts,
        23 * 3600
    );
}
#[test]
fn recurrence() {
    let r=parse_ics("BEGIN:VEVENT\nUID:a\nDTSTART;VALUE=DATE:20270101\nDURATION:P1D\nRRULE:FREQ=WEEKLY;BYDAY=FR;UNTIL=20270115\nEXDATE:20270108\nRDATE:20270120\nEND:VEVENT\nBEGIN:VEVENT\nUID:bad\nEND:VEVENT");
    assert_eq!(r.events.len(), 3);
    assert_eq!(r.warnings.len(), 1);
    assert!(r.events.values().all(|e| e.ends - e.starts == 86400));
}
#[test]
fn overrides() {
    for freq in ["MONTHLY", "YEARLY"] {
        let report=parse_ics(&format!("BEGIN:VEVENT\nUID:x\nDTSTART:20270101T000000Z\nDTEND:20270101T010000Z\nRRULE:FREQ={freq};COUNT=2\nEND:VEVENT\nBEGIN:VEVENT\nUID:x\nRECURRENCE-ID:20270101T000000Z\nDTSTART:20270102T000000Z\nSUMMARY:changed\nEND:VEVENT"));
        assert_eq!(report.events.len(), 2);
        assert_eq!(report.events["x"].summary, "changed");
        assert!(report.events.values().any(|e| e.ends - e.starts == 3600));
    }
}
/// The old values come from version 1.0.0 of this pack before 16.1.1, which used chrono.
#[test]
fn times_are_those_that_chrono_gave() {
    let zones = [
        ("America/New_York", 0xb80a_b6ff_d114_40c5),
        ("America/St_Johns", 0x2e83_a5c1_9b1c_c2f5),
        ("Asia/Kathmandu", 0xc389_162b_73c7_3295),
        ("Asia/Seoul", 0xc257_0211_dd3f_27b7),
        ("Australia/Lord_Howe", 0x86bb_a5e9_2d9a_8c4a),
        ("Europe/Berlin", 0xe355_3c36_60c0_39e4),
        ("Europe/London", 0xdc2c_ba8f_cc36_7ecd),
    ];
    let rules = [
        "FREQ=DAILY;COUNT=400",
        "FREQ=DAILY;INTERVAL=3;UNTIL=20280401T120000Z",
        "FREQ=WEEKLY;INTERVAL=2;BYDAY=SU,WE;WKST=SU;COUNT=90",
        "FREQ=MONTHLY;BYDAY=-1SU,2SU;COUNT=60",
        "FREQ=MONTHLY;BYMONTHDAY=-1,31;COUNT=60",
        "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1;COUNT=40",
        "FREQ=YEARLY;BYMONTH=3,10;BYDAY=-1SU;UNTIL=20400101",
        "FREQ=YEARLY;BYDAY=20MO,-53SU,53MO;COUNT=12",
        "FREQ=YEARLY;COUNT=5",
    ];
    for (zone, expected) in zones {
        let mut seen = 0xcbf2_9ce4_8422_2325u64;
        let mut note = |value: i64| {
            for byte in value.to_be_bytes() {
                seen = (seen ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        for start in [
            "19991231T233000",
            "20240229T013000",
            "20270314T023000",
            "20311026T020060",
        ] {
            for rule in rules {
                let report = parse_ics(&format!("BEGIN:VEVENT\nUID:u\nDTSTART;TZID={zone}:{start}\nDURATION:PT45M\nRRULE:{rule}\nEXDATE;TZID={zone}:20270315T023000\nRDATE;TZID={zone}:20300101T120000\nEND:VEVENT"));
                note(report.warnings.len() as i64);
                let mut times: Vec<_> =
                    report.events.values().map(|e| (e.starts, e.ends)).collect();
                times.sort_unstable();
                for (starts, ends) in times {
                    note(starts);
                    note(ends);
                }
            }
        }
        assert_eq!(seen, expected, "{zone}: {seen:#x}");
    }
}
#[test]
fn a_time_that_the_clock_skips_never_becomes_an_event() {
    let count = |rule: &str| {
        let report = parse_ics(&format!("BEGIN:VEVENT\nUID:u\nDTSTART;TZID=Europe/Berlin:20270314T023000\nRRULE:{rule}\nEND:VEVENT"));
        report.events.len()
    };
    assert_eq!(count("FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU;COUNT=20"), 1);
    assert_eq!(count("FREQ=YEARLY;BYMONTH=3;BYDAY=-53SU;COUNT=20"), 1);
}
