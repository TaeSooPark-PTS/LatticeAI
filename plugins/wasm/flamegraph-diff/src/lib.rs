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
    use std::io::Read;
    let mut bytes = vec![];
    let data = if data.starts_with(&[31, 139]) {
        flate2::read::GzDecoder::new(data)
            .take(16777217)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > 16777216 {
            return None;
        }
        bytes.as_slice()
    } else {
        data
    };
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

pub fn regressions(
    before: &Profile,
    after: &Profile,
    commit: &str,
) -> Option<Vec<(String, i128, String)>> {
    let mut delta = Profile::new();
    for (stack, cost, _) in diff(before, after, commit)? {
        let name = stack.rsplit(';').next()?;
        let entry = delta.entry(name.to_owned()).or_default();
        *entry = entry.checked_add(cost)?;
    }
    delta.retain(|_, v| *v > 0);
    diff(&Profile::new(), &delta, commit)
}
#[test]
fn aggregate() {
    let r = regressions(
        &collapsed("a;x 1").unwrap(),
        &collapsed("a;x 4\nb;x 3\nc;y 5").unwrap(),
        "head",
    )
    .unwrap();
    assert_eq!(r[0], ("x".into(), 6, "head".into()));
}
pub fn flame(before: &Profile, after: &Profile) -> Option<String> {
    #[derive(Default)]
    struct Node<'a> {
        weight: u128,
        delta: i128,
        children: BTreeMap<&'a str, Node<'a>>,
    }
    let mut root = Node::default();
    let mut depth = 0;
    for stack in before
        .keys()
        .chain(after.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let a = before.get(stack).copied().unwrap_or_default();
        let b = after.get(stack).copied().unwrap_or_default();
        let weight = a.unsigned_abs().max(b.unsigned_abs());
        root.weight = root.weight.checked_add(weight)?;
        let mut node = &mut root;
        for (i, name) in stack.split(';').enumerate() {
            if i >= 128 {
                return None;
            }
            depth = depth.max(i + 1);
            node = node.children.entry(name).or_default();
            node.weight += weight;
            node.delta = node.delta.checked_add(b.checked_sub(a)?)?;
        }
    }
    let height = depth * 24;
    let mut svg =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="960" height="{height}">"#);
    let mut queue = vec![(&root, 0., height)];
    let unit = 960. / root.weight.max(1) as f64;
    while let Some((node, mut x, y)) = queue.pop() {
        for (name, child) in &node.children {
            let w = child.weight as f64 * unit;
            let y = y - 24;
            let color = match child.delta.cmp(&0) {
                std::cmp::Ordering::Greater => "salmon",
                std::cmp::Ordering::Less => "lightblue",
                _ => "silver",
            };
            let label = name
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let delta = child.delta;
            svg.push_str(&format!(r#"<svg x="{x}" y="{y}" width="{w}" height="24"><title>{label} {delta:+}</title><rect width="100%" height="23" fill="{color}"/><text x="3" y="16">{label} {delta:+}</text></svg>"#));
            queue.push((child, x, y));
            x += w;
        }
    }
    svg.push_str("</svg>");
    Some(svg)
}
