use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::{Extension, Router};
use lattice_auth::AuthConfig;
use tower::ServiceExt;

use super::*;

fn seen_router() -> Router {
    Router::new()
        .route(
            "/api/echo",
            get(|Extension(ctx): Extension<ExecContext>| async move {
                format!(
                    "{}|{}|{:?}|{}|{}",
                    ctx.ids().run_id.as_str(),
                    ctx.principal().subject,
                    ctx.priority(),
                    ctx.workspace().workspace_id,
                    ctx.ids().label
                )
            }),
        )
        .route("/mcp", get(|Extension(ctx): Extension<ExecContext>| async move {
            format!("{:?}", ctx.priority())
        }))
        .route("/host/health", get(|ctx: Option<Extension<ExecContext>>| async move {
            ctx.is_some().to_string()
        }))
        .route("/api/empty", get(|| async { StatusCode::NO_CONTENT }))
}

async fn text(response: Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .expect("body");
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

fn get_request(path: &str) -> Request<Body> {
    Request::get(path).body(Body::empty()).expect("request")
}

#[test]
fn exempt_routes_match_whole_paths_and_directories_only() {
    assert!(is_exempt("/host/health"));
    assert!(is_exempt("/host/metrics"));
    assert!(is_exempt("/static"));
    assert!(is_exempt("/static/app/index.js"));
    assert!(is_exempt("/icons/192.png"));
    assert!(!is_exempt("/host/healthz"));
    assert!(!is_exempt("/staticky"));
    assert!(!is_exempt("/host/status"));
    assert!(!is_exempt("/chat"));
    assert!(!is_exempt("/"));
    for (route, reason) in EXEMPT_ROUTES {
        assert!(route.starts_with('/'), "{route} must be an absolute path");
        assert!(!reason.trim().is_empty(), "{route} needs a reason");
    }
}

#[test]
fn a_priority_header_can_lower_but_never_raise_the_surface_priority() {
    let mut headers = HeaderMap::new();
    assert_eq!(priority_of("/chat", &headers), Priority::Interactive);
    assert_eq!(priority_of("/mcp", &headers), Priority::Agent);
    assert_eq!(priority_of("/mcp/messages", &headers), Priority::Agent);
    assert_eq!(priority_of("/mcpx", &headers), Priority::Interactive);
    headers.insert(PRIORITY_HEADER, HeaderValue::from_static("background"));
    assert_eq!(priority_of("/chat", &headers), Priority::Background);
    assert_eq!(priority_of("/mcp", &headers), Priority::Background);
    headers.insert(PRIORITY_HEADER, HeaderValue::from_static("interactive"));
    assert_eq!(priority_of("/mcp", &headers), Priority::Agent);
    headers.insert(PRIORITY_HEADER, HeaderValue::from_static("agent"));
    assert_eq!(priority_of("/chat", &headers), Priority::Agent);
}

#[test]
fn the_principal_comes_from_the_verified_identity_never_from_a_header() {
    let dir = tempfile::tempdir().expect("dir");
    let mut spoofed = HeaderMap::new();
    spoofed.insert(
        "x-lattice-principal",
        HeaderValue::from_static("admin@example.com"),
    );
    spoofed.insert(
        "authorization",
        HeaderValue::from_static("Bearer not-a-session"),
    );

    assert_eq!(principal_of(None, &spoofed).subject, ANONYMOUS);

    let open = AuthState::new(AuthConfig {
        data_dir: dir.path().to_path_buf(),
        require_auth: false,
        ..AuthConfig::default()
    });
    assert_eq!(
        principal_of(Some(&open), &spoofed),
        Principal::local_owner()
    );

    let closed = AuthState::new(AuthConfig {
        data_dir: dir.path().to_path_buf(),
        require_auth: true,
        ..AuthConfig::default()
    });
    let refused = principal_of(Some(&closed), &spoofed);
    assert_eq!(refused.subject, ANONYMOUS);
    assert_eq!(refused.role, ANONYMOUS);
    assert!(!refused.local_user);
}

#[tokio::test]
async fn every_non_exempt_request_carries_its_own_scope_to_the_handler() {
    let scope = Arc::new(RequestExecState::new());
    let app = HarnessRouter::seal(seen_router(), Arc::clone(&scope));

    let first = app
        .clone()
        .oneshot(get_request("/api/echo"))
        .await
        .expect("response");
    let header = first
        .headers()
        .get(RUN_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .expect("run id header");
    let seen = text(first).await;
    let fields: Vec<&str> = seen.split('|').collect();
    assert_eq!(
        fields[0], header,
        "the handler sees the run id the client is told"
    );
    assert_eq!(fields[1], ANONYMOUS);
    assert_eq!(fields[2], "Interactive");
    assert_eq!(fields[3], ROOT_WORKSPACE);
    assert_eq!(fields[4], "GET /api/echo");

    let second = app
        .clone()
        .oneshot(get_request("/api/echo"))
        .await
        .expect("response");
    let other = second
        .headers()
        .get(RUN_ID_HEADER)
        .cloned()
        .expect("run id");
    assert_ne!(other.to_str().ok(), Some(header.as_str()));
    let _ = text(second).await;

    let agent = app
        .clone()
        .oneshot(get_request("/mcp"))
        .await
        .expect("response");
    assert_eq!(text(agent).await, "Agent");

    let empty = app
        .clone()
        .oneshot(get_request("/api/empty"))
        .await
        .expect("response");
    assert_eq!(empty.status(), StatusCode::NO_CONTENT);
    drop(empty);

    let health = app
        .clone()
        .oneshot(get_request("/host/health"))
        .await
        .expect("response");
    assert!(health.headers().get(RUN_ID_HEADER).is_none());
    assert_eq!(text(health).await, "false");

    let missing = app
        .oneshot(get_request("/nowhere"))
        .await
        .expect("response");
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert!(
        missing.headers().get(RUN_ID_HEADER).is_some(),
        "the fallback is inside the sealed router too"
    );
    let _ = text(missing).await;

    assert_eq!(
        scope.counts(),
        ExecScopeCounts {
            created: 5,
            exempt: 1,
            live: 0,
            cancelled: 0,
        }
    );
}

#[tokio::test]
async fn dropping_a_streaming_response_cancels_the_request_scope() {
    let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
    let tx = Arc::new(std::sync::Mutex::new(Some(tx)));
    let app = Router::new().route(
        "/api/stream",
        get(move |Extension(ctx): Extension<ExecContext>| {
            let tx = Arc::clone(&tx);
            async move {
                let watched = ctx.clone();
                lattice_base::resource::tasks::spawn(
                    "test.exec_layer",
                    lattice_base::resource::WorkClass::Foreground,
                    async move {
                        watched.cancelled().await;
                        if let Some(tx) = tx.lock().ok().and_then(|mut slot| slot.take()) {
                            let _ = tx.send(watched.is_cancelled());
                        }
                    },
                );
                Body::from_stream(never_ending())
            }
        }),
    );
    let scope = Arc::new(RequestExecState::new());
    let sealed = HarnessRouter::seal(app, Arc::clone(&scope));
    let response = sealed
        .oneshot(get_request("/api/stream"))
        .await
        .expect("response");
    assert_eq!(scope.counts().live, 1);
    drop(response);
    let cancelled = tokio::time::timeout(Duration::from_secs(5), rx)
        .await
        .expect("the handler's watcher must wake when the client goes away")
        .expect("sent");
    assert!(cancelled);
    assert_eq!(
        scope.counts(),
        ExecScopeCounts {
            created: 1,
            exempt: 0,
            live: 0,
            cancelled: 1,
        }
    );
}

fn never_ending() -> impl futures_core::Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static
{
    PendingStream
}

struct PendingStream;

impl futures_core::Stream for PendingStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Pending
    }
}
