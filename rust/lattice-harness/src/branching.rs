use lattice_harness_api::eval::RunStatus;
use lattice_harness_api::ids::RunId;
use lattice_harness_api::tool::{BranchHandle, BranchScore, BranchSpec, WorkspaceBrancher};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::orchestrator::{Orchestrator, RunOutcome, TaskRequest};
use crate::runtime::CancelToken;

#[derive(Debug, Clone, PartialEq)]
pub struct BestOfN {
    pub outcome: RunOutcome,
    pub winner: Option<BranchHandle>,
    pub scores: Vec<BranchScore>,
}

pub fn score_outcome(outcome: &RunOutcome) -> f32 {
    let base = match outcome.status {
        RunStatus::Succeeded => 1.0,
        RunStatus::NeedsReview => 0.5,
        RunStatus::Failed | RunStatus::Aborted | RunStatus::Cancelled => 0.0,
    };
    let confidence = outcome
        .verification
        .as_ref()
        .map(|report| report.confidence.clamp(0.0, 1.0))
        .unwrap_or(0.0);
    base + 0.25 * confidence * base
}

pub async fn best_of_n(
    orchestrator: &Orchestrator,
    brancher: &dyn WorkspaceBrancher,
    request: TaskRequest,
    candidates: u32,
    cancel: CancelToken,
) -> HarnessResult<BestOfN> {
    let base_root = request
        .workspace_root
        .clone()
        .ok_or_else(|| HarnessError::invalid("best-of-n needs a workspace root"))?;
    let branches = brancher
        .fork(BranchSpec {
            run_id: request.run_id.clone(),
            base_root,
            candidates: candidates.max(1),
            label: "best-of-n".to_string(),
        })
        .await?;
    if branches.is_empty() {
        return Err(HarnessError::internal("the brancher produced no branches"));
    }
    let mut shared = lattice_harness_api::model_kv::SharedPrompt::default();
    let mut scores: Vec<BranchScore> = Vec::new();
    let mut best: Option<(f32, usize, RunOutcome)> = None;
    for (index, branch) in branches.iter().enumerate() {
        if cancel.is_cancelled() {
            break;
        }
        let mut attempt = request.clone();
        attempt.run_id = RunId::new(format!("{}-b{index}", request.run_id));
        attempt.workspace_root = Some(branch.path.clone());
        let outcome = match orchestrator
            .run_branch(attempt, cancel.clone(), Some(&mut shared))
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                scores.push(BranchScore {
                    branch: branch.clone(),
                    score: 0.0,
                    passed: false,
                    notes: error.to_string(),
                });
                continue;
            }
        };
        let score = score_outcome(&outcome);
        scores.push(BranchScore {
            branch: branch.clone(),
            score,
            passed: outcome.status == RunStatus::Succeeded,
            notes: format!("{:?}", outcome.status),
        });
        let better = match &best {
            None => true,
            Some((best_score, _, best_outcome)) => {
                score > *best_score
                    || (score == *best_score && outcome.cost_usd < best_outcome.cost_usd)
            }
        };
        if better {
            best = Some((score, index, outcome));
        }
    }
    let Some((_, winner_index, outcome)) = best else {
        brancher.discard(branches).await?;
        return Err(HarnessError::internal(
            "no candidate branch produced an outcome",
        ));
    };
    let adopted = outcome.status == RunStatus::Succeeded;
    let mut winner: Option<BranchHandle> = None;
    let mut losers: Vec<BranchHandle> = Vec::new();
    for (index, branch) in branches.into_iter().enumerate() {
        if adopted && index == winner_index {
            winner = Some(branch);
        } else {
            losers.push(branch);
        }
    }
    if let Some(branch) = &winner {
        brancher.adopt(branch).await?;
    }
    brancher.discard(losers).await?;
    Ok(BestOfN {
        outcome,
        winner,
        scores,
    })
}
