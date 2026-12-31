use super::*;

#[derive(Deserialize)]
pub(super) struct PrepareBody {
    model: String,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    user_email: Option<String>,
    #[serde(default)]
    allow_download: bool,
    #[serde(default)]
    path: Option<String>,
}

pub(super) async fn prepare_model(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<PrepareBody>,
) -> Response {
    let owner = match require_model_admin(&state, &headers, body.user_email.as_deref()) {
        Ok(owner) => owner,
        Err(refusal) => return *refusal,
    };
    let request = LoadRequest {
        model_id: body.model,
        engine: body.engine,
        owner,
        allow_download: body.allow_download,
        draft_model_id: None,
        local_path: body.path,
    };
    match state.models.prepare_and_load(&request, None).await {
        Ok(reply) => Json(reply).into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

fn sse_frame(event: &str, payload: &Value) -> String {
    let data = serde_json::to_string(payload).unwrap_or_else(|_| "{}".into());
    format!("event: {event}\ndata: {data}\n\n")
}

pub(super) async fn prepare_model_stream(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<PrepareBody>,
) -> Response {
    let owner = match require_model_admin(&state, &headers, body.user_email.as_deref()) {
        Ok(owner) => owner,
        Err(refusal) => return *refusal,
    };
    let request = LoadRequest {
        model_id: body.model,
        engine: body.engine,
        owner,
        allow_download: body.allow_download,
        draft_model_id: None,
        local_path: body.path,
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, Infallible>>(64);
    let models = Arc::clone(&state.models);
    lattice_base::resource::tasks::spawn(
        "runtime.stream",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            let progress_tx = tx.clone();
            let sink: ProgressSink = Arc::new(move |payload| {
                let _ = progress_tx.try_send(Ok(sse_frame("progress", &payload)));
            });
            match models.prepare_and_load(&request, Some(sink)).await {
                Ok(result) => {
                    let _ = tx.send(Ok(sse_frame("complete", &result))).await;
                }
                Err(error) => {
                    let _ = tx
                        .send(Ok(sse_frame(
                            "error",
                            &json!({"status": error.status, "detail": error.detail}),
                        )))
                        .await;
                }
            }
        },
    );
    let stream = ReceiverStream(rx);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
