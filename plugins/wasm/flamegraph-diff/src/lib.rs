use prost::Message;
use std::collections::BTreeMap;
pub type Profile = BTreeMap<String, i128>;
#[derive(Message)]
struct Raw {
    #[prost(message, repeated, tag = "2")]
    samples: Vec<Sample>,
    #[prost(message, repeated, tag = "4")]
    locations: Vec<Location>,
    #[prost(message, repeated, tag = "5")]
    functions: Vec<Function>,
    #[prost(string, repeated, tag = "6")]
    strings: Vec<String>,
}
#[derive(Message)]
struct Sample {
    #[prost(uint64, repeated, tag = "1")]
    ids: Vec<u64>,
    #[prost(int64, repeated, tag = "2")]
    values: Vec<i64>,
}
#[derive(Message)]
struct Location {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(message, repeated, tag = "4")]
    lines: Vec<Line>,
}
#[derive(Message)]
struct Line {
    #[prost(uint64, tag = "1")]
    function: u64,
}
#[derive(Message)]
struct Function {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(int64, tag = "2")]
    name: i64,
}
pub fn pprof(data: &[u8], metric: usize) -> Option<Profile> {
    let p = Raw::decode(data).ok()?;
    let mut out = Profile::new();
    let names: BTreeMap<_, _> = p.functions.iter().map(|f| (f.id, f.name)).collect();
    let locations: BTreeMap<_, _> = p.locations.iter().map(|l| (l.id, &l.lines)).collect();
    for s in p.samples {
        let mut stack = vec![];
        for id in s.ids.iter().rev() {
            for line in locations.get(id)?.iter().rev() {
                stack.push(
                    p.strings
                        .get(usize::try_from(*names.get(&line.function)?).ok()?)?
                        .as_str(),
                )
            }
        }
        if stack.is_empty() {
            return None;
        }
        *out.entry(stack.join(";")).or_default() += i128::from(*s.values.get(metric)?)
    }
    Some(out)
}
pub fn collapsed(data: &str) -> Option<Profile> {
    let mut p = Profile::new();
    for line in data.lines() {
        let (stack, count) = line.trim().rsplit_once(' ')?;
        if stack.split(';').any(str::is_empty) {
            return None;
        }
        *p.entry(stack.to_owned()).or_default() += i128::from(count.parse::<u64>().ok()?)
    }
    Some(p)
}
pub fn diff(
    before: &Profile,
    after: &Profile,
    commit: &str,
) -> Option<Vec<(String, i128, String)>> {
    let mut result = vec![];
    for key in before
        .keys()
        .chain(after.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let delta = after
            .get(key)
            .copied()
            .unwrap_or_default()
            .checked_sub(before.get(key).copied().unwrap_or_default())?;
        if delta != 0 {
            result.push((key.clone(), delta, commit.to_owned()))
        }
    }
    result.sort_by_key(|x| std::cmp::Reverse(x.1));
    Some(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let a = collapsed("a;b 3\na;b 2\nc 2").unwrap();
        let b = collapsed("a;b 8").unwrap();
        let d = diff(&a, &b, "sha").unwrap();
        assert_eq!(d[0].1, 3);
        assert_eq!(d[1].1, -2);
        assert!(pprof(&[255], 0).is_none());
    }
}
