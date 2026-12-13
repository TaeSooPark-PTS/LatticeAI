use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::kernel::multi_agent::{ConflictRecord, ConflictResolution, OrchestrationStatus};
use crate::kernel::multi_agent_runner::{RoleMode, RoleOutput, RunnerRole, VerifierVerdict};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub verdict: VerifierVerdict,
    pub reasons: Vec<String>,
    pub evidence: Vec<String>,
}

impl VerificationReport {
    fn needs_review(reasons: Vec<String>, evidence: Vec<String>) -> Self {
        Self {
            verdict: VerifierVerdict::NeedsReview,
            reasons,
            evidence,
        }
    }
}

pub struct VerificationInput<'a> {
    pub verifier: &'a RoleOutput,
    pub outputs: &'a [(RunnerRole, RoleOutput)],
    pub conflicts: &'a [ConflictRecord],
    pub settled: OrchestrationStatus,
}

pub fn known_evidence(outputs: &[(RunnerRole, RoleOutput)]) -> BTreeSet<String> {
    let mut known = BTreeSet::new();
    for (_, output) in outputs {
        if output.mode != RoleMode::Live {
            continue;
        }
        let cited = output
            .sources
            .iter()
            .chain(output.claims.iter().flat_map(|claim| claim.sources.iter()))
            .chain(
                output
                    .tool_uses
                    .iter()
                    .filter_map(|tool| tool.receipt.as_ref()),
            );
        for item in cited {
            let item = item.trim();
            if !item.is_empty() {
                known.insert(item.to_string());
            }
        }
    }
    known
}

fn mode_reasons(input: &VerificationInput<'_>) -> Vec<String> {
    let mut reasons = Vec::new();
    for (role, output) in input.outputs {
        if output.mode != RoleMode::Live {
            reasons.push(format!(
                "{} ran in {} mode, so its output is not evidence",
                role.as_str(),
                output.mode.as_str()
            ));
        }
    }
    if input.verifier.mode != RoleMode::Live {
        reasons.push(format!(
            "verifier ran in {} mode and cannot approve an outcome",
            input.verifier.mode.as_str()
        ));
    }
    reasons
}

fn evidence_reasons(input: &VerificationInput<'_>, known: &BTreeSet<String>) -> Vec<String> {
    let mut reasons = Vec::new();
    for (role, output) in input.outputs.iter().chain(std::iter::once(&(
        RunnerRole::Verifier,
        input.verifier.clone(),
    ))) {
        for claim in &output.claims {
            if claim.sources.iter().all(|source| source.trim().is_empty()) {
                reasons.push(format!(
                    "claim '{}' from {} cites no source",
                    claim.key,
                    role.as_str()
                ));
            }
        }
        for tool in &output.tool_uses {
            if tool.receipt.as_deref().is_none_or(|r| r.trim().is_empty()) {
                reasons.push(format!(
                    "tool '{}' used by {} has no result receipt",
                    tool.tool,
                    role.as_str()
                ));
            }
        }
    }
    let cited: Vec<&str> = input
        .verifier
        .sources
        .iter()
        .map(|source| source.trim())
        .filter(|source| !source.is_empty())
        .collect();
    if cited.is_empty() {
        reasons.push("verifier cited no evidence for its verdict".into());
    }
    for source in cited {
        if !known.contains(source) {
            reasons.push(format!("verifier cited '{source}', which no role produced"));
        }
    }
    for conflict in input.conflicts {
        let rationale_present = conflict
            .rationale
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        if conflict.resolution != ConflictResolution::AdjudicatedBySupervisor || !rationale_present
        {
            reasons.push(format!(
                "conflict '{}' has no resolution evidence",
                conflict.conflict_id
            ));
        }
    }
    reasons
}

pub fn adjudicate(input: &VerificationInput<'_>) -> VerificationReport {
    let known = known_evidence(input.outputs);
    let mut evidence: Vec<String> = input
        .verifier
        .sources
        .iter()
        .map(|source| source.trim().to_string())
        .filter(|source| !source.is_empty())
        .collect();
    let modes = mode_reasons(input);
    let verifier_live = input.verifier.mode == RoleMode::Live;
    match input.verifier.verdict {
        Some(VerifierVerdict::Rejected) if verifier_live => {
            return VerificationReport {
                verdict: VerifierVerdict::Rejected,
                reasons: vec!["the verifier explicitly rejected the outcome".into()],
                evidence,
            };
        }
        _ if !modes.is_empty() => return VerificationReport::needs_review(modes, evidence),
        None => {
            return VerificationReport::needs_review(
                vec!["the verifier returned no verdict".into()],
                evidence,
            )
        }
        Some(VerifierVerdict::NeedsReview) => {
            return VerificationReport::needs_review(
                vec!["the verifier asked for human review".into()],
                evidence,
            )
        }
        Some(VerifierVerdict::Rejected) | Some(VerifierVerdict::Verified) => {}
    }
    let mut reasons = evidence_reasons(input, &known);
    match input.verifier.source_support.as_deref() {
        Some(id) if id.starts_with("source:") => evidence.push(id.to_owned()),
        _ => reasons.push("the cited builder answer lacks source support".into()),
    }
    match input.settled {
        OrchestrationStatus::Completed => {}
        OrchestrationStatus::NeedsReview => {
            reasons.push("high-severity conflicts were left unresolved".into())
        }
        other => reasons.push(format!("orchestration did not settle cleanly ({other:?})")),
    }
    if reasons.is_empty() {
        VerificationReport {
            verdict: VerifierVerdict::Verified,
            reasons,
            evidence,
        }
    } else {
        VerificationReport::needs_review(reasons, evidence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::multi_agent::{AgentRole, ConflictSeverity};
    use crate::kernel::multi_agent_runner::{RoleClaim, ToolUse};

    fn live(summary: &str, receipt: &str) -> RoleOutput {
        RoleOutput {
            summary: summary.into(),
            mode: RoleMode::Live,
            tool_uses: vec![ToolUse {
                tool: "llm_completion".into(),
                est_tokens: 16,
                receipt: Some(receipt.into()),
            }],
            sources: vec![receipt.into()],
            ..RoleOutput::default()
        }
    }

    fn verifier(verdict: VerifierVerdict, cites: &[&str]) -> RoleOutput {
        RoleOutput {
            source_support: Some("source:fixture".into()),
            verdict: Some(verdict),
            sources: cites.iter().map(|s| s.to_string()).collect(),
            ..live("verdict", "r-verifier")
        }
    }

    fn conflict(rationale: Option<&str>, resolution: ConflictResolution) -> ConflictRecord {
        ConflictRecord {
            conflict_id: "c1".into(),
            role_a: AgentRole::Executor,
            role_b: AgentRole::Reviewer,
            claim_a: "a".into(),
            claim_b: "b".into(),
            sources: vec![],
            severity: ConflictSeverity::Medium,
            resolution,
            rationale: rationale.map(str::to_string),
        }
    }

    #[test]
    fn verified_requires_cited_known_evidence_and_receipts() {
        let outputs = vec![(RunnerRole::Builder, live("built", "r-builder"))];
        let ok = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &["r-builder"]),
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(ok.verdict, VerifierVerdict::Verified, "{:?}", ok.reasons);

        let mut unsupported = verifier(VerifierVerdict::Verified, &["r-builder"]);
        unsupported.source_support = None;
        unsupported.artifact = serde_json::json!({"source_support":"source:forged"});
        let report = adjudicate(&VerificationInput {
            verifier: &unsupported,
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(report.verdict, VerifierVerdict::NeedsReview);
        let uncited = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &[]),
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(uncited.verdict, VerifierVerdict::NeedsReview);

        let invented = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &["made-up"]),
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(invented.verdict, VerifierVerdict::NeedsReview);
        assert!(invented.reasons.iter().any(|r| r.contains("made-up")));

        let mut no_receipt = live("built", "r-builder");
        no_receipt.tool_uses[0].receipt = None;
        let outputs = vec![(RunnerRole::Builder, no_receipt)];
        let missing = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &["r-builder"]),
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(missing.verdict, VerifierVerdict::NeedsReview);
    }

    #[test]
    fn unsourced_claims_and_unresolved_conflicts_need_review() {
        let mut builder = live("built", "r-builder");
        builder.claims.push(RoleClaim {
            key: "latency".into(),
            value: "8".into(),
            critical: false,
            sources: vec![" ".into()],
        });
        let outputs = vec![(RunnerRole::Builder, builder)];
        let report = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &["r-builder"]),
            outputs: &outputs,
            conflicts: &[conflict(None, ConflictResolution::Open)],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(report.verdict, VerifierVerdict::NeedsReview);
        assert!(report.reasons.iter().any(|r| r.contains("latency")));
        assert!(report.reasons.iter().any(|r| r.contains("c1")));

        let outputs = vec![(RunnerRole::Builder, live("built", "r-builder"))];
        let resolved = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &["r-builder"]),
            outputs: &outputs,
            conflicts: &[conflict(
                Some("bench r-builder shows 8ms"),
                ConflictResolution::AdjudicatedBySupervisor,
            )],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(resolved.verdict, VerifierVerdict::Verified);
    }

    #[test]
    fn mock_output_never_approves_and_rejection_is_preserved() {
        let mut mock_builder = live("built", "r-builder");
        mock_builder.mode = RoleMode::Mock;
        let outputs = vec![(RunnerRole::Builder, mock_builder)];
        let report = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &["r-builder"]),
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(report.verdict, VerifierVerdict::NeedsReview);

        let mut mock_verifier = verifier(VerifierVerdict::Verified, &["r-builder"]);
        mock_verifier.mode = RoleMode::Mock;
        let outputs = vec![(RunnerRole::Builder, live("built", "r-builder"))];
        let report = adjudicate(&VerificationInput {
            verifier: &mock_verifier,
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(report.verdict, VerifierVerdict::NeedsReview);

        let rejected = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Rejected, &["r-builder"]),
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(rejected.verdict, VerifierVerdict::Rejected);

        mock_verifier.verdict = Some(VerifierVerdict::Rejected);
        let mock_rejected = adjudicate(&VerificationInput {
            verifier: &mock_verifier,
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(mock_rejected.verdict, VerifierVerdict::NeedsReview);
    }

    #[test]
    fn missing_verdict_and_unsettled_orchestration_need_review() {
        let outputs = vec![(RunnerRole::Builder, live("built", "r-builder"))];
        let mut silent = verifier(VerifierVerdict::Verified, &["r-builder"]);
        silent.verdict = None;
        let report = adjudicate(&VerificationInput {
            verifier: &silent,
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::Completed,
        });
        assert_eq!(report.verdict, VerifierVerdict::NeedsReview);

        let report = adjudicate(&VerificationInput {
            verifier: &verifier(VerifierVerdict::Verified, &["r-builder"]),
            outputs: &outputs,
            conflicts: &[],
            settled: OrchestrationStatus::NeedsReview,
        });
        assert_eq!(report.verdict, VerifierVerdict::NeedsReview);
    }
}
