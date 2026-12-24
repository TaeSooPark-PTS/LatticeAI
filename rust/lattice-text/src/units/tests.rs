use super::*;

fn decimal(text: &str) -> Decimal {
    Decimal::parse(text).expect("decimal")
}

fn verdicts(text: &str) -> Vec<Verdict> {
    audit(text).iter().map(|finding| finding.verdict).collect()
}

fn assert_all(verdict: Verdict, claims: &[&str]) {
    for claim in claims {
        assert_eq!(
            verdicts(claim),
            vec![verdict],
            "{claim}: {:?}",
            audit(claim)
        );
    }
}

#[test]
fn correct_equations_conversions_and_percentages_are_verified() {
    assert_all(
        Verdict::Verified,
        &[
            "5 km + 300 m = 5.3 km",
            "60 km/h × 2 h = 120 km",
            "총 이동 거리는 60 km/h * 2 h = 120 km입니다.",
            "10 N / 2 m² = 5 Pa",
            "합 5 km + 300 m = 5.3 km",
            "10 Ω × 2 A = 20 V",
            "10 \u{2126} × 2 A = 20 V",
            "9.8 m/s² × 10 kg = 98 N",
            "1 kWh = 3.6 MJ",
            "1 mile = 1.609 km",
            "1평 = 3.3㎡",
            "25 °C = 77 °F",
            "-40 °C = -40 °F",
            "25°C - 20°C = 5°C",
            "1,200,000원 × 3 = 3,600,000원",
            "3억 2천만원 + 8천만원 = 4억원",
            "2만 5,000원 × 2 = 5만원",
            "3개 × 1,000원 = 3,000원",
            "$1.5 million × 2 = $3 million",
            "30 / 120 = 25%",
            "100원 × 10% = 10원",
            "2^10 = 1024",
            "$5/kg × 2 kg = $10",
            "(3 + 4) × 2 = 14",
            "- 12 + 30 = 42",
            "1) 12 + 30 = 42",
            "**12 + 30 = 42**입니다",
            "합계(3 + 4 = 7)",
            "10 km (6.2 miles)",
            "1시간은 60분이다",
            "1 mile is about 1.6 km.",
            "120명 중 30명(25%)",
            "30 out of 120 (25%)",
            "매출이 100만원에서 120만원으로 20% 증가했다",
            "from 100 to 80, a 20% decrease",
            "점유율이 5%에서 7%로 2%p 상승",
            "1 / 3 = 0.33",
            "1년 = 12개월",
        ],
    );
}

#[test]
fn wrong_results_report_the_expected_value() {
    assert_all(
        Verdict::Wrong,
        &[
            "5 km + 300 m = 5.5 km",
            "7 × 8 = 57",
            "1 mile = 1.8 km",
            "25 °C = 80 °F",
            "0.1 + 0.2 = 0.4",
            "1,000,000 + 1 = 1,000,000",
            "10 km (7.5 miles)",
            "120명 중 30명(30%)",
            "100만원에서 120만원으로 25% 증가",
            "100에서 80으로 20% 증가",
            "5%에서 7%로 3%p 상승",
            "3억 2천만원 + 8천만원 = 5억원",
        ],
    );
    let text = "거리: 5 km + 300 m = 5.5 km 입니다";
    let finding = &audit(text)[0];
    assert_eq!(finding.expected, Some(decimal("5.3")));
    assert_eq!(finding.stated, Some(decimal("5.5")));
    assert_eq!(finding.unit.as_deref(), Some("km"));
    assert_eq!(&text[finding.start..finding.end], finding.claim);
    assert_eq!(finding.claim, "5 km + 300 m = 5.5 km");
}

#[test]
fn no_calculation_with_mismatched_units_passes() {
    let measures = [
        "m", "kg", "s", "A", "K", "mol", "cd", "GB", "rpm", "m²", "L", "N", "Pa", "J", "W", "V",
        "Ω", "km/h", "원", "달러", "유로", "명", "개", "%p", "개월",
    ];
    for left in measures {
        for right in measures.iter().filter(|right| **right != left) {
            for claim in [
                format!("2 {left} + 3 {right} = 5 {left}"),
                format!("2 {left} - 1 {right} = 1 {right}"),
                format!("2 {left} × 3 = 6 {right}"),
                format!("6 {left} = 6 {right}"),
            ] {
                let found = audit(&claim);
                assert_eq!(found.len(), 1, "{claim}");
                assert!(
                    matches!(found[0].verdict, Verdict::UnitMismatch | Verdict::Undecided),
                    "{claim}: {:?}",
                    found[0]
                );
            }
        }
    }
    assert_all(
        Verdict::UnitMismatch,
        &[
            "5 km + 3 kg = 8 km",
            "10,000원 + 5달러 = 10,005원",
            "60 km/h × 2 h = 120 km/h",
            "2 m × 3 m = 6 m",
            "2 A × 3 = 6 C",
            "5 m × 3 s = 15 s",
            "2시간 + 3 = 5시간",
            "10,000원 × 8시간 = 80,000달러",
        ],
    );
}

#[test]
fn a_price_or_rate_written_without_its_per_is_not_called_a_mismatch() {
    for claim in [
        "시급 10,000원 × 8시간 = 80,000원",
        "시급 10,000원 × 8시간 × 5일 = 400,000원",
        "시급 10,000원 × 8시간 × 3명 = 240,000원",
        "시급 10,000원 × 30분 = 5,000원",
        "시급 10,000원 × 8시간 + 5,000원 = 85,000원",
        "80,000원 ÷ 8시간 = 10,000원",
        "80,000원 ÷ 10,000원 = 8시간",
        "3,000원 × 5 kg = 15,000원",
        "하루 30 km × 5일 = 150 km",
        "300 km ÷ 3시간 = 100 km",
    ] {
        let found = audit(claim);
        assert_eq!(found.len(), 1, "{claim}");
        assert_eq!(found[0].verdict, Verdict::Undecided, "{claim}: {found:?}");
        assert_eq!(found[0].reason, Some(Reason::ImpliedRate), "{claim}");
    }
    assert_all(
        Verdict::Verified,
        &[
            "10,000원/시간 × 8시간 = 80,000원",
            "3개 × 1,000원 = 3,000원",
        ],
    );
}

#[test]
fn unclear_claims_are_undecided_instead_of_verified() {
    let cases = [
        ("1 GB = 1024 MB", Reason::AmbiguousUnit),
        ("1년 = 365일", Reason::AmbiguousUnit),
        ("100 + 10% = 110", Reason::AmbiguousPercent),
        ("2 × 20 °C = 40 °C", Reason::AbsoluteTemperature),
        ("$1 = 1,400원", Reason::DeclaredRate),
        ("1박스 = 12개", Reason::DeclaredRate),
        ("5 / 0 = 0", Reason::DivisionByZero),
        ("1 kg = 2 lb", Reason::Rounding),
        ("2 / 3 = 0.66", Reason::Rounding),
        ("10^38 × 10^38 = 1", Reason::Overflow),
    ];
    for (claim, reason) in cases {
        let found = audit(claim);
        assert_eq!(found.len(), 1, "{claim}");
        assert_eq!(found[0].verdict, Verdict::Undecided, "{claim}: {found:?}");
        assert_eq!(found[0].reason, Some(reason), "{claim}");
    }
}

#[test]
fn text_without_a_checkable_claim_is_left_alone() {
    for text in [
        "",
        "x + 5 = 10",
        "2x + 5 = 10",
        "f(5) = 10",
        "log 100 = 2",
        "sqrt(16) = 4",
        "assert 5 == 6",
        "if a <= 5 = 3",
        "1 << 3 = 8",
        "2 ** 3 = 8",
        "https://example.com/?a=5&b=6",
        "버전 1.2.3 = 최신",
        "사과 3개 + 배 2개 = 5개",
        "사과 3개, 배 2개 = 5개",
        "5km는 3000m보다 길다",
        "5 km (2시간)",
        "5분의 1 = 0.2",
        "0x1F = 31",
        "from 67.8 MB to 64 KiB",
        "1010₂ = 10",
        "$5 \\times 3 = 15$",
        "$5 + 3 = 8$",
        "2026-12-24 14:30 회의",
        "인구 3만 2024년 기준",
        "120명 중 30명은 25% 증가",
        "가 | 나 = 다 ½ ㎏",
    ] {
        assert!(audit(text).is_empty(), "{text}: {:?}", audit(text));
    }
}

#[test]
fn table_totals_are_recomputed_per_column() {
    let table = "| 항목 | 금액 | 비중 | 단가 | 수량 |\n|---|---:|---|---|---|\n\
        | A | 1,000원 | 33.3% | 10 | 3 |\n| B | 2,000원 | 33.3% | 20 | - |\n\
        | 소계 | 3,000원 | 66.6% | | 3 |\n| C | (500)원 | 33.3% | 30 | 4 |\n\
        | **합계** | **2,600원** | 100% | 99 | 7 |\n";
    let found = audit(&table.replace("(500)원", "-500원"));
    let seen: Vec<_> = found
        .iter()
        .map(|finding| (finding.kind, finding.verdict, finding.expected))
        .collect();
    assert_eq!(
        seen,
        vec![
            (ClaimKind::Total, Verdict::Wrong, Some(decimal("2500"))),
            (ClaimKind::Total, Verdict::Undecided, Some(decimal("99.9"))),
            (ClaimKind::Total, Verdict::Verified, Some(decimal("7"))),
        ]
    );
    assert_eq!(found[0].claim, "**2,600원**");

    let mixed = "| a | b |\n|-|-|\n| x | 1 km |\n| y | 500 m |\n| total | 1.5 km |";
    assert_eq!(verdicts(mixed), vec![Verdict::Verified]);
    let broken = mixed.replace("500 m", "500 g");
    assert_eq!(verdicts(&broken), vec![Verdict::UnitMismatch]);
}

#[test]
fn values_convert_and_evaluate_with_explicit_rounding() {
    let half_up = Rounding::HalfUp;
    let convert = |value: &str, from: &str, to: &str, places| {
        convert(decimal(value), from, to, places, half_up)
    };
    assert_eq!(convert("1", "inch", "mm", 6), Ok(decimal("25.4")));
    assert_eq!(convert("1", "gal", "L", 9), Ok(decimal("3.785411784")));
    assert_eq!(convert("1", "acre", "㎡", 7), Ok(decimal("4046.8564224")));
    assert_eq!(convert("1", "atm", "Torr", 6), Ok(decimal("760")));
    assert_eq!(convert("1", "psi", "Pa", 3), Ok(decimal("6894.757")));
    assert_eq!(convert("1", "mmHg", "Pa", 6), Ok(decimal("133.322387")));
    assert_eq!(convert("1", "lbf", "N", 13), Ok(decimal("4.4482216152605")));
    assert_eq!(convert("1", "Btu", "J", 8), Ok(decimal("1055.05585262")));
    assert_eq!(convert("1", "hp", "W", 6), Ok(decimal("745.699872")));
    assert_eq!(convert("1", "PS", "W", 5), Ok(decimal("735.49875")));
    assert_eq!(convert("1", "kgf", "N", 5), Ok(decimal("9.80665")));
    assert_eq!(convert("1", "cal", "J", 3), Ok(decimal("4.184")));
    assert_eq!(convert("100", "mph", "km/h", 4), Ok(decimal("160.9344")));
    assert_eq!(convert("1", "knot", "km/h", 3), Ok(decimal("1.852")));
    assert_eq!(convert("180", "deg", "rad", 9), Ok(decimal("3.141592654")));
    assert_eq!(convert("0", "K", "°F", 2), Ok(decimal("-459.67")));
    assert_eq!(convert("1", "TiB", "GiB", 0), Ok(decimal("1024")));
    assert_eq!(convert("1", "g/cm^3", "kg/m³", 0), Ok(decimal("1000")));
    assert!(matches!(
        convert("1", "kg", "m", 2),
        Err(Reason::DimensionMismatch { .. })
    ));
    assert_eq!(
        convert("1", "zorkmid", "m", 2),
        Err(Reason::UnknownUnit("zorkmid".into()))
    );
    assert_eq!(
        evaluate("2 kg × 3 m/s^2", "N", 2, half_up),
        Ok(decimal("6"))
    );
    assert_eq!(evaluate("2 + 3 × 4", "", 2, half_up), Ok(decimal("14")));
    assert_eq!(evaluate("2 +", "", 2, half_up), Err(Reason::Unsupported));
}

#[test]
fn hostile_input_is_bounded() {
    let nested = format!("{}1{} = 1", "(".repeat(5_000), ")".repeat(5_000));
    assert!(audit(&nested).is_empty());
    for text in [
        "1 ".repeat(20_000),
        "1=".repeat(20_000),
        "1만 ".repeat(20_000),
    ] {
        audit(&text);
    }
    for text in [
        "9".repeat(500) + " = 1",
        "1e999 = 1".into(),
        "1 = 1e-99".into(),
    ] {
        assert!(!verdicts(&text).contains(&Verdict::Verified), "{text}");
    }
}

#[test]
fn findings_survive_serialization() {
    let found = audit("5 km + 3 kg = 8 km, 7 × 8 = 57");
    assert_eq!(found.len(), 2);
    let encoded = serde_json::to_string(&found).expect("encode");
    let decoded: Vec<Finding> = serde_json::from_str(&encoded).expect("decode");
    assert_eq!(decoded, found);
}
