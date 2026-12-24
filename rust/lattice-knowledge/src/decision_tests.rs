use super::*;

const TODAY: &str = "2026-12-25";

fn body(target: Option<Target>) -> DecisionBody {
    DecisionBody {
        title: " 번역 업체 선정 ".into(),
        options: vec!["한빛번역".into(), "새길번역".into()],
        chosen: 0,
        reason: "작년에 납기를 지켰다".into(),
        assumptions: vec!["단가가 오르지 않는다".into(), " ".into()],
        expected: Expectation {
            statement: "비용이 1,250만 원을 넘지 않는다".into(),
            probability: 70,
            target,
        },
        review_on: "2027년 3월 31일".into(),
    }
}

#[test]
fn a_decision_keeps_what_was_written_and_normalizes_the_review_day() {
    let checked = body(None).checked(TODAY).expect("decision");
    assert_eq!(checked.title, "번역 업체 선정");
    assert_eq!(checked.choice(), "한빛번역");
    assert_eq!(checked.assumptions, vec!["단가가 오르지 않는다"]);
    assert_eq!(checked.review_on, "2027-03-31");
}

#[test]
fn incomplete_decisions_are_refused_with_the_reason() {
    let refused = |change: fn(&mut DecisionBody)| {
        let mut draft = body(None);
        change(&mut draft);
        draft.checked(TODAY).expect_err("refused")
    };
    assert_eq!(
        refused(|d| d.title = " ".into()),
        DecisionError::MissingTitle
    );
    assert_eq!(
        refused(|d| d.options = vec!["같다".into(), "같다".into()]),
        DecisionError::TooFewOptions
    );
    assert_eq!(
        refused(|d| d.options = vec!["x".into(); MAX_OPTIONS + 1]),
        DecisionError::TooManyOptions
    );
    assert_eq!(refused(|d| d.chosen = 2), DecisionError::UnknownChoice);
    assert_eq!(
        refused(|d| d.assumptions = vec!["a".into(); MAX_ASSUMPTIONS + 1]),
        DecisionError::TooManyAssumptions
    );
    assert_eq!(
        refused(|d| d.expected.statement = String::new()),
        DecisionError::MissingExpectation
    );
    assert_eq!(
        refused(|d| d.expected.probability = 101),
        DecisionError::ProbabilityOutOfRange
    );
    assert!(matches!(
        refused(|d| d.review_on = "내년쯤".into()),
        DecisionError::UnreadableDay { .. }
    ));
    assert!(matches!(
        refused(|d| d.reason = "가".repeat(MAX_TEXT + 1)),
        DecisionError::TextTooLong { .. }
    ));
}

#[test]
fn days_are_read_the_way_people_write_them() {
    for text in [
        "2026년 12월 24일",
        "2026년12월24일",
        "2026-12-24",
        "2026. 12. 24.",
        "2026/12/24",
    ] {
        assert_eq!(
            parse_day(text, TODAY).as_deref(),
            Some("2026-12-24"),
            "{text}"
        );
    }
    assert_eq!(parse_day("12월 24일", TODAY).as_deref(), Some("2027-12-24"));
    assert_eq!(parse_day("12월 31일", TODAY).as_deref(), Some("2026-12-31"));
    for text in ["2026년 2월 30일", "2026-13-01", "12월", "1,250만 원", ""] {
        assert_eq!(parse_day(text, TODAY), None, "{text}");
    }
}

#[test]
fn amounts_keep_their_unit_and_refuse_more_than_one_number() {
    let read = |text: &str| parse_amount(text).map(|(value, unit)| (value.to_string(), unit));
    let won = Some(("12500000".to_string(), "KRW".to_string()));
    for text in ["1,250만 원", "1250만원", "₩12,500,000", "12500000 KRW"] {
        assert_eq!(read(text), won, "{text}");
    }
    assert_eq!(read("35%"), Some(("35".into(), "%".into())));
    assert_eq!(read("-3.5 kg"), Some(("-3.5".into(), "kg".into())));
    for text in ["", "약 천만 원", "100원에서 200원", "₩100원"] {
        assert_eq!(read(text), None, "{text}");
    }
}

#[test]
fn a_measured_result_is_compared_without_asking_the_person() {
    let target = Target::read(Comparator::AtMost, "1,250만 원", TODAY).expect("target");
    let decision = body(Some(target)).checked(TODAY).expect("decision");
    let report = |actual: &str| ReportedOutcome {
        actual: actual.into(),
        happened: Some(true),
        wrong_assumptions: vec![0, 0],
        ..Default::default()
    };
    let missed = compare(&decision, &report("1,400만 원"), TODAY).expect("compared");
    assert!(!missed.came_true);
    assert_eq!(missed.basis, Basis::Measured);
    assert_eq!(
        missed.difference.map(|d| d.to_string()).as_deref(),
        Some("1500000")
    );
    assert_eq!(
        missed.difference_percent.map(|d| d.to_string()).as_deref(),
        Some("12")
    );
    assert_eq!(missed.wrong_assumptions, vec![0]);
    assert!(
        compare(&decision, &report("1,250만 원"), TODAY)
            .expect("equal")
            .came_true
    );
    assert!(matches!(
        compare(&decision, &report("9,000달러"), TODAY),
        Err(DecisionError::UnitMismatch { .. })
    ));
    assert_eq!(
        compare(&decision, &report(""), TODAY),
        Err(DecisionError::MissingOutcome)
    );
}

#[test]
fn a_loss_that_is_smaller_than_expected_is_a_positive_difference() {
    let target = Target::read(Comparator::AtLeast, "-100만 원", TODAY).expect("target");
    let decision = body(Some(target)).checked(TODAY).expect("decision");
    let report = ReportedOutcome {
        actual: "-50만 원".into(),
        ..Default::default()
    };
    let compared = compare(&decision, &report, TODAY).expect("compared");
    assert!(compared.came_true);
    assert_eq!(
        compared
            .difference_percent
            .map(|d| d.to_string())
            .as_deref(),
        Some("50")
    );
}

#[test]
fn a_day_target_counts_the_days_between() {
    let target = Target::read(Comparator::AtMost, "2026년 12월 24일", TODAY).expect("target");
    assert!(matches!(target, Target::Day { .. }));
    let decision = body(Some(target)).checked(TODAY).expect("decision");
    let report = ReportedOutcome {
        actual: "2027년 1월 2일".into(),
        ..Default::default()
    };
    let late = compare(&decision, &report, TODAY).expect("compared");
    assert!(!late.came_true);
    assert_eq!(late.difference, Some(Decimal::from_int(9)));
    let unreadable = ReportedOutcome {
        actual: "아직".into(),
        ..Default::default()
    };
    assert!(matches!(
        compare(&decision, &unreadable, TODAY),
        Err(DecisionError::UnreadableDay { .. })
    ));
}

#[test]
fn a_decision_without_a_target_needs_a_yes_or_no() {
    let decision = body(None).checked(TODAY).expect("decision");
    assert_eq!(
        compare(&decision, &ReportedOutcome::default(), TODAY),
        Err(DecisionError::MissingOutcome)
    );
    let said = ReportedOutcome {
        happened: Some(true),
        wrong_assumptions: vec![1],
        ..Default::default()
    };
    assert_eq!(
        compare(&decision, &said, TODAY),
        Err(DecisionError::UnknownAssumption)
    );
    let said = ReportedOutcome {
        happened: Some(true),
        ..Default::default()
    };
    let compared = compare(&decision, &said, TODAY).expect("compared");
    assert_eq!(
        (compared.came_true, compared.basis),
        (true, Basis::Reported)
    );
}
