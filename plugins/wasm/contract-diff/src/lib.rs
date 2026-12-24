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
pub fn compare<'a>(
    base: &BTreeMap<&'a str, &'a str>,
    draft: &BTreeMap<&'a str, &'a str>,
) -> Vec<Difference<'a>> {
    let mut out = vec![];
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
        let d = compare(
            &BTreeMap::new(),
            &BTreeMap::from([("1", "갱신 불명"), ("2", "terminate by 2027-01-01")]),
        );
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
pub fn clauses(input: &str) -> Option<BTreeMap<&str, &str>> {
    let header = regex::Regex::new(
        r"(?im)^[ \t]*((?:(?:Article|Section)[ \t]+[0-9]+(?:\.[0-9]+)*)|(?:제[0-9]+[조항호])+|[0-9]+(?:\.[0-9]+)*(?:\.|[ \t])|[①-⑳])\.?[ \t]*",
    )
    .ok()?;
    let mut starts = header.captures_iter(input).peekable();
    let mut out = BTreeMap::new();
    while let Some(h) = starts.next() {
        let m = h.get(0)?;
        if out.is_empty() && !input[..m.start()].trim().is_empty() {
            out.insert("preamble", input[..m.start()].trim());
        }
        let end = starts
            .peek()
            .and_then(|c| c.get(0))
            .map_or(input.len(), |x| x.start());
        let body = input[m.end()..end].trim();
        let key = h.get(1)?.as_str().trim().trim_end_matches('.');
        if body.is_empty() || out.insert(key, body).is_some() {
            return None;
        }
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
