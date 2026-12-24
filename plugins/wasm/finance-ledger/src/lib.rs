#[derive(Clone, Debug)]
pub struct Posting {
    pub account: String,
    pub signed_cents: i64,
}
pub struct Entry {
    evidence: String,
    lines: Vec<Posting>,
}
impl Entry {
    pub fn balanced(evidence: String, lines: Vec<Posting>) -> Option<Self> {
        if evidence.trim().is_empty()
            || lines.len() < 2
            || lines
                .iter()
                .any(|l| l.account.trim().is_empty() || l.signed_cents == 0)
            || lines
                .iter()
                .map(|l| i128::from(l.signed_cents))
                .sum::<i128>()
                != 0
        {
            return None;
        }
        Some(Self { evidence, lines })
    }
    pub fn receipt(source: &str, items: &[(&str, i64)], total: i64, payment: &str) -> Option<Self> {
        if total <= 0 || items.iter().any(|(_, c)| *c <= 0) {
            return None;
        }
        let mut lines: Vec<_> = items
            .iter()
            .map(|(a, c)| Posting {
                account: a.to_string(),
                signed_cents: *c,
            })
            .collect();
        lines.push(Posting {
            account: payment.to_string(),
            signed_cents: -total,
        });
        Self::balanced(source.to_string(), lines)
    }
    pub fn authoritative_local_record(&self) -> (&str, &[Posting]) {
        (&self.evidence, &self.lines)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let rows = [("food", 15), ("tax", 2)];
        assert!(Entry::receipt("r", &rows, 18, "cash").is_none());
        assert_eq!(
            Entry::receipt("r", &rows, 17, "cash")
                .unwrap()
                .authoritative_local_record()
                .1
                .len(),
            3
        );
    }
}
