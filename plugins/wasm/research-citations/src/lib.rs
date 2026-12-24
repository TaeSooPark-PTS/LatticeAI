use std::collections::{BTreeMap, BTreeSet};
pub fn bibliography(input: &str) -> Option<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    if input.trim_start().starts_with('[') {
        for row in serde_json::from_str::<Vec<serde_json::Value>>(input).ok()? {
            let id = row.get("id")?.as_str()?;
            let title = row.get("title")?.as_str()?;
            if map.insert(id.to_string(), title.to_string()).is_some() {
                return None;
            }
        }
    } else {
        for entry in input.split('@').skip(1) {
            let (id, fields) = entry.split_once('{')?.1.split_once(',')?;
            let title = fields
                .split_once("title")?
                .1
                .trim()
                .strip_prefix('=')?
                .trim();
            let t = if let Some(s) = title.strip_prefix('{') {
                let mut depth = 1usize;
                let end = s.char_indices().find_map(|(i, c)| {
                    match c {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => (),
                    }
                    (depth == 0).then_some(i)
                })?;
                &s[..end]
            } else {
                title.strip_prefix('"')?.split_once('"')?.0
            };
            if map.insert(id.trim().to_owned(), t.to_owned()).is_some() {
                return None;
            }
        }
    }
    (!map.is_empty()
        && map
            .iter()
            .all(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty()))
    .then_some(map)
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
