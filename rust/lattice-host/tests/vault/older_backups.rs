use axum::http::Method;
use lattice_base::store::sealed::{self, Header};
use serde_json::{json, Value};

use crate::backups::finds;
use crate::home::{Home, Running};
use crate::redacted::upload;

const DOCUMENT: &str = "모과나무 3316 아래에 열쇠가 있다";
const PASSPHRASE: &str = "seven grey herons at the weir";

async fn write(running: &Running, word: &str) {
    let note = json!({"type": "note", "title": word, "content": format!("{word} 이사")});
    running
        .ok(Method::POST, "/knowledge-graph/ingest", note)
        .await;
}

async fn call(running: &Running, name: &str, body: Value) -> Value {
    let path = format!("/api/knowledge-graph/{name}");
    running.ok(Method::POST, &path, body).await
}

fn path_of(made: &Value) -> String {
    made["path"]
        .as_str()
        .unwrap_or_else(|| panic!("{made}"))
        .to_owned()
}

#[tokio::test]
async fn backups_from_before_and_after_the_encryption_come_back_encrypted() {
    let home = Home::new().await;
    let plain = home.start().await;
    write(&plain, "earlywren").await;
    upload(&plain, "quince.txt", DOCUMENT).await;
    let earlier = path_of(&call(&plain, "backup", json!({})).await);
    let archive = json!({"passphrase": PASSPHRASE});
    let archive = path_of(&call(&plain, "archive", archive).await);
    plain
        .ok(Method::POST, "/api/vault/protect", json!({}))
        .await;
    plain.stop().await;

    let running = home.start().await;
    assert_eq!(running.vault().await["problem"], Value::Null);
    write(&running, "lateheron").await;
    let later = path_of(&call(&running, "backup", json!({})).await);
    assert_eq!(home.files_with("lateheron"), Vec::<String>::new());

    call(
        &running,
        "restore",
        json!({"path": earlier, "confirm": true}),
    )
    .await;
    assert!(finds(&running, "earlywren").await);
    assert!(!finds(&running, "lateheron").await);
    call(&running, "restore", json!({"path": later, "confirm": true})).await;
    assert!(finds(&running, "lateheron").await);

    let wrong = json!({"path": archive, "passphrase": "eight", "mode": "replace", "confirm": true});
    let (status, _) = running
        .ask(Method::POST, "/api/knowledge-graph/archive/restore", wrong)
        .await;
    assert_eq!(status, 400);
    assert!(
        finds(&running, "lateheron").await,
        "a wrong word changes nothing"
    );
    let right =
        json!({"path": archive, "passphrase": PASSPHRASE, "mode": "replace", "confirm": true});
    call(&running, "archive/restore", right).await;
    assert!(finds(&running, "earlywren").await);
    assert!(!finds(&running, "lateheron").await);
    running.stop().await;

    for word in ["earlywren", "lateheron", DOCUMENT] {
        assert_eq!(home.files_with(word), Vec::<String>::new(), "{word}");
    }
    for database in sealed::databases(&home.data()).unwrap() {
        let header = sealed::header_of_file(&database).unwrap();
        assert_ne!(header, Header::Plain, "{}", database.display());
    }

    let sealed_home = home.start().await;
    let moved = json!({"passphrase": PASSPHRASE});
    let moved = path_of(&call(&sealed_home, "archive", moved).await);
    sealed_home.stop().await;
    let other = Home::new().await;
    let elsewhere = other.start().await;
    let restore =
        json!({"path": moved, "passphrase": PASSPHRASE, "mode": "replace", "confirm": true});
    call(&elsewhere, "archive/restore", restore).await;
    assert!(finds(&elsewhere, "earlywren").await);
    elsewhere.stop().await;
}
