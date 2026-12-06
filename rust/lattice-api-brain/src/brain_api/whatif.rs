use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_core::numeric::Decimal;
use lattice_core::scenario::{breakpoints, rank_at, Assumption, CostModel};
use lattice_core::scenario_store::{list_scenarios, load_scenario, save_scenario};
use serde_json::{json, Value};

use super::{auth_scope, map_domain_err, parse_json_body};
use lattice_retrieval_state::shared::{detail_response, ok_json, BrainState};

pub const MAX_QUANTITIES: usize = 64;

pub fn router(state: BrainState) -> Router {
    Router::new()
        .route("/api/brain/whatif/compute", post(compute))
        .route(
            "/api/brain/whatif/scenarios",
            get(list_saved).post(save_saved),
        )
        .route("/api/brain/whatif/scenarios/{scenario_id}", get(load_saved))
        .with_state(state)
}

fn decode<T: for<'de> serde::Deserialize<'de>>(body: &Value, key: &str) -> Result<T, Response> {
    serde_json::from_value(body.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|error| detail_response(400, &format!("invalid `{key}`: {error}")))
}

pub fn evaluate(models: &[CostModel], quantities: &[Decimal]) -> Value {
    let points = match breakpoints(models) {
        Ok(points) => points,
        Err(error) => {
            return json!({"withheld": true, "reason": error, "message": error.to_string()});
        }
    };
    let mut probes: Vec<Decimal> = quantities.to_vec();
    for point in &points {
        if point.exact {
            for delta in [-1, 0, 1] {
                if let Some(value) = point.quantity.checked_add(Decimal::from_int(delta)) {
                    if !value.is_negative() {
                        probes.push(value);
                    }
                }
            }
        }
    }
    probes.sort();
    probes.dedup();
    probes.truncate(MAX_QUANTITIES);
    let rankings: Vec<Value> = probes
        .iter()
        .filter_map(|quantity| rank_at(models, *quantity).ok())
        .map(|ranking| json!(ranking))
        .collect();
    json!({"withheld": false, "breakpoints": points, "rankings": rankings})
}

async fn compute(State(state): State<BrainState>, req: Request) -> Response {
    if let Err(refusal) = auth_scope(&state, &req, false) {
        return refusal;
    }
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let models: Vec<CostModel> = match decode(&body, "models") {
        Ok(models) => models,
        Err(refusal) => return refusal,
    };
    let quantities: Vec<Decimal> = match body.get("quantities") {
        Some(_) => match decode(&body, "quantities") {
            Ok(quantities) => quantities,
            Err(refusal) => return refusal,
        },
        None => Vec::new(),
    };
    if quantities.len() > MAX_QUANTITIES {
        return detail_response(400, "too many quantities");
    }
    ok_json(&evaluate(&models, &quantities))
}

async fn list_saved(State(state): State<BrainState>, req: Request) -> Response {
    let (email, ws) = match auth_scope(&state, &req, false) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let scope = ws.clone();
    match state
        .store()
        .write_conn(move |conn| list_scenarios(conn, &scope, &email))
        .await
    {
        Ok(items) => ok_json(&json!({"workspace_id": ws, "scenarios": items})),
        Err(error) => map_domain_err(error),
    }
}

async fn save_saved(State(state): State<BrainState>, req: Request) -> Response {
    let (email, ws) = match auth_scope(&state, &req, true) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let models: Vec<CostModel> = match decode(&body, "models") {
        Ok(models) => models,
        Err(refusal) => return refusal,
    };
    let assumptions: Vec<Assumption> = match body.get("assumptions") {
        Some(_) => match decode(&body, "assumptions") {
            Ok(assumptions) => assumptions,
            Err(refusal) => return refusal,
        },
        None => Vec::new(),
    };
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("scenario")
        .to_string();
    match state
        .store()
        .write_conn(move |conn| save_scenario(conn, &ws, &email, &title, &models, &assumptions))
        .await
    {
        Ok(saved) => ok_json(&saved),
        Err(error) => map_domain_err(error),
    }
}

async fn load_saved(
    State(state): State<BrainState>,
    Path(scenario_id): Path<String>,
    req: Request,
) -> Response {
    let (email, ws) = match auth_scope(&state, &req, false) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let lookup = scenario_id.clone();
    match state
        .store()
        .write_conn(move |conn| load_scenario(conn, &ws, &email, &lookup))
        .await
    {
        Ok(Some(saved)) => {
            let quantities: Vec<Decimal> = saved
                .assumptions
                .iter()
                .filter(|assumption| assumption.name == "quantity")
                .map(|assumption| assumption.value)
                .collect();
            let result = evaluate(&saved.models, &quantities);
            ok_json(&json!({"scenario": saved, "result": result}))
        }
        Ok(None) => detail_response(404, &format!("scenario '{scenario_id}' not found")),
        Err(error) => map_domain_err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluation_probes_both_sides_of_every_exact_breakpoint() {
        let model = |id: &str, fixed: i64, per_unit: i64| CostModel {
            id: id.into(),
            label: id.into(),
            fixed: Decimal::from_int(fixed),
            per_unit: Decimal::from_int(per_unit),
            currency: "KRW".into(),
            unit: "ea".into(),
            evidence: Vec::new(),
        };
        let result = evaluate(&[model("A", 100_000, 1_000), model("B", 0, 2_000)], &[]);
        let quantities: Vec<String> = result["rankings"]
            .as_array()
            .expect("rankings")
            .iter()
            .map(|ranking| ranking["quantity"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(quantities, vec!["99", "100", "101"]);
        let mut other = model("C", 0, 1);
        other.unit = "box".into();
        assert_eq!(
            evaluate(&[model("A", 1, 1), other], &[])["withheld"],
            json!(true)
        );
    }
}
