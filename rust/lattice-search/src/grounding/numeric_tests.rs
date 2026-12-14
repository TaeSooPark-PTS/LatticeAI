use super::*;

fn quote_passages() -> Vec<EvidencePassage> {
    vec![
        EvidencePassage {
            id: "cell:quote-a:unit".into(),
            title: "공급사 A 견적서 단가".into(),
            text: "공급사 A 견적 단가는 1,200,000원이다.".into(),
            is_superseded: false,
            confidence: 0.95,
        },
        EvidencePassage {
            id: "cell:quote-b:unit".into(),
            title: "공급사 A 개정 견적서 단가".into(),
            text: "공급사 A 개정 견적 단가는 1,320,000원이다.".into(),
            is_superseded: false,
            confidence: 0.95,
        },
    ]
}

#[test]
fn thousands_separators_and_korean_units_are_the_same_number() {
    let verdict = verify_grounding_and_abstention(
        "공급사 A 견적 단가는 얼마인가?",
        &quote_passages(),
        Some("공급사 A 견적 단가는 120만 원이다."),
        &["cell:quote-a:unit".into()],
    );
    assert!(!verdict.claim_verdicts[0].numeric_mismatch, "{verdict:?}");
    assert!(verdict.claim_verdicts[0].supported, "{verdict:?}");
    let wrong = verify_grounding_and_abstention(
        "공급사 A 견적 단가는 얼마인가?",
        &quote_passages(),
        Some("공급사 A 견적 단가는 130만 원이다."),
        &["cell:quote-a:unit".into()],
    );
    assert!(wrong.claim_verdicts[0].numeric_mismatch);
}

fn receipt(inputs: &[&str]) -> ComputedReceipt {
    ComputedReceipt {
        id: "calc:diff".into(),
        label: "공급사 A 개정 견적 단가 차액".into(),
        inputs: inputs.iter().map(|id| id.to_string()).collect(),
        formula: "1320000 - 1200000".into(),
        result: lattice_knowledge::numeric::Decimal::from_int(120_000),
    }
}

#[test]
fn a_rust_computed_difference_is_evidence_not_a_numeric_mismatch() {
    let answer = "공급사 A 개정 견적 단가 차액은 12만 원이다.";
    let plain = verify_grounding_and_abstention(
        "공급사 A 개정 견적 단가 차액은?",
        &quote_passages(),
        Some(answer),
        &[],
    );
    assert!(plain.claim_verdicts[0].numeric_mismatch);
    let receipts = [receipt(&["cell:quote-a:unit", "cell:quote-b:unit"])];
    let verdict = verify_grounding_with_receipts(
        "공급사 A 개정 견적 단가 차액은?",
        &quote_passages(),
        Some(answer),
        &["calc:diff".into()],
        &receipts,
    );
    assert!(!verdict.claim_verdicts[0].numeric_mismatch, "{verdict:?}");
    assert!(verdict.claim_verdicts[0].supported, "{verdict:?}");
    assert!(!verdict.should_abstain);
    assert_eq!(verdict.citation_precision, 1.0);
}

#[test]
fn receipts_over_missing_or_superseded_inputs_are_not_admitted() {
    let mut passages = quote_passages();
    assert!(receipt_passages(&passages, &[receipt(&["cell:unknown"])]).is_empty());
    assert!(receipt_passages(&passages, &[receipt(&[])]).is_empty());
    passages[1].is_superseded = true;
    assert!(receipt_passages(
        &passages,
        &[receipt(&["cell:quote-a:unit", "cell:quote-b:unit"])]
    )
    .is_empty());
}
