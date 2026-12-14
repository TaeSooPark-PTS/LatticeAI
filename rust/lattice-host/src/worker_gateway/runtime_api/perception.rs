use super::*;

#[derive(Deserialize)]
pub(super) struct AsrBody {
    audio_b64: String,
    #[serde(default)]
    mime: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    language: Option<String>,
}

pub(super) async fn worker_asr(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<AsrBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let audio = match base64::engine::general_purpose::STANDARD.decode(body.audio_b64.trim()) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": format!("invalid base64 audio payload: {error}")})),
            )
                .into_response();
        }
    };
    let request = TranscriptionRequest {
        audio,
        filename: body.filename,
        mime: body.mime,
        language: body.language,
    };
    match state.whisper.transcribe(request).await {
        Ok(transcript) => Json(json!({
            "status": "ok",
            "text": transcript.text,
            "segments": transcript.segments,
            "language": transcript.language,
            "model_id": transcript.model_id,
            "provider": transcript.provider,
            "duration_ms": transcript.duration_ms,
        }))
        .into_response(),
        Err(error) => Json(json!({
            "status": "unavailable",
            "text": "",
            "provider": state.whisper.provider(),
            "detail": error.to_string(),
        }))
        .into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct ExtractBody {
    #[serde(default)]
    text: String,
    #[serde(default = "default_extract_kind")]
    kind: String,
}

fn default_extract_kind() -> String {
    "message".into()
}

pub(super) async fn worker_extract(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<ExtractBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let kind = match body.kind.trim().to_ascii_lowercase().as_str() {
        "message" => ExtractKind::Message,
        "document" => ExtractKind::Document,
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": format!("'{other}' is not a valid extraction kind")})),
            )
                .into_response();
        }
    };
    let completer = ModelCompleter(Arc::clone(&state.models));
    match llm_extract(&completer, &body.text, kind).await {
        Ok(reply) => Json(reply).into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"detail": "A model is unavailable for concept extraction."})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
pub(super) struct ParseBody {
    filename: String,
    content_b64: String,
}

pub(super) async fn worker_parse(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<ParseBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let bytes = match base64::engine::general_purpose::STANDARD.decode(body.content_b64.trim()) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": format!("invalid base64 content payload: {error}")})),
            )
                .into_response();
        }
    };
    if state.pdfium.accepts(
        std::path::Path::new(&body.filename)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or(""),
    ) && state.pdfium.ready().await
    {
        let request = DocumentParseRequest {
            filename: body.filename.clone(),
            bytes: bytes.clone(),
            options: DocumentParseOptions {
                include_layout: true,
                include_chars: false,
                max_pages: None,
            },
        };
        if let Ok(parsed) = state.pdfium.parse(request).await {
            let preview: String = parsed.text.chars().take(500).collect();
            let chars = parsed.text.chars().count();
            return Json(json!({
                "filename": parsed.filename,
                "ext": parsed.ext,
                "parser": parsed.parser,
                "content": parsed.text,
                "preview": preview,
                "chars": chars,
                "pages": parsed.pages,
                "metadata": parsed.metadata,
                "tables": parsed.tables,
            }))
            .into_response();
        }
    }
    match lattice_ingest_pipeline::parse::native_parse(&body.filename, &bytes).await {
        Ok(Some(object)) => Json(Value::Object(object)).into_response(),
        Ok(None) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": format!("unsupported document format: {}", body.filename)})),
        )
            .into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": error.to_string()})),
        )
            .into_response(),
    }
}
