use axum::extract::{Path, Request, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use lattice_graph_store::scenario_store::{list_scenarios, load_scenario, save_scenario};
use lattice_knowledge::scenario::{breakpoints, rank_at, Assumption, CostModel};
use lattice_render::{evidence_sheet, render_workbook, Cell, EvidenceRow, Sheet};
use lattice_text::numeric::Decimal;
use serde_json::{json, Value};

use super::{auth_scope, map_domain_err, parse_json_body};
use lattice_search::state::shared::{detail_response, ok_json, BrainState};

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

const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

fn decode_models(body: &mut Value) -> Result<Vec<CostModel>, Response> {
    if let Some(models) = body.get_mut("models").and_then(Value::as_array_mut) {
        if models.len() > 64 {
            return Err(detail_response(400, "too many cost options"));
        }
        for model in models {
            let krw = model["currency"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("KRW"));
            for field in ["fixed", "per_unit"] {
                let Some(raw) = model[field].as_str() else {
                    continue;
                };
                let trimmed = raw.trim();
                let value = if krw {
                    trimmed.strip_suffix('원').unwrap_or(trimmed).trim()
                } else {
                    trimmed
                };
                if !value.contains(',') && Decimal::parse(value).is_some() {
                    model[field] = json!(value);
                    continue;
                }
                let mentions = lattice_text::numeric::parse_numbers(value);
                let [amount] = mentions.as_slice() else {
                    return Err(detail_response(400, "expected a single decimal amount"));
                };
                if amount.start != 0 || amount.end != value.len() {
                    return Err(detail_response(400, "invalid decimal amount"));
                }
                model[field] = json!(amount.value);
            }
        }
    }
    decode(body, "models")
}

fn workbook(result: &Value, models: &[CostModel]) -> Response {
    if result["withheld"] != false {
        return detail_response(
            422,
            result["message"].as_str().unwrap_or("comparison withheld"),
        );
    }
    let mut rows = vec![["Quantity", "Option", "Currency", "Total", "Unit"]
        .into_iter()
        .map(|name| Cell::Text(name.into()))
        .collect()];
    let mut evidence = Vec::new();
    for ranking in result["rankings"].as_array().into_iter().flatten() {
        for line in ranking["lines"].as_array().into_iter().flatten() {
            let Some(model) = models.iter().find(|model| line["model_id"] == model.id) else {
                return detail_response(422, "missing cost option");
            };
            let total = line["total"].as_str().unwrap_or_default();
            rows.push(vec![
                Cell::Fixed {
                    fixed: ranking["quantity"].as_str().unwrap_or_default().into(),
                },
                Cell::Text(model.label.clone()),
                Cell::Text(model.currency.clone()),
                Cell::Fixed {
                    fixed: total.into(),
                },
                Cell::Text(model.unit.clone()),
            ]);
            evidence.push(EvidenceRow {
                cell: format!("Costs!D{}", rows.len()),
                source: if model.evidence.is_empty() {
                    "User assumption".into()
                } else {
                    model.evidence.join(", ")
                },
                quote: line["receipt"]["label"].as_str().unwrap_or_default().into(),
                formula: line["receipt"]["formula"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
            });
        }
    }
    if evidence.is_empty() {
        return detail_response(422, "enter a quantity to export");
    }
    let mut points = vec![vec![
        Cell::Text("Left".into()),
        Cell::Text("Right".into()),
        Cell::Text("Quantity".into()),
        Cell::Text("Formula".into()),
    ]];
    for point in result["breakpoints"].as_array().into_iter().flatten() {
        points.push(vec![
            Cell::Text(point["left"].as_str().unwrap_or_default().into()),
            Cell::Text(point["right"].as_str().unwrap_or_default().into()),
            Cell::Text(point["quantity"].as_str().unwrap_or_default().into()),
            Cell::Text(
                point["receipt"]["formula"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
            ),
        ]);
    }
    match render_workbook(&[
        Sheet::new("Costs", rows),
        Sheet::new("Breakpoints", points),
        evidence_sheet(&evidence),
    ]) {
        Ok(bytes) => (
            [
                (axum::http::header::CONTENT_TYPE, XLSX),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    "attachment; filename=what-if.xlsx",
                ),
                (axum::http::header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Err(error) => detail_response(422, &error.to_string()),
    }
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
    let mut rankings = Vec::new();
    for quantity in probes {
        match rank_at(models, quantity) {
            Ok(ranking) => rankings.push(ranking),
            Err(error) => {
                return json!({"withheld":true, "reason":error, "message":error.to_string()})
            }
        }
    }
    json!({"withheld": false, "breakpoints": points, "rankings": rankings})
}

async fn compute(State(state): State<BrainState>, req: Request) -> Response {
    if let Err(refusal) = auth_scope(&state, &req, false) {
        return refusal;
    }
    let export = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .is_some_and(|value| value == XLSX);
    let mut body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let models = match decode_models(&mut body) {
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
    let result = evaluate(&models, &quantities);
    if export {
        workbook(&result, &models)
    } else {
        ok_json(&result)
    }
}

async fn list_saved(State(state): State<BrainState>, req: Request) -> Response {
    let (email, ws) = match auth_scope(&state, &req, false) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let scope = ws.clone();
    match state
        .store()
        .write_conn(move |conn| list_scenarios::<CostModel, Assumption>(conn, &scope, &email))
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
    let mut body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let models = match decode_models(&mut body) {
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
        .write_conn(move |conn| load_scenario::<CostModel, Assumption>(conn, &ws, &email, &lookup))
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

    #[tokio::test]
    async fn korean_cost_receipts_and_accounting_negatives_export_without_a_model() {
        let mut body = json!({"models":[{"id":"a","label":"A","currency":"KRW","unit":"ea","fixed":"1억 2천만 원","per_unit":"(1,000)"}]});
        let models = decode_models(&mut body).expect("amounts");
        let result = evaluate(&models, &[Decimal::from_int(2)]);
        assert_eq!(result["rankings"][0]["lines"][0]["total"], "119998000");
        let response = workbook(&result, &models);
        assert_eq!(response.headers()[axum::http::header::CONTENT_TYPE], XLSX);
        let bytes = axum::body::to_bytes(response.into_body(), 1_000_000)
            .await
            .expect("xlsx");
        assert!(bytes.starts_with(b"PK"));
        body["models"][0]["fixed"] = json!("120만 원 + 9");
        assert!(decode_models(&mut body).is_err());
        assert_eq!(workbook(&json!({"withheld":true}), &models).status(), 422);
    }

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
