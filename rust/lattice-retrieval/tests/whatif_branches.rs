#[allow(dead_code)]
mod common;

use common::brain::Install;
use serde_json::{json, Value};

const DOCUMENT: &str = "webdoc:d2c86342c46b9109f94f5486";
const BRANCHES: &str = "/api/brain/whatif/branches";

async fn send(install: &Install, method: &str, path: &str, body: Value) -> (u16, Value) {
    let cookie = format!("session_token={}", install.token);
    let (status, _, text) = install
        .issue(&json!({
            "method": method,
            "path": path,
            "query": {},
            "request_headers": {"cookie": cookie, "x-lattice-language": "ko"},
            "request_body": body,
        }))
        .await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn call(install: &Install, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = send(install, method, path, body).await;
    assert_eq!(status, 200, "{method} {path}: {value}");
    value
}

/// Every row of every table but the scenarios, so that nothing can change unseen.
fn everything_else(install: &Install) -> Vec<String> {
    let conn =
        rusqlite::Connection::open(install.data_dir().join("knowledge_graph.sqlite")).expect("db");
    let mut names = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND sql NOT LIKE '%VIRTUAL%' AND name <> 'whatif_scenarios' ORDER BY name")
        .expect("names");
    let tables: Vec<String> = names
        .query_map([], |row| row.get(0))
        .expect("tables")
        .map(|name| name.expect("name"))
        .collect();
    let mut rows = Vec::new();
    for table in tables {
        let mut all = conn
            .prepare(&format!("SELECT * FROM \"{table}\""))
            .expect("table");
        let width = all.column_count();
        let mut found = all.query([]).expect("rows");
        while let Some(row) = found.next().expect("row") {
            let cells: Vec<String> = (0..width)
                .map(|index| format!("{:?}", row.get_ref(index).expect("cell")))
                .collect();
            rows.push(format!("{table}|{}", cells.join("|")));
        }
    }
    rows.sort();
    rows
}

fn branch(assumed_false: Value) -> Value {
    json!({
        "variables": [
            {"name": "분량", "base": "300쪽", "changed": "450쪽"},
            {"name": "하루 분량", "base": "30쪽"},
            {"name": "하루 인건비", "base": "1,250만 원"}
        ],
        "formulas": [{"name": "인건비", "expression": "총 기간 * 하루 인건비"}],
        "tasks": [
            {"name": "번역", "days": "분량 / 하루 분량"},
            {"name": "감수", "days": "5일", "after": ["번역"]}
        ],
        "start": "2026년 12월 24일",
        "assumed_false": assumed_false
    })
}

async fn decide(install: &Install, evidence: &str, title: &str) -> Value {
    call(
        install,
        "POST",
        "/api/brain/decisions",
        json!({
            "title": title,
            "options": ["한빛번역", "새길번역"],
            "chosen": 0,
            "expected": "제때 끝난다",
            "probability": 80,
            "review_on": "2027-01-31",
            "evidence": [{"node_id": evidence}]
        }),
    )
    .await
}

#[tokio::test]
async fn a_branch_shows_every_effect_and_leaves_the_graph_as_it_was() {
    let install = Install::start().await;
    let first = decide(&install, DOCUMENT, "번역 업체 선정").await;
    let node = first["node_id"].as_str().expect("node");
    decide(&install, node, "인쇄 일정").await;
    let before = everything_else(&install);

    let input = json!({"branch": branch(json!([DOCUMENT]))});
    let tried = call(&install, "POST", &format!("{BRANCHES}/simulate"), input).await;
    assert_eq!(tried["schedule"][1]["base_end"], "2027-01-07");
    assert_eq!(tried["schedule"][1]["changed_end"], "2027-01-12");
    let cost = &tried["effects"][3];
    assert_eq!(
        (&cost["base"], &cost["changed"]),
        (&json!("187500000"), &json!("250000000"))
    );
    let affected: Vec<(&str, i64)> = tried["impact"]["affected"]
        .as_array()
        .expect("affected")
        .iter()
        .filter(|item| item["node_type"] == "Decision")
        .map(|item| {
            (
                item["title"].as_str().expect("title"),
                item["steps"].as_i64().expect("steps"),
            )
        })
        .collect();
    assert!(affected.contains(&("번역 업체 선정", 1)), "{tried}");
    assert!(affected.contains(&("인쇄 일정", 2)), "{tried}");

    let saved = call(
        &install,
        "POST",
        BRANCHES,
        json!({"title": "분량이 늘면", "branch": branch(json!([DOCUMENT]))}),
    )
    .await;
    assert_eq!(saved["outcome"], tried);
    let id = saved["saved"]["scenario_id"].as_str().expect("id");
    let child = call(
        &install,
        "POST",
        BRANCHES,
        json!({"title": "더 늘면", "parent_id": id, "branch": branch(json!([]))}),
    )
    .await;
    assert_eq!(child["saved"]["parent_id"], json!(id));
    let loaded = call(&install, "GET", &format!("{BRANCHES}/{id}"), Value::Null).await;
    assert_eq!(loaded, saved);
    let listed = call(&install, "GET", BRANCHES, Value::Null).await;
    assert_eq!(listed["branches"].as_array().map(Vec::len), Some(2));
    let costs = call(&install, "GET", "/api/brain/whatif/scenarios", Value::Null).await;
    assert_eq!(costs["scenarios"], json!([]));

    assert_eq!(everything_else(&install), before);
}

#[tokio::test]
async fn a_replaced_decision_is_not_counted_as_affected() {
    let install = Install::start().await;
    let old = decide(&install, DOCUMENT, "예전 결정").await;
    call(
        &install,
        "POST",
        "/api/brain/decisions",
        json!({
            "title": "새 결정", "options": ["가", "나"], "chosen": 1, "expected": "된다",
            "probability": 60, "review_on": "2027-01-31", "replaces": old["decision_id"]
        }),
    )
    .await;
    let input = json!({"branch": {"assumed_false": [DOCUMENT]}});
    let tried = call(&install, "POST", &format!("{BRANCHES}/simulate"), input).await;
    assert!(!tried.to_string().contains("예전 결정"), "{tried}");
}

#[tokio::test]
async fn what_cannot_be_computed_is_explained_in_korean() {
    let install = Install::start().await;
    for (body, status, says) in [
        (json!({"branch": {}}), 422, "하나는 적어"),
        (
            json!({"branch": {"assumed_false": ["nowhere"]}}),
            422,
            "찾을 수 없습니다",
        ),
        (
            json!({"branch": {"variables": [{"name": "단가", "base": "비쌈"}]}}),
            422,
            "'비쌈'",
        ),
        (
            json!({"branch": {
                "variables": [{"name": "단가", "base": "1,250만 원"}],
                "formulas": [{"name": "합계", "expression": "단가 + 3명"}]
            }}),
            422,
            "'KRW', '명'",
        ),
    ] {
        let (got, answer) = send(&install, "POST", &format!("{BRANCHES}/simulate"), body).await;
        let detail = answer["detail"].as_str().unwrap_or("");
        assert_eq!(got, status, "{answer}");
        assert!(detail.contains(says), "{detail}");
    }
    let (status, _) = send(
        &install,
        "POST",
        BRANCHES,
        json!({"branch": branch(json!([]))}),
    )
    .await;
    assert_eq!(status, 422);
    let (status, _) = send(&install, "GET", &format!("{BRANCHES}/none"), Value::Null).await;
    assert_eq!(status, 404);
}
