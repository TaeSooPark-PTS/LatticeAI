use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use futures_core::Stream;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};

use super::{handlers_runs, require_user, WorkflowDesignerState, TERMINAL_STATUSES};

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowStreamEvent {
    pub run_id: String,
    pub status: String,
    pub payload: Value,
}

struct WorkflowSseStream {
    rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
}

impl Stream for WorkflowSseStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_recv(cx)
    }
}

pub(super) fn channel() -> broadcast::Sender<WorkflowStreamEvent> {
    let (tx, _) = broadcast::channel(128);
    tx
}

pub(super) async fn run_stream(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path(run_id): Path<String>,
) -> Response {
    let user = match require_user(&state, &headers) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(run) = state.store.find_workflow_run(&run_id) else {
        return lattice_auth::response::json_response(
            StatusCode::NOT_FOUND,
            &json!({"detail": "workflow run not found"}).to_string(),
            None,
        );
    };
    if handlers_runs::access(&state, &user, &run).is_none() {
        return lattice_auth::response::json_response(
            StatusCode::NOT_FOUND,
            &json!({"detail": "workflow run not found"}).to_string(),
            None,
        );
    }
    let workspace = run["workspace_id"]
        .as_str()
        .unwrap_or("personal")
        .to_string();
    let mut rx_bus = state.events_tx.subscribe();
    let store = state.store.clone();
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    lattice_base::resource::tasks::spawn_service(
        "workflow.stream",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            let initial = serde_json::to_string(&run).unwrap_or_else(|_| "{}".into());
            let _ = tx
                .send(Ok(Bytes::from(format!(
                    "event: snapshot\ndata: {initial}\n\n"
                ))))
                .await;
            let current_status = run
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if TERMINAL_STATUSES.contains(&current_status.as_str()) {
                return;
            }
            let mut poll_tick = tokio::time::interval(Duration::from_millis(250));
            let mut last_rendered = initial;
            loop {
                tokio::select! {
                    _ = poll_tick.tick() => {
                        if let Ok(latest) = store.get_workflow_run(&run_id, &workspace) {
                            let text = serde_json::to_string(&latest).unwrap_or_else(|_| "{}".into());
                            if text != last_rendered {
                                last_rendered = text.clone();
                                if tx.send(Ok(Bytes::from(format!("event: update\ndata: {text}\n\n")))).await.is_err() {
                                    break;
                                }
                            }
                            let st = latest.get("status").and_then(Value::as_str).unwrap_or("");
                            if TERMINAL_STATUSES.contains(&st) {
                                break;
                            }
                        }
                    }
                    recv = rx_bus.recv() => {
                        if let Ok(ev) = recv {
                            if ev.run_id != run_id {
                                continue;
                            }
                            let text = serde_json::to_string(&ev.payload).unwrap_or_else(|_| "{}".into());
                            if tx.send(Ok(Bytes::from(format!("event: update\ndata: {text}\n\n")))).await.is_err() {
                                break;
                            }
                            if TERMINAL_STATUSES.contains(&ev.status.as_str()) {
                                break;
                            }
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
        .body(Body::from_stream(WorkflowSseStream { rx }))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}
