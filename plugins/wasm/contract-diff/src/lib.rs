use std::collections::{BTreeMap, BTreeSet};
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
    for clause in base
        .keys()
        .chain(draft.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        let before = base.get(clause).copied();
        let after = draft.get(clause).copied();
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
        .map(|(en, _)| en)
        .collect();
        let dates: Vec<_> = source
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .filter(|d| {
                d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-' && valid_date(d)
            })
            .collect();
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
    let mut out = BTreeMap::new();
    for line in input.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (id, text) = line.split_once(char::is_whitespace)?;
        if text.trim().is_empty() || out.insert(id.trim_end_matches('.'), text.trim()).is_some() {
            return None;
        }
    }
    Some(out)
}
#[test]
fn align() {
    let a = clauses("1. renew\n2. penalty").unwrap();
    let b = clauses("2. penalty\n1. renew 2025-02-29").unwrap();
    let changes = compare(&a, &b);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].deadline, Deadline::Undecided);
}
