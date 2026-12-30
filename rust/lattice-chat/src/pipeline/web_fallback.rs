use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;
use lattice_search::grounding::sanitize_web_search_query;
use serde_json::{json, Map, Value};

use crate::contracts::ChatRequest;
use crate::history::json_body;
use crate::sse::{data_frame, stream_response, DONE};
use crate::stream::frame_channel;

pub(crate) fn is_policy_locked() -> bool {
    !lattice_base::runtime::org_limits::current().outside_network || lattice_egress::offline()
}

pub(crate) fn offer_for_abstention(raw_query: &str, reason: &Value) -> Option<Value> {
    let query = sanitize_web_search_query(raw_query);
    if query.is_empty() {
        return None;
    }
    let reason_str = reason
        .as_str()
        .unwrap_or("insufficient_evidence")
        .to_string();
    Some(json!({
        "suggested": true,
        "query": query,
        "reason": reason_str,
        "policy_locked": is_policy_locked(),
    }))
}

fn error_code_from_tool_error(message: &str) -> &'static str {
    if message.contains("web_search_rate_limited") {
        "web_search_rate_limited"
    } else if message.contains("web_search_captcha") {
        "web_search_captcha"
    } else {
        "web_search_failed"
    }
}

fn format_web_answer(query: &str, results: &[Value], language: &str) -> String {
    if results.is_empty() {
        return if language == "ko" {
            format!("웹 검색 결과(\"{query}\")를 찾지 못했습니다. 이 결과는 로컬 브레인 메모리에 저장되지 않습니다.")
        } else {
            format!("No web search results were found for \"{query}\". Web results are isolated from local Brain memory.")
        };
    }
    let mut lines = Vec::with_capacity(results.len() + 2);
    if language == "ko" {
        lines.push(format!(
            "웹 검색 결과(\"{query}\")입니다. (로컬 브레인 메모리와 분리됨)"
        ));
    } else {
        lines.push(format!(
            "Web search results for \"{query}\" (isolated from local Brain memory):"
        ));
    }
    for item in results {
        let citation = item
            .get("citation_id")
            .and_then(Value::as_str)
            .unwrap_or("web");
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let url = item.get("url").and_then(Value::as_str).unwrap_or_default();
        let snippet = item
            .get("snippet")
            .and_then(Value::as_str)
            .unwrap_or_default();
        lines.push(format!("- [{citation}] {title} ({url}): {snippet}"));
    }
    lines.join("\n")
}

fn respond_payload(
    req: &ChatRequest,
    model_id: &str,
    message: String,
    web_results: Vec<Value>,
    grounding: Value,
    error: Option<(&str, String)>,
) -> Response {
    let mut body = OrderedMap::new();
    if req.stream {
        let (sink, stream) = frame_channel();
        let piece = json!({"chunk": message, "model": model_id});
        body.insert("chunk", json!(""));
        body.insert("model", json!(model_id));
        body.insert("source", json!("web"));
        body.insert("memory_isolated", json!(true));
        body.insert("web_results", Value::Array(web_results));
        body.insert("grounding", grounding);
        if let Some((code, detail)) = error {
            body.insert("error_code", json!(code));
            body.insert("error", json!(detail));
        }
        let trailer = serde_json::to_value(body).unwrap_or(Value::Null);
        lattice_base::resource::tasks::spawn(
            "chat.web_fallback",
            lattice_base::resource::WorkClass::Interactive,
            async move {
                if !piece["chunk"].as_str().unwrap_or("").is_empty() {
                    let _ = sink.send(data_frame(&piece)).await;
                }
                let _ = sink.send(data_frame(&trailer)).await;
                let _ = sink.send(DONE).await;
            },
        );
        return stream_response(
            Body::from_stream(stream),
            &[("X-Model", model_id), ("X-Source", "web")],
        );
    }
    body.insert("response", json!(message));
    body.insert("source", json!("web"));
    body.insert("memory_isolated", json!(true));
    body.insert("web_results", Value::Array(web_results));
    body.insert("grounding", grounding);
    let status = if let Some((code, detail)) = error {
        body.insert("error_code", json!(code));
        body.insert("error", json!(detail));
        if code == "web_fallback_policy_locked" {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::BAD_GATEWAY
        }
    } else {
        StatusCode::OK
    };
    json_body(status, &serde_json::to_value(body).unwrap_or(Value::Null))
}

pub(crate) async fn run_web_fallback(
    req: &ChatRequest,
    model_id: &str,
    language: &str,
) -> Response {
    if is_policy_locked() {
        let detail = if language == "ko" {
            "조직 또는 오프라인 정책으로 웹 검색 폴백이 잠겨 있습니다.".to_string()
        } else {
            "Web search fallback is locked by organization or offline policy.".to_string()
        };
        let grounding = json!({
            "status": "no_context",
            "source": "web",
            "reason": detail,
        });
        return respond_payload(
            req,
            model_id,
            detail.clone(),
            Vec::new(),
            grounding,
            Some(("web_fallback_policy_locked", detail)),
        );
    }
    let raw_query = req
        .web_search_query
        .as_deref()
        .filter(|q| !q.trim().is_empty())
        .unwrap_or(&req.message);
    let query = sanitize_web_search_query(raw_query);
    if query.is_empty() {
        let detail = if language == "ko" {
            "민감 정보를 마스킹한 뒤 검색할 웹 질의가 비어 있습니다.".to_string()
        } else {
            "Web search query is empty after masking sensitive local data.".to_string()
        };
        let grounding = json!({
            "status": "no_context",
            "source": "web",
            "reason": detail,
        });
        return respond_payload(
            req,
            model_id,
            detail.clone(),
            Vec::new(),
            grounding,
            Some(("web_search_empty_query", detail)),
        );
    }
    let mut args = Map::new();
    args.insert("query".into(), json!(query));
    args.insert("max_results".into(), json!(5));
    match lattice_agent::tools::web::web_search(&args).await {
        Ok(payload) => {
            let results: Vec<Value> = payload
                .get("results")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|mut item| {
                    if let Some(obj) = item.as_object_mut() {
                        obj.insert("source".into(), json!("web"));
                    }
                    item
                })
                .collect();
            let message = format_web_answer(&query, &results, language);
            let grounding = json!({
                "status": "web_fallback",
                "source": "web",
                "label": if language == "ko" { "웹 검색 결과" } else { "Web search results" },
                "query": query,
                "source_ids": [],
                "cited": [],
                "web_results": results,
                "memory_isolated": true,
            });
            respond_payload(req, model_id, message, results, grounding, None)
        }
        Err(err) => {
            let code = error_code_from_tool_error(&err.message);
            let grounding = json!({
                "status": "no_context",
                "source": "web",
                "reason": err.message,
                "error_code": code,
            });
            respond_payload(
                req,
                model_id,
                err.message.clone(),
                Vec::new(),
                grounding,
                Some((code, err.message)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_for_abstention_masks_sensitive_data_and_sets_suggested_true() {
        let offer = offer_for_abstention(
            "What is Rust 2026? /Users/me/key.pem sk-1234567890abcdef",
            &json!("no_retrieved_evidence"),
        )
        .expect("offer");
        assert_eq!(offer["suggested"], true);
        assert_eq!(offer["reason"], "no_retrieved_evidence");
        let query = offer["query"].as_str().expect("query");
        assert!(query.contains("Rust 2026"));
        assert!(!query.contains("/Users/me"));
        assert!(!query.contains("sk-123456"));
    }

    #[test]
    fn error_code_classifier_recognizes_rate_limit_and_captcha() {
        assert_eq!(
            error_code_from_tool_error("web_search_rate_limited: HTTP 429"),
            "web_search_rate_limited"
        );
        assert_eq!(
            error_code_from_tool_error("web_search_captcha: anomaly-modal"),
            "web_search_captcha"
        );
        assert_eq!(error_code_from_tool_error("other"), "web_search_failed");
    }
}
