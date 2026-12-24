use super::*;

const TODAY: &str = "2026-12-01";

fn variable(name: &str, base: &str, changed: &str) -> Variable {
    Variable {
        name: name.into(),
        base: base.into(),
        changed: changed.into(),
    }
}

fn formula(name: &str, expression: &str) -> Formula {
    Formula {
        name: name.into(),
        expression: expression.into(),
    }
}

fn task(name: &str, days: &str, after: &[&str]) -> Task {
    Task {
        name: name.into(),
        days: days.into(),
        after: after.iter().map(|name| name.to_string()).collect(),
    }
}

fn translation() -> Branch {
    Branch {
        variables: vec![
            variable("분량", "300쪽", "450쪽"),
            variable("하루 분량", "30쪽", ""),
            variable("하루 인건비", "50만 원", ""),
            variable("세율", "10%", ""),
        ],
        formulas: vec![
            formula("총비용", "인건비 + 인건비 × 세율"),
            formula("인건비", "총 기간 * 하루 인건비"),
        ],
        tasks: vec![
            task("인쇄", "1주", &["감수"]),
            task("번역", "분량 / 하루 분량", &[]),
            task("감수", "5일", &["번역"]),
        ],
        start: "2026년 12월 24일".into(),
        assumed_false: vec![],
    }
}

fn effect_of<'a>(outcome: &'a Outcome, name: &str) -> &'a Effect {
    outcome
        .effects
        .iter()
        .find(|effect| effect.name == name)
        .expect(name)
}

#[test]
fn a_changed_value_moves_the_schedule_and_the_cost() {
    let outcome = simulate(&translation(), TODAY).expect("outcome");
    let work = &outcome.schedule[1];
    assert_eq!(
        (work.base_start.as_str(), work.base_end.as_str()),
        ("2026-12-24", "2027-01-02")
    );
    assert_eq!(work.changed_end, "2027-01-07");
    let print = &outcome.schedule[0];
    assert_eq!(
        (print.base_end.as_str(), print.changed_end.as_str()),
        ("2027-01-14", "2027-01-19")
    );
    assert_eq!(print.days, 5);
    let cost = effect_of(&outcome, "총비용");
    assert_eq!(cost.base.to_string(), "12100000");
    assert_eq!(cost.changed.to_string(), "14850000");
    assert_eq!(cost.unit, "KRW");
    assert_eq!(cost.difference.to_string(), "2750000");
    assert_eq!(cost.percent.map(|p| p.to_string()), Some("22.73".into()));
    assert!(effect_of(&outcome, "하루 분량").difference.is_zero());
}

fn value(expression: &str) -> Result<String, BranchError> {
    let branch = Branch {
        variables: vec![
            variable("단가", "1,250만 원", ""),
            variable("단가 인상", "2", ""),
        ],
        formulas: vec![formula("답", expression)],
        ..Default::default()
    };
    simulate(&branch, TODAY).map(|outcome| {
        let answer = effect_of(&outcome, "답");
        format!("{} {}", answer.base, answer.unit)
            .trim()
            .to_string()
    })
}

#[test]
fn formulas_follow_the_usual_order_and_keep_units() {
    assert_eq!(value("2 + 3 * 4"), Ok("14".into()));
    assert_eq!(value("(2 + 3) * -4"), Ok("-20".into()));
    assert_eq!(value("단가 * 단가 인상"), Ok("25000000 KRW".into()));
    assert_eq!(value("단가 - (100만 원) - 0"), Ok("11500000 KRW".into()));
    assert_eq!(value("단가 / 500만 원"), Ok("2.5".into()));
    assert_eq!(value("단가 / 3명"), Ok("4166666.666667 KRW".into()));
    assert_eq!(value("1 / 3"), Ok("0.333333".into()));
}

#[test]
fn unclear_formulas_are_refused() {
    let unit = |left: &str, right: &str| BranchError::UnitMismatch {
        left: left.into(),
        right: right.into(),
    };
    assert_eq!(value("단가 + 3명"), Err(unit("KRW", "명")));
    assert_eq!(value("단가 + 100달러"), Err(unit("KRW", "USD")));
    assert_eq!(value("단가 * 단가"), Err(unit("KRW", "KRW")));
    assert_eq!(
        value("단가표 * 2"),
        Err(BranchError::UnknownName {
            text: "단가표".into()
        })
    );
    assert_eq!(
        value("답 + 1"),
        Err(BranchError::Circular { name: "답".into() })
    );
    assert_eq!(
        value("1 / 0"),
        Err(BranchError::DivisionByZero { name: "답".into() })
    );
    for text in ["", "2 +", "(2", "2 )", "* 3"] {
        assert_eq!(
            value(text),
            Err(BranchError::UnreadableFormula { name: "답".into() }),
            "{text}"
        );
    }
    assert!(value(&"(".repeat(200)).is_err());
    assert!(value(&"-".repeat(200)).is_err());
    assert!(matches!(
        value("99999999999999999999 * 99999999999999999999"),
        Err(BranchError::Overflow { .. })
    ));
}

#[test]
fn a_schedule_that_cannot_happen_is_refused() {
    let refused = |change: &dyn Fn(&mut Branch)| {
        let mut branch = translation();
        change(&mut branch);
        simulate(&branch, TODAY).expect_err("refused")
    };
    assert_eq!(
        refused(&|b| b.tasks[1].after = vec!["인쇄".into()]),
        BranchError::Circular {
            name: "인쇄".into()
        }
    );
    assert_eq!(
        refused(&|b| b.tasks[1].days = "총 기간".into()),
        BranchError::Circular {
            name: "총 기간".into()
        }
    );
    assert_eq!(
        refused(&|b| b.tasks[2].after = vec!["없는 일".into()]),
        BranchError::UnknownName {
            text: "없는 일".into()
        }
    );
    assert_eq!(
        refused(&|b| b.tasks[2].days = "3명".into()),
        BranchError::NotADuration {
            name: "감수".into()
        }
    );
    assert!(matches!(
        refused(&|b| b.start = String::new()),
        BranchError::UnreadableDay { .. }
    ));
    assert!(matches!(
        refused(&|b| b.tasks.clear()),
        BranchError::UnknownName { .. }
    ));
}

#[test]
fn names_have_to_be_there_and_differ() {
    let mut branch = translation();
    branch.formulas[0].name = "분량".into();
    assert!(matches!(
        simulate(&branch, TODAY),
        Err(BranchError::NameTaken { .. })
    ));
    branch.formulas[0].name = " ".into();
    assert_eq!(simulate(&branch, TODAY), Err(BranchError::MissingName));
    assert_eq!(simulate(&Branch::default(), TODAY), Err(BranchError::Empty));
    branch.variables = vec![variable("가", "1", ""); MAX_ENTRIES + 1];
    assert_eq!(simulate(&branch, TODAY), Err(BranchError::TooMany));
}
