use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::response::Redirect;
use axum::routing::{any, get};
use axum::Router;

use crate::http_client::{HttpClientSpec, HttpPurpose};
use crate::policy::Refusal;

async fn counting_server(landing: &'static str) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&hits);
    let app = Router::new()
        .route(
            "/away",
            get(move || async move { Redirect::temporary(landing) }),
        )
        .fallback(any(move || {
            let seen = Arc::clone(&seen);
            async move {
                seen.fetch_add(1, Ordering::SeqCst);
                "ok"
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    (format!("http://{address}"), hits)
}

fn client(purpose: HttpPurpose) -> crate::Client {
    HttpClientSpec::new(purpose)
        .bypass_proxy()
        .build()
        .expect("client")
}

fn refusal(error: &crate::Error) -> Option<Refusal> {
    error.denied().map(|denied| denied.refusal)
}

#[tokio::test]
async fn a_refused_request_never_reaches_the_server() {
    let (origin, hits) = counting_server("/").await;
    let reader = client(HttpPurpose::WebFetch);
    let written = reader.post(&origin).body("notes").send().await;
    assert_eq!(refusal(&written.expect_err("write")), Some(Refusal::Method));
    let carried = reader.get(&origin).body("notes").send().await;
    assert_eq!(
        refusal(&carried.expect_err("body")),
        Some(Refusal::BodySize)
    );
    let bridge = client(HttpPurpose::LocalBridge);
    let large = vec![b'x'; 9 * 1024 * 1024];
    let sent = bridge.post(&origin).body(large).send().await;
    assert_eq!(refusal(&sent.expect_err("size")), Some(Refusal::BodySize));
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(reader.get(&origin).send().await.is_ok());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_configured_origin_counts_only_for_the_client_it_was_given_to() {
    let provider = client(HttpPurpose::ModelProvider);
    let approved = provider
        .clone()
        .for_origin("https://api.example.invalid/v1");
    let url = "https://api.example.invalid/v1/chat";
    let refused = provider.post(url).body("{}").send().await;
    assert_eq!(refusal(&refused.expect_err("host")), Some(Refusal::Host));
    let dialled = approved.post(url).body("{}").send().await;
    assert_eq!(refusal(&dialled.expect_err("no such host")), None);
    let private = approved.local_only().post(url).body("{}").send().await;
    assert_eq!(
        refusal(&private.expect_err("local")),
        Some(Refusal::LocalOnly)
    );
}

#[tokio::test]
async fn a_redirect_away_from_the_approved_hosts_is_not_followed() {
    let (elsewhere, hits) = counting_server("/").await;
    let landing: &'static str = Box::leak(format!("{elsewhere}/stolen").into_boxed_str());
    let (origin, _) = counting_server(landing).await;
    let provider = client(HttpPurpose::ModelProvider);
    let error = provider
        .get(format!("{origin}/away"))
        .send()
        .await
        .expect_err("redirect");
    assert!(refusal(&error).is_none());
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_invalid_header_is_a_builder_error() {
    let (origin, hits) = counting_server("/").await;
    let error = client(HttpPurpose::LocalService)
        .get(&origin)
        .header("x-note", "line\nbreak")
        .send()
        .await
        .expect_err("header");
    assert!(error.is_builder());
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}
