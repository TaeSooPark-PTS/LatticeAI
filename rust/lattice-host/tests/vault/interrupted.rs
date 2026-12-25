use std::path::Path;
use std::time::Duration;

use axum::http::Method;
use lattice_base::store::sealed::{self, Header};
use serde_json::{json, Value};

use crate::home::{Home, Running};
use crate::redacted::upload;

const NOTES: usize = 12;
const DOCUMENT: &str = "비취색 등대 5521 의 도면은 서랍에 있다";

fn note(number: usize) -> String {
    format!("harborquail{number} 은 {} 번 창고에 있다", 7000 + number)
}

fn forms(folder: &Path) -> (usize, usize) {
    let found = sealed::databases(folder).unwrap();
    let count = |wanted: fn(&Header) -> bool| {
        let headers = found.iter().map(|path| sealed::header_of_file(path));
        headers
            .filter(|header| header.as_ref().is_ok_and(wanted))
            .count()
    };
    (
        count(|header| *header == Header::Plain),
        count(|header| matches!(header, Header::Other(_))),
    )
}

async fn has_everything(running: &Running) {
    for number in 0..NOTES {
        let search = format!("/knowledge-graph/search?q=harborquail{number}");
        let found = running.ok(Method::GET, &search, Value::Null).await;
        assert!(
            found.to_string().contains(&note(number)),
            "{number}: {found}"
        );
    }
    let documents = running
        .ok(Method::GET, "/knowledge-graph/documents", Value::Null)
        .await;
    let documents = documents["documents"].as_array().unwrap();
    assert!(documents
        .iter()
        .any(|one| one["filename"] == "lighthouse.txt"));
}

/// Cuts the program off at later and later moments of its start until it gets through once.
async fn cut_until_done(home: &Home, done: impl Fn(&Home) -> bool) -> Vec<(usize, usize)> {
    let mut seen = Vec::new();
    let mut wait = 4_u64;
    for _ in 1..60 {
        let running = home.launch();
        tokio::time::sleep(Duration::from_millis(wait)).await;
        running.cut().await;
        // WHY: a busy or slow computer needs seconds to start a program, a fast one much less.
        wait += (wait / 12).max(4);
        seen.push(forms(&home.data()));
        if done(home) {
            return seen;
        }
    }
    panic!("the move never ended: {seen:?}");
}

#[tokio::test]
async fn a_move_that_is_cut_off_again_and_again_loses_nothing() {
    let home = Home::new().await;
    let plain = home.start().await;
    for number in 0..NOTES {
        let body = json!({"type": "note", "title": format!("harborquail{number}"), "content": note(number)});
        plain
            .ok(Method::POST, "/knowledge-graph/ingest", body)
            .await;
    }
    upload(&plain, "lighthouse.txt", DOCUMENT).await;
    has_everything(&plain).await;
    plain
        .ok(Method::POST, "/api/vault/protect", json!({}))
        .await;
    plain.stop().await;
    assert!(!home.files_with(DOCUMENT).is_empty());

    let seen = cut_until_done(&home, |home| forms(&home.data()).0 == 0).await;
    assert!(
        seen.iter().any(|(plain, sealed)| *plain > 0 && *sealed > 0),
        "no cut fell into the move: {seen:?}"
    );
    let sealed_home = home.start().await;
    let overview = sealed_home.vault().await;
    assert_eq!(overview["problem"], Value::Null, "{overview}");
    assert_eq!(overview["waiting"], json!({"databases": 0, "files": 0}));
    has_everything(&sealed_home).await;
    assert_eq!(home.files_with(DOCUMENT), Vec::<String>::new());
    assert_eq!(home.files_with("harborquail"), Vec::<String>::new());

    sealed_home
        .ok(Method::POST, "/api/vault/remove", json!({}))
        .await;
    sealed_home.stop().await;
    cut_until_done(&home, |home| forms(&home.data()).1 == 0).await;
    let plain = home.start().await;
    assert_eq!(plain.vault().await["protected"], false);
    has_everything(&plain).await;
    plain.stop().await;
}
