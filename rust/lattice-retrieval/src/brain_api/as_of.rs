use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use lattice_base::pytext::parse_iso;
use lattice_graph_store::as_of::{passages, snapshot, AsOf};
use lattice_graph_store::decision_store::Asker;
use lattice_knowledge::decision::parse_day;
use lattice_search::state::shared::{detail_response, message_response, ok_json, BrainState};
use lattice_search::temporal::calendar::{iso, DAY_SECS};
use lattice_search::temporal::reason::{read_question, reason};
use serde::Deserialize;
use serde_json::json;

use super::decisions::{refused, today, Caller};
use super::parse_json_body;

pub fn router(state: BrainState) -> Router {
    Router::new()
        .route("/api/brain/as-of/ask", post(ask))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct AskInput {
    question: String,
    #[serde(default)]
    valid_at: String,
    #[serde(default)]
    known_at: String,
}

/// The last second of a day a person wrote. A day without a year is the latest one up to tomorrow.
fn end_of_day(text: &str, today: &str) -> Option<f64> {
    let text = text.trim();
    let mut day = parse_day(text, today)?;
    let start = |day: &str| parse_iso(Some(day));
    if start(&day)? > start(today)? + DAY_SECS && text.contains('월') && !text.contains('년') {
        let year: i64 = today.get(..4)?.parse().ok()?;
        day = parse_day(&format!("{}년 {text}", year - 1), today)?;
    }
    parse_iso(Some(&day)).map(|start| start + DAY_SECS - 1.0)
}

async fn ask(State(state): State<BrainState>, req: Request) -> Response {
    let caller = match Caller::of(&state, &req, false) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let input: AskInput = match parse_json_body(req).await.map(serde_json::from_value) {
        Ok(Ok(input)) => input,
        Ok(Err(error)) => return detail_response(422, &error.to_string()),
        Err(refusal) => return refusal,
    };
    let (today, zone) = (today(&state), state.zone());
    let mut days = [None, None];
    for (day, text) in days.iter_mut().zip([&input.valid_at, &input.known_at]) {
        if text.trim().is_empty() {
            continue;
        }
        *day = end_of_day(text, &today);
        if day.is_none() {
            let args = [("text", text.trim())];
            return message_response(422, "as_of.unreadable_day", caller.lang, &args);
        }
    }
    let [given, known] = days;
    let now = parse_iso(Some(&state.now())).unwrap_or(0.0);
    let question = read_question(&input.question, now, zone);
    if question.terms.is_empty() {
        return message_response(422, "as_of.empty_question", caller.lang, &[]);
    }
    let asked = given.or(question.valid);
    let at = AsOf {
        valid: asked.or(known).unwrap_or(now),
        asked: asked.or(known).is_some(),
        known: known.map(|end| zone.utc_of(end)),
    };
    let (email, workspace) = (caller.email.clone(), caller.workspace.clone());
    let terms = question.terms.clone();
    let found = state
        .store()
        .read(move |conn| {
            let asker = Asker {
                workspace: &workspace,
                person: &email,
            };
            let passages = passages(conn, &terms, at)?;
            Ok(reason(&snapshot(conn, asker, at)?, &terms, &passages))
        })
        .await;
    match found {
        Ok(found) => ok_json(&json!({
            "terms": question.terms,
            "valid_at": iso(if at.asked { at.valid } else { zone.wall_of(now) }),
            "known_at": known.map(iso),
            "answer": found,
        })),
        Err(error) => refused(error, caller.lang),
    }
}
