use std::path::Path;
use std::time::Duration;

use axum::http::Method;
use serde_json::{json, Value};

use crate::home::{Home, Running};

const BACKUPS: &str = "/api/vault/backups";
const RESTORE: &str = "/api/vault/restore";
const FIRST: &str = "wolframotter";
const SECOND: &str = "quartzheron";

pub async fn protected(home: &Home) -> (Running, String) {
    let plain = home.start().await;
    let made = plain
        .ok(Method::POST, "/api/vault/protect", json!({}))
        .await;
    let code = made["recovery_code"].as_str().unwrap().to_owned();
    plain.stop().await;
    (home.start().await, code)
}

async fn write(running: &Running, word: &str) {
    let note = json!({"type": "note", "title": word, "content": format!("{word} 이사 일정")});
    running
        .ok(Method::POST, "/knowledge-graph/ingest", note)
        .await;
}

pub async fn finds(running: &Running, word: &str) -> bool {
    let search = format!("/knowledge-graph/search?q={word}");
    let found = running.ok(Method::GET, &search, Value::Null).await;
    found.to_string().contains(&format!("{word} 이사"))
}

/// Waits until the work with the backups is over.
pub async fn settled(running: &Running) -> Value {
    for _ in 0..400 {
        let backups = running.ok(Method::GET, BACKUPS, Value::Null).await;
        if backups["running"].is_null() {
            return backups;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the work with the backups never ended");
}

pub async fn take(running: &Running, note: &str) -> Value {
    let begun = running
        .ok(Method::POST, BACKUPS, json!({"note": note}))
        .await;
    assert!(begun["running"].is_object(), "{begun}");
    let done = settled(running).await;
    assert_eq!(done["last"]["problem"], Value::Null, "{done}");
    assert_eq!(done["snapshots"][0]["note"], note);
    done
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap()
}

fn garble_a_pack(folder: &Path) {
    let pack = std::fs::read_dir(folder.join("packs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut bytes = std::fs::read(&pack).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&pack, bytes).unwrap();
}

#[tokio::test]
async fn a_backup_stores_little_and_comes_back_at_the_next_start() {
    let home = Home::new().await;
    let plain = home.start().await;
    let (status, _) = plain.ask(Method::POST, BACKUPS, json!({})).await;
    assert_eq!(status, 409, "an unprotected folder has no backup key");
    plain.stop().await;

    let (running, _) = protected(&home).await;
    write(&running, FIRST).await;
    let first = take(&running, "before the move").await;
    write(&running, SECOND).await;
    let second = take(&running, "after the move").await;
    assert_eq!(second["snapshots"].as_array().unwrap().len(), 2);
    let third = take(&running, "nothing changed").await;
    let newest = &third["snapshots"][0];
    assert!(
        number(&newest["new_bytes"]) * 2 < number(&newest["bytes"]),
        "{newest}"
    );
    assert_eq!(home.files_with(FIRST), Vec::<String>::new());

    let id = first["snapshots"][0]["id"].clone();
    let wanted = json!({"snapshot": id});
    running.ok(Method::POST, RESTORE, wanted.clone()).await;
    let waiting = settled(&running).await;
    assert_eq!(waiting["waiting"]["snapshot"], id, "{waiting}");
    assert!(finds(&running, SECOND).await, "nothing changes until then");
    let (status, _) = running
        .ask(Method::POST, "/api/vault/change-key", json!({}))
        .await;
    assert_eq!(status, 409);
    let called_off = running.ok(Method::DELETE, RESTORE, Value::Null).await;
    assert_eq!(called_off["waiting"], Value::Null);
    running.stop().await;

    let running = home.start().await;
    assert!(finds(&running, SECOND).await);
    running.ok(Method::POST, RESTORE, wanted).await;
    settled(&running).await;
    running.stop().await;

    let running = home.start().await;
    let backups = settled(&running).await;
    assert_eq!(backups["problem"], Value::Null, "{backups}");
    assert_eq!(backups["waiting"], Value::Null);
    assert_eq!(backups["restored"]["snapshot"], id);
    assert!(finds(&running, FIRST).await);
    assert!(!finds(&running, SECOND).await);
    let safety = backups["restored"]["safety"].clone();
    assert_eq!(backups["snapshots"][0]["id"], safety);
    assert_eq!(backups["snapshots"][0]["kind"], "before_restore");

    running
        .ok(Method::POST, RESTORE, json!({"snapshot": safety}))
        .await;
    settled(&running).await;
    running.stop().await;
    let running = home.start().await;
    assert!(finds(&running, SECOND).await, "the restore can be undone");
    running.stop().await;
}

#[tokio::test]
async fn another_computer_restores_with_the_recovery_code() {
    let drive = tempfile::tempdir().unwrap();
    let old = Home::new().await;
    let (running, code) = protected(&old).await;
    write(&running, FIRST).await;
    let inside = json!({"folder": old.data().join("vault")});
    assert_eq!(running.ask(Method::PUT, BACKUPS, inside).await.0, 422);
    let place = json!({"folder": drive.path(), "daily": true});
    let chosen = running.ok(Method::PUT, BACKUPS, place).await;
    assert_eq!(
        (&chosen["daily"], &chosen["own_folder"]),
        (&json!(true), &json!(false))
    );
    let id = take(&running, "").await["snapshots"][0]["id"].clone();
    let renewed = running
        .ok(Method::POST, "/api/vault/recovery-code", json!({}))
        .await["recovery_code"]
        .clone();
    running.stop().await;

    let new = Home::new().await;
    let (running, _) = protected(&new).await;
    let open = format!("{BACKUPS}/open");
    let with = |code: &Value| json!({"folder": drive.path(), "code": code});
    let (status, _) = running.ask(Method::POST, &open, with(&json!(code))).await;
    assert_eq!(status, 422, "a replaced code opens no backup");
    let listed = running.ok(Method::POST, &open, with(&renewed)).await;
    assert_eq!(listed["snapshots"][0]["id"], id);
    let foreign = json!({"folder": drive.path()});
    assert_eq!(running.ask(Method::PUT, BACKUPS, foreign).await.0, 409);
    let wanted = json!({"snapshot": id, "folder": drive.path(), "code": renewed});
    running.ok(Method::POST, RESTORE, wanted).await;
    assert_eq!(settled(&running).await["last"]["problem"], Value::Null);
    running.stop().await;
    let running = new.start().await;
    assert!(finds(&running, FIRST).await);
    running.stop().await;
    assert_eq!(new.files_with(FIRST), Vec::<String>::new());
}

#[tokio::test]
async fn damage_is_named_and_a_deleted_backup_frees_its_space() {
    let home = Home::new().await;
    let (running, _) = protected(&home).await;
    write(&running, FIRST).await;
    take(&running, "one").await;
    write(&running, SECOND).await;
    let two = take(&running, "two").await;
    let check = format!("{BACKUPS}/check");
    running.ok(Method::POST, &check, json!({})).await;
    let whole = settled(&running).await;
    assert_eq!(whole["last"]["checked"]["whole"], true, "{whole}");

    let id = two["snapshots"][1]["id"].as_str().unwrap();
    let left = running
        .ok(Method::DELETE, &format!("{BACKUPS}/{id}"), Value::Null)
        .await;
    assert_eq!(left["snapshots"].as_array().unwrap().len(), 1);
    assert!(number(&left["stored_bytes"]) <= number(&two["stored_bytes"]));

    garble_a_pack(Path::new(left["folder"].as_str().unwrap()));
    running.ok(Method::POST, &check, json!({})).await;
    let damaged = settled(&running).await;
    assert_eq!(damaged["last"]["checked"]["whole"], false, "{damaged}");
    let last = damaged["snapshots"][0]["id"].clone();
    assert_eq!(
        damaged["last"]["checked"]["damaged_snapshots"],
        json!([last])
    );
    running
        .ok(Method::POST, RESTORE, json!({"snapshot": last}))
        .await;
    let refused = settled(&running).await;
    assert_ne!(refused["last"]["problem"], Value::Null, "{refused}");
    assert_eq!(refused["waiting"], Value::Null);
    running.stop().await;
    let running = home.start().await;
    assert!(finds(&running, SECOND).await);
    running.stop().await;
}
