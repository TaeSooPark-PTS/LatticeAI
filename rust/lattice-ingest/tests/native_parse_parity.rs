use std::io::{Cursor, Write};

use lattice_ingest_pipeline::parse::{native_parse, ParseError};
use lattice_knowledge::archive_limits::{MAX_DOC_ENTRIES, MAX_ENTRY_BYTES};
use serde_json::Value;
use zip::write::SimpleFileOptions;

#[tokio::test]
async fn native_readers_match_frozen_python_responses() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/native_parity/parse");
    for name in [
        "article.html",
        "paragraphs.docx",
        "sparse.xlsx",
        "cells-50000.xlsx",
        "slides.pptx",
    ] {
        let bytes = std::fs::read(directory.join(name)).unwrap();
        let actual = Value::Object(native_parse(name, &bytes).await.unwrap().unwrap());
        let expected: Value =
            serde_json::from_slice(&std::fs::read(directory.join(format!("{name}.json"))).unwrap())
                .unwrap();
        for field in ["ext", "filename", "chars", "paragraphs", "sheets", "slides"] {
            assert_eq!(actual[field], expected[field], "{name} {field}");
        }
        for field in ["preview", "content"] {
            let actual = actual[field].as_str().unwrap();
            let expected = expected[field].as_str().unwrap();
            let limit = if field == "preview" { 500 } else { 50_000 };
            assert!(actual.chars().count() <= limit, "{name} {field}");
            let actual = actual.replace("2026-01-15T09:30:00", "2026-01-15 09:30:00");
            assert_eq!(
                actual.split_whitespace().collect::<Vec<_>>(),
                expected.split_whitespace().collect::<Vec<_>>(),
                "{name} {field}"
            );
        }
    }
}

fn archive(items: impl IntoIterator<Item = (String, &'static [u8])>) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in items {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[tokio::test]
async fn invalid_and_oversized_office_packages_are_rejected() {
    assert!(matches!(
        native_parse("broken.docx", b"PK malformed").await,
        Err(ParseError::Package(_))
    ));
    let unsafe_path = archive([("../unexpected.xml".into(), b"data".as_slice())]);
    assert!(matches!(
        native_parse("unsafe.docx", &unsafe_path).await,
        Err(ParseError::Part(_))
    ));
    let too_many = archive((0..=MAX_DOC_ENTRIES).map(|i| (format!("{i}.xml"), b"".as_slice())));
    assert!(matches!(
        native_parse("many.docx", &too_many).await,
        Err(ParseError::Limit)
    ));

    let mut oversized = archive([("word/document.xml".into(), b"<document/>".as_slice())]);
    let directory = oversized
        .windows(4)
        .position(|bytes| bytes == b"PK\x01\x02")
        .unwrap();
    let size = u32::try_from(MAX_ENTRY_BYTES + 1).unwrap().to_le_bytes();
    oversized[directory + 24..directory + 28].copy_from_slice(&size);
    assert!(matches!(
        native_parse("oversized.docx", &oversized).await,
        Err(ParseError::Limit)
    ));

    let mut expanded = archive((0..3).map(|i| (format!("part-{i}.xml"), b"<part/>".as_slice())));
    let offsets: Vec<_> = expanded
        .windows(4)
        .enumerate()
        .filter_map(|(at, bytes)| (bytes == b"PK\x01\x02").then_some(at))
        .collect();
    for at in offsets {
        let size = u32::try_from(MAX_ENTRY_BYTES).unwrap().to_le_bytes();
        expanded[at + 24..at + 28].copy_from_slice(&size);
    }
    assert!(matches!(
        native_parse("expanded.pptx", &expanded).await,
        Err(ParseError::Limit)
    ));

    let malformed = archive([("[Content_Types].xml".into(), b"<Types><broken>".as_slice())]);
    assert!(matches!(
        native_parse("bad.xlsx", &malformed).await,
        Err(ParseError::Xml)
    ));
}

#[tokio::test]
async fn native_upload_folder_and_watch_do_not_call_the_parse_worker() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use axum::body::Body;
    use axum::http::Request;
    use axum::{
        routing::{get, post},
        Json, Router,
    };
    use lattice_auth::{AuthConfig, AuthState};
    use lattice_base::store::{RuntimeConfig, Store};
    use lattice_egress::worker::WorkerSeamClient;
    use lattice_graph_store::graph_write::GraphWriter;
    use lattice_ingest::local_files_api::{self, LocalFilesState};
    use serde_json::json;
    use tower::ServiceExt;

    let count = Arc::new(AtomicUsize::new(0));
    let worker = Router::new()
        .route(
            "/worker/sysinfo",
            get(|| async { Json(json!({"capabilities": {"llm_extraction_ready": false}})) }),
        )
        .route(
            "/worker/parse",
            post({
                let count = count.clone();
                move || async move {
                    count.fetch_add(1, Ordering::Relaxed);
                    Json(json!({"content": "PDF from the worker", "pages": 1}))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let worker = tokio::spawn(async move { axum::serve(listener, worker).await.unwrap() });
    let data = tempfile::tempdir().unwrap();
    let email = "owner@lattice.test";
    std::fs::write(data.path().join("users.json"), json!({email: {
        "email": email, "id": "user:test", "role": "admin", "disabled": false, "password": "unused"
    }}).to_string()).unwrap();
    let auth = AuthState::new(AuthConfig {
        require_auth: true,
        data_dir: data.path().into(),
        ..AuthConfig::default()
    });
    let session = auth.sessions().create("user:test", Some(email));
    let cookie = format!("session_token={session}");
    let store = Arc::new(Store::open(&data.path().join("knowledge_graph.sqlite")).unwrap());
    let graph = GraphWriter::open(store.clone(), data.path().join("blobs")).unwrap();
    let runtime =
        RuntimeConfig::resolve(data.path().to_str(), None, Some(&origin), Some(data.path()));
    let state = Arc::new(
        LocalFilesState::new(auth, Some(store), runtime)
            .with_graph(graph)
            .with_seam(WorkerSeamClient::new(origin).unwrap()),
    );
    let app = local_files_api::router(state.clone());
    let parse = |name: &str, bytes: Vec<u8>| {
        app.clone().oneshot(
            Request::post("/upload/document")
                .header("cookie", &cookie)
                .header("x-filename", name)
                .body(Body::from(bytes))
                .unwrap(),
        )
    };
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/native_parity/parse");
    for (input, name) in [
        ("article.html", "article.html"),
        ("article.html", "article.htm"),
        ("paragraphs.docx", "paragraphs.docx"),
        ("sparse.xlsx", "sparse.xlsx"),
        ("slides.pptx", "slides.pptx"),
    ] {
        let response = parse(name, std::fs::read(folder.join(input)).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "{name}");
    }
    assert_eq!(
        parse("bad.docx", b"broken".to_vec())
            .await
            .unwrap()
            .status(),
        422
    );
    let library = tempfile::tempdir().unwrap();
    let path = library.path().to_str().unwrap();
    let approval = state.permissions().probe(path, "read", email, "");
    let token = approval["approval_token"].as_str().unwrap();
    assert!(state.permissions().approve(token));
    let post_folder = |route: &str| {
        app.clone().oneshot(Request::post(route)
            .header("cookie", &cookie)
            .header("content-type", "application/json")
            .body(Body::from(json!({"path": path, "kind": "folder", "approved": true, "approval_token": token}).to_string())).unwrap())
    };
    std::fs::copy(
        folder.join("paragraphs.docx"),
        library.path().join("folder.docx"),
    )
    .unwrap();
    let folder_response = post_folder("/api/ingestion/folder").await.unwrap();
    assert_eq!(folder_response.status(), 200);
    let payload: Value = serde_json::from_slice(
        &axum::body::to_bytes(folder_response.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(payload["ingested"], 1, "{payload}");
    let watch_response = post_folder("/api/ingestion/watch").await.unwrap();
    assert_eq!(watch_response.status(), 200);
    std::fs::copy(
        folder.join("sparse.xlsx"),
        library.path().join("watched.xlsx"),
    )
    .unwrap();
    let report = local_files_api::scan_watches(&state).await;
    assert_eq!(report["watches"][0]["ingested"], 1, "{report}");
    assert_eq!(count.load(Ordering::Relaxed), 0);
    assert_eq!(
        parse("legacy.pdf", b"%PDF-1.1".to_vec())
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(count.load(Ordering::Relaxed), 1);
    worker.abort();
}

#[tokio::test]
async fn workbook_uses_shared_strings_and_cached_values() {
    let book = archive([
        ("[Content_Types].xml".into(), br#"<Types/>"#.as_slice()),
        ("_rels/.rels".into(), br#"<Relationships><Relationship Id="book" Type="x/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.as_slice()),
        ("xl/workbook.xml".into(), br#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Shared" r:id="sheet"/></sheets></workbook>"#.as_slice()),
        ("xl/_rels/workbook.xml.rels".into(), br#"<Relationships><Relationship Id="sheet" Type="x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="strings" Type="x/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#.as_slice()),
        ("xl/sharedStrings.xml".into(), br#"<sst><si><r><t>Atlas</t></r><r><t> &amp; Orion</t></r></si></sst>"#.as_slice()),
        ("xl/worksheets/sheet1.xml".into(), br#"<worksheet><sheetData><row r="2"><c r="B2" t="s"><v>0</v></c><c r="C2"><f>SUM(A1:A10)</f><v>42</v></c><c r="D2" t="d"><v>2026-01-15T09:30:00</v></c></row></sheetData></worksheet>"#.as_slice()),
    ]);
    let parsed = native_parse("shared.xlsx", &book).await.unwrap().unwrap();
    assert_eq!(
        parsed["content"],
        "[Sheet: Shared]\n\t\t\t\n\tAtlas & Orion\t42\t2026-01-15T09:30:00"
    );
}

#[tokio::test]
async fn html_parser_recovers_body_when_head_tag_is_unclosed() {
    let malformed =
        b"<html><head><title>Title Only<style>.x{}</style><body><p>Visible Body</p></body></html>";
    let parsed = native_parse("unclosed_head.html", malformed)
        .await
        .unwrap()
        .unwrap();
    let content = parsed["content"].as_str().unwrap();
    assert!(content.contains("Title Only"), "{content}");
    assert!(content.contains("Visible Body"), "{content}");
    assert!(!content.contains(".x{}"), "{content}");

    let implicit_body = b"<html><head><title>Doc</title><p>Paragraph without body tag</p></html>";
    let parsed2 = native_parse("implicit_body.html", implicit_body)
        .await
        .unwrap()
        .unwrap();
    let content2 = parsed2["content"].as_str().unwrap();
    assert!(
        content2.contains("Paragraph without body tag"),
        "{content2}"
    );
}
