use std::collections::BTreeMap;
pub const NOTICE: &str = "For review only. This is not legal advice.";
#[derive(Debug, PartialEq)]
pub enum Deadline<'a> {
    Undecided,
    ProposeReminder(&'a str),
}
pub struct Difference<'a> {
    pub clause: &'a str,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
    pub obligations: Vec<&'static str>,
    pub deadline: Deadline<'a>,
}
pub fn compare<'a, K: Ord + AsRef<str>>(
    base: &'a BTreeMap<K, &'a str>,
    draft: &'a BTreeMap<K, &'a str>,
) -> Vec<Difference<'a>> {
    let flatten = |m: &'a BTreeMap<K, &'a str>| m.iter().map(|(k, v)| (k.as_ref(), *v)).collect();
    compare_flat(&flatten(base), &flatten(draft))
}
fn compare_flat<'a>(
    base: &BTreeMap<&'a str, &'a str>,
    draft: &BTreeMap<&'a str, &'a str>,
) -> Vec<Difference<'a>> {
    let mut out = vec![];
    let dotted = regex::Regex::new(r"\b[0-9]{4}\.[0-9]{2}\.[0-9]{2}\b").ok();
    let korean = regex::Regex::new(r"(\d{4})년\s*(\d{1,2})월\s*(\d{1,2})일").ok();
    let mut aligned = BTreeMap::new();
    let mut remaining = base.clone();
    for exact in [true, false] {
        for (&id, &text) in draft {
            if aligned.contains_key(id) {
                continue;
            }
            let mut candidates = remaining.iter().filter(|(_, old)| {
                if exact {
                    **old == text
                } else {
                    old.lines().next() == text.lines().next()
                }
            });
            if let Some((&key, _)) = candidates.next() {
                if candidates.next().is_none() {
                    aligned.insert(id, remaining.remove(key).unwrap_or_default());
                }
            }
        }
    }
    let mut pairs = Vec::new();
    for (&key, &text) in draft {
        let prior = aligned.get(key).copied().or_else(|| remaining.remove(key));
        pairs.push((key, prior, Some(text)));
    }
    pairs.extend(remaining.into_iter().map(|(k, v)| (k, Some(v), None)));
    pairs.sort_by_key(|p| p.0);
    for (clause, before, after) in pairs {
        if before == after {
            continue;
        }
        let source = after.unwrap_or_default();
        let text = source.to_lowercase();
        let obligations: Vec<_> = [
            ("renew", "갱신"),
            ("terminat", "해지"),
            ("penalty", "위약금"),
            ("liability", "배상한도"),
        ]
        .into_iter()
        .filter(|(en, ko)| text.contains(en) || text.contains(ko))
        .map(|(en, _)| match en {
            "terminat" => "termination",
            "renew" => "renewal",
            other => other,
        })
        .collect();
        let mut dates: Vec<_> = source
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .filter(|d| {
                d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-' && valid_date(d)
            })
            .collect();
        if let Some(re) = &dotted {
            dates.extend(
                re.find_iter(source)
                    .map(|m| m.as_str())
                    .filter(|s| valid_date(&s.replace('.', "-"))),
            )
        }
        if let Some(re) = &korean {
            dates.extend(
                re.captures_iter(source)
                    .filter(|c| valid_date(&format!("{}-{}-{}", &c[1], &c[2], &c[3])))
                    .filter_map(|c| c.get(0).map(|m| m.as_str())),
            );
        }
        let deadline = match dates.as_slice() {
            [d] if !obligations.is_empty() => Deadline::ProposeReminder(d),
            _ => Deadline::Undecided,
        };
        out.push(Difference {
            clause,
            before,
            after,
            obligations,
            deadline,
        })
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let empty = BTreeMap::new();
        let draft = BTreeMap::from([("1", "갱신 불명"), ("2", "terminate by 2027-01-01")]);
        let d = compare(&empty, &draft);
        assert_eq!(d[0].deadline, Deadline::Undecided);
        assert_eq!(d[1].deadline, Deadline::ProposeReminder("2027-01-01"));
    }
}

fn valid_date(s: &str) -> bool {
    let mut parts = s.split('-').map(|p| p.parse::<u32>());
    let (Some(Ok(y)), Some(Ok(m)), Some(Ok(d))) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let max = match m {
        2 if y % 400 == 0 || y % 4 == 0 && y % 100 != 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    y > 0 && d > 0 && d <= max && parts.next().is_none()
}
pub fn clauses(input: &str) -> Option<BTreeMap<String, &str>> {
    parse(input, &mut vec![])
}
pub fn parse<'a>(input: &'a str, warnings: &mut Vec<String>) -> Option<BTreeMap<String, &'a str>> {
    let header = regex::Regex::new(
        r"(?im)^[ \t]*((?:(?:Article|Section)[ \t]+[0-9]+(?:\.[0-9]+)*)|(?:제[ \t]*[0-9]+[ \t]*[조항호])+(?:의[0-9]+)?\b|[0-9]+(?:\.[0-9]+)*\.|[0-9]+(?:\.[0-9]+)+\b|[①-⑳])\.?[ \t]*",
    )
    .ok()?;
    let mut parent = String::new();
    let mut paragraph = String::new();
    let mut counts = BTreeMap::new();
    let date =
        regex::Regex::new(r"^([0-9]{4})\.[ \t]*([0-9]{1,2})\.[ \t]*([0-9]{1,2})(?:[^0-9]|$)")
            .ok()?;
    let mut starts = header
        .captures_iter(input)
        .filter(|h| {
            let line = h.get(1).map_or("", |m| &input[m.start()..]);
            !date
                .captures(line)
                .is_some_and(|d| valid_date(&format!("{}-{}-{}", &d[1], &d[2], &d[3])))
        })
        .peekable();
    let mut out = BTreeMap::new();
    while let Some(h) = starts.next() {
        let m = h.get(0)?;
        if out.is_empty() && !input[..m.start()].trim().is_empty() {
            out.insert("preamble".into(), input[..m.start()].trim());
        }
        let end = starts
            .peek()
            .and_then(|c| c.get(0))
            .map_or(input.len(), |x| x.start());
        let body = input[m.end()..end].trim();
        let key = h.get(1)?.as_str().trim().trim_end_matches('.');
        let key = if key.starts_with('제') && key.contains('조') {
            paragraph.clear();
            parent = key.split_whitespace().collect();
            parent.clone()
        } else if !parent.is_empty() {
            let marker = h.get(1)?.as_str().trim();
            if marker.starts_with(|c| ('①'..='⑳').contains(&c)) || marker.ends_with('항') {
                paragraph = format!("{parent} {marker}");
                paragraph.clone()
            } else {
                format!(
                    "{} {marker}",
                    if paragraph.is_empty() {
                        &parent
                    } else {
                        &paragraph
                    }
                )
            }
        } else {
            key.to_owned()
        };
        if body.is_empty() && (key == parent || key == paragraph) {
            continue;
        }
        if body.is_empty() {
            return None;
        }
        let count = counts.entry(key.clone()).or_insert(0);
        *count += 1;
        let unique = if *count > 1 {
            warnings.push(format!("duplicate: {key}"));
            format!("{key} #{count}")
        } else {
            key
        };
        out.insert(unique, body);
    }
    (!out.is_empty()).then_some(out)
}
#[test]
fn align() {
    let a = clauses("1. renew\n2. penalty").unwrap();
    let b = clauses("2. penalty\n1. renew 2025-02-29").unwrap();
    let changes = compare(&a, &b);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].deadline, Deadline::Undecided);
}
#[test]
fn korean() {
    let a = clauses("제1조 목적\n여러 줄\n본문\n제2조 갱신\n기한").unwrap();
    let b = clauses("제3조 목적\n여러 줄\n본문\n제4조 갱신\n2027년 1월 1일").unwrap();
    let d = compare(&a, &b);
    assert_eq!(d.len(), 1);
    assert!(d[0].before.is_some());
    assert_eq!(d[0].deadline, Deadline::ProposeReminder("2027년 1월 1일"));
}

#[test]
fn renumber_does_not_hide_deletions() {
    let old = clauses("제1조 A\n제2조 B").unwrap();
    let new = clauses("제1조 B").unwrap();
    let changes = compare(&old, &new);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].before, Some("A"));
    assert_eq!(changes[0].after, None);
}

#[test]
fn a_date_at_the_start_of_a_line_is_not_a_clause() {
    for date in ["2027.06.30.", "2027.06.30", "2027. 6. 30."] {
        let body = format!("(해지)\n계약은\n{date}까지 해지할 수 있다.");
        let source = format!("제1조 {body}\n1. 통지한다.");
        let found = clauses(&source).unwrap();
        assert_eq!(found.len(), 2, "{date}");
        assert_eq!(found["제1조"], body);
        assert_eq!(found["제1조 1."], "통지한다.");
    }
    assert_eq!(clauses("2027.13.40. A\n1.2.3 B").unwrap().len(), 2);
}
