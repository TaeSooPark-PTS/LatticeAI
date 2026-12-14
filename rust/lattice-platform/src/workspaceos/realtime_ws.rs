use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_pycompat::pyjson::OrderedMap;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::realtime::{allowed_scopes, event_matches_scope, RealtimeState};

pub(crate) async fn realtime_ws(
    State(state): State<RealtimeState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    ws: WebSocketUpgrade,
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
    let last_event_id = parse_last_event_id(
        headers
            .get("last-event-id")
            .and_then(|v| v.to_str().ok())
            .or_else(|| query.get("last_event_id").map(String::as_str)),
    );
    ws.on_upgrade(move |socket| handle_socket(socket, state, scope, last_event_id))
}

fn parse_last_event_id(raw: Option<&str>) -> Option<u64> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .strip_prefix("rt:")
        .unwrap_or(trimmed)
        .parse::<u64>()
        .ok()
}

async fn handle_socket(
    mut socket: WebSocket,
    state: RealtimeState,
    scope: Option<HashSet<String>>,
    last_event_id: Option<u64>,
) {
    let mut rx = state.bus.subscribe();
    state.bus.subscribers.fetch_add(1, Ordering::SeqCst);

    let replay: Vec<OrderedMap> = match last_event_id {
        Some(after) => state.bus.since_seq(after, scope.as_ref()),
        None => {
            let mut recent = state.bus.recent(10, scope.as_ref());
            recent.reverse();
            recent
        }
    };
    let mut last_sent_seq = 0u64;
    for ev in replay {
        let seq = ev.get("seq").and_then(Value::as_u64).unwrap_or(0);
        if seq > last_sent_seq {
            last_sent_seq = seq;
        }
        if send_event(&mut socket, &ev).await.is_err() {
            state.bus.subscribers.fetch_sub(1, Ordering::SeqCst);
            return;
        }
    }

    let mut heartbeat = tokio::time::interval(Duration::from_secs(20));
    heartbeat.tick().await;
    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                if socket.send(Message::Ping(Default::default())).await.is_err() {
                    break;
                }
            }
            recv = rx.recv() => {
                match recv {
                    Ok(ev) => {
                        let seq = ev.get("seq").and_then(Value::as_u64).unwrap_or(0);
                        if seq <= last_sent_seq || !event_matches_scope(&ev, scope.as_ref()) {
                            continue;
                        }
                        last_sent_seq = seq;
                        if send_event(&mut socket, &ev).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            inbound = socket.recv() => {
                match inbound {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Ping(data))) => {
                        if socket.send(Message::Pong(data)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(txt))) if txt.trim() == "ping" => {
                        let _ = socket
                            .send(Message::Text(json!({"type": "pong"}).to_string().into()))
                            .await;
                    }
                    _ => {}
                }
            }
        }
    }
    state.bus.subscribers.fetch_sub(1, Ordering::SeqCst);
}

async fn send_event(socket: &mut WebSocket, event: &OrderedMap) -> Result<(), ()> {
    let text = serde_json::to_string(event).unwrap_or_else(|_| "{}".into());
    socket
        .send(Message::Text(text.into()))
        .await
        .map_err(|_| ())
}
