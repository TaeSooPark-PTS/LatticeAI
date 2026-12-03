#[allow(dead_code)]
mod common;

use serde_json::{json, Value};

const NOTE: &str = "주간 회의\n참석: 김철수, 박영희\n견적서 정리가 필요하다.\n디자인 시안은 박영희가 맡기로 함. 12월 10일까지 공유.";
const UNSEEN: &str = "월간 회의\n참석: 이수진, 최민호\n예산안 검토는 최민호가 담당하기로 함. 1월 5일까지 제출.\n홍보 문구 수정 필요.";

async fn call(install: &common::brain::Install, method: &str, path: &str, body: Value) -> Value {
    let cookie = format!("session_token={}", install.token);
    let (status, _, text) = install
        .issue(&json!({
            "method": method,
            "path": path,
            "query": {},
            "request_headers": {"cookie": cookie},
            "request_body": body,
        }))
        .await;
    assert_eq!(status, 200, "{method} {path}: {text}");
    serde_json::from_str(&text).expect("json")
}

fn spec() -> Value {
    json!({
        "goal": "회의록을 인수인계표로 정리한다",
        "fields": [
            {"name": "task", "kind": "text", "require_evidence": false},
            {"name": "owner", "kind": "person"},
            {"name": "due", "kind": "date"}
        ],
        "allowed_tools": ["knowledge_search"],
        "examples": [{"id": "ex:teach", "source_text": NOTE,
                      "expected": {"owner": "미정"}}]
    })
}

fn proposed(owner: &str, evidence: Option<&str>) -> Value {
    json!([{"name": "task", "value": "견적서 정리"},
           {"name": "owner", "value": owner, "evidence": evidence},
           {"name": "due", "value": ""}])
}

#[tokio::test]
async fn a_taught_rule_carries_to_an_unseen_note_and_can_be_rolled_back() {
    let install = common::brain::Install::start().await;
    let created = call(
        &install,
        "POST",
        "/api/brain/task-specs",
        json!({"title": "Meeting handoff", "spec": spec()}),
    )
    .await;
    let id = created["spec_id"].as_str().expect("spec id").to_string();
    let base = format!("/api/brain/task-specs/{id}");

    let corrected = call(
        &install,
        "POST",
        &format!("{base}/corrections"),
        json!({"correction": {"field": "owner", "before": "김철수", "after": "미정",
                              "reason": "담당자를 추측했네. 명시되지 않으면 미정"}}),
    )
    .await;
    assert_eq!(corrected["revision"]["revision"], json!(2));
    assert_eq!(corrected["correction"]["local_only"], json!(true));
    assert_eq!(
        corrected["correction"]["external_training_upload_allowed"],
        json!(false)
    );

    let cases = json!([
        {"example_id": "ex:mentioned", "source": NOTE,
         "proposed": proposed("김철수", Some("참석: 김철수, 박영희")),
         "expected": {"owner": "미정"}},
        {"example_id": "ex:assigned", "source": NOTE,
         "proposed": proposed("박영희", Some("디자인 시안은 박영희가 맡기로 함")),
         "expected": {"owner": "박영희"}}
    ]);
    let first = call(
        &install,
        "POST",
        &format!("{base}/trial"),
        json!({"revision": 1, "cases": cases}),
    )
    .await;
    assert_eq!(first["state"], json!("trial"), "{first}");
    call(
        &install,
        "POST",
        &format!("{base}/activate"),
        json!({"revision": 1}),
    )
    .await;
    let trial = call(
        &install,
        "POST",
        &format!("{base}/trial"),
        json!({"revision": 2, "cases": [
            {"example_id": "ex:mentioned", "source": NOTE,
             "proposed": proposed("김철수", Some("참석: 김철수, 박영희")),
             "expected": {"owner": "미정"}},
            {"example_id": "ex:assigned", "source": NOTE,
             "proposed": proposed("박영희", Some("디자인 시안은 박영희가 맡기로 함")),
             "expected": {"owner": "박영희"}}
        ]}),
    )
    .await;
    assert_eq!(trial["state"], json!("trial"), "{trial}");

    let activated = call(
        &install,
        "POST",
        &format!("{base}/activate"),
        json!({"revision": 2}),
    )
    .await;
    assert_eq!(activated["spec"]["active_revision"], json!(2));
    let skill_path = activated["skill"]["path"].as_str().expect("skill path");
    assert!(std::path::Path::new(skill_path).join("SKILL.md").is_file());
    assert!(skill_path.starts_with(install.data_dir().to_string_lossy().as_ref()));

    let unseen = call(
        &install,
        "POST",
        &format!("{base}/adjudicate"),
        json!({"source": UNSEEN, "proposed": [
            {"name": "task", "value": "예산안 검토"},
            {"name": "owner", "value": "최민호", "evidence": "예산안 검토는 최민호가 담당하기로 함"},
            {"name": "due", "value": "1월 5일", "evidence": "1월 5일까지 제출"}
        ]}),
    )
    .await;
    assert_eq!(unseen["needs_review"], json!(false), "{unseen}");
    let guessed = call(
        &install,
        "POST",
        &format!("{base}/adjudicate"),
        json!({"source": UNSEEN, "proposed": [
            {"name": "task", "value": "홍보 문구 수정"},
            {"name": "owner", "value": "이수진", "evidence": "참석: 이수진, 최민호"},
            {"name": "due", "value": ""}
        ]}),
    )
    .await;
    let owner = &guessed["adjudication"]["fields"][1]["verdict"];
    assert_eq!(owner["verdict"], json!("unknown"), "{guessed}");
    assert_eq!(owner["value"], json!("미정"));

    let restored = call(&install, "POST", &format!("{base}/rollback"), json!({})).await;
    assert_eq!(restored["spec"]["active_revision"], json!(1));
    let manifest = std::fs::read_to_string(std::path::Path::new(skill_path).join("SKILL.md"))
        .expect("manifest");
    assert!(manifest.contains("revision 1"), "{manifest}");

    let read = call(&install, "GET", &base, Value::Null).await;
    assert_eq!(read["spec"]["latest_revision"], json!(2));
    assert!(read["history"].as_array().expect("history").len() >= 6);
}

#[tokio::test]
async fn whatif_reports_the_breakpoint_and_withholds_mixed_units() {
    let install = common::brain::Install::start().await;
    let model = |id: &str, fixed: &str, per: &str, unit: &str| {
        json!({"id": id, "label": id, "fixed": fixed, "per_unit": per,
               "currency": "KRW", "unit": unit, "evidence": [format!("cell:{id}")]})
    };
    let result = call(
        &install,
        "POST",
        "/api/brain/whatif/compute",
        json!({"models": [model("A", "100,000", "1000", "ea"), model("B", "0", "2000", "ea")]}),
    )
    .await;
    assert_eq!(result["breakpoints"][0]["quantity"], json!("100"));
    assert_eq!(result["rankings"][0]["order"], json!(["B", "A"]));
    assert_eq!(result["rankings"][2]["order"], json!(["A", "B"]));
    let mixed = call(
        &install,
        "POST",
        "/api/brain/whatif/compute",
        json!({"models": [model("A", "1", "1", "ea"), model("B", "0", "2", "box")]}),
    )
    .await;
    assert_eq!(mixed["withheld"], json!(true));
    let saved = call(
        &install,
        "POST",
        "/api/brain/whatif/scenarios",
        json!({"title": "Q1", "models": [model("A", "100000", "1000", "ea"), model("B", "0", "2000", "ea")],
               "assumptions": [{"name": "quantity", "value": "150", "unit": "ea"}]}),
    )
    .await;
    let id = saved["scenario_id"].as_str().expect("scenario id");
    let restored = call(
        &install,
        "GET",
        &format!("/api/brain/whatif/scenarios/{id}"),
        Value::Null,
    )
    .await;
    let quantities: Vec<&str> = restored["result"]["rankings"]
        .as_array()
        .expect("rankings")
        .iter()
        .filter_map(|ranking| ranking["quantity"].as_str())
        .collect();
    assert_eq!(quantities, vec!["99", "100", "101", "150"]);
}
