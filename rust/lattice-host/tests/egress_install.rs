//! The outbound proxy of the application. It is alone in this program, because a process has one.
#![cfg(unix)]

use std::time::Duration;

use axum::routing::any;
use axum::Router;
use futures_util::StreamExt;
use lattice_auth::audit_sqlite::{query_recent_events, verify_audit_chain};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::proxy::{with_carried, Carried};

#[tokio::test(flavor = "multi_thread")]
async fn requests_are_audited_and_a_new_policy_closes_them() {
    let data = tempfile::tempdir().expect("data dir");
    lattice_host::egress::install(data.path()).expect("install");

    let echo = |headers: axum::http::HeaderMap| async move {
        let key = headers
            .get("authorization")
            .and_then(|key| key.to_str().ok());
        let first = futures_util::stream::iter([Ok::<_, std::io::Error>(
            key.unwrap_or("none").to_string(),
        )]);
        axum::body::Body::from_stream(first.chain(futures_util::stream::pending()))
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let router = Router::new().fallback(any(echo));
    tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });
    let origin = format!("http://0.0.0.0:{port}");
    let client = HttpClientSpec::new(HttpPurpose::ModelProvider)
        .bypass_proxy()
        .build()
        .expect("client")
        .for_origin(&origin);

    let mut open = client
        .get(&origin)
        .bearer_auth("sk-a-long-enough-secret")
        .send()
        .await
        .expect("send");
    let seen = open.chunk().await.expect("chunk").expect("bytes");
    assert_eq!(&seen[..], b"Bearer sk-a-long-enough-secret");

    let both = Carried {
        private_data: true,
        tainted_input: true,
    };
    let refused = with_carried(both, client.get(&origin).send()).await;
    assert!(refused.expect_err("refused").denied().is_some());

    lattice_base::runtime::epoch::advance_policy();
    let cut = tokio::time::timeout(Duration::from_secs(2), open.chunk()).await;
    assert!(cut.expect("ends at once").is_err());

    let mut kinds = Vec::new();
    for _ in 0..200 {
        kinds = query_recent_events(data.path(), 10, None)
            .expect("events")
            .iter()
            .map(|event| event["event_type"].as_str().unwrap_or_default().to_string())
            .collect();
        if kinds.iter().any(|kind| kind == "egress_revocation") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    kinds.sort();
    assert_eq!(
        kinds,
        ["egress_refused", "egress_revocation", "egress_send"]
    );
    assert!(verify_audit_chain(data.path()).expect("chain").is_intact());
    let text = query_recent_events(data.path(), 10, None).expect("events");
    assert!(!format!("{text:?}").contains("sk-a-long-enough"));
}
