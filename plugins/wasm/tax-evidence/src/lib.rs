use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
pub struct Document<'a> {
    pub bytes: &'a [u8],
    pub text: &'a str,
    pub evidence: &'a str,
}
pub struct Item<'a> {
    pub category: &'a str,
    pub hash: [u8; 32],
    pub evidence: &'a str,
    pub attachment: Option<&'a [u8]>,
}
pub struct Packet<'a> {
    pub index: Vec<Item<'a>>,
    pub missing: BTreeSet<&'a str>,
}
pub fn prepare<'a>(
    docs: &[Document<'a>],
    required: &[&'a str],
    redact: bool,
) -> Option<Packet<'a>> {
    let mut missing: BTreeSet<_> = required.iter().copied().collect();
    let mut index = vec![];
    for d in docs {
        if d.bytes.is_empty() || d.evidence.trim().is_empty() {
            return None;
        }
        let text = d.text.to_lowercase();
        let category = [
            ("donation", "기부금"),
            ("medical", "의료비"),
            ("invoice", "세금계산서"),
            ("receipt", "영수증"),
        ]
        .into_iter()
        .find(|(a, b)| text.contains(a) || text.contains(b))
        .map_or("undecided", |(a, _)| a);
        missing.remove(category);
        index.push(Item {
            category,
            hash: Sha256::digest(d.bytes).into(),
            evidence: d.evidence,
            attachment: (!redact).then_some(d.bytes),
        })
    }
    Some(Packet { index, missing })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let p = prepare(
            &[Document {
                bytes: b"abc",
                text: "기부금",
                evidence: "p1",
            }],
            &["donation", "medical"],
            true,
        )
        .unwrap();
        assert_eq!(p.missing, BTreeSet::from(["medical"]));
        assert!(p.index[0].attachment.is_none());
        assert_eq!(p.index[0].hash[0], 0xba);
    }
}
