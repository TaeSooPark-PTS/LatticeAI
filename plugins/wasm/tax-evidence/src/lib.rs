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
        let text = d.text.to_lowercase().split_whitespace().collect::<String>();
        let category = [
            ("donation", "기부금"),
            ("medical", "의료비"),
            ("invoice", "세금계산서"),
            ("cash_receipt", "현금영수증"),
            ("card", "카드전표"),
            ("education", "교육비"),
            ("insurance", "보험료"),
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

impl Packet<'_> {
    pub fn redacted_index(&self) -> Vec<(&str, [u8; 32], [u8; 32])> {
        self.index
            .iter()
            .map(|i| {
                (
                    i.category,
                    i.hash,
                    Sha256::digest(i.evidence.as_bytes()).into(),
                )
            })
            .collect()
    }
}
#[test]
fn anonymize() {
    let d = Document {
        bytes: b"receipt",
        text: "medical",
        evidence: "name/file#page1",
    };
    let packet = prepare(&[d], &["medical", "receipt"], true).unwrap();
    let index = packet.redacted_index();
    assert_eq!(index[0].0, "medical");
    assert_eq!(
        index[0].2,
        <[u8; 32]>::from(Sha256::digest(b"name/file#page1"))
    );
    assert!(packet.missing.contains("receipt"));
}
