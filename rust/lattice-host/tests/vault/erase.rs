use std::path::{Path, PathBuf};

use axum::http::Method;
use lattice_base::store::sealed;
use lattice_vault::{files, Vault};
use serde_json::{json, Value};

use crate::backups::{protected, settled, take};
use crate::home::{Home, Running};

const ERASE: &str = "/api/vault/erase";
const BACKUPS: &str = "/api/vault/backups";
const RESTORE: &str = "/api/vault/restore";
/// Stands in everything that is written in the workspace.
const ITS: &str = "vermilionibex";
const OURS: &str = "quartzheron";

async fn in_workspace(running: &Running, id: &str, path: &str, body: Value) -> Value {
    let headers = [("x-workspace-id", id)];
    let (status, answer) = running.ask_with(Method::POST, path, body, &headers).await;
    assert_eq!(status, 200, "{path}: {answer}");
    answer
}

fn note(word: &str) -> Value {
    json!({"type": "note", "title": word, "content": format!("{word} 이사 일정")})
}

async fn finds(running: &Running, word: &str) -> bool {
    let search = format!("/knowledge-graph/search?q={word}");
    let found = running.ok(Method::GET, &search, Value::Null).await;
    found.to_string().contains(&format!("{word} 이사"))
}

async fn fill(running: &Running) -> String {
    let made = running
        .ok(Method::POST, "/workspace/orgs", json!({"name": "Alkanet"}))
        .await;
    let id = made["workspace"]["workspace_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let file = [("x-workspace-id", id.as_str()), ("x-filename", "plan.txt")];
    let text = json!(format!("{ITS} 이사 일정"));
    let (status, answer) = running
        .ask_with(Method::POST, "/upload/document", text, &file)
        .await;
    assert_eq!(status, 200, "{answer}");
    let search = format!("/knowledge-graph/search?q={ITS}");
    let found = running
        .ask_with(Method::GET, &search, Value::Null, &file)
        .await;
    assert!(found.1.to_string().contains(ITS), "{}", found.1);
    let memory = json!({"kind": "long_term", "content": format!("{ITS} likes tea")});
    in_workspace(running, &id, "/workspace/memories", memory).await;
    let named = json!({"name": ITS});
    in_workspace(running, &id, "/workspace/snapshots", named).await;
    let workflow = json!({"name": ITS, "nodes": [], "edges": []});
    in_workspace(running, &id, "/workspace/workflows", workflow).await;
    running
        .ok(Method::POST, "/knowledge-graph/ingest", note(OURS))
        .await;
    let ours = json!({"name": "ours"});
    running.ok(Method::POST, "/workspace/snapshots", ours).await;
    id
}

fn every_file(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            every_file(&path, found);
        } else {
            found.push(path);
        }
    }
}

/// The files that contain `word` once they are decrypted.
fn holding(root: &Path, vault: Vault, word: &str) -> Vec<String> {
    let vault = lattice_host::gateway::vault::start::publish(vault);
    let mut found = Vec::new();
    every_file(root, &mut found);
    let databases = sealed::databases(root).unwrap();
    found.retain(|path| {
        let bytes = if databases.contains(path) {
            sealed::image(path).unwrap().to_vec()
        } else {
            files::read(path).unwrap_or_else(|_| std::fs::read(path).unwrap())
        };
        bytes
            .windows(word.len())
            .any(|part| part == word.as_bytes())
    });
    drop(vault);
    found
        .iter()
        .map(|path| path.strip_prefix(root).unwrap().display().to_string())
        .collect()
}

#[tokio::test]
async fn an_erased_workspace_is_gone_from_every_file_and_no_backup_brings_it_back() {
    let home = Home::new().await;
    let (running, code) = protected(&home).await;
    let id = fill(&running).await;
    let backup = take(&running, "with it").await["snapshots"][0]["id"].clone();
    let offered = running.ok(Method::GET, ERASE, Value::Null).await;
    assert_eq!(
        offered["workspaces"],
        json!([{"id": id, "name": "Alkanet"}])
    );

    let ask = |id: &str, copies: bool| json!({"workspace_id": id, "remove_copies": copies});
    for (id, refused) in [("personal", 422), ("ws-nobody", 404)] {
        let (status, _) = running.ask(Method::POST, ERASE, ask(id, false)).await;
        assert_eq!(status, refused);
    }
    let erased = running.ok(Method::POST, ERASE, ask(&id, false)).await;
    let state = |answer: &Value| answer["erasures"][0]["state"].clone();
    assert_eq!(state(&erased["erase"]), "waits_for_restart", "{erased}");
    assert!(Vault::open_with_code(&home.data(), &code).is_err());
    let (status, _) = running.ask(Method::POST, ERASE, ask(&id, false)).await;
    assert_eq!(status, 409);
    let (status, _) = running.ask(Method::POST, BACKUPS, json!({})).await;
    assert_eq!(status, 409, "a backup would keep what is being erased");
    assert!(finds(&running, OURS).await);
    running.stop().await;

    let running = home.start().await;
    let after = running.ok(Method::GET, ERASE, Value::Null).await;
    assert_eq!(state(&after), "copies_remain", "{after}");
    assert_eq!(after["erasures"][0]["copies"], 1, "{after}");
    assert!(finds(&running, OURS).await);
    running.stop().await;
    let look = |word: &str| {
        let vault = Vault::open_on_device(&home.data()).unwrap();
        holding(&home.data(), vault, word)
    };
    assert_eq!(look(ITS), Vec::<String>::new());
    assert!(!look(OURS).is_empty());

    let running = home.start().await;
    running
        .ok(Method::POST, RESTORE, json!({"snapshot": backup}))
        .await;
    settled(&running).await;
    running.stop().await;
    let running = home.start().await;
    assert_eq!(settled(&running).await["restored"]["snapshot"], backup);
    assert!(finds(&running, OURS).await);
    running.stop().await;
    assert_eq!(look(ITS), Vec::<String>::new());

    let running = home.start().await;
    running.ok(Method::POST, ERASE, ask(&id, true)).await;
    assert_eq!(settled(&running).await["snapshots"], json!([]));
    running.stop().await;
    let running = home.start().await;
    let after = running.ok(Method::GET, ERASE, Value::Null).await;
    assert_eq!(state(&after), "complete", "{after}");
    take(&running, "without it").await;
    let after = running.ok(Method::GET, ERASE, Value::Null).await;
    assert_eq!(state(&after), "complete", "{after}");
    running.stop().await;
}
