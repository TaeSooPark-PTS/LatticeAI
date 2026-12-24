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
                d.len() == 10
                    && d.as_bytes()[4] == b'-'
                    && d.as_bytes()[7] == b'-'
                    && d.bytes().filter(u8::is_ascii_digit).count() == 8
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
