use axum::http::Method;
use serde_json::{json, Value};

use crate::backups::protected;
use crate::home::{Home, Running};

const READ: &str = "/api/knowledge-graph/redacted/read";
const MAKE: &str = "/api/knowledge-graph/redacted/make";
const CHECK: &str = "/api/knowledge-graph/redacted/check";
const TEXT: &str = "계약자 홍길동, 연락처 010-1234-5678 금액: 1,200만원 끝";

pub async fn upload(running: &Running, name: &str, text: &str) -> String {
    let file = [("x-filename", name)];
    let answer = running
        .ask_with(Method::POST, "/upload/document", json!(text), &file)
        .await;
    assert_eq!(answer.0, 200, "{}", answer.1);
    let list = running
        .ok(Method::GET, "/knowledge-graph/documents", Value::Null)
        .await;
    let documents = list["documents"].as_array().unwrap();
    let ours = documents.iter().find(|one| one["filename"] == name);
    ours.unwrap()["id"].as_str().unwrap().to_owned()
}

fn place(read: &Value, word: &str) -> usize {
    let pieces = read["pieces"].as_array().unwrap();
    pieces.iter().position(|piece| piece == word).unwrap()
}

async fn verdict(running: &Running, share: &Value) -> Value {
    let asked = json!({"share": share});
    running.ok(Method::POST, CHECK, asked).await
}

#[tokio::test]
async fn a_document_is_shown_in_part_and_another_device_can_check_it() {
    let home = Home::new().await;
    let (running, _) = protected(&home).await;
    let id = upload(&running, "contract.txt", TEXT).await;
    let read = running
        .ok(Method::POST, READ, json!({"document_id": id}))
        .await;
    let whole: String = read["pieces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|piece| piece.as_str().unwrap())
        .collect();
    assert_eq!(whole, json!(TEXT).to_string());
    let phone = place(&read, "010-1234-5678");
    assert_eq!(
        read["suggested"],
        json!([{"from": phone, "to": phone + 1, "kind": "phone"}])
    );
    let name = place(&read, "홍길동");

    let hide = json!([[name, name + 1], [phone, phone + 1]]);
    let ask = json!({"document_id": id, "root": read["root"], "hide": hide, "hide_title": true});
    let share = running.ok(Method::POST, MAKE, ask.clone()).await;
    let text = share.to_string();
    let source = read["source_sha256"].as_str().unwrap();
    for hidden in ["홍길동", "1234-5678", "contract.txt", source] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
    let own = verdict(&running, &share).await;
    assert_eq!(own["checked"]["from"], "this_device", "{own}");
    assert_eq!(own["checked"]["hidden"], 2);
    assert_eq!(own["checked"]["gaps"], 2);

    let mut open = ask.clone();
    open["hide"] = json!([]);
    open["hide_title"] = json!(false);
    open["show_source"] = json!(true);
    let open = running.ok(Method::POST, MAKE, open).await;
    assert_eq!(open["document"]["root"], share["document"]["root"]);
    assert_eq!(open["document"]["title"], "contract.txt");
    assert_eq!(open["document"]["source_sha256"], source);

    let refused = [
        ("root", json!("00".repeat(32)), 409),
        ("document_id", json!("file:nobody"), 404),
        ("hide", json!([[0, 1_000]]), 422),
        ("hide", json!([[2, 1]]), 422),
        ("reveal", json!(true), 422),
    ];
    for (field, value, status) in refused {
        let mut wrong = ask.clone();
        wrong[field] = value;
        let answer = running.ask(Method::POST, MAKE, wrong).await;
        assert_eq!(answer.0, status, "{field}: {}", answer.1);
    }
    running.stop().await;
    let running = home.start().await;
    let again = running
        .ok(Method::POST, READ, json!({"document_id": id}))
        .await;
    assert_eq!(again["root"], read["root"]);
    running.stop().await;

    let elsewhere = Home::new().await;
    let other = elsewhere.start().await;
    let theirs = verdict(&other, &share).await;
    let checked = &theirs["checked"];
    assert_eq!(checked["from"], "unknown", "{theirs}");
    assert_eq!(checked["fingerprint"], share["signer"]["fingerprint"]);
    assert_eq!(checked["title"], Value::Null);
    assert!(checked["parts"].to_string().contains("200만원"));

    let changes: [fn(&mut Value); 5] = [
        |share| share["document"]["parts"][0]["text"] = json!("\"계약자 김철수"),
        |share| share["document"]["title"] = json!("other.txt"),
        |share| share["made_at"] = json!("2020-01-01T00:00:00"),
        |share| share["document"]["parts"][1]["hidden"] = json!(2),
        |share| {
            share["document"]["covers"].as_array_mut().unwrap().pop();
        },
    ];
    for (index, change) in changes.iter().enumerate() {
        let mut changed = share.clone();
        change(&mut changed);
        let verdict = verdict(&other, &changed).await;
        assert_eq!(verdict["problem"], "altered", "{index}");
        assert_eq!(verdict["checked"], Value::Null);
    }
    let nonsense = verdict(&other, &json!({"format": "something"})).await;
    assert_eq!(nonsense["problem"], "not_a_share");
    let mut renamed = share.clone();
    renamed["signer"]["fingerprint"] = json!("aaaa:bbbb:cccc:dddd");
    assert_eq!(verdict(&other, &renamed).await["problem"], "not_a_share");
    other.stop().await;
}
