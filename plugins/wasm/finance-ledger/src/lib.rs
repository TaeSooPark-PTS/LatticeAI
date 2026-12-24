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
        if total <= 0 || items.iter().any(|(_, c)| *c == 0) {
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

pub fn from_table(evidence: &str, rows: &[(&str, &str)], payment: &str) -> Option<Entry> {
    from_currency(
        evidence,
        rows,
        payment,
        if rows.iter().any(|(k, _)| {
            matches!(
                k.trim(),
                "합계" | "총액" | "합계금액" | "받을금액" | "결제금액"
            )
        }) {
            "KRW"
        } else {
            "USD"
        },
    )
}
pub fn from_currency(
    evidence: &str,
    rows: &[(&str, &str)],
    payment: &str,
    currency: &str,
) -> Option<Entry> {
    let digits = match currency {
        "KRW" | "JPY" | "VND" | "CLP" => 0,
        "KWD" | "BHD" | "OMR" | "JOD" | "TND" => 3,
        "USD" | "EUR" | "GBP" | "CNY" | "CAD" | "CHF" | "AUD" | "INR" => 2,
        _ => return None,
    };
    let mut items = vec![];
    let mut total = None;
    for &(label, amount) in rows {
        let amount = amount.trim();
        let amount = if currency == "KRW" {
            amount
                .strip_prefix('₩')
                .unwrap_or(amount)
                .trim()
                .trim_end_matches('원')
                .trim()
        } else {
            amount
        };
        let negative = amount.starts_with('-');
        let amount = amount.strip_prefix('-').unwrap_or(amount);
        let (units, frac) = amount.split_once('.').unwrap_or((amount, ""));
        let mut groups = units.split(',');
        let first = groups.next()?;
        if first.is_empty()
            || (units.contains(',') && first.len() > 3)
            || groups.any(|g| g.len() != 3)
            || frac.len() > digits
            || amount.ends_with('.')
        {
            return None;
        }
        let raw = format!("{}{frac:0<digits$}", units.replace(',', ""));
        if !raw.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let cents = raw.parse::<i64>().ok()? * if negative { -1 } else { 1 };
        if label.trim().eq_ignore_ascii_case("total")
            || matches!(
                label.trim(),
                "합계" | "총액" | "합계금액" | "받을금액" | "결제금액"
            )
        {
            if total.replace(cents).is_some() {
                return None;
            }
        } else {
            items.push((label, cents))
        }
    }
    Entry::receipt(evidence, &items, total?, payment)
}
#[test]
fn receipt_rows() {
    let e = from_table(
        "doc",
        &[("food", "1.02"), ("tax", "0.07"), ("total", "1.09")],
        "cash",
    )
    .unwrap();
    assert_eq!(e.lines[2].signed_cents, -109);
    assert!(from_table("doc", &[("food", "1.02"), ("total", "1.03")], "cash").is_none());
}
#[test]
fn won() {
    for total in ["합계", "총액"] {
        let rows = [("food", "12,000"), (total, "12000")];
        assert_eq!(
            from_currency("r", &rows, "cash", "KRW").unwrap().lines[0].signed_cents,
            12000
        );
    }
    assert!(from_currency("r", &[("a", "12,00"), ("total", "1200")], "x", "KRW").is_none());
}
