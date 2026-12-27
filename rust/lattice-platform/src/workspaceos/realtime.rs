use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use futures_core::Stream;
use lattice_auth::AuthState;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};

use crate::workspaceos::project_sessions::{detail, json_ok, now_iso_utc, parse_json_object};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/realtime/ws"),
    ("GET", "/realtime/ws"),
    ("GET", "/realtime/stream"),
    ("GET", "/realtime/feed"),
    ("GET", "/realtime/presence"),
    ("POST", "/realtime/presence/join"),
    ("POST", "/realtime/presence/leave"),
];

const REALTIME_VERSION: &str = "2.2.0";
const FEED_LIMIT: usize = 200;

#[derive(Clone)]
pub struct RealtimeState {
    pub auth: Arc<AuthState>,
    pub bus: Arc<RealtimeBus>,
}

impl RealtimeState {
    pub fn new(auth: Arc<AuthState>) -> Self {
        Self {
            auth,
            bus: Arc::new(RealtimeBus::new()),
        }
    }
}

pub fn router(state: RealtimeState) -> Router {
    Router::new()
        .route("/realtime/stream", get(realtime_stream))
        .route("/api/realtime/stream", get(realtime_stream))
        .route(
            "/realtime/ws",
            get(crate::workspaceos::realtime_ws::realtime_ws),
        )
        .route(
            "/api/realtime/ws",
            get(crate::workspaceos::realtime_ws::realtime_ws),
        )
        .route("/realtime/feed", get(realtime_feed))
        .route("/realtime/presence", get(realtime_presence))
        .route("/realtime/presence/join", post(realtime_join))
        .route("/realtime/presence/leave", post(realtime_leave))
        .with_state(state)
}

/// The workspaces a caller may follow. In the personal workspace, which every account shares,
/// `viewer` limits presence to the caller's own.
#[derive(Debug, Clone)]
pub struct RealtimeScope {
    pub workspaces: HashSet<String>,
    pub viewer: Option<String>,
}

impl RealtimeScope {
    fn admits(&self, workspace_id: Option<&str>, user: Option<&str>) -> bool {
        let workspace = workspace_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("personal");
        self.workspaces.contains(workspace)
            && (workspace != "personal"
                || self.viewer.is_none()
                || user.is_none()
                || user == self.viewer.as_deref())
    }
}

pub(crate) fn allowed_scopes(
    identity: &lattice_auth::Identity,
    headers: &HeaderMap,
    requested_ws: Option<&str>,
) -> Option<RealtimeScope> {
    let explicit = requested_ws
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-workspace-id")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    if identity.email.is_empty() {
        explicit.map(|ws| RealtimeScope {
            workspaces: HashSet::from([ws.to_string()]),
            viewer: None,
        })
    } else {
        let mut set = HashSet::new();
        set.insert("personal".into());
        if let Some(ws) = explicit {
            set.insert(ws.to_string());
        }
        Some(RealtimeScope {
            workspaces: set,
            viewer: Some(identity.email.clone()),
        })
    }
}

struct SseFrameStream {
    rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
    _guard: SubscriberGuard,
}

impl Stream for SseFrameStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

struct SubscriberGuard {
    bus: Arc<RealtimeBus>,
}

impl Drop for SubscriberGuard {
    fn drop(&mut self) {
        self.bus.subscribers.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn event_matches_scope(event: &OrderedMap, scope: Option<&RealtimeScope>) -> bool {
    scope.is_none_or(|scope| {
        scope.admits(
            event.get("workspace_id").and_then(Value::as_str),
            event
                .get("payload")
                .and_then(|payload| payload.get("user"))
                .and_then(Value::as_str),
        )
    })
}

async fn realtime_stream(
    State(state): State<RealtimeState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(id) => id,
        Err(refusal) => return refusal,
    };
    let scope = allowed_scopes(
        &identity,
        &headers,
        query.get("workspace_id").map(String::as_str),
    );
    let live = query
        .get("live")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let max_live_events = query
        .get("max_events")
        .and_then(|v| v.parse::<usize>().ok());

    if !live {
        let events = state.bus.recent(10, scope.as_ref());
        let mut body = String::new();
        for event in events {
            body.push_str(&sse_format(&event));
        }
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache")
            .header("x-accel-buffering", "no")
            .header(header::CONNECTION, "keep-alive")
            .body(Body::from(body))
            .unwrap_or_else(|_| Response::new(Body::empty()));
    }

    let mut broadcast_rx = state.bus.subscribe();
    state.bus.subscribers.fetch_add(1, Ordering::SeqCst);
    let guard = SubscriberGuard {
        bus: Arc::clone(&state.bus),
    };
    let backlog = state.bus.recent(10, scope.as_ref());
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);

    lattice_base::resource::tasks::spawn_service(
        "workspace.realtime",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            for event in backlog.into_iter().rev() {
                if tx.send(Ok(Bytes::from(sse_format(&event)))).await.is_err() {
                    return;
                }
            }
            let mut delivered = 0usize;
            if max_live_events == Some(0) {
                return;
            }
            let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
            heartbeat.tick().await;
            loop {
                tokio::select! {
                    _ = heartbeat.tick() => {
                        if tx.send(Ok(Bytes::from_static(b": keepalive\n\n"))).await.is_err() {
                            break;
                        }
                    }
                    recv = broadcast_rx.recv() => {
                        match recv {
                            Ok(event) => {
                                if !event_matches_scope(&event, scope.as_ref()) {
                                    continue;
                                }
                                if tx.send(Ok(Bytes::from(sse_format(&event)))).await.is_err() {
                                    break;
                                }
                                delivered += 1;
                                if let Some(cap) = max_live_events {
                                    if delivered >= cap {
                                        break;
                                    }
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        },
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .header(header::CONNECTION, "keep-alive")
        .body(Body::from_stream(SseFrameStream { rx, _guard: guard }))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

async fn realtime_feed(
    State(state): State<RealtimeState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(id) => id,
        Err(refusal) => return refusal,
    };
    let limit = query
        .get("limit")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(50);
    let scope = allowed_scopes(
        &identity,
        &headers,
        query.get("workspace_id").map(String::as_str),
    );
    let events = state.bus.recent(limit, scope.as_ref());
    let contracts: Vec<Value> = events
        .iter()
        .filter_map(|e| e.get("contract").cloned())
        .collect();
    let mut map = OrderedMap::new();
    map.insert("events", json!(events));
    map.insert("contracts", json!(contracts));
    map.insert("stats", json!(state.bus.stats()));
    json_ok(map)
}

async fn realtime_presence(State(state): State<RealtimeState>, headers: HeaderMap) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(id) => id,
        Err(refusal) => return refusal,
    };
    let scope = allowed_scopes(&identity, &headers, None);
    let mut map = OrderedMap::new();
    map.insert("presence", json!(state.bus.presence(scope.as_ref())));
    map.insert("stats", json!(state.bus.stats()));
    json_ok(map)
}

async fn realtime_join(
    State(state): State<RealtimeState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(id) => id,
        Err(refusal) => return refusal,
    };
    let object = if body.is_empty() {
        serde_json::Map::new()
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(refusal) => return refusal,
        }
    };
    let scope = allowed_scopes(&identity, &headers, None);
    let mut workspace_id = object
        .get("workspace_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(scope) = scope.as_ref() {
        if workspace_id.is_none() {
            if scope.workspaces.is_empty() {
                return detail(
                    StatusCode::FORBIDDEN,
                    "No accessible workspace for presence.",
                );
            }
            workspace_id = Some(if scope.workspaces.contains("personal") {
                "personal".into()
            } else {
                let mut ids: Vec<_> = scope.workspaces.iter().cloned().collect();
                ids.sort();
                ids.into_iter().next().unwrap_or_default()
            });
        } else if let Some(ws) = workspace_id.as_deref() {
            if !scope.workspaces.contains(ws) {
                return detail(StatusCode::FORBIDDEN, "Workspace presence access denied.");
            }
        }
    }
    let client_id = object
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(token8);
    let user = if identity.email.is_empty() {
        None
    } else {
        Some(identity.email.as_str())
    };
    match state.bus.join(&client_id, user, workspace_id.as_deref()) {
        Ok(record) => {
            let mut map = OrderedMap::new();
            map.insert("presence", json!(record));
            json_ok(map)
        }
        Err(message) => detail(StatusCode::FORBIDDEN, &message),
    }
}

async fn realtime_leave(
    State(state): State<RealtimeState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(id) => id,
        Err(refusal) => return refusal,
    };
    let object = if body.is_empty() {
        serde_json::Map::new()
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(refusal) => return refusal,
        }
    };
    if let Some(client_id) = object.get("client_id").and_then(Value::as_str) {
        let user = if identity.email.is_empty() {
            None
        } else {
            Some(identity.email.as_str())
        };
        if let Err(message) = state.bus.leave(client_id, user) {
            return detail(StatusCode::FORBIDDEN, &message);
        }
    }
    let mut map = OrderedMap::new();
    map.insert("status", json!("ok"));
    json_ok(map)
}

fn sse_format(event: &OrderedMap) -> String {
    let payload = serde_json::to_string(event).unwrap_or_else(|_| "{}".into());
    format!("data: {payload}\n\n")
}

fn token8() -> String {
    let mut buf = [0u8; 8];
    let _ = getrandom::fill(&mut buf);
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, buf)
}

pub struct RealtimeBus {
    feed: Mutex<Vec<OrderedMap>>,
    presence: Mutex<HashMap<String, OrderedMap>>,
    seq: Mutex<u64>,
    tx: broadcast::Sender<OrderedMap>,
    pub(crate) subscribers: AtomicUsize,
}

impl RealtimeBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            feed: Mutex::new(Vec::new()),
            presence: Mutex::new(HashMap::new()),
            seq: Mutex::new(0),
            tx,
            subscribers: AtomicUsize::new(0),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<OrderedMap> {
        self.tx.subscribe()
    }

    pub fn publish(&self, mut event: OrderedMap) -> OrderedMap {
        let mut seq = self.seq.lock().expect("seq");
        *seq += 1;
        let n = *seq;
        drop(seq);
        let mut enriched = OrderedMap::new();
        enriched.insert("seq", json!(n));
        enriched.insert("received_at", json!(now_iso_utc()));
        enriched.insert("area", event.remove("area").unwrap_or(json!("workspace")));
        enriched.insert(
            "event_type",
            event.remove("event_type").unwrap_or(json!("event")),
        );
        enriched.insert(
            "workspace_id",
            event.remove("workspace_id").unwrap_or(Value::Null),
        );
        enriched.insert("payload", event.remove("payload").unwrap_or(json!({})));
        for (k, v) in event.iter() {
            enriched.insert(k, v.clone());
        }
        enriched.insert("contract", json!(realtime_contract(&enriched)));
        let mut feed = self.feed.lock().expect("feed");
        feed.push(enriched.clone());
        if feed.len() > FEED_LIMIT {
            let drain = feed.len() - FEED_LIMIT;
            feed.drain(0..drain);
        }
        drop(feed);
        let _ = self.tx.send(enriched.clone());
        enriched
    }

    pub fn recent(&self, limit: usize, scope: Option<&RealtimeScope>) -> Vec<OrderedMap> {
        let feed = self.feed.lock().expect("feed");
        let mut events: Vec<OrderedMap> = feed
            .iter()
            .filter(|event| event_matches_scope(event, scope))
            .cloned()
            .collect();
        let keep = limit.clamp(1, FEED_LIMIT);
        if events.len() > keep {
            events = events.split_off(events.len() - keep);
        }
        events.reverse();
        events
    }

    pub fn since_seq(&self, after_seq: u64, scope: Option<&RealtimeScope>) -> Vec<OrderedMap> {
        let feed = self.feed.lock().expect("feed");
        feed.iter()
            .filter(|e| {
                e.get("seq")
                    .and_then(Value::as_u64)
                    .map(|seq| seq > after_seq)
                    .unwrap_or(false)
                    && event_matches_scope(e, scope)
            })
            .cloned()
            .collect()
    }

    pub fn join(
        &self,
        client_id: &str,
        user: Option<&str>,
        workspace_id: Option<&str>,
    ) -> Result<OrderedMap, String> {
        let stamp = now_iso_utc();
        let mut record = OrderedMap::new();
        record.insert("client_id", json!(client_id));
        record.insert("user", json!(user));
        record.insert("workspace_id", json!(workspace_id));
        record.insert("joined_at", json!(stamp));
        record.insert("last_seen", json!(stamp));
        {
            let mut presence = self.presence.lock().expect("presence");
            if let Some(existing) = presence.get(client_id) {
                if existing.get("user").and_then(Value::as_str) != user {
                    return Err("Presence client belongs to another user.".into());
                }
            }
            presence.insert(client_id.to_string(), record.clone());
        }
        let mut event = OrderedMap::new();
        event.insert("area", json!("presence"));
        event.insert("event_type", json!("join"));
        event.insert("workspace_id", json!(workspace_id));
        event.insert("payload", json!({"user": user, "client_id": client_id}));
        self.publish(event);
        Ok(record)
    }

    pub fn leave(&self, client_id: &str, user: Option<&str>) -> Result<(), String> {
        let record = {
            let mut presence = self.presence.lock().expect("presence");
            if let Some(existing) = presence.get(client_id) {
                if user.is_some() && existing.get("user").and_then(Value::as_str) != user {
                    return Err("Presence client belongs to another user.".into());
                }
            }
            presence.remove(client_id)
        };
        if let Some(record) = record {
            let mut event = OrderedMap::new();
            event.insert("area", json!("presence"));
            event.insert("event_type", json!("leave"));
            event.insert(
                "workspace_id",
                record.get("workspace_id").cloned().unwrap_or(Value::Null),
            );
            let user = record.get("user").cloned().unwrap_or(Value::Null);
            event.insert("payload", json!({"user": user, "client_id": client_id}));
            self.publish(event);
        }
        Ok(())
    }

    pub fn presence(&self, scope: Option<&RealtimeScope>) -> Vec<OrderedMap> {
        let presence = self.presence.lock().expect("presence");
        presence
            .values()
            .filter(|record| {
                scope.is_none_or(|scope| {
                    scope.admits(
                        record.get("workspace_id").and_then(Value::as_str),
                        record.get("user").and_then(Value::as_str),
                    )
                })
            })
            .cloned()
            .collect()
    }

    pub fn stats(&self) -> OrderedMap {
        let mut map = OrderedMap::new();
        map.insert("version", json!(REALTIME_VERSION));
        map.insert(
            "subscribers",
            json!(self.subscribers.load(Ordering::SeqCst)),
        );
        map.insert("presence", json!(self.presence.lock().expect("p").len()));
        map.insert("feed_size", json!(self.feed.lock().expect("f").len()));
        map.insert("transport", json!("sse"));
        map
    }
}

impl Default for RealtimeBus {
    fn default() -> Self {
        Self::new()
    }
}

fn realtime_contract(event: &OrderedMap) -> OrderedMap {
    let seq = event.get("seq").cloned().unwrap_or(json!(0));
    let payload = event.get("payload").cloned().unwrap_or(json!({}));
    let area = event
        .get("area")
        .and_then(Value::as_str)
        .unwrap_or("workspace");
    let event_type = event
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or("event");
    let received = event.get("received_at").cloned().unwrap_or(Value::Null);
    let mut map = OrderedMap::new();
    map.insert("run_id", Value::Null);
    map.insert("agent_id", json!(format!("realtime:{area}")));
    map.insert("runtime", json!("realtime"));
    map.insert("mode", json!("event"));
    map.insert("goal", json!(event_type));
    map.insert("roles", json!([]));
    map.insert("current_role", Value::Null);
    map.insert("retries", json!(0));
    map.insert(
        "timeline",
        json!([{
            "event": event_type,
            "timestamp": received,
            "payload": payload,
        }]),
    );
    map.insert(
        "artifacts",
        json!([{ "type": "realtime_payload", "payload": payload }]),
    );
    map.insert("blocking_reasons", json!([]));
    map.insert("is_terminal", json!(false));
    map.insert("family", json!("agent-run-contract/v1"));
    map.insert("schema_version", json!("realtime-event-contract/v1"));
    map.insert("kind", json!("realtime_event"));
    let seq_label = seq
        .as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| seq.to_string());
    map.insert("id", json!(format!("rt:{seq_label}")));
    map.insert("status", json!(event_type));
    map.insert("timestamp", received);
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_auth::AuthConfig;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn live_sse_stream_delivers_published_events_and_filters_workspaces() {
        let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), None));
        let state = RealtimeState::new(auth);
        let bus = Arc::clone(&state.bus);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router(state);
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let publisher = tokio::spawn({
            let bus = Arc::clone(&bus);
            async move {
                tokio::time::sleep(Duration::from_millis(40)).await;
                let mut other = OrderedMap::new();
                other.insert("area", json!("brain"));
                other.insert("event_type", json!("other-ws-note"));
                other.insert("workspace_id", json!("team-secret"));
                bus.publish(other);

                let mut mine = OrderedMap::new();
                mine.insert("area", json!("brain"));
                mine.insert("event_type", json!("personal-note"));
                mine.insert("workspace_id", json!("personal"));
                bus.publish(mine);
            }
        });

        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .bypass_proxy()
        .build()
        .unwrap();
        let resp = client
            .get(format!(
                "http://{addr}/api/realtime/stream?live=1&max_events=1&workspace_id=personal"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), lattice_egress::StatusCode::OK);
        let text = resp.text().await.unwrap();
        publisher.await.unwrap();

        assert!(text.contains("\"personal-note\""), "{text}");
        assert!(
            !text.contains("\"other-ws-note\""),
            "cross-workspace event leaked into personal SSE stream: {text}"
        );
    }

    #[test]
    fn presence_in_the_shared_personal_workspace_is_only_the_viewers_own() {
        let bus = RealtimeBus::new();
        let scope = |viewer: &str, workspaces: &[&str]| RealtimeScope {
            workspaces: workspaces.iter().map(|id| id.to_string()).collect(),
            viewer: Some(viewer.to_string()),
        };
        bus.join("a", Some("alpha@one.test"), None).unwrap();
        bus.join("b", Some("alpha@one.test"), Some("org-team"))
            .unwrap();
        bus.leave("a", Some("alpha@one.test")).unwrap();
        bus.join("c", Some("alpha@one.test"), Some("personal"))
            .unwrap();

        let owner = scope("alpha@one.test", &["personal"]);
        assert_eq!(bus.recent(10, Some(&owner)).len(), 3);
        assert_eq!(bus.presence(Some(&owner)).len(), 1);
        let stranger = scope("bravo@two.test", &["personal"]);
        assert!(bus.recent(10, Some(&stranger)).is_empty());
        assert!(bus.since_seq(0, Some(&stranger)).is_empty());
        assert!(bus.presence(Some(&stranger)).is_empty());
        let member = scope("bravo@two.test", &["personal", "org-team"]);
        assert_eq!(bus.recent(10, Some(&member)).len(), 1);
        assert_eq!(bus.presence(Some(&member)).len(), 1);
    }
}
