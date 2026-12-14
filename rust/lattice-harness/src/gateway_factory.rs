use std::sync::Arc;

use lattice_harness_api::exec::{InferencePort, InferencePortFactory};
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    ModelBackend, ModelRouter, RoutingDecision, RoutingRequest, ToolCallingMode,
};
use lattice_harness_api::HarnessResult;

use crate::model_gateway::{GatewayMetadata, InferenceGateway};

pub struct SingleBackendRouter {
    backend: Arc<dyn ModelBackend>,
    reason: &'static str,
}

impl SingleBackendRouter {
    pub fn new(backend: Arc<dyn ModelBackend>, reason: &'static str) -> Self {
        Self { backend, reason }
    }
}

impl ModelRouter for SingleBackendRouter {
    fn route(&self, _request: &RoutingRequest) -> HarnessResult<RoutingDecision> {
        let profile = self.backend.profile();
        Ok(RoutingDecision {
            model: profile.model_id,
            mode: ToolCallingMode::JsonRepair,
            tier: profile.tier,
            reason: self.reason.into(),
        })
    }

    fn backend(&self, _model: &ModelId) -> Option<Arc<dyn ModelBackend>> {
        Some(Arc::clone(&self.backend))
    }
}

#[derive(Clone, Default)]
pub struct GatewayFactory {
    metadata: GatewayMetadata,
}

impl GatewayFactory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_metadata(metadata: GatewayMetadata) -> Self {
        Self { metadata }
    }
}

impl InferencePortFactory for GatewayFactory {
    fn port_for(&self, backend: Arc<dyn ModelBackend>) -> Arc<dyn InferencePort> {
        let router = Arc::new(SingleBackendRouter::new(backend, "per-call backend"));
        Arc::new(InferenceGateway::new(router).with_metadata(self.metadata.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{mock_profile, ScriptedBackend};
    use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
    use lattice_harness_api::exec::{
        BudgetCell, ExecContext, ExecContextInit, ExecIds, InMemoryTraceSink, InferenceRequest,
        Ports, Principal, Priority, WorkspaceScope,
    };
    use lattice_harness_api::ids::RunId;
    use lattice_harness_api::model::{ChatMessage, ModelTier, Role, TaskClass};

    #[tokio::test]
    async fn a_factory_port_routes_every_call_to_its_backend_and_records_it() {
        let backend = Arc::new(ScriptedBackend::new(mock_profile("mock-a", ModelTier::Slm)));
        backend.push_text("first");
        let port = GatewayFactory::new().port_for(backend.clone());
        let trace = Arc::new(InMemoryTraceSink::new());
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("factory-1"),
                session_id: "factory".into(),
                label: "factory".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "personal".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: trace.clone(),
            ports: Arc::new(Ports::default()),
        });
        let request = InferenceRequest::new(
            TaskClass::Chat,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "hello"),
            }],
        );
        let response = port.infer(&ctx, request, None).await.expect("infer");
        assert_eq!(response.text, "first");
        assert_eq!(trace.snapshot().len(), 1);
        assert_eq!(trace.snapshot()[0].engine, "mock");
        assert_eq!(backend.requests().len(), 1);
        assert_eq!(backend.requests()[0].model.as_str(), "mock-a");
    }
}
