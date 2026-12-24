use std::collections::{BTreeMap, BTreeSet};
#[derive(Default, Debug, PartialEq)]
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
                let mut e = event.take()?;
                e.starts = start.take()?;
                if e.uid.is_empty() || cache.insert(e.uid.clone(), e).is_some() {
                    return None;
                }
            }
            _ => {
                if let Some(e) = event.as_mut() {
                    let (k, v) = line.split_once(':')?;
                    match k.split(';').next()? {
                        "UID" => e.uid = v.to_string(),
                        "SUMMARY" => e.summary = v.to_owned(),
                        "DTSTART" => {
                            start = Some(
                                chrono::NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%SZ")
                                    .ok()?
                                    .and_utc()
                                    .timestamp(),
                            )
                        }
                        "ATTENDEE" => {
                            e.people
                                .insert(v.to_lowercase().trim_start_matches("mailto:").to_owned());
                        }
                        "RRULE" | "RECURRENCE-ID" => return None,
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
