use std::collections::{BTreeMap, BTreeSet};
type Fields = BTreeMap<String, String>;
fn value(s: &mut &str) -> Option<String> {
    *s = s.trim_start();
    let open = s.chars().next()?;
    if !matches!(open, '{' | '"') {
        let end = s.find([',', '}', ')', '#'])?;
        let v = s[..end].trim();
        *s = &s[end..];
        return (!v.is_empty()).then(|| v.to_owned());
    }
    let mut depth = 0usize;
    let mut escape = false;
    for (i, c) in s.char_indices().skip(1) {
        if escape {
            escape = false;
            continue;
        }
        if c == '\\' {
            escape = true;
            continue;
        }
        if depth == 0 && ((open == '{' && c == '}') || (open == '"' && c == '"')) {
            let v = s[1..i].to_owned();
            *s = &s[i + 1..];
            return Some(v);
        }
        if c == '{' {
            depth += 1
        } else if c == '}' {
            depth = depth.checked_sub(1)?
        }
    }
    None
}
pub fn records(mut s: &str) -> Option<BTreeMap<String, Fields>> {
    let mut out = BTreeMap::new();
    if s.trim_start().starts_with('[') {
        for row in serde_json::from_str::<Vec<serde_json::Value>>(s).ok()? {
            let key = row.get("id")?.as_str()?.to_owned();
            let mut fields = Fields::new();
            for (k, v) in row.as_object()? {
                fields.insert(
                    k.to_lowercase(),
                    v.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string()),
                );
            }
            if out.insert(key, fields).is_some() {
                return None;
            }
        }
    } else {
        while let Some((_, entry)) = s.split_once('@') {
            let i = entry.find(['{', '('])?;
            if entry[..i].contains('@') {
                return None;
            }
            let end = if entry.as_bytes()[i] == b'{' {
                '}'
            } else {
                ')'
            };
            let (id, rest) = entry[i + 1..].split_once(',')?;
            s = rest;
            let mut fields = Fields::new();
            loop {
                s = s.trim_start();
                if let Some(rest) = s.strip_prefix(end) {
                    s = rest;
                    break;
                }
                let (name, rest) = s.split_once('=')?;
                s = rest;
                let mut v = value(&mut s)?;
                while let Some(rest) = s.trim_start().strip_prefix('#') {
                    s = rest;
                    v.push_str(&value(&mut s)?);
                }
                if fields.insert(name.trim().to_lowercase(), v).is_some() {
                    return None;
                }
                s = s.trim_start();
                if !s.starts_with(end) {
                    s = s.strip_prefix(',')?;
                }
            }
            if out.insert(id.trim().to_owned(), fields).is_some() {
                return None;
            }
        }
    }
    (!out.is_empty()
        && out.iter().all(|(k, v)| {
            !k.trim().is_empty() && v.get("title").is_some_and(|t| !t.trim().is_empty())
        }))
    .then_some(out)
}
pub fn bibliography(input: &str) -> Option<BTreeMap<String, String>> {
    records(input)?
        .into_iter()
        .map(|(k, mut v)| Some((k, v.remove("title")?)))
        .collect()
}
pub fn edges<'a>(
    catalog: &BTreeMap<String, String>,
    links: &[(&'a str, &'a str)],
) -> BTreeSet<(&'a str, &'a str)> {
    links
        .iter()
        .copied()
        .filter(|(a, b)| catalog.contains_key(*a) && catalog.contains_key(*b))
        .collect()
}
pub struct Finding<'a> {
    pub paper: &'a str,
    pub method: &'a str,
    pub sample: &'a str,
    pub positive: bool,
    pub page: u32,
    pub bbox: [u32; 4],
}
pub fn contradictions<'a>(
    catalog: &BTreeMap<String, String>,
    rows: &'a [Finding<'a>],
) -> Vec<(&'a Finding<'a>, &'a Finding<'a>)> {
    let mut out = vec![];
    for (i, a) in rows.iter().enumerate() {
        for b in &rows[..i] {
            if a.paper != b.paper
                && a.method == b.method
                && a.sample == b.sample
                && a.positive != b.positive
                && [a, b].iter().all(|r| {
                    catalog.contains_key(r.paper) && r.bbox[0] < r.bbox[2] && r.bbox[1] < r.bbox[3]
                })
            {
                out.push((a, b))
            }
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let c = bibliography("@article{a,title={A}}@book{b,title={B}}").unwrap();
        assert_eq!(edges(&c, &[("a", "b"), ("a", "x")]).len(), 1);
        assert_eq!(
            bibliography(r#"[{"id":"a","title":"A"}]"#).unwrap()["a"],
            "A"
        );
    }
}
#[test]
fn nested() {
    assert_eq!(
        bibliography("@article{a,title={A {GPU} study}}").unwrap()["a"],
        "A {GPU} study"
    );
}
#[test]
fn metadata() {
    let m = records(r#"@book{x,booktitle={bad},title={A @ B},author="Kim",year=2027,doi={10/x}}"#)
        .unwrap();
    for (k, v) in [
        ("title", "A @ B"),
        ("author", "Kim"),
        ("year", "2027"),
        ("doi", "10/x"),
    ] {
        assert_eq!(m["x"][k], v);
    }
}
