use std::collections::BTreeMap;
use std::fmt::Write;
use std::future::poll_fn;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock, Weak};
use std::task::{Context, Poll};
use std::time::Instant;

use axum::body::{Body, HttpBody};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::serve::{IncomingStream, Listener};
use axum::Router;
use lattice_harness_api::coverage::{CallPath, CoverageSnapshot};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};

use super::{product, GatewayState};

const REQUEST_ID: &str = "x-request-id";
const BOUNDS_MS: [u64; 8] = [5, 10, 25, 50, 100, 250, 1000, 5000];
const OTHER: &str = "<unmatched>";

#[derive(Default)]
struct RouteMetrics {
    statuses: [AtomicU64; 6],
    buckets: [AtomicU64; BOUNDS_MS.len() + 1],
    micros: AtomicU64,
}

impl RouteMetrics {
    fn observe(&self, status: StatusCode, micros: u64) {
        let bucket = BOUNDS_MS.partition_point(|bound| micros > bound * 1000);
        self.buckets[bucket].fetch_add(1, Relaxed);
        self.micros.fetch_add(micros, Relaxed);
        let class = usize::from(status.as_u16() / 100);
        self.statuses[if class <= 5 { class } else { 0 }].fetch_add(1, Relaxed);
    }

    fn render(&self, out: &mut String, route: &str) {
        for (class, count) in self.statuses.iter().enumerate() {
            let count = count.load(Relaxed);
            if count > 0 {
                let _ = writeln!(
                    out,
                    "lattice_http_requests_total{{route=\"{route}\",status_class=\"{class}xx\"}} {count}"
                );
            }
        }
        let mut count = 0;
        for (index, bucket) in self.buckets.iter().enumerate() {
            count += bucket.load(Relaxed);
            let bound = BOUNDS_MS.get(index).map_or_else(
                || "+Inf".into(),
                |ms| (f64::from(*ms as u32) / 1000.0).to_string(),
            );
            let _ = writeln!(
                out,
                "lattice_http_request_duration_seconds_bucket{{route=\"{route}\",le=\"{bound}\"}} {count}"
            );
        }
        let seconds = self.micros.load(Relaxed) as f64 / 1_000_000.0;
        let _ = writeln!(
            out,
            "lattice_http_request_duration_seconds_sum{{route=\"{route}\"}} {seconds}"
        );
        let _ = writeln!(
            out,
            "lattice_http_request_duration_seconds_count{{route=\"{route}\"}} {count}"
        );
    }
}

struct Metrics {
    routes: BTreeMap<String, RouteMetrics>,
    worker_routes: Vec<(String, String)>,
    sse: Arc<AtomicU64>,
    websocket: Arc<AtomicU64>,
    upgrades: AtomicU64,
}

impl Metrics {
    fn new(state: &GatewayState) -> Self {
        let worker_routes: Vec<_> = state
            .allowlist()
            .routes()
            .iter()
            .map(|route| (route.method.clone(), route.axum.clone()))
            .collect();
        let routes = product::mount_table()
            .iter()
            .flat_map(|(_, routes)| routes.iter().map(|(_, path)| *path))
            .chain(worker_routes.iter().map(|(_, path)| path.as_str()))
            .chain([
                OTHER,
                "/host/health",
                "/host/status",
                "/host/diagnostics",
                "/host/diagnostics/export",
                "/host/jobs",
                "/host/jobs/run",
                "/rust/search/hybrid",
                "/rust/search/keyword",
                "/rust/search/vector",
            ])
            .map(|path| (path.to_owned(), RouteMetrics::default()))
            .collect();
        Self {
            routes,
            worker_routes,
            sse: Arc::default(),
            websocket: Arc::default(),
            upgrades: AtomicU64::default(),
        }
    }

    fn route(&self, request: &Request) -> &RouteMetrics {
        let matched = request
            .extensions()
            .get::<MatchedPath>()
            .map(MatchedPath::as_str)
            .map(|path| path.replace("{*", "*").replace('{', ":").replace('}', ""));
        if let Some(metrics) = matched.as_deref().and_then(|path| self.routes.get(path)) {
            return metrics;
        }
        let path = request.uri().path();
        let worker = self.worker_routes.iter().find(|(method, template)| {
            method == request.method().as_str()
                && (template == path
                    || template.split_once('*').is_some_and(|(prefix, _)| {
                        path.strip_prefix(prefix)
                            .is_some_and(|suffix| !suffix.is_empty())
                    }))
        });
        worker.map_or(&self.routes[OTHER], |(_, template)| &self.routes[template])
    }
}

struct ActiveStream(Arc<AtomicU64>);

impl ActiveStream {
    fn new(counter: &Arc<AtomicU64>) -> Self {
        counter.fetch_add(1, Relaxed);
        Self(Arc::clone(counter))
    }
}

impl Drop for ActiveStream {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

#[derive(Clone)]
pub(super) struct Connection {
    addr: SocketAddr,
    upgraded: Weak<OnceLock<ActiveStream>>,
}

impl Connected<IncomingStream<'_, MeasuredListener>> for Connection {
    fn connect_info(stream: IncomingStream<'_, MeasuredListener>) -> Self {
        Self {
            addr: *stream.remote_addr(),
            upgraded: Arc::downgrade(&stream.io().upgraded),
        }
    }
}

pub(super) struct MeasuredListener(pub TcpListener);

impl Listener for MeasuredListener {
    type Io = MeasuredSocket;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (socket, addr) = Listener::accept(&mut self.0).await;
        // WHY: small pieces of speech and text must not wait until the ones before are confirmed.
        if let Err(error) = socket.set_nodelay(true) {
            tracing::debug!("a connection gathers small pieces: {error}");
        }
        (
            MeasuredSocket {
                socket,
                upgraded: Arc::default(),
            },
            addr,
        )
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

pub(super) struct MeasuredSocket {
    socket: TcpStream,
    upgraded: Arc<OnceLock<ActiveStream>>,
}

impl AsyncRead for MeasuredSocket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(context, buf)
    }
}

impl AsyncWrite for MeasuredSocket {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(context, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(context)
    }
}

fn request_id() -> HeaderValue {
    let token = lattice_auth::sessions::new_token();
    let hex = lattice_auth::sessions::hash_token(&token);
    let variant = (u8::from_str_radix(&hex[16..17], 16).expect("hex digit") & 3) | 8;
    let uuid = format!(
        "{}-{}-4{}-{variant:x}{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    );
    HeaderValue::from_str(&uuid).expect("UUID header")
}

async fn observe(
    State(metrics): State<Arc<Metrics>>,
    mut request: Request,
    next: Next,
) -> Response {
    let id = request
        .headers()
        .get(REQUEST_ID)
        .filter(|id| {
            let bytes = id.as_bytes();
            !bytes.is_empty() && bytes.len() <= 128 && bytes.iter().all(u8::is_ascii_graphic)
        })
        .cloned()
        .unwrap_or_else(request_id);
    request.headers_mut().insert(REQUEST_ID, id.clone());
    let connection = request
        .extensions()
        .get::<ConnectInfo<Connection>>()
        .map(|info| info.0.clone());
    if let Some(peer) = &connection {
        request.extensions_mut().insert(ConnectInfo(peer.addr));
    }
    let websocket = request
        .headers()
        .get(header::UPGRADE)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"));
    if !request.method().is_safe() {
        lattice_base::resource::tasks::TaskRegistry::process().touch();
    }
    let route = metrics.route(&request);
    let start = Instant::now();
    let mut response = next.run(request).await;
    route.observe(response.status(), start.elapsed().as_micros() as u64);
    response.headers_mut().insert(REQUEST_ID, id);
    if websocket && response.status() == StatusCode::SWITCHING_PROTOCOLS {
        metrics.upgrades.fetch_add(1, Relaxed);
        if let Some(upgraded) = connection.and_then(|peer| peer.upgraded.upgrade()) {
            upgraded.get_or_init(|| ActiveStream::new(&metrics.websocket));
        }
    }
    let is_sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(';').next() == Some("text/event-stream"));
    if is_sse {
        let guard = ActiveStream::new(&metrics.sse);
        let (mut parts, mut body) = response.into_parts();
        parts.headers.remove(header::CONTENT_LENGTH);
        let (sink, stream) = lattice_chat::stream::frame_channel();
        lattice_base::resource::tasks::spawn_service(
            "host.metrics_stream",
            lattice_base::resource::WorkClass::Interactive,
            async move {
                let _guard = guard;
                loop {
                    let frame = tokio::select! {
                        _ = sink.closed() => break,
                        frame = poll_fn(|context| Pin::new(&mut body).poll_frame(context)) => frame,
                    };
                    let Some(Ok(frame)) = frame else { break };
                    if let Ok(data) = frame.into_data() {
                        if !sink.send(data).await {
                            break;
                        }
                    }
                }
            },
        );
        response = Response::from_parts(parts, Body::from_stream(stream));
    }
    response
}

async fn scrape(
    State((state, metrics)): State<(Arc<GatewayState>, Arc<Metrics>)>,
    request: Request,
) -> Response {
    let loopback = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|peer| peer.0.ip().is_loopback());
    if !loopback {
        let Some(product) = state.product() else {
            return StatusCode::FORBIDDEN.into_response();
        };
        if product.auth.trusted_local_owner() {
            return StatusCode::FORBIDDEN.into_response();
        }
        if let Err(response) = product.auth.require_admin(request.headers()) {
            return response;
        }
    }
    let mut out = String::from(
        "# TYPE lattice_http_requests_total counter\n# TYPE lattice_http_request_duration_seconds histogram\n",
    );
    for (path, route) in &metrics.routes {
        if route.statuses.iter().any(|count| count.load(Relaxed) > 0) {
            route.render(&mut out, path);
        }
    }
    let cache = lattice_search::hnsw::cache_stats();
    let worker = state.status();
    let _ = write!(
        out,
        "# TYPE lattice_hnsw_cache_total counter\nlattice_hnsw_cache_total{{result=\"hit\"}} {}\nlattice_hnsw_cache_total{{result=\"miss\"}} {}\n\
         # TYPE lattice_worker_running gauge\nlattice_worker_running {}\n\
         # TYPE lattice_worker_healthy gauge\nlattice_worker_healthy {}\n\
         # TYPE lattice_active_streams gauge\nlattice_active_streams{{transport=\"sse\"}} {}\nlattice_active_streams{{transport=\"websocket\"}} {}\n\
         # TYPE lattice_websocket_upgrades_total counter\nlattice_websocket_upgrades_total {}\n",
        cache.cache_hits,
        cache.cache_misses,
        u8::from(worker.running),
        u8::from(worker.healthy),
        metrics.sse.load(Relaxed),
        metrics.websocket.load(Relaxed),
        metrics.upgrades.load(Relaxed),
    );
    render_tasks(
        &mut out,
        &lattice_base::resource::TaskRegistry::process().snapshot(),
    );
    render_exec_scopes(&mut out, state.exec_scope().counts());
    render_inference_path(&mut out, state.settings().inference_path());
    if let Some(product) = state.product() {
        render_inference_calls(
            &mut out,
            &[
                ("runtime", product.native_runtime.models.gateway_coverage()),
                ("chat", product.chat_coverage.snapshot()),
            ],
        );
        let store = product.graph.store();
        let _ = write!(
            out,
            "# TYPE lattice_sqlite_pool_capacity gauge\nlattice_sqlite_pool_capacity{{access=\"read\"}} {}\nlattice_sqlite_pool_capacity{{access=\"write\"}} {}\n",
            store.readers().capacity(),
            store.writers().capacity()
        );
    }
    (
        [
            (
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        out,
    )
        .into_response()
}

fn render_tasks(out: &mut String, tasks: &[lattice_base::resource::TaskStat]) {
    out.push_str("# TYPE lattice_tasks_live gauge\n# TYPE lattice_tasks_started_total counter\n");
    for task in tasks {
        let _ = writeln!(
            out,
            "lattice_tasks_live{{name=\"{}\"}} {}\nlattice_tasks_started_total{{name=\"{}\"}} {}",
            task.name, task.live, task.name, task.started
        );
    }
}

fn render_exec_scopes(out: &mut String, counts: super::exec_layer::ExecScopeCounts) {
    let _ = write!(
        out,
        "# TYPE lattice_http_exec_contexts_total counter\n\
         lattice_http_exec_contexts_total{{scope=\"created\"}} {}\n\
         lattice_http_exec_contexts_total{{scope=\"exempt\"}} {}\n\
         lattice_http_exec_contexts_total{{scope=\"cancelled\"}} {}\n\
         # TYPE lattice_http_exec_contexts_live gauge\nlattice_http_exec_contexts_live {}\n",
        counts.created, counts.exempt, counts.cancelled, counts.live,
    );
}

fn render_inference_path(
    out: &mut String,
    selected: crate::worker_gateway::settings::InferencePath,
) {
    use crate::worker_gateway::settings::InferencePath;
    out.push_str("# TYPE lattice_inference_path gauge\n");
    for path in [
        InferencePath::Gateway,
        InferencePath::LegacyDirect,
        InferencePath::HarnessDisabled,
    ] {
        let _ = writeln!(
            out,
            "lattice_inference_path{{path=\"{}\"}} {}",
            path.as_str(),
            u8::from(path == selected)
        );
    }
}

fn render_inference_calls(out: &mut String, surfaces: &[(&str, CoverageSnapshot)]) {
    out.push_str("# TYPE lattice_inference_calls_total counter\n");
    for (surface, snapshot) in surfaces {
        for path in [CallPath::Gateway, CallPath::Direct] {
            let _ = writeln!(
                out,
                "lattice_inference_calls_total{{surface=\"{surface}\",path=\"{}\"}} {}",
                path.label(),
                snapshot.count(path)
            );
        }
    }
}

pub const MOUNTED: &[(&str, &str)] = &[("GET", "/host/metrics")];

pub fn router(app: Router, state: Arc<GatewayState>) -> Router {
    let metrics = Arc::new(Metrics::new(&state));
    app.merge(
        Router::new()
            .route("/host/metrics", get(scrape))
            .with_state((state, Arc::clone(&metrics))),
    )
    .layer(from_fn_with_state(metrics, observe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ws::WebSocketUpgrade;
    use tokio::time::{sleep, timeout, Duration};

    use crate::gateway::StatusProvider;
    use crate::supervisor::WorkerStatus;

    struct IdleWorker;

    impl StatusProvider for IdleWorker {
        fn status(&self) -> WorkerStatus {
            WorkerStatus::idle(4826, false)
        }

        fn worker_origin(&self) -> String {
            self.status().origin
        }
    }

    async fn server(app: Router) -> String {
        let state = Arc::new(GatewayState::new(Arc::new(IdleWorker)).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(
                MeasuredListener(listener),
                router(app, state).into_make_service_with_connect_info::<Connection>(),
            )
            .await
            .unwrap();
        });
        origin
    }

    async fn expect_streams(
        client: &lattice_egress::Client,
        origin: &str,
        transport: &str,
        count: u8,
    ) {
        let line = format!("lattice_active_streams{{transport=\"{transport}\"}} {count}");
        timeout(Duration::from_secs(3), async {
            loop {
                let metrics = client
                    .get(format!("{origin}/host/metrics"))
                    .send()
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap();
                if metrics.lines().any(|sample| sample == line) {
                    break;
                }
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("missing metric {line}"));
    }

    #[test]
    fn governed_tasks_render_a_live_gauge_and_a_started_counter() {
        let mut out = String::new();
        render_tasks(
            &mut out,
            &[lattice_base::resource::TaskStat {
                name: "chat.answer",
                live: 2,
                started: 9,
            }],
        );
        assert_eq!(
            out,
            "# TYPE lattice_tasks_live gauge\n# TYPE lattice_tasks_started_total counter\n\
             lattice_tasks_live{name=\"chat.answer\"} 2\n\
             lattice_tasks_started_total{name=\"chat.answer\"} 9\n"
        );
    }

    #[test]
    fn inference_calls_render_one_counter_per_surface_and_path() {
        let mut out = String::new();
        render_inference_calls(
            &mut out,
            &[
                (
                    "runtime",
                    CoverageSnapshot {
                        gateway: 7,
                        direct: 0,
                    },
                ),
                (
                    "chat",
                    CoverageSnapshot {
                        gateway: 2,
                        direct: 1,
                    },
                ),
            ],
        );
        assert_eq!(
            out,
            "# TYPE lattice_inference_calls_total counter\n\
             lattice_inference_calls_total{surface=\"runtime\",path=\"gateway\"} 7\n\
             lattice_inference_calls_total{surface=\"runtime\",path=\"direct\"} 0\n\
             lattice_inference_calls_total{surface=\"chat\",path=\"gateway\"} 2\n\
             lattice_inference_calls_total{surface=\"chat\",path=\"direct\"} 1\n"
        );
    }

    #[test]
    fn the_configured_inference_path_is_published_as_a_one_hot_gauge() {
        let mut out = String::new();
        render_inference_path(
            &mut out,
            crate::worker_gateway::settings::InferencePath::LegacyDirect,
        );
        assert_eq!(
            out,
            "# TYPE lattice_inference_path gauge\n\
             lattice_inference_path{path=\"gateway\"} 0\n\
             lattice_inference_path{path=\"legacy_direct\"} 1\n\
             lattice_inference_path{path=\"harness_disabled\"} 0\n"
        );
    }

    #[tokio::test]
    async fn active_websockets_follow_the_upgraded_socket_lifetime() {
        let app = Router::new().route(
            "/api/realtime/ws",
            get(|upgrade: WebSocketUpgrade| async move {
                upgrade.on_upgrade(|mut socket| async move {
                    while socket.recv().await.is_some_and(|message| message.is_ok()) {}
                })
            }),
        );
        let origin = server(app).await;
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client");
        let response = client
            .get(format!("{origin}/api/realtime/ws"))
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        let socket = response.upgrade().await.unwrap();
        expect_streams(&client, &origin, "websocket", 1).await;
        drop(socket);
        expect_streams(&client, &origin, "websocket", 0).await;
    }

    #[tokio::test]
    async fn active_sse_streams_drop_when_the_client_disconnects() {
        let app = Router::new().route(
            "/host/status",
            get(|| async {
                let (sink, stream) = lattice_chat::stream::frame_channel();
                tokio::spawn(async move {
                    sink.send("data: active\n\n").await;
                    sink.closed().await;
                });
                (
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    Body::from_stream(stream),
                )
            }),
        );
        let origin = server(app).await;
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client");
        let mut response = client
            .get(format!("{origin}/host/status"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.chunk().await.unwrap().unwrap(), "data: active\n\n");
        expect_streams(&client, &origin, "sse", 1).await;
        drop(response);
        expect_streams(&client, &origin, "sse", 0).await;
    }
}
