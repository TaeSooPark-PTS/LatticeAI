mod repeat;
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
fn date(k: &str, v: &str) -> Option<chrono::DateTime<chrono_tz::Tz>> {
    let zone = match k.split(';').find_map(|p| p.strip_prefix("TZID=")) {
        Some(z) => z.parse::<chrono_tz::Tz>().ok()?,
        None => chrono_tz::Tz::UTC,
    };
    let local = if v.len() == 8 {
        chrono::NaiveDate::parse_from_str(v, "%Y%m%d")
            .ok()?
            .and_hms_opt(0, 0, 0)?
    } else {
        chrono::NaiveDateTime::parse_from_str(v.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?
    };
    local.and_local_timezone(zone).single()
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
            "DTEND" => end = Some(date(k, v)?.timestamp()),
            "DURATION" => duration = Some(seconds(v)?),
            "RECURRENCE-ID" => original = Some(date(k, v)?.timestamp()),
            "STATUS" => cancelled = v == "CANCELLED",
            "RRULE" => rules.push(v),
            "RDATE" | "EXDATE" => {
                for raw in v.split(',') {
                    let t = date(k, raw)?.timestamp();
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
    let first = start.timestamp();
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
        limited |= repeat::append(rule, start, &mut extra)?;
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
    let doc = roxmltree::Document::parse(xml).ok()?;
    let mut cache = Cache::new();
    for n in doc
        .descendants()
        .filter(|n| n.has_tag_name("calendar-data"))
    {
        for (k, v) in read_ics(n.text()?)? {
            if cache.insert(k, v).is_some() {
                return None;
            }
        }
    }
    Some(cache)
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
