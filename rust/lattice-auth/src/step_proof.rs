//! Proof of what an autonomous run did and on what grounds.
//!
//! Every changing step of a run leaves two records in the audit hash chain: one before it runs,
//! with the policy and the evidence it rests on, and one with how it ended. Each record of a run
//! names the one before it, so a missing, changed or reordered step shows. Anyone who holds the
//! records can check them with [`check`], or with SHA-256 over their JSON with sorted keys.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use lattice_base::redact::redact_secrets;
use lattice_base::runtime::sha256_text;
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::audit::{begin_action, record_in_chain, sorted_json};
use crate::audit_sink::AuditRisk;
use crate::trust::TrustLabel;

/// The event that is stored before a step runs.
pub const STARTED: &str = "agent_tool_call";
/// The event that is stored once a step has ended.
pub const ENDED: &str = "agent_step_end";

const VERSION: u64 = 1;

/// SHA-256 over the JSON of `value` with sorted keys.
pub fn digest(value: &Value) -> String {
    sha256_text(&sorted_json(value).to_string())
}

/// What a step acts on, as it was found. An unknown state is `None`, not a guess.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Observed {
    pub subject: Option<String>,
    pub state: Option<String>,
}

/// What a step is about to do, and on what grounds.
#[derive(Debug, Clone, Serialize)]
pub struct StepClaim {
    pub tool: String,
    pub tier: &'static str,
    /// The least trusted text that led to the step.
    pub origin: TrustLabel,
    /// Who or what allowed it.
    pub approval: String,
    pub policy: Value,
    pub args_hash: String,
    /// Hash of the request and of the steps so far, which the decision rests on.
    pub evidence_hash: Option<String>,
    pub before: Observed,
}

/// How a step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Failed,
    /// The application stopped while the step was running.
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepEnd {
    pub outcome: Outcome,
    pub result_hash: Option<String>,
    pub after: Observed,
    /// Whether what the step was for is really there; `None` when that cannot be observed.
    pub holds: Option<bool>,
}

impl StepEnd {
    fn unknown() -> Self {
        Self {
            outcome: Outcome::Unknown,
            result_hash: None,
            after: Observed::default(),
            holds: None,
        }
    }
}

/// For whom a run acts, as its records show it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Actor<'a> {
    pub user_email: Option<&'a str>,
    pub workspace_id: Option<&'a str>,
    pub source: &'a str,
}

#[derive(Debug, Default)]
struct At {
    records: u64,
    last: Option<String>,
    /// The step that has started but not ended.
    open: Option<StepClaim>,
    unended: bool,
}

/// The records of one run, in order.
#[derive(Debug)]
pub struct RunProof {
    run_id: String,
    at: Mutex<At>,
}

fn start_of(run_id: &str) -> String {
    sha256_text(&format!("lattice.step-proof.v{VERSION}:{run_id}"))
}

impl RunProof {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            at: Mutex::default(),
        }
    }

    /// Continues a run that already has records, such as a workflow that waited for approval.
    /// A step that was cut off is recorded as one whose end is unknown.
    pub fn resume(data_dir: &Path, run_id: &str, actor: Actor<'_>) -> Result<Self, String> {
        let records = crate::audit_sqlite::proofs_of(data_dir, run_id)?;
        let last = records.last().map(|record| &record["proof"]);
        let unended = last.is_some_and(|proof| proof["phase"] == "before");
        let run = Self {
            run_id: run_id.to_string(),
            at: Mutex::new(At {
                records: records.len() as u64,
                last: last.and_then(|proof| proof["proof_hash"].as_str().map(str::to_string)),
                open: None,
                unended,
            }),
        };
        if unended {
            let tool = last.and_then(|proof| proof["step"]["tool"].as_str());
            run.store_end(
                data_dir,
                tool.unwrap_or_default(),
                &StepEnd::unknown(),
                actor,
            )?;
        }
        Ok(run)
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Whether a step has started whose end is not recorded.
    pub fn is_open(&self) -> bool {
        self.at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unended
    }

    /// How many steps have a record.
    pub fn steps(&self) -> u64 {
        self.at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .records
            .div_ceil(2)
    }

    fn sealed(&self, at: &At, phase: &str, step: Value) -> (Value, String) {
        let body = redact_secrets(&json!({
            "v": VERSION,
            "run_id": self.run_id,
            "seq": at.records + 1,
            "phase": phase,
            "prev": at.last.clone().unwrap_or_else(|| start_of(&self.run_id)),
            "step": step,
        }));
        let hash = digest(&body);
        let mut proof = body;
        proof["proof_hash"] = json!(hash);
        (proof, hash)
    }

    /// Stores that a step is about to run. On an error it must not run.
    pub fn begin(
        &self,
        data_dir: &Path,
        claim: &StepClaim,
        actor: Actor<'_>,
    ) -> Result<(), String> {
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        if at.unended {
            return Err("it is not recorded how the step before it ended".into());
        }
        let step = serde_json::to_value(claim).map_err(|error| error.to_string())?;
        let (proof, hash) = self.sealed(&at, "before", step);
        let mut fields = event(&claim.tool, claim.tier, actor, proof);
        fields.insert("origin".into(), json!(claim.origin));
        begin_action(data_dir, STARTED, fields)?;
        at.records += 1;
        at.last = Some(hash);
        at.open = Some(claim.clone());
        at.unended = true;
        Ok(())
    }

    /// Stores how the step that was begun last ended.
    pub fn end(&self, data_dir: &Path, end: &StepEnd, actor: Actor<'_>) -> Result<(), String> {
        let tool = {
            let at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
            let open = at.open.as_ref().ok_or("no step has been started")?;
            open.tool.clone()
        };
        self.store_end(data_dir, &tool, end, actor)
    }

    fn store_end(
        &self,
        data_dir: &Path,
        tool: &str,
        end: &StepEnd,
        actor: Actor<'_>,
    ) -> Result<(), String> {
        let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        let step = serde_json::to_value(end).map_err(|error| error.to_string())?;
        let (proof, hash) = self.sealed(&at, "after", step);
        let mut fields = event(tool, "", actor, proof);
        fields.remove("action_tier");
        fields.insert("outcome".into(), json!(end.outcome));
        record_in_chain(data_dir, ENDED, fields, AuditRisk::High)
            .map_err(|error| error.to_string())?;
        at.records += 1;
        at.last = Some(hash);
        at.open = None;
        at.unended = false;
        Ok(())
    }
}

fn event(tool: &str, tier: &str, actor: Actor<'_>, proof: Value) -> Map<String, Value> {
    let mut fields = Map::new();
    for (key, value) in [
        ("tool", json!(tool)),
        ("action_tier", json!(tier)),
        ("source", json!(actor.source)),
        ("user_email", json!(actor.user_email)),
        ("workspace_id", json!(actor.workspace_id)),
        ("proof", proof),
    ] {
        fields.insert(key.into(), value);
    }
    fields
}

/// The records of a run, what they come to, and whether the chain that holds them is intact.
pub fn view(data_dir: &Path, run_id: &str) -> Result<Value, String> {
    let records = crate::audit_sqlite::proofs_of(data_dir, run_id)?;
    let proofs: Vec<Value> = records
        .iter()
        .map(|record| record["proof"].clone())
        .collect();
    let report = check(run_id, &proofs);
    let chain = crate::audit_sqlite::verify_audit_chain(data_dir)?;
    Ok(json!({
        "run_id": run_id,
        "intact": chain.is_intact() && report.broken_at.is_none(),
        "complete": report.is_whole(),
        "steps": report.steps,
        "unfinished": report.unfinished,
        "unmet": report.unmet,
        "chain": {"events": chain.events, "head": chain.head},
        "records": records,
    }))
}

/// What the records of a run come to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProofReport {
    pub steps: u64,
    /// Steps that started and whose end is not recorded or not known.
    pub unfinished: u64,
    /// Steps that ended without what they were for being there.
    pub unmet: u64,
    /// The first record that does not follow from the one before it.
    pub broken_at: Option<u64>,
}

impl ProofReport {
    pub fn is_whole(&self) -> bool {
        self.broken_at.is_none() && self.unfinished == 0
    }
}

/// Checks the records of one run against each other. It needs nothing but the records.
pub fn check(run_id: &str, proofs: &[Value]) -> ProofReport {
    let mut report = ProofReport::default();
    let mut previous = start_of(run_id);
    let mut open = false;
    for (index, proof) in proofs.iter().enumerate() {
        let seq = index as u64 + 1;
        let mut body = proof.clone();
        let stated = body
            .as_object_mut()
            .and_then(|fields| fields.remove("proof_hash"));
        let hash = digest(&body);
        let before = body["phase"] == "before";
        let follows = stated == Some(json!(hash))
            && body["run_id"] == run_id
            && body["seq"] == seq
            && body["prev"] == previous.as_str()
            && before != open;
        if !follows {
            report.broken_at.get_or_insert(seq);
        }
        if before {
            report.steps += 1;
        } else {
            report.unfinished += u64::from(body["step"]["outcome"] == "unknown");
            report.unmet += u64::from(body["step"]["holds"] == false);
        }
        open = before;
        previous = hash;
    }
    report.unfinished += u64::from(open);
    report
}
