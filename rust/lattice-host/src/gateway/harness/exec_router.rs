use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::IntoResponse;
use axum::routing::{get, post, MethodRouter};
use axum::Router;
use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InMemoryTraceSink, Ports, Principal,
    Priority, WorkspaceScope,
};
use lattice_harness_api::ids::RunId;

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct ExtractedExecContext(pub ExecContext);

impl ExtractedExecContext {
    pub fn into_inner(self) -> ExecContext {
        self.0
    }
}

impl<S> FromRequestParts<S> for ExtractedExecContext
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let seq = REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
        let subject = parts
            .headers
            .get("x-lattice-principal")
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("local-user")
            .to_string();
        let workspace_id = parts
            .headers
            .get("x-lattice-workspace")
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("default")
            .to_string();
        let priority = match parts
            .headers
            .get("x-lattice-priority")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
        {
            Some("background") => Priority::Background,
            Some("agent") => Priority::Agent,
            _ => Priority::Interactive,
        };
        let label = format!("{} {}", parts.method, parts.uri.path());
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new(format!("http-{seq}")),
                session_id: format!("http-sess-{seq}"),
                label,
            },
            principal: Principal {
                subject,
                role: "user".into(),
                local_user: true,
            },
            workspace: WorkspaceScope {
                workspace_id,
                root: None,
            },
            priority,
            deadline: Some(Instant::now() + Duration::from_secs(300)),
            budget: Arc::new(BudgetCell::unlimited()),
            trace: Arc::new(InMemoryTraceSink::new()),
            ports: Arc::new(Ports::default()),
        });
        Ok(Self(ctx))
    }
}

pub struct HarnessRouter<S = ()>
where
    S: Clone + Send + Sync + 'static,
{
    inner: Router<S>,
}

impl<S> Default for HarnessRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<S> HarnessRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    pub fn new() -> Self {
        Self {
            inner: Router::new(),
        }
    }

    pub fn get<H, Fut, Res>(mut self, path: &str, handler: H) -> Self
    where
        H: Fn(ExtractedExecContext) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Res> + Send + 'static,
        Res: IntoResponse + 'static,
    {
        self.inner = self.inner.route(path, get(handler));
        self
    }

    pub fn post<H, Fut, Res>(mut self, path: &str, handler: H) -> Self
    where
        H: Fn(ExtractedExecContext) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Res> + Send + 'static,
        Res: IntoResponse + 'static,
    {
        self.inner = self.inner.route(path, post(handler));
        self
    }

    pub fn route_method(mut self, path: &str, method: MethodRouter<S>) -> Self {
        self.inner = self.inner.route(path, method);
        self
    }

    pub fn into_router(self) -> Router<S> {
        self.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    #[tokio::test]
    async fn harness_router_extracts_exec_context_from_http_request() {
        let app = HarnessRouter::<()>::new()
            .get("/ping", |ctx: ExtractedExecContext| async move {
                let inner = ctx.into_inner();
                format!(
                    "{}|{:?}|{}",
                    inner.principal().subject,
                    inner.priority(),
                    inner.workspace().workspace_id
                )
            })
            .into_router();

        let req = Request::builder()
            .uri("/ping")
            .header("x-lattice-principal", "alice")
            .header("x-lattice-workspace", "ws-42")
            .header("x-lattice-priority", "agent")
            .body(Body::empty())
            .expect("req");
        let resp = app.oneshot(req).await.expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024)
            .await
            .expect("bytes");
        assert_eq!(
            std::str::from_utf8(&bytes).expect("utf8"),
            "alice|Agent|ws-42"
        );
    }
}
