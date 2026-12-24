#[derive(Debug, PartialEq)]
pub enum Change {
    Column,
    Formula,
    ConditionalFormat,
    Validation,
}
pub struct ChangeProposal<'a> {
    pub target: &'a str,
    pub change: Change,
    pub value: &'a str,
    pub revision: u64,
}
pub fn propose(
    instruction: &str,
    revision: u64,
    audit: impl Fn(&str) -> bool,
) -> Option<ChangeProposal<'_>> {
    let (verb, rest) = instruction.trim().split_once(' ')?;
    let (target, value) = rest.trim().split_once(' ')?;
    let value = value.trim();
    if target.is_empty()
        || !target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b':')
        || value.is_empty()
    {
        return None;
    }
    let change = match verb {
        "add-column" | "열추가" => Change::Column,
        "set-formula" | "수식" => Change::Formula,
        "highlight" | "강조" => Change::ConditionalFormat,
        "validate" | "검증" => Change::Validation,
        _ => return None,
    };
    if (change == Change::Formula && !value.starts_with('='))
        || ((change != Change::Column || value.starts_with(['=', '+', '-', '@'])) && !audit(value))
    {
        return None;
    }
    Some(ChangeProposal {
        target,
        change,
        value,
        revision,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        assert!(propose("수식 B4 =SUM(B1:B3)", 4, |_| false).is_none());
        assert_eq!(
            propose("수식 B4 =SUM(B1:B3)", 4, |_| true)
                .unwrap()
                .revision,
            4
        );
    }
}

pub fn batch(
    text: &str,
    revision: u64,
    audit: impl Fn(&str) -> bool,
) -> Option<Vec<ChangeProposal<'_>>> {
    let mut targets = std::collections::BTreeSet::new();
    let patches = text
        .lines()
        .map(|s| {
            let patch = propose(s, revision, &audit)?;
            targets
                .insert(patch.target.to_ascii_uppercase())
                .then_some(patch)
        })
        .collect::<Option<Vec<_>>>()?;
    (!patches.is_empty()).then_some(patches)
}
#[test]
fn atomic() {
    assert!(batch("set-formula A2 =1\nset-formula a2 =2", 1, |_| true).is_none());
    assert!(batch("add-column A Cost\nset-formula B2 =BAD()", 1, |s| !s
        .contains("BAD"))
    .is_none());
}
