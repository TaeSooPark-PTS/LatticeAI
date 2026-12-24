//! The proxy that a whole process shares. It is alone in this program.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use axum::routing::any;
use axum::Router;
use futures_util::StreamExt;
use lattice_egress::credentials::Vault;
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::permit::PermitDesk;
use lattice_egress::proxy::{
    install, AlreadyInstalled, ChainJournal, EgressJournal, OutboundProxy,
};

fn proxy(journal: &Arc<ChainJournal>) -> Arc<OutboundProxy> {
    let journal: Arc<dyn EgressJournal> = Arc::<ChainJournal>::clone(journal);
    let desk = PermitDesk::new(4).expect("desk");
    Arc::new(OutboundProxy::direct(
        Arc::new(desk),
        Arc::new(Vault::default()),
        journal,
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_is_installed_once_and_ends_what_was_open_before() {
    let drip = || async {
        let first = futures_util::stream::iter([Ok::<_, std::io::Error>("first")]);
        axum::body::Body::from_stream(first.chain(futures_util::stream::pending()))
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let router = Router::new().fallback(any(drip));
    tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });
    let origin = format!("http://0.0.0.0:{port}");
    let client = HttpClientSpec::new(HttpPurpose::LocalService)
        .bypass_proxy()
        .build()
        .expect("client")
        .for_origin(&origin);

    let mut early = client.get(&origin).send().await.expect("before");
    early.chunk().await.expect("part");
    let journal = Arc::new(ChainJournal::default());
    assert_eq!(install(proxy(&journal)), Ok(()));
    let cut = tokio::time::timeout(Duration::from_secs(5), early.chunk()).await;
    assert!(cut.expect("ends").is_err());

    let other = Arc::new(ChainJournal::default());
    assert_eq!(install(proxy(&other)), Err(AlreadyInstalled));
    client.get(&origin).send().await.expect("after");
    assert_eq!(journal.links().len(), 1);
    assert_eq!(journal.links()[0].event.policy_epoch, 4);
    assert!(other.links().is_empty());
}
