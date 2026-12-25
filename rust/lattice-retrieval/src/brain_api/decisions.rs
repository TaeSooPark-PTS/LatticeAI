use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_base::pytext::parse_iso;
use lattice_base::store::CoreError;
use lattice_base::zone::Zone;
use lattice_graph_store::decision_store::{
    evidence_states, list_decisions, load_decision, Asker, DecisionRecord, EvidenceAsk, NewDecision,
};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_knowledge::calibration::{calibrate, Judgement};
use lattice_knowledge::decision::{
    compare, Comparator, DecisionBody, DecisionError, Expectation, ReportedOutcome, Target,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{auth_scope, parse_json_body};
use lattice_search::state::shared::{
    detail_response, lang_of, message_response, ok_json, BrainState, Query,
};

pub fn router(state: BrainState) -> Router {
    Router::new()
        .route("/api/brain/calibration", get(calibration))
        .route("/api/brain/decisions", get(list).post(record))
        .route("/api/brain/decisions/{decision_id}", get(load))
        .route("/api/brain/decisions/{decision_id}/outcomes", post(report))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct TargetInput {
    comparator: Comparator,
    text: String,
}

#[derive(Debug, Deserialize)]
struct DecisionInput {
    title: String,
    options: Vec<String>,
    chosen: usize,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    assumptions: Vec<String>,
    expected: String,
    probability: u8,
    #[serde(default)]
    target: Option<TargetInput>,
    review_on: String,
    #[serde(default)]
    evidence: Vec<EvidenceAsk>,
    #[serde(default)]
    shared: bool,
    #[serde(default)]
    replaces: Option<String>,
}

pub(super) struct Caller {
    pub(super) email: String,
    pub(super) workspace: String,
    pub(super) lang: &'static str,
}

impl Caller {
    pub(super) fn of(state: &BrainState, req: &Request, write: bool) -> Result<Self, Response> {
        let (email, workspace) = auth_scope(state, req, write)?;
        Ok(Self {
            email,
            workspace,
            lang: lang_of(req.headers()),
        })
    }

    pub(super) fn asker(&self) -> Asker<'_> {
        Asker {
            workspace: &self.workspace,
            person: &self.email,
        }
    }
}

/// Answers with the catalog message `<family>.<kind>` of an error that serializes with a `kind`.
pub(super) fn refusal_of(family: &str, error: &impl serde::Serialize, lang: &str) -> Response {
    let value = serde_json::to_value(error).unwrap_or(Value::Null);
    let id = format!("{family}.{}", value["kind"].as_str().unwrap_or("unknown"));
    let args: Vec<(&str, &str)> = value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((key.as_str(), value.as_str()?)))
        .collect();
    message_response(422, &id, lang, &args)
}

pub(super) fn refused(error: CoreError, lang: &str) -> Response {
    match error {
        CoreError::InvalidRequest(id) => {
            let status = match id.split_once('.').map_or("", |(_, reason)| reason) {
                "not_found" | "merge_not_found" => 404,
                "not_owner" | "other_workspace" => 403,
                "already_replaced" => 409,
                _ => 422,
            };
            message_response(status, &id, lang, &[])
        }
        other => detail_response(500, &other.to_string()),
    }
}

fn day_on(zone: Zone, now: &str) -> String {
    zone.day_of_stamp(now)
        .unwrap_or_else(|| now.chars().take(10).collect())
}

/// The day it is where the person is.
pub(super) fn today(state: &BrainState) -> String {
    day_on(state.zone(), &state.now())
}

fn writer(state: &BrainState, lang: &str) -> Result<GraphWriter, Response> {
    state
        .graph()
        .cloned()
        .ok_or_else(|| message_response(503, "common.graph_disabled", lang, &[]))
}

/// The record with what follows from it today: who sees it, whether it is due and how it ended.
fn view(record: &DecisionRecord, person: &str, today: &str) -> Value {
    let status = if record.replaced_by.is_some() {
        "replaced"
    } else if !record.outcomes.is_empty() {
        "reviewed"
    } else if record.review_on.as_str() <= today {
        "due"
    } else {
        "open"
    };
    let mut value = json!(record);
    value["status"] = json!(status);
    value["mine"] = json!(record.owner == person);
    value["comparison"] = record
        .outcomes
        .last()
        .map_or(Value::Null, |last| last.comparison.clone());
    value
}

async fn list(State(state): State<BrainState>, req: Request) -> Response {
    let caller = match Caller::of(&state, &req, false) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let today = today(&state);
    match state
        .read(move |conn| {
            let views: Vec<Value> = list_decisions(conn, caller.asker())?
                .iter()
                .map(|record| view(record, &caller.email, &today))
                .collect();
            Ok(json!({
                "workspace_id": caller.workspace,
                "today": today,
                "due": views.iter().filter(|v| v["status"] == "due" && v["mine"] == true).count(),
                "decisions": views,
            }))
        })
        .await
    {
        Ok(body) => ok_json(&body),
        Err(refusal) => refusal,
    }
}

/// What a decision says about its owner's judgement, if its result is known and untouched.
fn judgement(record: &DecisionRecord) -> Option<Judgement> {
    if !record.intact {
        return None;
    }
    let probability = record.body["expected"]["probability"].as_u64()?;
    Some(Judgement {
        probability: u8::try_from(probability).ok()?,
        came_true: record.outcomes.last()?.comparison["came_true"].as_bool()?,
    })
}

/// How well stated chances matched the results: one's own, or those the workspace shares.
async fn calibration(State(state): State<BrainState>, req: Request) -> Response {
    let caller = match Caller::of(&state, &req, false) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let scope = Query::from_uri(req.uri())
        .get("scope")
        .unwrap_or("personal")
        .to_string();
    let team = match scope.as_str() {
        "personal" => false,
        "team" => true,
        _ => return message_response(422, "decision.unknown_scope", caller.lang, &[]),
    };
    match state
        .read(move |conn| {
            let judgements: Vec<Judgement> = list_decisions(conn, caller.asker())?
                .iter()
                .filter(|record| {
                    if team {
                        record.shared
                    } else {
                        record.owner == caller.email
                    }
                })
                .filter_map(judgement)
                .collect();
            let mut body = json!(calibrate(&judgements));
            body["scope"] = json!(scope);
            Ok(body)
        })
        .await
    {
        Ok(body) => ok_json(&body),
        Err(refusal) => refusal,
    }
}

fn read_body(input: &DecisionInput, today: &str) -> Result<DecisionBody, DecisionError> {
    let target = input
        .target
        .as_ref()
        .filter(|target| !target.text.trim().is_empty())
        .map(|target| Target::read(target.comparator, &target.text, today))
        .transpose()?;
    DecisionBody {
        title: input.title.clone(),
        options: input.options.clone(),
        chosen: input.chosen,
        reason: input.reason.clone(),
        assumptions: input.assumptions.clone(),
        expected: Expectation {
            statement: input.expected.clone(),
            probability: input.probability,
            target,
        },
        review_on: input.review_on.clone(),
    }
    .checked(today)
}

fn summary_of(body: &DecisionBody) -> String {
    [body.choice(), &body.reason, &body.expected.statement]
        .into_iter()
        .chain(body.assumptions.iter().map(String::as_str))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn blocking<T: Send + 'static>(
    lang: &str,
    work: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, Response> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| detail_response(500, &error.to_string()))?
        .map_err(|error| refused(error, lang))
}

async fn record(State(state): State<BrainState>, req: Request) -> Response {
    let caller = match Caller::of(&state, &req, true) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let graph = match writer(&state, caller.lang) {
        Ok(graph) => graph,
        Err(refusal) => return refusal,
    };
    let input: DecisionInput = match parse_json_body(req).await {
        Ok(body) => match serde_json::from_value(body) {
            Ok(input) => input,
            Err(error) => return detail_response(422, &error.to_string()),
        },
        Err(refusal) => return refusal,
    };
    let today = today(&state);
    let body = match read_body(&input, &today) {
        Ok(body) => body,
        Err(error) => return refusal_of("decision", &error, caller.lang),
    };
    let lang = caller.lang;
    let work = move || {
        let new = NewDecision {
            title: body.title.clone(),
            summary: summary_of(&body),
            review_on: body.review_on.clone(),
            body: json!(body),
            shared: input.shared,
            evidence: input.evidence,
            replaces: input.replaces.filter(|id| !id.trim().is_empty()),
        };
        let record = graph.record_decision(caller.asker(), &new)?;
        Ok(view(&record, &caller.email, &today))
    };
    match blocking(lang, work).await {
        Ok(view) => ok_json(&view),
        Err(refusal) => refusal,
    }
}

async fn load(
    State(state): State<BrainState>,
    Path(decision_id): Path<String>,
    req: Request,
) -> Response {
    let caller = match Caller::of(&state, &req, false) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let (lang, now, day) = (caller.lang, state.now(), today(&state));
    let found = state
        .read(move |conn| {
            let Some(record) = load_decision(conn, caller.asker(), &decision_id)? else {
                return Ok(None);
            };
            let epoch = parse_iso(Some(&now)).unwrap_or(f64::MAX);
            let states = evidence_states(conn, &record.evidence, epoch)?;
            let mut value = view(&record, &caller.email, &day);
            value["evidence_now"] = json!(states);
            Ok(Some(value))
        })
        .await;
    match found {
        Ok(Some(value)) => ok_json(&value),
        Ok(None) => message_response(404, "decision.not_found", lang, &[]),
        Err(refusal) => refusal,
    }
}

async fn report(
    State(state): State<BrainState>,
    Path(decision_id): Path<String>,
    req: Request,
) -> Response {
    let caller = match Caller::of(&state, &req, true) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let graph = match writer(&state, caller.lang) {
        Ok(graph) => graph,
        Err(refusal) => return refusal,
    };
    let outcome: ReportedOutcome = match parse_json_body(req).await {
        Ok(body) => match serde_json::from_value(body) {
            Ok(outcome) => outcome,
            Err(error) => return detail_response(422, &error.to_string()),
        },
        Err(refusal) => return refusal,
    };
    let today = today(&state);
    let lang = caller.lang;
    let work = move || {
        let mut unfit = None;
        let written = graph.record_decision_outcome(caller.asker(), &decision_id, |body| {
            let body: DecisionBody = serde_json::from_value(body.clone())
                .map_err(|error| CoreError::Runtime(error.to_string()))?;
            match compare(&body, &outcome, &today) {
                Ok(comparison) => Ok((json!(outcome), json!(comparison))),
                Err(error) => {
                    unfit = Some(error);
                    Err(CoreError::Runtime("the result does not fit".into()))
                }
            }
        });
        match (written, unfit) {
            (_, Some(error)) => Ok(Err(error)),
            (Err(error), None) => Err(error),
            (Ok(record), None) => Ok(Ok(view(&record, &caller.email, &today))),
        }
    };
    match blocking(lang, work).await {
        Ok(Ok(view)) => ok_json(&view),
        Ok(Err(error)) => refusal_of("decision", &error, lang),
        Err(refusal) => refusal,
    }
}
