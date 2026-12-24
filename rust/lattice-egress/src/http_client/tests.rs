use std::time::Duration;

use axum::response::Redirect;
use axum::routing::get;
use axum::Router;

use super::{may_follow, HttpClientError, HttpClientSpec, HttpPurpose, ProxyRoute, Redirects};

async fn serve() -> String {
    let app = Router::new()
        .route("/hop", get(|| async { Redirect::temporary("/landing") }))
        .route("/landing", get(|| async { "landed" }))
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                "late"
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    format!("http://{address}")
}

#[test]
fn a_new_spec_follows_redirects_through_the_system_proxy_without_deadlines() {
    let spec = HttpClientSpec::new(HttpPurpose::WebFetch);
    assert_eq!(spec.purpose(), HttpPurpose::WebFetch);
    assert_eq!(spec.redirects(), Redirects::Follow);
    assert_eq!(spec.proxy(), ProxyRoute::System);
    let tightened = spec.refuse_redirects().bypass_proxy();
    assert_eq!(tightened.redirects(), Redirects::Refuse);
    assert_eq!(tightened.proxy(), ProxyRoute::Bypass);
}

#[test]
fn every_purpose_builds_a_client_and_has_a_distinct_label() {
    let mut labels: Vec<&str> = HttpPurpose::ALL
        .iter()
        .map(|purpose| purpose.label())
        .collect();
    for purpose in HttpPurpose::ALL {
        HttpClientSpec::new(purpose)
            .timeout(Duration::from_secs(1))
            .connect_timeout(Duration::from_secs(1))
            .read_timeout(Duration::from_secs(1))
            .refuse_redirects()
            .bypass_proxy()
            .build()
            .expect("client");
    }
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(labels.len(), HttpPurpose::ALL.len());
}

#[test]
fn a_build_error_names_its_purpose() {
    let error = HttpClientError {
        purpose: HttpPurpose::McpServer,
        detail: "no tls backend".into(),
    };
    assert_eq!(error.purpose(), HttpPurpose::McpServer);
    assert_eq!(error.detail(), "no tls backend");
    assert_eq!(
        error.to_string(),
        "failed to build MCP server HTTP client: no tls backend"
    );
}

#[tokio::test]
async fn a_refusing_client_returns_the_redirect_and_a_following_client_lands() {
    let origin = serve().await;
    let refusing = HttpClientSpec::new(HttpPurpose::ModelProvider)
        .refuse_redirects()
        .bypass_proxy()
        .build()
        .expect("client");
    let response = refusing
        .get(format!("{origin}/hop"))
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
    let following = HttpClientSpec::new(HttpPurpose::WebFetch)
        .bypass_proxy()
        .build()
        .expect("client");
    let body = following
        .get(format!("{origin}/hop"))
        .send()
        .await
        .expect("response")
        .text()
        .await
        .expect("body");
    assert_eq!(body, "landed");
}

#[tokio::test]
async fn the_total_deadline_bounds_a_slow_response() {
    let origin = serve().await;
    let client = HttpClientSpec::new(HttpPurpose::LocalBridge)
        .timeout(Duration::from_millis(100))
        .bypass_proxy()
        .build()
        .expect("client");
    let error = client
        .get(format!("{origin}/slow"))
        .send()
        .await
        .expect_err("deadline");
    assert!(error.is_timeout());
}

#[test]
fn a_public_host_cannot_redirect_into_this_network() {
    let url = |raw: &str| reqwest::Url::parse(raw).expect("address");
    let public = url("https://example.com/page");
    let follow =
        |from: &reqwest::Url, to: &reqwest::Url| may_follow(HttpPurpose::WebFetch, from, to, false);
    for inward in [
        "http://127.0.0.1:8080/admin",
        "http://localhost/",
        "http://192.168.0.1/",
        "http://169.254.169.254/latest/meta-data",
        "http://[::1]/",
    ] {
        assert!(!follow(&public, &url(inward)), "{inward}");
    }
    assert!(!follow(
        &url("http://192.168.0.1/"),
        &url("http://localhost/")
    ));
    assert!(follow(&public, &url("https://cdn.example.net/")));
    assert!(follow(
        &url("http://127.0.0.1/"),
        &url("http://127.0.0.1/x")
    ));
}
