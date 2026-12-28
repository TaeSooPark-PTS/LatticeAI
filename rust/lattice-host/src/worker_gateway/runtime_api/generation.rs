use super::*;

#[derive(Deserialize)]
pub(super) struct AgentLlmBody {
    #[serde(default)]
    local_only: bool,
    message: String,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default = "default_max_tokens")]
    max_tokens: u32,
    #[serde(default = "default_temperature")]
    temperature: f64,
    #[serde(default)]
    stop: Vec<String>,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    image_data: Option<String>,
    #[serde(default)]
    cite_sources: Option<bool>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    history: Vec<lattice_backends::runtime::remote::WireMessage>,
}

fn default_max_tokens() -> u32 {
    4096
}

fn default_temperature() -> f64 {
    0.2
}

/// The person behind a session, or `None` for the owner of a machine without accounts.
pub(super) fn person_of(identity: &Identity) -> Option<&str> {
    (!identity.is_local_owner()).then_some(identity.email.as_str())
}

pub(super) async fn agent_llm(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<AgentLlmBody>,
) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(identity) => identity,
        Err(refusal) => return refusal,
    };
    let person = person_of(&identity);
    tenants::on_behalf_of(person, agent_answer(&state, person, body)).await
}

pub(super) async fn agent_answer(
    state: &NativeRuntime,
    person: Option<&str>,
    body: AgentLlmBody,
) -> Response {
    let request = Generation {
        model_id: body.model_id,
        message: body.message,
        context: body.context,
        messages: Vec::new(),
        max_tokens: body.max_tokens,
        temperature: body.temperature,
        stop: body.stop,
        prefix: body.prefix,
        image_data: body.image_data,
        cite_sources: body.cite_sources.unwrap_or(false),
        document: body.mode.as_deref() == Some("document"),
        sampling: None,
        context_in_turn: false,
        asker: None,
        grammar: None,
    }
    .with_turns(body.history);
    let local_only = body.local_only
        || lattice_chat::boundary::request_network_mode(
            None,
            &state.auth.config().data_dir,
            person,
            Some("personal"),
        ) == lattice_chat::boundary::NetworkMode::LocalOnly;
    match state
        .models
        .generate_checked(&request, None, local_only)
        .await
    {
        Ok(text) => Json(json!({
            "text": text,
            "model": state.models.current_model(),
        }))
        .into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

#[derive(Deserialize)]
pub(super) struct StreamLlmBody {
    #[serde(default)]
    local_only: bool,
    #[serde(default)]
    model_id: Option<String>,
    message: String,
    #[serde(default)]
    context: Option<String>,
    #[serde(default = "default_max_tokens")]
    max_tokens: u32,
    #[serde(default = "default_temperature")]
    temperature: f64,
    #[serde(default)]
    image_data: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    messages: Vec<lattice_backends::runtime::remote::WireMessage>,
    #[serde(default)]
    layout: Option<String>,
    #[serde(default)]
    asker: Option<lattice_backends::runtime::Asker>,
}

impl StreamLlmBody {
    /// Whether the chat sent this. It names its asker and takes the turn at the model itself.
    pub(super) fn is_from_chat(&self) -> bool {
        self.asker.is_some()
    }
}

fn stream_generation(body: StreamLlmBody) -> Generation {
    let document = body.mode.as_deref() == Some("document");
    let context_in_turn =
        !document && body.layout.as_deref() == Some(lattice_base::chat_layout::TURN_CONTEXT_LAYOUT);
    Generation {
        model_id: body.model_id,
        message: body.message,
        context: body.context,
        messages: if context_in_turn {
            body.messages
        } else {
            Vec::new()
        },
        max_tokens: body.max_tokens,
        temperature: body.temperature,
        stop: Vec::new(),
        prefix: None,
        image_data: body.image_data,
        cite_sources: true,
        document,
        sampling: None,
        context_in_turn,
        asker: body.asker,
        grammar: None,
    }
}

fn name_the_asker(request: &mut Generation, person: Option<&str>) {
    // WHY: a cached prompt is continued for the person named here, so nobody may name another.
    if let (Some(asker), Some(person)) = (&mut request.asker, person) {
        asker.person = person.to_owned();
    }
}

struct FrameQueue {
    tx: tokio::sync::mpsc::Sender<Result<String, Infallible>>,
    pending: std::collections::VecDeque<String>,
    closed: bool,
}

impl FrameQueue {
    fn new(tx: tokio::sync::mpsc::Sender<Result<String, Infallible>>) -> Self {
        Self {
            tx,
            pending: std::collections::VecDeque::new(),
            closed: false,
        }
    }

    fn push(&mut self, frame: String) -> bool {
        if self.closed {
            return false;
        }
        self.pending.push_back(frame);
        while let Some(next) = self.pending.pop_front() {
            match self.tx.try_send(Ok(next)) {
                Ok(()) => {}
                Err(tokio::sync::mpsc::error::TrySendError::Full(Ok(next))) => {
                    self.pending.push_front(next);
                    return true;
                }
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    self.pending.clear();
                    self.closed = true;
                    return false;
                }
            }
        }
        true
    }

    async fn finish(mut self, tail: Vec<String>) {
        if self.closed {
            return;
        }
        self.pending.extend(tail);
        while let Some(frame) = self.pending.pop_front() {
            if self.tx.send(Ok(frame)).await.is_err() {
                return;
            }
        }
    }
}

pub(super) async fn worker_llm_stream(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<StreamLlmBody>,
) -> Response {
    let identity = match state.auth.require_user(&headers) {
        Ok(identity) => identity,
        Err(refusal) => return refusal,
    };
    let person = person_of(&identity).map(str::to_owned);
    stream_answer(&state, Asking::Person(person), body)
}

/// Who a streamed answer is for.
pub(super) enum Asking {
    /// A request of its own, from this person or from the owner of a machine without accounts.
    Person(Option<String>),
    /// Code of this process that already has its turn at the model.
    WithItsTurn,
}

pub(super) fn stream_answer(
    state: &NativeRuntime,
    asking: Asking,
    body: StreamLlmBody,
) -> Response {
    let on_this_device = body
        .model_id
        .as_deref()
        .is_some_and(|id| state.models.is_on_this_device(id));
    let local_only = body.local_only
        || match &asking {
            Asking::WithItsTurn => on_this_device,
            Asking::Person(person) => {
                lattice_chat::boundary::request_network_mode(
                    None,
                    &state.auth.config().data_dir,
                    person.as_deref(),
                    Some("personal"),
                ) == lattice_chat::boundary::NetworkMode::LocalOnly
            }
        };
    if body.local_only {
        let local = state.models.model_on_this_device();
        if local.is_none() || local != body.model_id {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"detail": "The selected local model is unavailable."})),
            )
                .into_response();
        }
    }
    let mut request = stream_generation(body);
    if let Asking::Person(person) = &asking {
        name_the_asker(&mut request, person.as_deref());
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, Infallible>>(128);
    let models = Arc::clone(&state.models);
    lattice_base::resource::tasks::spawn(
        "runtime.stream",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            let mut queue = FrameQueue::new(tx);
            let answer = models.stream_checked(&request, local_only, |chunk| {
                queue.push(format!(
                    "data: {}\n\n",
                    serde_json::to_string(&json!({"text": chunk})).unwrap_or_else(|_| "{}".into())
                ))
            });
            let outcome = match &asking {
                Asking::Person(person) => tenants::on_behalf_of(person.as_deref(), answer).await,
                Asking::WithItsTurn => tenants::within_a_turn(answer).await,
            };
            let mut tail = Vec::new();
            if let Err(error) = outcome {
                tail.push(format!(
                    "data: {}\n\n",
                    serde_json::to_string(&json!({"error": error.message()}))
                        .unwrap_or_else(|_| "{}".into())
                ));
            } else {
                tail.push("data: [DONE]\n\n".to_string());
            }
            queue.finish(tail).await;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_slow_stream_reader_receives_every_frame_in_order() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let mut queue = FrameQueue::new(tx);
        for index in 0..5 {
            assert!(queue.push(format!("frame {index}")));
        }
        let finish = tokio::spawn(queue.finish(vec!["done".into()]));
        let mut received = Vec::new();
        while let Some(Ok(frame)) = rx.recv().await {
            received.push(frame);
        }
        finish.await.unwrap();
        let expected: Vec<String> = (0..5)
            .map(|index| format!("frame {index}"))
            .chain(["done".to_string()])
            .collect();
        assert_eq!(received, expected);
    }

    #[tokio::test]
    async fn a_closed_stream_stops_generation() {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut queue = FrameQueue::new(tx);
        drop(rx);
        assert!(!queue.push("frame".into()));
        assert!(!queue.push("next".into()));
        queue.finish(vec!["done".into()]).await;
    }

    #[test]
    fn worker_stream_body_selects_the_turn_context_layout_only_for_chat() {
        let parse = |body: Value| -> Generation {
            stream_generation(serde_json::from_value(body).expect("body"))
        };
        let turn = parse(json!({
            "message": "q2",
            "context": "[1] doc",
            "layout": "turn_context",
            "messages": [{"role": "user", "content": "q1"}, {"role": "assistant", "content": "a1"}],
        }));
        assert!(turn.context_in_turn);
        assert_eq!(turn.messages.len(), 2);
        let document = parse(json!({
            "message": "q2",
            "context": "system",
            "layout": "turn_context",
            "mode": "document",
            "messages": [{"role": "user", "content": "q1"}],
        }));
        assert!(!document.context_in_turn);
        assert!(document.messages.is_empty());
        let legacy = parse(json!({"message": "q2", "context": "[1] doc"}));
        assert!(!legacy.context_in_turn);
        assert_eq!(legacy.asker, None);
        let asked = parse(json!({
            "message": "q",
            "asker": {"workspace": "team", "person": "ann@example.com"},
        }));
        let mut forged = asked;
        name_the_asker(&mut forged, None);
        assert_eq!(
            forged.asker.as_ref().expect("asker").person,
            "ann@example.com"
        );
        name_the_asker(&mut forged, Some("bob@example.com"));
        assert_eq!(forged.asker.expect("asker").person, "bob@example.com");
        assert!(legacy.messages.is_empty());
    }
}
