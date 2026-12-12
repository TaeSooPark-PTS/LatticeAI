use std::sync::Arc;

use lattice_harness::router::estimate_difficulty;
use lattice_harness_api::model::{
    ChatMessage, GenerationRequest, ModelRouter, Role, RoutingRequest, TaskKind,
};
use lattice_harness_api::tool::{Verdict, VerificationReport, VerificationRequest, Verifier};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::Value;

pub const VERIFIER_PROMPT: &str = "You are a strict verifier. Decide whether the claim fulfils the goal using only the evidence listed. Reply with one JSON object and nothing else: {\"verdict\": \"pass\" | \"fail\" | \"needs_review\", \"reasons\": [\"...\"], \"confidence\": 0.0-1.0}. Use needs_review whenever the evidence is insufficient.";

const MAX_EVIDENCE_CHARS: usize = 1_200;

pub struct ModelVerifier {
    exec: Option<lattice_harness_api::exec::ExecContext>,
    router: Arc<dyn ModelRouter>,
    allow_cloud: bool,
    sensitive: bool,
}

impl ModelVerifier {
    pub fn within(mut self, exec: lattice_harness_api::exec::ExecContext) -> Self {
        self.exec = Some(exec);
        self
    }

    pub fn new(router: Arc<dyn ModelRouter>, allow_cloud: bool, sensitive: bool) -> Self {
        Self {
            router,
            exec: None,
            allow_cloud,
            sensitive,
        }
    }
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_EVIDENCE_CHARS {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(MAX_EVIDENCE_CHARS).collect();
    clipped.push_str("...");
    clipped
}

pub fn verification_prompt(request: &VerificationRequest) -> String {
    let mut prompt = format!(
        "Goal:\n{}\n\nClaim:\n{}\n\nEvidence:\n",
        request.goal, request.claim
    );
    if request.evidence.is_empty() {
        prompt.push_str("(no tool evidence was gathered)\n");
    }
    for (index, item) in request.evidence.iter().enumerate() {
        prompt.push_str(&format!("{}. {}\n", index + 1, clip(item)));
    }
    prompt
}

pub fn parse_verdict(text: &str) -> VerificationReport {
    let undecided = |reason: &str| VerificationReport {
        verdict: Verdict::NeedsReview,
        reasons: vec![reason.to_string()],
        checked: vec!["model_verifier".to_string()],
        confidence: 0.0,
    };
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return undecided("the verifier reply carried no verdict object");
    };
    if end < start {
        return undecided("the verifier reply carried no verdict object");
    }
    let Ok(value) = serde_json::from_str::<Value>(&text[start..=end]) else {
        return undecided("the verifier reply was not valid JSON");
    };
    let verdict = match value
        .get("verdict")
        .and_then(Value::as_str)
        .map(|verdict| verdict.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("pass") => Verdict::Pass,
        Some("fail") => Verdict::Fail,
        Some("needs_review") => Verdict::NeedsReview,
        _ => return undecided("the verifier reply named no known verdict"),
    };
    let reasons = value
        .get("reasons")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let confidence = value
        .get("confidence")
        .and_then(Value::as_f64)
        .map(|confidence| confidence.clamp(0.0, 1.0) as f32)
        .unwrap_or(0.5);
    VerificationReport {
        verdict,
        reasons,
        checked: vec!["model_verifier".to_string()],
        confidence,
    }
}

impl Verifier for ModelVerifier {
    fn verify<'a>(
        &'a self,
        request: VerificationRequest,
    ) -> BoxFuture<'a, HarnessResult<VerificationReport>> {
        Box::pin(async move {
            let prompt = verification_prompt(&request);
            let estimated = (prompt.chars().count() / 4) as u32;
            let decision = self.router.route(&RoutingRequest {
                task_kind: TaskKind::Verify,
                difficulty: estimate_difficulty(&request.goal, 0, estimated),
                needs_tools: false,
                needs_vision: false,
                estimated_input_tokens: estimated,
                prior_failures: 0,
                allow_cloud: self.allow_cloud && !self.sensitive,
                sensitive: self.sensitive,
                excluded: Vec::new(),
            })?;
            let backend = self.router.backend(&decision.model).ok_or_else(|| {
                HarnessError::not_found(format!("verifier backend {}", decision.model))
            })?;
            let mut generation = GenerationRequest::new(
                decision.model,
                vec![
                    ChatMessage::text(Role::System, VERIFIER_PROMPT),
                    ChatMessage::text(Role::User, prompt),
                ],
            );
            generation.run_id = Some(request.run_id.clone());
            generation.timeout_ms = 60_000;
            let response = match &self.exec {
                Some(exec) => {
                    exec.generate(
                        generation,
                        lattice_harness_api::model::TaskClass::GroundedAnswer,
                    )
                    .await?
                }
                None => backend.generate(generation, None).await?,
            };
            Ok(parse_verdict(&response.text))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness::mock::{mock_profile, ScriptedBackend, StaticRouter};
    use lattice_harness_api::ids::RunId;
    use lattice_harness_api::model::{ModelBackend, ModelTier};

    fn request() -> VerificationRequest {
        VerificationRequest {
            run_id: RunId::new("r"),
            goal: "say hi".into(),
            claim: "hi".into(),
            evidence: vec!["read_file: hi".into()],
            artifacts: Vec::new(),
        }
    }

    #[test]
    fn verdicts_parse_and_unknown_replies_fail_closed() {
        assert_eq!(
            parse_verdict(r#"ok {"verdict":"PASS","reasons":["fine"],"confidence":2}"#).verdict,
            Verdict::Pass
        );
        assert_eq!(
            parse_verdict(r#"{"verdict":"fail"}"#).verdict,
            Verdict::Fail
        );
        assert_eq!(
            parse_verdict(r#"{"verdict":"needs_review"}"#).verdict,
            Verdict::NeedsReview
        );
        assert_eq!(parse_verdict("looks good").verdict, Verdict::NeedsReview);
        assert_eq!(parse_verdict("} {").verdict, Verdict::NeedsReview);
        assert_eq!(parse_verdict("{not json}").verdict, Verdict::NeedsReview);
        assert_eq!(
            parse_verdict(r#"{"verdict":"maybe"}"#).verdict,
            Verdict::NeedsReview
        );
        assert!(verification_prompt(&request()).contains("read_file: hi"));
        let empty = VerificationRequest {
            evidence: Vec::new(),
            ..request()
        };
        assert!(verification_prompt(&empty).contains("no tool evidence"));
        let long = VerificationRequest {
            evidence: vec!["x".repeat(5_000)],
            ..request()
        };
        assert!(verification_prompt(&long).len() < 2_000);
    }

    #[tokio::test]
    async fn the_routed_backend_decides_and_errors_propagate() {
        let backend = Arc::new(ScriptedBackend::new(mock_profile("v", ModelTier::Slm)));
        backend.push_text(r#"{"verdict":"pass","reasons":["grounded"]}"#);
        let lanes: Vec<Arc<dyn ModelBackend>> = vec![backend.clone()];
        let verifier = ModelVerifier::new(Arc::new(StaticRouter::new(lanes)), false, false);
        let report = verifier.verify(request()).await.expect("report");
        assert_eq!(report.verdict, Verdict::Pass);
        assert_eq!(report.reasons, vec!["grounded".to_string()]);
        assert!(verifier.verify(request()).await.is_err());
    }
}
