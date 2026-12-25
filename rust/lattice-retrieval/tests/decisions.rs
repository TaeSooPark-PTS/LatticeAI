#[allow(dead_code)]
mod common;

use common::brain::Install;
use serde_json::{json, Value};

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

fn connection(install: &Install) -> rusqlite::Connection {
    rusqlite::Connection::open(install.data_dir().join("knowledge_graph.sqlite")).expect("graph")
}

const DOCUMENT: &str = "webdoc:d2c86342c46b9109f94f5486";

fn decision() -> Value {
    json!({
        "title": "번역 업체 선정",
        "options": ["한빛번역", "새길번역", "직접 번역"],
        "chosen": 0,
        "reason": "작년에 납기를 지켰다",
        "assumptions": ["단가가 오르지 않는다", "분량은 300쪽이다"],
        "expected": "총비용이 1,250만 원을 넘지 않는다",
        "probability": 70,
        "target": {"comparator": "at_most", "text": "1,250만 원"},
        "review_on": "2026년 12월 24일",
        "evidence": [{"node_id": DOCUMENT}]
    })
}

#[tokio::test]
async fn a_decision_is_recorded_pinned_and_compared_with_what_happened() {
    let install = Install::start().await;
    let made = call(&install, "POST", "/api/brain/decisions", decision()).await;
    assert_eq!(made["review_on"], "2026-12-24");
    assert_eq!(made["body"]["expected"]["target"]["value"], "12500000");
    assert_eq!(made["body"]["expected"]["target"]["unit"], "KRW");
    assert_eq!(made["status"], "open", "{made}");
    assert_eq!(made["evidence"][0]["title"], "Rust 이관 회의록");
    let path = format!(
        "/api/brain/decisions/{}",
        made["decision_id"].as_str().expect("id")
    );

    connection(&install)
        .execute(
            "UPDATE nodes SET title = '고친 회의록' WHERE id = ?1",
            [DOCUMENT],
        )
        .expect("edit");
    let later = call(&install, "GET", &path, Value::Null).await;
    assert_eq!(later["evidence"], made["evidence"]);
    assert_eq!(later["evidence_now"], json!(["changed"]));
    assert_eq!(later["intact"], true);

    let ended = call(
        &install,
        "POST",
        &format!("{path}/outcomes"),
        json!({"actual": "1,400만 원", "note": "분량이 늘었다", "wrong_assumptions": [1]}),
    )
    .await;
    assert_eq!(ended["status"], "reviewed");
    assert_eq!(ended["comparison"]["came_true"], false);
    assert_eq!(ended["comparison"]["difference"], "1500000");
    assert_eq!(ended["comparison"]["difference_percent"], "12");
    let corrected = call(
        &install,
        "POST",
        &format!("{path}/outcomes"),
        json!({"actual": "1,240만 원"}),
    )
    .await;
    assert_eq!(corrected["comparison"]["came_true"], true);
    assert_eq!(corrected["outcomes"].as_array().map(Vec::len), Some(2));
}

#[tokio::test]
async fn a_decision_cannot_be_changed_or_deleted_through_any_route() {
    let install = Install::start().await;
    let made = call(&install, "POST", "/api/brain/decisions", decision()).await;
    let path = format!(
        "/api/brain/decisions/{}",
        made["decision_id"].as_str().expect("id")
    );
    for method in ["DELETE", "PUT", "PATCH"] {
        let (status, _) = send(&install, method, &path, json!({"title": "바꾸기"})).await;
        assert_eq!(status, 405, "{method}");
    }
    let next = json!({"replaces": made["decision_id"]});
    let mut renewed = decision();
    renewed["replaces"] = next["replaces"].clone();
    renewed["chosen"] = json!(1);
    call(&install, "POST", "/api/brain/decisions", renewed.clone()).await;
    let (status, refusal) = send(&install, "POST", "/api/brain/decisions", renewed).await;
    assert_eq!(status, 409, "{refusal}");
    let listed = call(&install, "GET", "/api/brain/decisions", Value::Null).await;
    let statuses: Vec<&str> = listed["decisions"]
        .as_array()
        .expect("decisions")
        .iter()
        .filter_map(|item| item["status"].as_str())
        .collect();
    assert_eq!(statuses, vec!["open", "replaced"]);
}

#[tokio::test]
async fn refusals_reach_the_person_in_korean() {
    let install = Install::start().await;
    let refused = |key: &'static str, value: Value, status: u16, says: &'static str| {
        let install = &install;
        async move {
            let mut body = decision();
            body[key] = value;
            let (got, answer) = send(install, "POST", "/api/brain/decisions", body).await;
            assert_eq!(got, status, "{key}: {answer}");
            let detail = answer["detail"].as_str().unwrap_or("").to_string();
            assert!(detail.contains(says), "{key}: {detail}");
        }
    };
    refused("title", json!(" "), 422, "제목").await;
    refused("review_on", json!("내년쯤"), 422, "'내년쯤'").await;
    refused("options", json!(["하나"]), 422, "두 개 이상").await;
    refused(
        "evidence",
        json!([{"node_id": "nowhere"}]),
        422,
        "찾을 수 없습니다",
    )
    .await;
    refused(
        "evidence",
        json!([{"node_id": DOCUMENT, "quote": "없는 말"}]),
        422,
        "인용",
    )
    .await;
    let (status, answer) = send(
        &install,
        "GET",
        "/api/brain/decisions/dec:none",
        Value::Null,
    )
    .await;
    assert_eq!(status, 404, "{answer}");
}

#[tokio::test]
async fn the_graph_node_holds_the_choice_but_never_the_probability() {
    let install = Install::start().await;
    let made = call(&install, "POST", "/api/brain/decisions", decision()).await;
    let (kind, summary, metadata): (String, String, String) = connection(&install)
        .query_row(
            "SELECT type, summary, metadata_json FROM nodes WHERE id = ?1",
            [made["node_id"].as_str().expect("node")],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("node");
    assert_eq!(kind, "Decision");
    assert!(summary.starts_with("한빛번역"));
    let metadata: Value = serde_json::from_str(&metadata).expect("metadata");
    assert_eq!(metadata["local_only"], true);
    assert!(!format!("{summary}{metadata}").contains("probability"));
    let found = call(&install, "GET", "/api/brain/decisions", Value::Null).await;
    assert_eq!(found["decisions"].as_array().map(Vec::len), Some(1));
}

fn dump_of(install: &Install) -> Vec<String> {
    let conn = connection(install);
    let mut rows = conn
        .prepare(
            "SELECT id || title || COALESCE(summary, '') || metadata_json || raw_json FROM nodes
             UNION ALL SELECT id || attrs FROM nodes_v2
             UNION ALL SELECT id || metadata_json FROM edges ORDER BY 1",
        )
        .expect("rows");
    let found = rows
        .query_map([], |row| row.get::<_, String>(0))
        .expect("dump");
    found.map(|row| row.expect("row")).collect()
}

#[tokio::test]
async fn calibration_is_counted_from_the_results_and_stays_out_of_the_graph() {
    let install = Install::start().await;
    let empty = call(&install, "GET", "/api/brain/calibration", Value::Null).await;
    assert_eq!(
        (&empty["count"], &empty["brier"]),
        (&json!(0), &Value::Null)
    );
    for index in 0..10 {
        let mut body = decision();
        body["probability"] = json!(90);
        body["shared"] = json!(index < 2);
        let made = call(&install, "POST", "/api/brain/decisions", body).await;
        let actual = if index % 2 == 0 {
            "1,200만 원"
        } else {
            "1,300만 원"
        };
        call(
            &install,
            "POST",
            &format!(
                "/api/brain/decisions/{}/outcomes",
                made["decision_id"].as_str().expect("id")
            ),
            json!({"actual": actual}),
        )
        .await;
    }
    call(&install, "POST", "/api/brain/decisions", decision()).await;
    let before = dump_of(&install);
    let mine = call(&install, "GET", "/api/brain/calibration", Value::Null).await;
    assert_eq!(mine["count"], 10);
    assert_eq!(mine["brier"], "0.4100");
    assert_eq!(mine["reference_brier"], "0.2500");
    assert_eq!(mine["confidence"], "overconfident");
    assert_eq!(mine["leaning"], "too_hopeful");
    assert_eq!(
        mine["curve"],
        json!([{"from": 80, "to": 100, "count": 10, "stated": "90.0", "happened": "50.0"}])
    );
    let again = call(&install, "GET", "/api/brain/calibration", Value::Null).await;
    assert_eq!(mine, again);
    assert_eq!(dump_of(&install), before);
    assert!(before
        .iter()
        .all(|row| !row.contains("brier") && !row.contains("probability")));

    let (status, _, text) = install
        .issue(&json!({
            "method": "GET",
            "path": "/api/brain/calibration",
            "query": {"scope": "team"},
            "request_headers": {"cookie": format!("session_token={}", install.token)},
        }))
        .await;
    assert_eq!(status, 200, "{text}");
    let team: Value = serde_json::from_str(&text).expect("team");
    assert_eq!(
        (&team["count"], &team["confidence"]),
        (&json!(2), &json!("not_enough"))
    );
}

#[tokio::test]
async fn a_decision_that_is_not_shared_is_hidden_from_colleagues_in_the_graph() {
    use lattice_graph_store::viewer_scope::foreign_conversation_ids;
    let install = Install::start().await;
    let mut nodes = Vec::new();
    for shared in [false, true] {
        let mut body = decision();
        body["shared"] = json!(shared);
        let made = call(&install, "POST", "/api/brain/decisions", body).await;
        nodes.push((made["node_id"].as_str().expect("node").to_owned(), made));
    }
    let ids: Vec<String> = nodes.iter().map(|(id, _)| id.clone()).collect();
    let owner = nodes[0].1["owner"].as_str().expect("owner").to_owned();
    let conn = connection(&install);
    let hidden = |viewer: &str| foreign_conversation_ids(&conn, &ids, viewer).expect("hidden");
    assert!(hidden(&owner).is_empty());
    let from_others = hidden("someone.else@example.com");
    assert_eq!(
        from_others.into_iter().collect::<Vec<_>>(),
        [ids[0].clone()]
    );
}
