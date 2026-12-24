use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Event {
    pub uid: String,
    pub summary: String,
    pub starts: i64,
    pub people: BTreeSet<String>,
}
pub type Cache = BTreeMap<String, Event>;
pub fn read_ics(data: &str) -> Option<Cache> {
    let mut cache = Cache::new();
    let mut event = None;
    let mut start = None;
    let mut repeat = None;
    let unfolded = data
        .replace("\r\n", "\n")
        .replace("\n ", "")
        .replace("\n\t", "");
    for line in unfolded.lines() {
        match line {
            "BEGIN:VEVENT" => {
                if event.is_some() {
                    return None;
                }
                event = Some(Event::default());
                start = None
            }
            "END:VEVENT" => {
                let e = event.take()?;
                let (local, zone): (chrono::NaiveDateTime, chrono_tz::Tz) = start.take()?;
                let (count, days) = repeat.take().unwrap_or((1, 1));
                for i in 0..count {
                    let date = local.checked_add_days(chrono::Days::new(i * days))?;
                    let mut instance = e.clone();
                    instance.starts = date.and_local_timezone(zone).single()?.timestamp();
                    if i != 0 {
                        instance.uid = format!("{}#{}", e.uid, instance.starts)
                    }
                    let e = instance;
                    if e.uid.is_empty() || cache.insert(e.uid.clone(), e).is_some() {
                        return None;
                    }
                }
            }
            _ => {
                if let Some(e) = event.as_mut() {
                    let (k, v) = line.split_once(':')?;
                    match k.split(';').next()? {
                        "UID" => e.uid = v.to_string(),
                        "SUMMARY" => e.summary = v.to_owned(),
                        "DTSTART" => {
                            let zone = if k == "DTSTART" && v.ends_with('Z') {
                                chrono_tz::UTC
                            } else {
                                k.strip_prefix("DTSTART;TZID=")?.parse().ok()?
                            };
                            start = Some((
                                chrono::NaiveDateTime::parse_from_str(
                                    v.trim_end_matches('Z'),
                                    "%Y%m%dT%H%M%S",
                                )
                                .ok()?,
                                zone,
                            ));
                        }
                        "ATTENDEE" => {
                            e.people
                                .insert(v.to_lowercase().trim_start_matches("mailto:").to_owned());
                        }
                        "RRULE" => {
                            let mut freq = None;
                            let mut count = None;
                            let mut interval = 1u64;
                            for pair in v.split(';') {
                                match pair.split_once('=')? {
                                    ("FREQ", "DAILY") => freq = Some(1),
                                    ("FREQ", "WEEKLY") => freq = Some(7),
                                    ("COUNT", n) => count = Some(n.parse::<u64>().ok()?),
                                    ("INTERVAL", n) => interval = n.parse().ok()?,
                                    _ => return None,
                                }
                            }
                            let n = count?;
                            if !(1..=1000).contains(&n)
                                || !(1..=365).contains(&interval)
                                || repeat.is_some()
                            {
                                return None;
                            }
                            repeat = Some((n, freq? * interval));
                        }
                        "EXDATE" | "RDATE" | "RECURRENCE-ID" => return None,
                        _ => (),
                    }
                }
            }
        }
    }
    event.is_none().then_some(cache)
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
