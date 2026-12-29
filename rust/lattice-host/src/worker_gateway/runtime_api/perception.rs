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
    let identity = match state.auth.require_user(&headers) {
        Ok(identity) => identity,
        Err(refusal) => return refusal,
    };
    let person = person_of(&identity);
    tenants::on_behalf_of(person, transcribe(&state, body)).await
}

pub(super) async fn transcribe(state: &NativeRuntime, body: AsrBody) -> Response {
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
    let _turn = match tenants::turn_at_the_model(None, 0).await {
        Ok(turn) => turn,
        Err(refusal) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"detail": refusal.to_string()})),
            )
                .into_response();
        }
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
    let identity = match state.auth.require_user(&headers) {
        Ok(identity) => identity,
        Err(refusal) => return refusal,
    };
    let person = person_of(&identity);
    tenants::on_behalf_of(person, extract(&state, body)).await
}

pub(super) async fn extract(state: &NativeRuntime, body: ExtractBody) -> Response {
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

/// The tables with merged cells that ingest and the agent read as well, and what was lost.
async fn table_blocks(filename: &str, bytes: &[u8]) -> (Value, Value) {
    match lattice_ingest_pipeline::parse::parse_document(filename, bytes).await {
        Ok(Some(document)) => {
            let tables: Vec<_> = document
                .blocks
                .iter()
                .filter_map(|block| block.as_table())
                .collect();
            (json!(tables), json!(document.table_issues))
        }
        Ok(None) => (json!([]), json!([])),
        Err(error) => (json!([]), json!([{ "reason": error.to_string() }])),
    }
}

pub(super) async fn worker_parse(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<ParseBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    parse(&state, body).await
}

pub(super) async fn parse(state: &NativeRuntime, body: ParseBody) -> Response {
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
            let (blocks, issues) = table_blocks(&body.filename, &bytes).await;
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
                "table_blocks": blocks,
                "table_issues": issues,
            }))
            .into_response();
        }
    }
    match lattice_ingest_pipeline::parse::native_parse(&body.filename, &bytes).await {
        Ok(Some(mut object)) => {
            let (blocks, issues) = table_blocks(&body.filename, &bytes).await;
            object.insert("table_blocks".into(), blocks);
            object.insert("table_issues".into(), issues);
            Json(Value::Object(object)).into_response()
        }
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
