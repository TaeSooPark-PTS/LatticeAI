use crate::home::{Home, Running};
use crate::product_controls::{product, request};
use axum::http::{Method, StatusCode};
use lattice_base::store::sealed;
use lattice_egress::header::{ACCEPT, ORIGIN};
use lattice_host::gateway::vault::{start, MOUNTED};
use lattice_vault::files;
use serde_json::{json, Value};

const CONTRACT: &str = include_str!("../../../fixtures/openapi/vault.json");
const SECRET: &str = "청록색 고래 9417 은 화요일에 이사한다";
const ANY_USER: &str = "/api/vault/signing/options";
const ANCHOR: &str = "zanzibarquokka";

async fn finds_the_note(running: &Running) -> bool {
    let search = format!("/knowledge-graph/search?q={ANCHOR}");
    let found = running.ok(Method::GET, &search, Value::Null).await;
    found.to_string().contains(SECRET)
}

#[test]
fn the_contract_lists_every_route() {
    let contract: Value = serde_json::from_str(CONTRACT).unwrap();
    let mut listed: Vec<String> =
        serde_json::from_value(contract["operation_order"].clone()).unwrap();
    let mut mounted: Vec<String> = MOUNTED
        .iter()
        .map(|(method, path)| {
            let path = path.replace(":key_id", "{key_id}");
            format!("{method} {}", path.replace(":backup_id", "{backup_id}"))
        })
        .collect();
    listed.sort();
    mounted.sort();
    assert_eq!(listed, mounted);
}

#[tokio::test]
async fn only_an_administrator_may_look_at_the_keys() {
    let folder = tempfile::tempdir().unwrap();
    let (state, tokens) = product(folder.path(), &["member@lattice.test"]);
    let router = lattice_host::gateway::product::product_router(&state);
    for (method, path) in MOUNTED.iter().filter(|route| route.1 != ANY_USER) {
        let method = Method::from_bytes(method.as_bytes()).unwrap();
        let (status, _, _) = request(&router, method, path, &tokens[0], None, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    assert!(!lattice_vault::Vault::exists(folder.path()));
}

#[tokio::test]
async fn a_data_folder_is_encrypted_locked_opened_and_made_plain_again() {
    let home = Home::new().await;

    let plain = home.start().await;
    let note = json!({"type": "note", "title": ANCHOR, "content": format!("{ANCHOR} {SECRET}")});
    plain
        .ok(Method::POST, "/knowledge-graph/ingest", note)
        .await;
    assert!(finds_the_note(&plain).await);
    assert_eq!(plain.vault().await["protected"], false);
    let made = plain
        .ok(Method::POST, "/api/vault/protect", json!({}))
        .await;
    let code = made["recovery_code"].as_str().unwrap().to_owned();
    assert_eq!(made["pending"], "protect");
    assert!(made["waiting"]["databases"].as_u64().unwrap() > 0);
    assert_eq!(plain.vault().await.get("recovery_code"), None);
    assert!(
        finds_the_note(&plain).await,
        "the open product keeps working"
    );
    plain.stop().await;
    assert!(!home.files_with(SECRET).is_empty());

    let sealed_home = home.start().await;
    let overview = sealed_home.vault().await;
    assert_eq!(overview["pending"], Value::Null, "{overview}");
    assert_eq!(overview["problem"], Value::Null, "{overview}");
    assert_eq!(overview["waiting"], json!({"databases": 0, "files": 0}));
    assert_eq!(home.files_with(SECRET), Vec::<String>::new());
    assert_eq!(home.files_with(ANCHOR), Vec::<String>::new());
    assert!(finds_the_note(&sealed_home).await);
    sealed_home.stop().await;
    assert_eq!(home.files_with(SECRET), Vec::<String>::new());

    home.forget_this_device();
    let mut locked = home.launch();
    let door = locked.door("locked").await;
    assert_eq!(door["recovery"], true);
    let page = locked
        .http
        .get(format!("{}/app", locked.base))
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 423, "a service worker keeps no such page");
    assert!(page.text().await.unwrap().contains("/vault/door.js"));
    let api = locked.http.get(format!("{}/api/vault", locked.base));
    let refused = api.send().await.unwrap();
    assert_eq!(refused.status(), 423);
    assert_eq!(
        refused.json::<Value>().await.unwrap()["error"],
        "vault_locked"
    );
    let open = |code: &str| {
        locked
            .http
            .post(format!("{}/vault/door/open", locked.base))
            .json(&json!({"with": "code", "code": code}))
    };
    let foreign = open(&code).header(ORIGIN, "http://evil.example");
    assert_eq!(foreign.send().await.unwrap().status(), 403);
    let mut wrong: Vec<char> = code.chars().collect();
    wrong[0] = if wrong[0] == '2' { '3' } else { '2' };
    let wrong: String = wrong.into_iter().collect();
    assert_eq!(open(&wrong).send().await.unwrap().status(), 422);
    assert_eq!(open(&code).send().await.unwrap().status(), 200);
    locked.product().await;
    assert!(finds_the_note(&locked).await);
    locked
        .ok(Method::POST, "/api/vault/change-key", json!({}))
        .await;
    assert_eq!(locked.vault().await["pending"], "change_key");
    locked.stop().await;

    let changed = home.start().await;
    let overview = changed.vault().await;
    assert_eq!(overview["pending"], Value::Null, "{overview}");
    assert!(finds_the_note(&changed).await);
    changed
        .ok(Method::POST, "/api/vault/remove", json!({}))
        .await;
    changed.stop().await;

    let plain = home.start().await;
    assert_eq!(plain.vault().await["protected"], false);
    assert!(finds_the_note(&plain).await);
    plain.stop().await;
    assert!(!home.files_with(SECRET).is_empty());
    assert!(!lattice_vault::Vault::exists(&home.data()));
    assert!(sealed::databases(&home.data())
        .unwrap()
        .iter()
        .all(|path| std::fs::read(path)
            .unwrap()
            .starts_with(b"SQLite format 3\0")));
}

#[tokio::test]
async fn a_closed_program_leaves_the_door() {
    let home = Home::new().await;
    std::fs::create_dir_all(home.data()).unwrap();
    std::env::set_var(lattice_vault::device::KEYSTORE_ENV, "software");
    drop(lattice_vault::Vault::create(&home.data(), "2026-12-25T00:00:00+09:00").unwrap());
    home.forget_this_device();
    let locked = home.launch();
    locked.door("locked").await;
    locked.stop().await;
    assert!(!home.data().join("knowledge_graph.sqlite").exists());
    assert!(start::opened(&home.data()).is_none());
    assert!(files::plain_files(&home.data()).unwrap().is_empty());
}
