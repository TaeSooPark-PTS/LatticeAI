use axum::http::Method;
use lattice_egress::worker::{InProcessRoutes, WorkerSeamClient};
use lattice_harness_api::BoxFuture;
use serde::de::DeserializeOwned;

use super::generation::{agent_answer, stream_answer, Asking, StreamLlmBody};
use super::perception::{extract, parse, transcribe};
use super::*;

const WORKER_KIND_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What the host's own code may ask the runtime without a request over the network.
///
/// The shipped Python worker only runs MLX models. The model list, answers, speech and document
/// parsing belong to this runtime, which is asked first whenever it can answer. A worker of
/// another kind, such as a second host, may have models of its own and is asked when this
/// runtime has none.
///
/// Concepts are read by rules unless `LATTICEAI_LLM_EXTRACTION` is set to true, because a chat
/// waits until its message is in the graph and a model needs several answers for each text.
pub struct RuntimeRoutes {
    runtime: Arc<NativeRuntime>,
    worker: WorkerSeamClient,
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, Box<Response>> {
    serde_json::from_slice(body).map_err(|error| {
        Box::new(
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"detail": error.to_string()})),
            )
                .into_response(),
        )
    })
}

impl RuntimeRoutes {
    /// Makes `runtime` answer what is asked through `seam` and its clones.
    pub fn serve(seam: &WorkerSeamClient, runtime: &Arc<NativeRuntime>) {
        seam.serve_in_process(Arc::new(Self {
            runtime: Arc::clone(runtime),
            worker: seam.past_this_process().with_timeout(WORKER_KIND_WAIT),
        }));
    }

    /// Whether the worker is the shipped one. One that is asleep says so and is the shipped one too.
    async fn worker_only_runs_mlx(&self) -> bool {
        let health = self.worker.get_json("/health").await.unwrap_or_default();
        matches!(health["worker"].as_str(), Some("mlx" | "idle"))
    }

    fn extracts_with_the_model(&self) -> bool {
        let asked_for = (self.runtime.models.env())("LATTICEAI_LLM_EXTRACTION");
        asked_for.is_some()
            && lattice_backends::runtime::lattice_extraction_enabled(self.runtime.models.env())
    }

    async fn sysinfo(&self) -> Response {
        let mut info = self.runtime.models.sysinfo().await;
        if !self.extracts_with_the_model() {
            info["capabilities"]["llm_extraction_ready"] = json!(false);
        }
        Json(info).into_response()
    }

    async fn respond(&self, method: &Method, path: &str, body: &[u8]) -> Option<Response> {
        let state = &self.runtime;
        let has_model = state.models.current_model().is_some();
        let answer = match (method.as_str(), path) {
            ("GET", "/models") if has_model || self.worker_only_runs_mlx().await => {
                Ok(Json(state.models.loaded_body()).into_response())
            }
            ("GET", "/worker/sysinfo") if has_model => Ok(self.sysinfo().await),
            ("POST", "/worker/llm/stream") if has_model => read(body).map(|body: StreamLlmBody| {
                let asking = if body.is_from_chat() {
                    Asking::WithItsTurn
                } else {
                    Asking::Person(None)
                };
                stream_answer(state, asking, body)
            }),
            ("POST", "/agent/llm") if has_model => match read(body) {
                Ok(body) => Ok(agent_answer(state, None, body).await),
                Err(refusal) => Err(refusal),
            },
            ("POST", "/worker/extract") if has_model && self.extracts_with_the_model() => {
                match read(body) {
                    Ok(body) => Ok(extract(state, body).await),
                    Err(refusal) => Err(refusal),
                }
            }
            ("POST", "/worker/asr") if state.whisper.installed() => match read(body) {
                Ok(body) => Ok(transcribe(state, body).await),
                Err(refusal) => Err(refusal),
            },
            ("POST", "/worker/parse") if state.pdfium.ready().await => match read(body) {
                Ok(body) => Ok(parse(state, body).await),
                Err(refusal) => Err(refusal),
            },
            _ => return None,
        };
        Some(answer.unwrap_or_else(|refusal| *refusal))
    }
}

impl InProcessRoutes for RuntimeRoutes {
    fn answer<'a>(
        &'a self,
        method: &'a Method,
        path: &'a str,
        body: &'a [u8],
    ) -> BoxFuture<'a, Option<axum::http::Response<lattice_egress::Body>>> {
        Box::pin(async move {
            let answer = self.respond(method, path, body).await?;
            Some(answer.map(|body| lattice_egress::Body::wrap_stream(body.into_data_stream())))
        })
    }
}
