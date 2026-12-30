use std::collections::BTreeSet;

use axum::body::Body;
use axum::http::StatusCode;
use axum::response::Response;
use lattice_base::chat_layout::HistoryMessage;
use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};

use crate::boundary::{request_network_mode, strip_cloud_prefix, NetworkMode};
use crate::contracts::ChatRequest;
use crate::documents;
use crate::graph::{
    build_context_quality_with_query, build_graph_trace, QUALITY_LIMIT, TRACE_LIMIT,
};
use crate::helpers::{assess_answer_grounding, detect_language, language_hint};
use crate::history::json_body;
use crate::intents::{persist_entry, HistoryMeta};
use crate::noticed;
use crate::publication::ContextDeps;
use crate::sse::{data_frame, stream_response, DONE};
use crate::state::ChatState;
use crate::stream::frame_channel;
use crate::worker::{ChatLayout, ChatWorker, FrameReader, LlmFrame};

use super::abstain::{abstention_response, local_only_evidence_message};
use super::answers::{document_response, hybrid_response, persist_answer, CloudRetrieval};
use super::publish::{
    revoked_answer, revoked_response, revoked_trace, NumericEvidence, Publisher, Stopped,
    TurnAccess, TurnBarrier,
};
use super::retrieval::{prior_user_messages, retrieve_gated, without_echoes, IMAGE_MARKER};
use super::reuse::{self, Reader, Reuse};
use super::{file_path_count, now_secs, recent_context, recent_messages};

const INCOMPLETE: &str = "The model stream ended before the answer was complete.";

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_model_turn(
    state: ChatState,
    mut req: ChatRequest,
    edges: &mut Vec<Value>,
    access: TurnAccess,
    model_id: String,
    effective_email: Option<String>,
    workspace_id: Option<String>,
    hist_email: Option<String>,
    hist_nick: Option<String>,
) -> Response {
    let mode = request_network_mode(
        req.network_mode.as_deref(),
        &state.config.data_dir,
        effective_email.as_deref(),
        workspace_id.as_deref(),
    );
    let profile = state.model_profile(&model_id);
    let export = if profile.off_device {
        if mode == NetworkMode::LocalOnly {
            return super::external_refusal();
        }
        let Some(policy) = crate::boundary::export_policy(
            &state.config.data_dir,
            effective_email.as_deref(),
            workspace_id.as_deref(),
        ) else {
            return super::external_refusal();
        };
        if req.image_data.is_some() && !policy.allow_multimodal {
            return super::external_refusal();
        }
        Some(policy)
    } else {
        None
    };
    let noticed = if profile.off_device {
        Vec::new()
    } else {
        noticed::find(&state, &req.message, &model_id, effective_email.as_deref()).await
    };
    let fence = reuse::begin(&state).filter(|_| !profile.off_device && noticed.is_empty());
    let language = detect_language(&req.message);
    let mut prompt_context = format!(
        "[LANGUAGE: {}]\n{}",
        language_hint(language),
        req.context.as_deref().unwrap_or("")
    );
    let query_plan = lattice_search::query_plan::plan_query(
        strip_cloud_prefix(&req.message),
        &prior_user_messages(
            &state,
            effective_email.as_deref(),
            req.conversation_id.as_deref(),
            workspace_id.as_deref(),
        ),
    );
    let grounding_required = lattice_search::self_rag::enabled()
        && req.context.as_deref().is_none_or(str::is_empty)
        && req.image_data.is_none()
        && !documents::detect_document_intent(&req.message)
        && lattice_search::self_rag::requires_grounding(&query_plan.original);
    // WHY: a noticed text is evidence, too, so an empty graph is no reason to give no answer.
    let graph_has_to_know = grounding_required && noticed.is_empty();
    let turn_now = now_secs();
    let temporal_ranking = lattice_search::temporal::TemporalRanking::from_env();
    let search_text = lattice_search::temporal::search_text_for(
        &query_plan.standalone,
        turn_now,
        &temporal_ranking,
    );
    let effective_query = lattice_search::query_embed::effective_hybrid_query(&search_text, false);
    let viewer = effective_email
        .as_deref()
        .and_then(|email| state.auth.graph_viewer(email));
    let allowed = match workspace_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => lattice_graph_store::workspace_scope(Some(id), viewer.as_deref()),
        None => viewer.as_deref().map(|v| {
            lattice_graph_store::with_viewer(
                BTreeSet::from([lattice_graph_store::DEFAULT_WORKSPACE_ID.to_string()]),
                Some(v),
            )
        }),
    };
    let query_embed =
        super::retrieval::embed_query(&state, &effective_query, allowed.as_ref()).await;
    let question_vector = reuse::meaning(&query_embed);
    let mut deps = ContextDeps::new(allowed.clone());
    let mut context_trace = None;
    let mut knowledge = String::new();
    let turn_layout = !lattice_base::chat_layout::legacy_layout_from_env();
    let mut history = (turn_layout && !profile.off_device).then(|| {
        recent_messages(
            &state,
            "",
            effective_email.as_deref(),
            req.conversation_id.as_deref(),
            workspace_id.as_deref(),
            req.image_data.is_none() || req.stream,
        )
    });
    let recent = if turn_layout || profile.off_device {
        String::new()
    } else {
        recent_context(
            &state,
            effective_email.as_deref(),
            req.conversation_id.as_deref(),
            workspace_id.as_deref(),
            if req.stream {
                10
            } else if req.image_data.is_some() {
                6
            } else {
                10
            },
            req.image_data.is_none() || req.stream,
        )
    };
    let told = noticed::part(&noticed);
    let Some(context_budget) = super::allocation::plan(
        &profile,
        req.max_tokens,
        &[
            &req.message,
            &prompt_context,
            &recent,
            told.as_ref().map_or("", |(part, _)| part.as_str()),
        ],
        history.as_mut(),
    ) else {
        return json_body(
            StatusCode::PAYLOAD_TOO_LARGE,
            &json!({
                "code":"context_window_exceeded",
                "detail":"The input is too long for this model. Shorten it to leave room for an answer."
            }),
        );
    };
    if req.max_tokens > 0 {
        req.max_tokens = context_budget.reply_tokens as i64;
    }
    let multiple = !query_plan.sub_queries.is_empty()
        || lattice_search::route::asks_for_links(&query_plan.standalone);
    let mut conflicts = false;
    let mut context_request = lattice_search::ContextRequest {
        query: query_plan.standalone.clone(),
        sub_queries: query_plan.sub_queries.clone(),
        annotate_temporal: true,
        budget: context_budget.budget_tokens as i64,
        density_aware: true,
        knowledge: true,
        knowledge_limit: context_budget.knowledge_limit(multiple),
        user_email: effective_email.clone(),
        conversation_id: req.conversation_id.clone(),
        workspace_id: workspace_id.clone(),
        viewer: viewer.clone(),
        now_secs: turn_now,
        query_embedding: query_embed.query_vector.clone(),
        semantic_degraded: query_embed.degraded_reason.clone(),
        temporal: Some(temporal_ranking),
        leave_out: fence.and_then(|_| {
            let (reader, workspace) = (effective_email.as_deref(), workspace_id.as_deref());
            without_echoes(&state, reader, workspace, &req.message)
        }),
        ..Default::default()
    };
    let mut gated = retrieve_gated(
        &state,
        &query_plan,
        &context_request,
        graph_has_to_know,
        export.as_ref(),
        (!profile.off_device && !model_id.is_empty()).then_some(model_id.as_str()),
        effective_email.as_deref(),
        workspace_id.as_deref(),
    )
    .await;
    let cloud_plan = gated.plan_for(&query_plan);
    let historical = gated.found.as_ref().is_some_and(|found| found.historical);
    let mut diversity = Value::Null;
    if let Some(found) = gated.found {
        if req.stream
            && req
                .spatial_snapshot_id
                .as_deref()
                .is_some_and(super::spatial::valid_id)
        {
            if let Some(conn) = state.read_conn() {
                *edges = super::spatial::expansion(&conn, found.matches(), &context_request)
                    .unwrap_or_default();
            }
        }
        deps.track_slot("knowledge", &found.payload);
        diversity = found.diversity;
        context_request.knowledge_limit = found
            .payload
            .get("matches")
            .and_then(Value::as_array)
            .map_or(0, |matches| matches.len() as i64);
        context_request.knowledge_payload = Some(found.payload);
    }
    if profile.off_device && context_request.knowledge_payload.is_none() {
        context_request.knowledge = false;
    }
    if let Some(conn) = state.read_conn() {
        let request = context_request;
        if let Ok(assembled) =
            lattice_search::assemble_context(&conn, &LocalEmbeddingModel::default(), &request)
        {
            context_trace = assembled.get("trace").cloned().map(|mut trace| {
                if let Some(object) = trace.as_object_mut() {
                    object.insert(
                        "context_window_tokens".into(),
                        json!(context_budget.window_tokens),
                    );
                    conflicts = object
                        .get("hybrid")
                        .and_then(|value| value["conflicts"].as_u64())
                        .is_some_and(|count| count > 0);
                    object.insert(
                        "knowledge_limit".into(),
                        json!(context_budget.knowledge_limit(multiple)),
                    );
                    object.insert(
                        "reply_reserve_tokens".into(),
                        json!(context_budget.reply_tokens),
                    );
                    object.insert("query_plan".into(), query_plan.as_json());
                    object.insert("diversity".into(), diversity.clone());
                    object.insert("self_rag".into(), gated.report.clone());
                }
                trace
            });
            if let Some(text) = assembled.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    prompt_context.push_str("\n\n");
                    prompt_context.push_str(text);
                    knowledge = text.to_string();
                }
            }
        }
    }

    if graph_has_to_know && knowledge.is_empty() && gated.abstention.is_none() {
        gated.abstention = Some(super::retrieval::unavailable(&query_plan));
        gated.report["insufficient_context"] = json!(true);
        if let Some(trace) = context_trace.as_mut() {
            trace["self_rag"] = gated.report.clone();
        }
    }
    let prepared = if profile.off_device {
        documents::DocumentPreparation {
            is_document: documents::detect_document_intent(&req.message),
            context: prompt_context,
            retrieval: Some(json!({"context_markdown": knowledge})),
            off_device: true,
        }
    } else {
        documents::prepare_for(
            state.read_conn().as_ref(),
            &req.message,
            &prompt_context,
            workspace_id.as_deref(),
            viewer.as_deref(),
            now_secs(),
        )
    };
    if let Some(retrieval) = prepared.retrieval.as_ref() {
        deps.track_slot("documents", retrieval);
    }
    prompt_context = prepared.context.clone();
    if let Some(image) = req.image_data.as_deref() {
        let screenshot = documents::screenshot_context(image);
        if !screenshot.is_empty() {
            prompt_context.push_str("\n\n");
            prompt_context.push_str(&screenshot);
        }
    }

    if let Some((part, _)) = told.as_ref() {
        prompt_context.push_str("\n\n");
        prompt_context.push_str(part);
    }

    if state.config.auto_read_chat_paths {
        let count = file_path_count(&req.message);
        if count > 0 {
            state.audit(
                "auto_file_context_blocked",
                &json!({
                    "user_email": effective_email,
                    "path_count": count,
                    "allow_file_context": req.allow_file_context,
                    "reason": "local file context requires an explicit approved file/tool flow",
                }),
            );
            if req.allow_file_context {
                return json_body(
                    StatusCode::BAD_REQUEST,
                    &json!({
                        "detail": "Automatic local file reads are disabled in chat. \
                                   Attach the file, upload it, or use an approved \
                                   local-file tool flow."
                    }),
                );
            }
        }
    }

    let conn = state.read_conn();
    let mut trace_seed = build_graph_trace(
        conn.as_ref(),
        &query_plan.standalone,
        &prompt_context,
        TRACE_LIMIT,
        allowed.as_ref(),
    );
    for key in ["graph_nodes", "source_files"] {
        deps.track_slot("trace", &trace_seed[key]);
    }
    if let Some(trace) = context_trace {
        if let Some(object) = trace_seed.as_object_mut() {
            object.insert("context_assembly".into(), trace);
        }
    }
    if let (Some(object), Some((_, used))) = (trace_seed.as_object_mut(), told) {
        object.insert("noticed".into(), noticed::notice(&noticed, used));
    }
    let context_quality = build_context_quality_with_query(
        conn.as_ref(),
        &LocalEmbeddingModel::default(),
        &query_plan.standalone,
        allowed.as_ref(),
        QUALITY_LIMIT,
        now_secs(),
        query_embed.query_vector,
        query_embed.degraded_reason,
    );
    if let Some(object) = trace_seed.as_object_mut() {
        object.insert("context_quality".into(), context_quality.clone());
    }
    if gated.abstention.is_none()
        && context_quality
            .get("nodes")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            > 0
    {
        if let Some(funnel) = state.funnel.as_ref() {
            funnel.record_recall_success();
        }
    }

    let history_message = if req.image_data.is_some() {
        format!("{}{IMAGE_MARKER}", req.message)
    } else {
        req.message.clone()
    };
    let meta = HistoryMeta {
        email: hist_email.as_deref(),
        nickname: hist_nick.as_deref(),
        source: req.source.as_deref().or(Some("web")),
        conversation_id: req.conversation_id.as_deref(),
        workspace_id: workspace_id.as_deref(),
    };
    persist_entry(&state, "user", &history_message, &meta).await;
    state.notify("user", &req.message, req.source.as_deref());

    if let Some(verdict) = gated.abstention.as_ref() {
        return abstention_response(
            &state,
            &req,
            &model_id,
            verdict.message(language),
            json!(verdict.reason),
            &trace_seed,
            &context_quality,
            effective_email.as_deref(),
            workspace_id.as_deref(),
            &meta,
        )
        .await;
    }

    let mut barrier = match TurnBarrier::new(&state, access.clone(), deps) {
        Ok(barrier) => barrier,
        Err(reason) => {
            persist_answer(
                &state,
                &req,
                &revoked_answer(""),
                &revoked_trace(reason),
                effective_email.as_deref(),
                workspace_id.as_deref(),
                &meta,
            )
            .await;
            return revoked_response(reason);
        }
    };
    if prepared.is_document && state.config.enable_graph() {
        return document_response(
            &state,
            &req,
            &prepared,
            barrier,
            &model_id,
            effective_email.as_deref(),
            workspace_id.as_deref(),
            &meta,
            &trace_seed,
        )
        .await;
    }

    if !profile.off_device && mode == NetworkMode::CloudAllowed {
        let policy = crate::boundary::resolve_hybrid_policy(
            &state.config.data_dir,
            effective_email.as_deref(),
            workspace_id.as_deref(),
        );
        let matched_nodes = context_quality
            .get("nodes")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if let Some(reason) = crate::boundary::escalation_reason(
            policy.escalation,
            model_id.is_empty(),
            matched_nodes,
            &req.message,
        ) {
            if let Some(provider) = state.resolved_cloud_provider() {
                if provider.configured() {
                    if let Some(response) = hybrid_response(
                        &state,
                        &req,
                        mode,
                        provider,
                        &access,
                        reason,
                        effective_email.as_deref(),
                        workspace_id.as_deref(),
                        &meta,
                        CloudRetrieval {
                            plan: &cloud_plan,
                            grounding_required,
                            historical,
                        },
                    )
                    .await
                    {
                        return response;
                    }
                }
            }
        }
        if model_id.is_empty() && grounding_required {
            return abstention_response(
                &state,
                &req,
                &model_id,
                local_only_evidence_message(language),
                json!("evidence_not_shareable"),
                &trace_seed,
                &context_quality,
                effective_email.as_deref(),
                workspace_id.as_deref(),
                &meta,
            )
            .await;
        }
    }

    let stream_context = if recent.is_empty() {
        prompt_context.clone()
    } else if req.stream || req.image_data.is_some() {
        format!("[RECENT CONVERSATION]\n{recent}\n\n{prompt_context}")
            .trim()
            .to_string()
    } else if prompt_context.is_empty() {
        recent
    } else {
        format!("{recent}\n{prompt_context}")
    };

    let reuse = Reuse::new(
        &state,
        fence.filter(|_| req.image_data.is_none() && !conflicts && !knowledge.is_empty()),
        &req,
        &Reader {
            workspace: workspace_id.as_deref(),
            email: effective_email.as_deref(),
            allowed: allowed.as_ref(),
        },
        question_vector,
        reuse::Prompt {
            model_digest: profile.digest.as_deref(),
            window: context_budget.window_tokens,
            model_id: &model_id,
            context: &stream_context,
            knowledge: &knowledge,
            slots: barrier.slots(),
            history: history.as_deref(),
        },
    );
    let evidence = if grounding_required {
        let turns = history.iter().flatten().map(|turn| turn.content.as_str());
        let context = [req.message.as_str(), stream_context.as_str()];
        NumericEvidence::required(context.into_iter().chain(turns))
    } else {
        NumericEvidence::default()
    };
    if req.stream {
        return stream_model_turn(
            state,
            req,
            barrier,
            mode == NetworkMode::LocalOnly,
            evidence,
            model_id,
            stream_context,
            trace_seed,
            context_quality,
            effective_email,
            workspace_id,
            hist_email,
            hist_nick,
            history,
            reuse,
        );
    }

    let layout = match history.as_deref() {
        Some(history) => ChatLayout::TurnContext(history),
        None => ChatLayout::Legacy,
    };
    let earlier = reuse.as_ref().and_then(Reuse::recall);
    let completion = match earlier.as_ref() {
        Some(earlier) => Completion {
            text: earlier.text.clone(),
            ..Completion::default()
        },
        None => {
            collect_completion(
                state
                    .worker_for(effective_email.as_deref(), workspace_id.as_deref())
                    .as_ref(),
                Some(&model_id),
                &req.message,
                &stream_context,
                req.max_tokens,
                req.temperature,
                req.image_data.as_deref(),
                false,
                layout,
            )
            .await
        }
    };
    if let Err(reason) = barrier.check() {
        persist_answer(
            &state,
            &req,
            &revoked_answer(""),
            &revoked_trace(reason),
            effective_email.as_deref(),
            workspace_id.as_deref(),
            &meta,
        )
        .await;
        return revoked_response(reason);
    }
    let (answer, calculations, may_cache) = evidence.complete(
        barrier.mode(mode == NetworkMode::LocalOnly),
        &completion.text,
    );
    if let Some(reuse) = reuse
        .as_ref()
        .filter(|_| may_cache && completion.may_be_kept())
    {
        reuse.keep(&completion.text);
    }
    let stream_error = completion.error;
    let mut persisted = answer.clone();
    if let Some(error) = stream_error.as_ref() {
        persisted = if persisted.is_empty() {
            format!("[stream_error] {error}")
        } else {
            format!("{persisted}\n\n[stream_error] {error}")
        };
    }
    let grounding = assess_answer_grounding(&answer, Some(&trace_seed), Some(&context_quality));
    if let Some(object) = trace_seed.as_object_mut() {
        object.insert("grounding".into(), grounding.clone());
        if let Some(earlier) = earlier.as_ref() {
            object.insert("answer_cache".into(), reuse::notice(earlier));
        }
    }
    let record = persist_answer(
        &state,
        &req,
        &persisted,
        &trace_seed,
        effective_email.as_deref(),
        workspace_id.as_deref(),
        &meta,
    )
    .await;
    let mut body = OrderedMap::new();
    body.insert("response", json!(answer));
    body.insert("trace_id", record.get("id").cloned().unwrap_or(Value::Null));
    body.insert("trace", record);
    body.insert("context_quality", context_quality);
    body.insert("grounding", grounding);
    if !calculations.is_empty() {
        body.insert("calculations", json!(calculations));
    }
    if let Some(earlier) = earlier.as_ref() {
        body.insert("answer_cache", reuse::notice(earlier));
    }
    let status = if let Some(error) = stream_error {
        body.insert("error", json!(error));
        body.insert("detail", json!(error));
        StatusCode::BAD_GATEWAY
    } else {
        StatusCode::OK
    };
    json_body(status, &serde_json::to_value(body).unwrap_or(Value::Null))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stream_model_turn(
    state: ChatState,
    req: ChatRequest,
    mut barrier: TurnBarrier,
    local_only: bool,
    evidence: NumericEvidence,
    model_id: String,
    context: String,
    mut trace_seed: Value,
    context_quality: Value,
    effective_email: Option<String>,
    workspace_id: Option<String>,
    hist_email: Option<String>,
    hist_nick: Option<String>,
    history: Option<Vec<HistoryMessage>>,
    reuse: Option<Reuse>,
) -> Response {
    let (sink, stream) = frame_channel();
    let header_model = model_id.clone();
    lattice_base::resource::tasks::spawn(
        "chat.model_turn",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            let mode = barrier.mode(local_only);
            let mut publisher = Publisher::new(&sink, &mut barrier, mode, evidence, |text| {
                let mut payload = OrderedMap::new();
                payload.insert("chunk", json!(text));
                payload.insert("model", json!(model_id));
                serde_json::to_value(payload).unwrap_or(Value::Null)
            });
            let mut stopped = None;
            let mut stream_error = None;
            let mut answer = Completion::default();
            let earlier = reuse.as_ref().and_then(Reuse::recall);
            if let Some(earlier) = earlier.as_ref() {
                stopped = publisher.push(&earlier.text).await.err();
                if stopped.is_none() {
                    stopped = publisher.finish().await.err();
                }
            } else if let Some(worker) = state
                .worker_for(effective_email.as_deref(), workspace_id.as_deref())
                .as_ref()
            {
                let connect = worker.llm_stream(
                    Some(&model_id),
                    &req.message,
                    &context,
                    req.max_tokens,
                    req.temperature,
                    req.image_data.as_deref(),
                    match history.as_deref() {
                        Some(history) => ChatLayout::TurnContext(history),
                        None => ChatLayout::Legacy,
                    },
                );
                let upstream = tokio::select! {
                    biased;
                    _ = sink.closed() => return,
                    upstream = connect => upstream,
                };
                match upstream {
                    Ok(mut upstream) => {
                        answer.complete = !upstream.marks_the_end();
                        let mut reader = FrameReader::new();
                        'model: loop {
                            let chunk = tokio::select! {
                                biased;
                                _ = sink.closed() => return,
                                chunk = upstream.chunk() => chunk,
                            };
                            let chunk = match chunk {
                                Ok(Some(chunk)) => chunk,
                                Ok(None) => break,
                                Err(error) => {
                                    stream_error = Some(error.to_string());
                                    break;
                                }
                            };
                            for frame in reader.push(&chunk) {
                                match frame {
                                    LlmFrame::Text(text) => {
                                        answer.text.push_str(&text);
                                        if let Err(reason) = publisher.push(&text).await {
                                            stopped = Some(reason);
                                            break 'model;
                                        }
                                    }
                                    LlmFrame::Error(error) => {
                                        if let Err(reason) = publisher.finish().await {
                                            stopped = Some(reason);
                                            break 'model;
                                        }
                                        stream_error = Some(error.clone());
                                        let mut payload = OrderedMap::new();
                                        payload.insert("error", json!(error));
                                        payload.insert("model", json!(model_id));
                                        let _ = sink
                                            .send(data_frame(
                                                &serde_json::to_value(payload)
                                                    .unwrap_or(Value::Null),
                                            ))
                                            .await;
                                    }
                                    LlmFrame::Done => answer.complete = true,
                                }
                            }
                        }
                        if stopped.is_none() {
                            match reader.finish() {
                                Some(LlmFrame::Text(text)) => {
                                    answer.text.push_str(&text);
                                    stopped = publisher.push(&text).await.err();
                                }
                                Some(LlmFrame::Error(error)) => stream_error = Some(error),
                                Some(LlmFrame::Done) => answer.complete = true,
                                None => {}
                            }
                            if !answer.complete && stream_error.is_none() {
                                stream_error = Some(INCOMPLETE.into());
                            }
                        }
                        if stopped.is_none() {
                            stopped = publisher.finish().await.err();
                        }
                    }
                    Err(error) => {
                        stream_error = Some(error.to_string());
                        let mut payload = OrderedMap::new();
                        payload.insert("error", json!(error.to_string()));
                        payload.insert("model", json!(model_id));
                        let _ = sink
                            .send(data_frame(
                                &serde_json::to_value(payload).unwrap_or(Value::Null),
                            ))
                            .await;
                    }
                }
            } else {
                stream_error = Some("no worker".into());
            }

            if stopped.is_none() {
                stopped = publisher.confirm().await.err();
            }
            let meta = HistoryMeta {
                email: hist_email.as_deref(),
                nickname: hist_nick.as_deref(),
                source: req.source.as_deref().or(Some("web")),
                conversation_id: req.conversation_id.as_deref(),
                workspace_id: workspace_id.as_deref(),
            };
            match stopped {
                Some(Stopped::Disconnected) => return,
                Some(Stopped::Revoked(reason)) => {
                    persist_answer(
                        &state,
                        &req,
                        &revoked_answer(publisher.published()),
                        &revoked_trace(reason),
                        effective_email.as_deref(),
                        workspace_id.as_deref(),
                        &meta,
                    )
                    .await;
                    let _ = sink.send(DONE).await;
                    return;
                }
                None => {}
            }
            answer.error.clone_from(&stream_error);
            if let Some(reuse) = reuse.as_ref().filter(|_| {
                answer.may_be_kept()
                    && publisher.withheld() == 0
                    && !publisher.published().is_empty()
            }) {
                reuse.keep(&answer.text);
            }
            let full = publisher.published().to_string();
            let mut persisted = full.clone();
            if let Some(error) = stream_error.as_ref() {
                persisted = if persisted.is_empty() {
                    format!("[stream_error] {error}")
                } else {
                    format!("{persisted}\n\n[stream_error] {error}")
                };
            }
            let grounding =
                assess_answer_grounding(&full, Some(&trace_seed), Some(&context_quality));
            if let Some(object) = trace_seed.as_object_mut() {
                object.insert("grounding".into(), grounding.clone());
                if let Some(earlier) = earlier.as_ref() {
                    object.insert("answer_cache".into(), reuse::notice(earlier));
                }
            }
            let record = persist_answer(
                &state,
                &req,
                &persisted,
                &trace_seed,
                effective_email.as_deref(),
                workspace_id.as_deref(),
                &meta,
            )
            .await;
            let mut trailer = OrderedMap::new();
            trailer.insert("chunk", json!(""));
            trailer.insert("model", json!(model_id));
            if let Some(id) = record.get("id") {
                trailer.insert("trace_id", id.clone());
                trailer.insert("trace", record);
            }
            trailer.insert("context_quality", context_quality);
            trailer.insert("grounding", grounding);
            if publisher.withheld() > 0 {
                trailer.insert("withheld_claims", json!(publisher.withheld()));
            }
            if !publisher.calculations().is_empty() {
                trailer.insert("calculations", json!(publisher.calculations()));
            }
            if let Some(earlier) = earlier.as_ref() {
                trailer.insert("answer_cache", reuse::notice(earlier));
            }
            if let Some(error) = stream_error {
                trailer.insert("error", json!(error));
            }
            publisher
                .send(&serde_json::to_value(trailer).unwrap_or(Value::Null))
                .await;
            let _ = sink.send(DONE).await;
        },
    );
    stream_response(Body::from_stream(stream), &[("X-Model", &header_model)])
}

/// What a model wrote for one question.
#[derive(Debug, Default)]
pub(crate) struct Completion {
    pub(crate) text: String,
    pub(crate) error: Option<String>,
    /// Whether the model reached the end of its answer. `false` when that is not known.
    pub(crate) complete: bool,
}

impl Completion {
    fn failed(error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }

    /// An answer that was given again counts as not complete, so it is never kept twice.
    fn may_be_kept(&self) -> bool {
        self.complete && self.error.is_none()
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn collect_completion(
    worker: Option<&ChatWorker>,
    model_id: Option<&str>,
    message: &str,
    context: &str,
    max_tokens: i64,
    temperature: f64,
    image_data: Option<&str>,
    document: bool,
    layout: ChatLayout<'_>,
) -> Completion {
    let Some(worker) = worker else {
        return Completion::failed("no worker".into());
    };
    let upstream = if document {
        worker
            .document_stream(model_id, message, context, max_tokens, temperature)
            .await
    } else {
        worker
            .llm_stream(
                model_id,
                message,
                context,
                max_tokens,
                temperature,
                image_data,
                layout,
            )
            .await
    };
    let mut upstream = match upstream {
        Ok(upstream) => upstream,
        Err(error) => return Completion::failed(error.to_string()),
    };
    let mut reader = FrameReader::new();
    let mut full = Completion {
        complete: !upstream.marks_the_end(),
        ..Completion::default()
    };
    loop {
        let chunk = match upstream.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(detail) => {
                full.error = Some(detail.to_string());
                break;
            }
        };
        for frame in reader.push(&chunk) {
            match frame {
                LlmFrame::Text(text) => full.text.push_str(&text),
                LlmFrame::Error(detail) => full.error = Some(detail),
                LlmFrame::Done => full.complete = true,
            }
        }
    }
    match reader.finish() {
        Some(LlmFrame::Text(text)) => full.text.push_str(&text),
        Some(LlmFrame::Error(error)) => full.error = Some(error),
        Some(LlmFrame::Done) => full.complete = true,
        None => {}
    }
    if !full.complete && full.error.is_none() {
        full.error = Some(INCOMPLETE.into());
    }
    full
}
