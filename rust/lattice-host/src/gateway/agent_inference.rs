use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_agent::seam::worker::{Completion, CompletionFuture, CompletionTransport, WorkerError};
use lattice_backends::runtime::remote::WireMessage;
use lattice_backends::runtime::{Generation, ModelRuntime, EXTERNAL_MODEL_BLOCKED};
use lattice_chat::boundary::{normalize_network_mode, request_network_mode, NetworkMode};
use lattice_harness_api::exec::ExecContext;

pub const RUNTIME_COMPLETION_LABEL: &str = "runtime:/agent/llm";

pub struct RuntimeCompletion {
    models: Arc<ModelRuntime>,
    data_dir: PathBuf,
    local_only: bool,
    bound: bool,
}

impl std::fmt::Debug for RuntimeCompletion {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeCompletion")
            .field("ready", &self.models.llm_ready())
            .finish()
    }
}

impl RuntimeCompletion {
    pub fn new(models: Arc<ModelRuntime>, data_dir: &Path) -> Self {
        Self {
            models,
            data_dir: data_dir.to_owned(),
            local_only: false,
            bound: false,
        }
    }

    pub fn shared(models: &Arc<ModelRuntime>, data_dir: &Path) -> Arc<dyn CompletionTransport> {
        Arc::new(Self::new(Arc::clone(models), data_dir))
    }

    fn answer<'a>(
        &'a self,
        scope: Option<&'a ExecContext>,
        generation: Generation,
    ) -> CompletionFuture<'a> {
        Box::pin(async move {
            self.models
                .generate_checked(&generation, scope, self.local_only(scope))
                .await
                .map_err(|error| {
                    WorkerError(format!(
                        "{RUNTIME_COMPLETION_LABEL} answered {}: {}",
                        error.status,
                        error.message()
                    ))
                })
        })
    }
}

pub fn generation_for(request: &Completion<'_>) -> Generation {
    let mut generation = Generation::chat(request.message);
    generation.model_id = request.model_id.map(str::to_string);
    generation.context = Some(request.context.to_string());
    generation.max_tokens = request.max_tokens;
    generation.temperature = request.temperature;
    generation.stop = request.stop.iter().map(|stop| stop.to_string()).collect();
    generation.prefix = (!request.prefix.is_empty()).then(|| request.prefix.to_string());
    generation.with_turns(
        request
            .history
            .iter()
            .map(|turn| WireMessage {
                role: turn.role_name().to_string(),
                content: turn.content.clone(),
            })
            .collect(),
    )
}

impl CompletionTransport for RuntimeCompletion {
    fn label(&self) -> String {
        RUNTIME_COMPLETION_LABEL.into()
    }

    fn complete<'a>(&'a self, request: Completion<'a>) -> CompletionFuture<'a> {
        self.complete_within(None, request)
    }

    fn complete_within<'a>(
        &'a self,
        scope: Option<&'a ExecContext>,
        request: Completion<'a>,
    ) -> CompletionFuture<'a> {
        self.answer(scope, generation_for(&request))
    }

    fn constrained<'a>(
        &'a self,
        scope: Option<&'a ExecContext>,
        request: Completion<'a>,
        grammar: &'a str,
    ) -> CompletionFuture<'a> {
        let mut generation = generation_for(&request);
        generation.grammar = Some(grammar.to_string());
        self.answer(scope, generation)
    }

    fn local_only(&self, scope: Option<&ExecContext>) -> bool {
        self.local_only
            || request_network_mode(
                None,
                &self.data_dir,
                scope.map(|ctx| ctx.principal().subject.as_str()),
                scope.map(|ctx| ctx.workspace().workspace_id.as_str()),
            ) == NetworkMode::LocalOnly
    }

    fn for_run(
        &self,
        scope: &ExecContext,
        models: &[Option<&str>],
        network_mode: Option<&str>,
    ) -> Result<Option<Arc<dyn CompletionTransport>>, WorkerError> {
        let local_only = self.local_only(Some(scope))
            || network_mode
                .is_some_and(|mode| normalize_network_mode(mode) == NetworkMode::LocalOnly);
        if local_only {
            for requested in models {
                if let Ok(Some((_, model))) = self.models.registry().resolve(*requested) {
                    if !model.answers_here() {
                        return Err(WorkerError(EXTERNAL_MODEL_BLOCKED.into()));
                    }
                }
            }
        }
        Ok(Some(Arc::new(Self {
            models: Arc::clone(&self.models),
            data_dir: self.data_dir.clone(),
            local_only,
            bound: self.models.llm_ready(),
        })))
    }

    fn available(&self, _model_id: Option<&str>) -> bool {
        self.bound || self.models.llm_ready()
    }
}

#[cfg(test)]
mod tests {
    use lattice_agent::seam::worker::TurnMessage;

    use super::*;

    #[test]
    fn a_completion_becomes_the_same_generation_the_compatibility_route_builds() {
        let history = [
            TurnMessage::user("User request: write"),
            TurnMessage::assistant("{\"action\":\"list_dir\"}"),
        ];
        let request = Completion {
            model_id: Some("local/model"),
            message: "Execute the next step.",
            context: "Rules",
            history: &history,
            max_tokens: 256,
            temperature: 0.15,
            stop: &["\n\nObservation:"],
            prefix: "{",
        };
        let generation = generation_for(&request);
        let mut expected = Generation::chat("Execute the next step.");
        expected.model_id = Some("local/model".into());
        expected.context = Some("Rules".into());
        expected.max_tokens = 256;
        expected.temperature = 0.15;
        expected.stop = vec!["\n\nObservation:".into()];
        expected.prefix = Some("{".into());
        let expected = expected.with_turns(vec![
            WireMessage {
                role: "user".into(),
                content: "User request: write".into(),
            },
            WireMessage {
                role: "assistant".into(),
                content: "{\"action\":\"list_dir\"}".into(),
            },
        ]);
        assert_eq!(generation, expected);
        let bare = generation_for(&Completion {
            model_id: None,
            history: &[],
            prefix: "",
            stop: &[],
            ..request
        });
        assert_eq!(bare.prefix, None);
        assert!(bare.messages.is_empty());
        assert!(bare.stop.is_empty());
        assert_eq!(bare.model_id, None);
    }
}
