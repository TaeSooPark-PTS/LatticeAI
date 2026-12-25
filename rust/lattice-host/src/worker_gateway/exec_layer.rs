use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::extract::connect_info::IntoMakeServiceWithConnectInfo;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::Response;
use axum::routing::future::RouteFuture;
use axum::Router;
use http_body::{Frame, SizeHint};
use lattice_auth::AuthState;
use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InferenceEvent, Ports, Principal, Priority,
    RecentTraceSink, WorkspaceScope,
};
use lattice_harness_api::ids::RunId;

pub const RUN_ID_HEADER: &str = "x-lattice-run-id";
pub const PRIORITY_HEADER: &str = "x-lattice-priority";
pub const ROOT_WORKSPACE: &str = "personal";
pub const ANONYMOUS: &str = "anonymous";
const RECENT_EVENTS: usize = 256;

pub const EXEMPT_ROUTES: &[(&str, &str)] = &[
    (
        "/host/health",
        "liveness probe that reads only the supervisor status",
    ),
    (
        "/host/metrics",
        "counter scrape that touches no model, tool or user data",
    ),
    ("/favicon.ico", "static shell asset"),
    ("/manifest.json", "static shell asset"),
    ("/sw.js", "static shell asset"),
    ("/static/", "static asset directory served from disk"),
    ("/icons/", "static icon directory served from disk"),
];

pub fn is_exempt(path: &str) -> bool {
    EXEMPT_ROUTES
        .iter()
        .any(|(route, _)| match route.strip_suffix('/') {
            Some(directory) => path == directory || path.starts_with(route),
            None => path == *route,
        })
}

pub fn priority_of(path: &str, headers: &HeaderMap) -> Priority {
    let surface = if path == "/mcp" || path.starts_with("/mcp/") {
        Priority::Agent
    } else {
        Priority::Interactive
    };
    let asked = match headers
        .get(PRIORITY_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
    {
        Some("background") => Priority::Background,
        Some("agent") => Priority::Agent,
        _ => Priority::Interactive,
    };
    surface.min(asked)
}

pub fn principal_of(auth: Option<&AuthState>, headers: &HeaderMap) -> Principal {
    match auth.and_then(|auth| auth.identity_of(headers)) {
        Some(identity) if identity.is_local_owner() => Principal::local_owner(),
        Some(identity) => Principal {
            subject: identity.email,
            role: identity.role,
            local_user: false,
        },
        None => Principal {
            subject: ANONYMOUS.into(),
            role: ANONYMOUS.into(),
            local_user: false,
        },
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExecScopeCounts {
    pub created: u64,
    pub exempt: u64,
    pub live: u64,
    pub cancelled: u64,
}

pub struct RequestExecState {
    auth: OnceLock<Arc<AuthState>>,
    trace: Arc<RecentTraceSink>,
    epoch: u64,
    created: AtomicU64,
    exempt: AtomicU64,
    live: AtomicU64,
    cancelled: AtomicU64,
}

impl Default for RequestExecState {
    fn default() -> Self {
        Self::new()
    }
}

impl RequestExecState {
    pub fn new() -> Self {
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0);
        Self {
            auth: OnceLock::new(),
            trace: Arc::new(RecentTraceSink::new(RECENT_EVENTS)),
            epoch,
            created: AtomicU64::new(0),
            exempt: AtomicU64::new(0),
            live: AtomicU64::new(0),
            cancelled: AtomicU64::new(0),
        }
    }

    pub fn bind_auth(&self, auth: Arc<AuthState>) {
        let accounts = Arc::downgrade(&auth);
        lattice_base::resource::tenants::look_up_with(move |person| {
            let accounts = accounts.upgrade()?.users().load();
            accounts.get(person).and_then(lattice_auth::tenant_of_user)
        });
        let _ = self.auth.set(auth);
    }

    pub fn counts(&self) -> ExecScopeCounts {
        ExecScopeCounts {
            created: self.created.load(Relaxed),
            exempt: self.exempt.load(Relaxed),
            live: self.live.load(Relaxed),
            cancelled: self.cancelled.load(Relaxed),
        }
    }

    pub fn recent_events(&self) -> Vec<InferenceEvent> {
        self.trace.snapshot()
    }

    pub fn context(&self, label: String, path: &str, headers: &HeaderMap) -> ExecContext {
        let seq = self.created.fetch_add(1, Relaxed) + 1;
        let run = format!("http-{:x}-{seq}", self.epoch);
        ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new(run.clone()),
                session_id: run,
                label,
            },
            principal: principal_of(self.auth.get().map(Arc::as_ref), headers),
            workspace: WorkspaceScope {
                workspace_id: ROOT_WORKSPACE.into(),
                root: None,
            },
            priority: priority_of(path, headers),
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: self.trace.clone(),
            ports: Arc::new(Ports::default()),
        })
    }
}

struct ScopeGuard {
    ctx: ExecContext,
    scope: Arc<RequestExecState>,
    finished: bool,
}

impl ScopeGuard {
    fn new(ctx: ExecContext, scope: Arc<RequestExecState>) -> Self {
        scope.live.fetch_add(1, Relaxed);
        Self {
            ctx,
            scope,
            finished: false,
        }
    }
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        self.scope.live.fetch_sub(1, Relaxed);
        if !self.finished {
            self.scope.cancelled.fetch_add(1, Relaxed);
            self.ctx.cancel();
        }
    }
}

struct ScopedBody {
    inner: Body,
    guard: ScopeGuard,
}

impl http_body::Body for ScopedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.inner).poll_frame(cx);
        match &polled {
            Poll::Ready(None) => this.guard.finished = true,
            Poll::Ready(Some(Ok(_))) if this.inner.is_end_stream() => this.guard.finished = true,
            _ => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

async fn attach(
    State(scope): State<Arc<RequestExecState>>,
    mut request: Request,
    next: Next,
) -> Response {
    if is_exempt(request.uri().path()) {
        scope.exempt.fetch_add(1, Relaxed);
        return next.run(request).await;
    }
    let label = format!("{} {}", request.method(), request.uri().path());
    let ctx = scope.context(label, request.uri().path(), request.headers());
    let run_id = HeaderValue::from_str(ctx.ids().run_id.as_str()).ok();
    request.extensions_mut().insert(ctx.clone());
    let mut guard = ScopeGuard::new(ctx, Arc::clone(&scope));
    let (mut parts, body) = next.run(request).await.into_parts();
    if let Some(run_id) = run_id {
        parts.headers.insert(RUN_ID_HEADER, run_id);
    }
    if parts.status == StatusCode::SWITCHING_PROTOCOLS || http_body::Body::is_end_stream(&body) {
        guard.finished = true;
    }
    Response::from_parts(parts, Body::new(ScopedBody { inner: body, guard }))
}

#[derive(Clone)]
pub struct HarnessRouter {
    app: Router,
}

impl HarnessRouter {
    pub fn seal(app: Router, scope: Arc<RequestExecState>) -> Self {
        Self {
            app: app.layer(from_fn_with_state(scope, attach)),
        }
    }

    pub fn into_make_service_with_connect_info<C>(
        self,
    ) -> IntoMakeServiceWithConnectInfo<Router, C> {
        self.app.into_make_service_with_connect_info::<C>()
    }
}

impl tower::Service<Request> for HarnessRouter {
    type Response = Response;
    type Error = Infallible;
    type Future = RouteFuture<Infallible>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        tower::Service::<Request>::poll_ready(&mut self.app, cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        self.app.call(request)
    }
}

#[cfg(test)]
mod tests;
