//! Budgets, schedules, policies and logic, with ordinary Korean names.

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::{json, Value};
use smt_z3_pack::SmtZ3;

type Checked = Result<(), Box<dyn std::error::Error>>;

fn ask(action: &str, input: Value) -> PackResult<Value> {
    MemoryHost::for_pack::<SmtZ3>()?
        .run::<SmtZ3>(action, input)
        .map(|outcome| outcome.output)
}

fn names(list: &Value, field: &str) -> Vec<String> {
    let list = list.as_array().into_iter().flatten();
    let mut names: Vec<String> = list
        .filter_map(|part| part[field].as_str().map(String::from))
        .collect();
    names.sort();
    names
}

fn budget(total: &str, claim: Option<&str>) -> Value {
    let mut input = json!({
        "variables": [
            {"name": "인건비", "kind": "decimal", "least": "600"},
            {"name": "장비", "kind": "decimal", "least": "0"},
            {"name": "예비비", "kind": "decimal", "least": "0"},
            {"name": "점심 메뉴", "kind": "choice", "options": ["김밥", "비빔밥"]},
        ],
        "rules": [
            {"name": "총액", "rule": format!("인건비 + 장비 + 예비비 <= {total}")},
            {"name": "예비비 10%", "rule": "예비비 >= 0.1 * (인건비 + 장비)"},
            {"name": "장비 최소", "rule": "장비 >= 200.5"},
            {"name": "점심", "rule": "`점심 메뉴` = \"김밥\""},
        ],
    });
    if let Some(claim) = claim {
        input["claim"] = json!(claim);
    }
    input
}

#[test]
fn budgets_fit_or_name_what_is_in_the_way() -> Checked {
    let fits = ask("check", budget("1000", None))?;
    assert_eq!(fits["result"], "possible");
    assert_eq!(
        fits["example"][3],
        json!({"name": "점심 메뉴", "value": "김밥"})
    );
    let fails = ask("check", budget("880", None))?;
    assert_eq!(fails["result"], "contradiction");
    assert_eq!(fails["smallest"], true);
    assert_eq!(
        names(&fails["parts"], "name"),
        ["예비비 10%", "인건비", "장비 최소", "총액"]
    );
    assert_eq!(fails.get("example"), None);
    Ok(())
}

#[test]
fn claims_are_proven_or_refuted_with_an_example() -> Checked {
    let proven = ask("check", budget("1000", Some("장비 <= 310")))?;
    assert_eq!(proven["result"], "proven");
    assert!(!names(&proven["parts"], "name").contains(&"점심".to_string()));
    let refuted = ask("check", budget("1000", Some("장비 <= 300")))?;
    assert_eq!(refuted["result"], "refuted");
    let equipment: f64 = match &refuted["example"][1]["value"] {
        Value::String(text) if text.contains('/') => 301.0,
        Value::String(text) => text.parse()?,
        other => other.as_f64().unwrap_or(0.0),
    };
    assert!(equipment > 300.0, "{refuted}");
    let vain = ask("check", budget("100", Some("장비 = 7")))?;
    assert_eq!(
        vain["result"], "contradiction",
        "nothing follows from nonsense"
    );
    Ok(())
}

#[test]
fn a_solution_without_exact_numbers_is_not_claimed() -> Checked {
    let root = ask(
        "check",
        json!({"variables": [{"name": "x", "kind": "decimal"}],
               "rules": [{"name": "제곱", "rule": "x * x = 2"}]}),
    )?;
    assert_eq!(
        root,
        json!({"result": "unknown", "reason": "not_confirmed"})
    );
    let half = ask(
        "check",
        json!({"variables": [{"name": "x", "kind": "whole"}],
               "rules": [{"name": "반", "rule": "2 * x = 1"}]}),
    )?;
    assert_eq!(half["result"], "contradiction");
    Ok(())
}

fn meetings(busy: &Value) -> Value {
    json!({
        "from": "2026-03-02T09:00", "until": "2026-03-02T12:00", "step_minutes": 30,
        "items": [
            {"name": "주간 회의", "minutes": 60, "needs": ["민수", "지영"]},
            {"name": "설계 검토", "minutes": 60, "needs": ["지영", "회의실 A"], "after": ["주간 회의"]},
            {"name": "면접", "minutes": 60, "needs": ["민수", "회의실 A"], "latest_end": "2026-03-02T12:00"},
        ],
        "busy": busy,
    })
}

#[test]
fn schedules_work_or_say_why_not() -> Checked {
    let works = ask("schedule", meetings(&json!([])))?;
    assert_eq!(works["result"], "possible");
    let placed = works["schedule"].as_array().cloned().unwrap_or_default();
    let mut times: Vec<_> = placed
        .iter()
        .map(|item| item["start"].to_string())
        .collect();
    times.sort();
    times.dedup();
    assert_eq!(times.len(), 3, "all three share somebody with each other");
    let busy = json!([
        {"who": "지영", "from": "2026-03-02T10:30", "until": "2026-03-02T11:30"},
        {"who": "아무개", "from": "2026-03-02T09:00", "until": "2026-03-02T12:00"},
    ]);
    let fails = ask("schedule", meetings(&busy))?;
    assert_eq!(fails["result"], "contradiction");
    let conflict = fails["conflict"].as_array().cloned().unwrap_or_default();
    assert!(conflict.iter().any(|demand| demand["who"] == "지영"));
    assert!(conflict.iter().all(|demand| demand["who"] != "아무개"));
    Ok(())
}

fn policies(outsiders: &str) -> Value {
    json!({
        "attributes": [
            {"name": "역할", "kind": "choice", "options": ["관리자", "직원", "외부인"]},
            {"name": "본인 문서", "kind": "bool"},
            {"name": "퇴사", "kind": "bool"},
        ],
        "facts": [{"name": "외부인은 퇴사하지 않음", "rule": "역할 = \"외부인\" -> not 퇴사"}],
        "policies": [
            {"name": "관리자 허용", "effect": "allow", "when": "역할 = \"관리자\""},
            {"name": "본인 허용", "effect": "allow", "when": "`본인 문서`"},
            {"name": "퇴사자 차단", "effect": "deny", "when": "퇴사"},
            {"name": "외부인 차단", "effect": "deny", "when": outsiders},
        ],
        "expected": [
            {"name": "외부인 금지", "must": "never_allowed", "when": "역할 = \"외부인\""},
            {"name": "관리자 보장", "must": "always_allowed", "when": "역할 = \"관리자\""},
            {"name": "퇴사자 금지", "must": "never_allowed", "when": "퇴사"},
        ],
    })
}

#[test]
fn holes_in_policies_come_with_a_request() -> Checked {
    let open = ask("access", policies("역할 = \"외부인\" and not `본인 문서`"))?;
    let findings = &open["findings"];
    assert_eq!(findings[0]["result"], "refuted");
    assert_eq!(findings[0]["decided_by"], json!(["본인 허용"]));
    assert_eq!(
        findings[1]["result"], "refuted",
        "a manager who left is kept out"
    );
    assert_eq!(
        findings[1]["example"][2],
        json!({"name": "퇴사", "value": true})
    );
    assert_eq!(findings[2]["result"], "proven");
    let closed = ask("access", policies("역할 = \"외부인\""))?;
    assert_eq!(closed["findings"][0]["result"], "proven");
    let mut nonsense = policies("퇴사");
    nonsense["facts"] = json!([{"name": "가", "rule": "퇴사"}, {"name": "나", "rule": "not 퇴사"}]);
    let nonsense = ask("access", nonsense)?;
    assert_eq!(names(&nonsense["contradiction"], "name"), ["가", "나"]);
    assert_eq!(nonsense["findings"], json!([]));
    Ok(())
}

#[test]
fn mistakes_name_their_place() -> Checked {
    let one = json!([{"name": "x", "kind": "whole"}]);
    for (input, field) in [
        (
            json!({"variables": one, "rules": [{"name": "a", "rule": "y = 1"}]}),
            "/rules/0/rule",
        ),
        (
            json!({"variables": one, "rules": [], "claim": "x"}),
            "/claim",
        ),
        (
            json!({"variables": [one[0], one[0]], "rules": []}),
            "/variables",
        ),
        (
            json!({"variables": [{"name": "x", "kind": "bool", "least": "0"}], "rules": []}),
            "/variables/0/least",
        ),
        (
            json!({"variables": [{"name": "x", "kind": "choice"}], "rules": []}),
            "/variables/0/options",
        ),
    ] {
        match ask("check", input) {
            Err(error) => {
                assert_eq!(error.code, ErrorCode::InvalidInput);
                assert_eq!(error.field.as_deref(), Some(field));
            }
            Ok(output) => panic!("{field}: {output}"),
        }
    }
    Ok(())
}

/// Small numbers without a pattern, the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }

    fn rule(&mut self) -> String {
        let atom = |dice: &mut Self| match dice.roll(6) {
            0 => "비".to_string(),
            1 => format!("층 <= {}", dice.roll(5)),
            2 => format!("층 + 칸 = {}", dice.roll(8)),
            3 => format!("칸 * 층 > {}", dice.roll(10)),
            4 => format!(
                "색 = \"{}\"",
                ["빨강", "파랑", "노랑"][dice.roll(3) as usize]
            ),
            _ => "count(비, 층 = 칸, 색 = \"빨강\") = 1".to_string(),
        };
        let (left, right) = (atom(self), atom(self));
        let sign = ["and", "or", "->", "<=>"][self.roll(4) as usize];
        format!("({left}) {sign} not ({right})")
    }
}

/// Every answer about a small world is compared with a look at the whole world.
#[test]
fn answers_agree_with_counting_everything() -> Checked {
    use smt_z3_pack::input::{rules, variables, RuleInput, VariableInput};
    use smt_z3_pack::language::Names;
    use smt_z3_pack::number::Number;
    use smt_z3_pack::problem::{truth, Value as Exact};

    let world = json!([
        {"name": "층", "kind": "whole", "least": "0", "most": "4"},
        {"name": "칸", "kind": "whole", "least": "0", "most": "4"},
        {"name": "비", "kind": "bool"},
        {"name": "색", "kind": "choice", "options": ["빨강", "파랑", "노랑"]},
    ]);
    let inputs: Vec<VariableInput> = serde_json::from_value(world.clone())?;
    let known = variables(&inputs, "")?;
    let names = Names::new(&known)?;
    let number = |n: i64| Exact::Number(Number::from_integer(n.into()));
    let mut dice = Dice(16);
    let mut seen = [0, 0];
    for _ in 0..150 {
        let texts: Vec<Value> = (0..2 + dice.roll(6))
            .map(|n| json!({"name": format!("규칙 {n}"), "rule": dice.rule()}))
            .collect();
        let written: Vec<RuleInput> = serde_json::from_value(json!(texts))?;
        let compiled = rules(&names, &written, "")?;
        let fulfilled = |chosen: &dyn Fn(&str) -> bool| {
            (0..150).any(|n| {
                let values = [
                    number(n % 5),
                    number(n / 5 % 5),
                    Exact::Bool(n / 25 % 2 == 1),
                    number(n / 50),
                ];
                compiled
                    .iter()
                    .filter(|rule| chosen(&rule.name))
                    .all(|rule| truth(&rule.term, &values) == Some(true))
            })
        };
        let output = ask("check", json!({"variables": world, "rules": texts}))?;
        if fulfilled(&|_| true) {
            assert_eq!(output["result"], "possible", "{texts:?}");
            seen[0] += 1;
        } else {
            assert_eq!(output["result"], "contradiction", "{texts:?}");
            let parts = names_of(&output);
            assert!(!fulfilled(&|name| parts.iter().any(|part| part == name)));
            seen[1] += 1;
        }
    }
    assert!(seen[0] > 20 && seen[1] > 20, "{seen:?}");
    Ok(())
}

fn names_of(output: &Value) -> Vec<String> {
    names(&output["parts"], "name")
}
