use super::*;

pub(super) fn knowledge_scope(workspace_id: Option<&str>, viewer: Option<&str>) -> Scope {
    match workspace_id.filter(|id| !id.is_empty()) {
        Some(id) => Scope {
            allowed_workspaces: lattice_graph_store::workspace_scope(Some(id), viewer),
            include_legacy_global: false,
        },
        None => match viewer.and_then(lattice_graph_store::viewer_scope::normalize_viewer) {
            Some(v) => Scope {
                allowed_workspaces: Some(lattice_graph_store::with_viewer(
                    BTreeSet::from([lattice_graph_store::DEFAULT_WORKSPACE_ID.to_string()]),
                    Some(&v),
                )),
                include_legacy_global: true,
            },
            None => Scope::default(),
        },
    }
}

pub(super) fn knowledge_options(request: &ContextRequest, limit: i64) -> ServiceHybridOptions {
    ServiceHybridOptions {
        limit,
        scope: knowledge_scope(request.workspace_id.as_deref(), request.viewer.as_deref()),
        now_secs: request.now_secs,
        query_embedding: request.query_embedding.clone(),
        semantic_degraded: request.semantic_degraded.clone(),
        keyword_ranking: if request.temporal.is_some() {
            crate::keyword::KeywordRanking::Relevance
        } else {
            crate::keyword::KeywordRanking::Legacy
        },
        leave_out: request.leave_out.clone(),
        ..ServiceHybridOptions::default()
    }
}

pub fn knowledge_fetch_limit(request: &ContextRequest) -> i64 {
    fetch_limit_for(
        request.knowledge_limit,
        &crate::rerank::RerankConfig::from_env(),
    )
}

pub fn fetch_limit_for(knowledge_limit: i64, rerank: &crate::rerank::RerankConfig) -> i64 {
    knowledge_limit.max(rerank.candidates as i64)
}

pub fn finalize_knowledge(
    plan: &mut crate::temporal::TemporalPlan,
    payload: &mut Value,
    request: &ContextRequest,
    pool: i64,
) {
    plan.apply_finalize_within(
        payload,
        pool.max(1) as usize,
        request.knowledge_limit.max(1) as usize,
    );
}

pub(super) fn match_key(item: &Value) -> String {
    string_of(
        item.get("id")
            .filter(|value| truthy(value))
            .or_else(|| item.get("node_id")),
    )
}

pub(super) fn score_of(item: &Value) -> f64 {
    item.get("score").and_then(Value::as_f64).unwrap_or(0.0)
}

pub fn merge_query_matches(primary: &mut Value, others: Vec<Value>, limit: usize) {
    let Some(matches) = primary.get_mut("matches").and_then(Value::as_array_mut) else {
        return;
    };
    let mut positions: BTreeMap<String, usize> = matches
        .iter()
        .enumerate()
        .map(|(position, item)| (match_key(item), position))
        .collect();
    for report in others {
        let Some(found) = report.get("matches").and_then(Value::as_array) else {
            continue;
        };
        for item in found {
            let mut item = item.clone();
            let weighted = score_of(&item) * SUB_QUERY_WEIGHT;
            if let Some(object) = item.as_object_mut() {
                object.insert("score".into(), Value::from(weighted));
            }
            match positions.get(&match_key(&item)) {
                Some(position) => {
                    if weighted > score_of(&matches[*position]) {
                        if let Some(object) = matches[*position].as_object_mut() {
                            object.insert("score".into(), Value::from(weighted));
                        }
                    }
                }
                None => {
                    positions.insert(match_key(&item), matches.len());
                    matches.push(item);
                }
            }
        }
    }
    matches.sort_by(|a, b| {
        score_of(b)
            .partial_cmp(&score_of(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    matches.truncate(limit);
    for (index, item) in matches.iter_mut().enumerate() {
        if let Some(object) = item.as_object_mut() {
            if object.contains_key("rank") {
                object.insert("rank".into(), Value::from(index + 1));
            }
        }
    }
}

pub(super) fn sub_search_texts(request: &ContextRequest, primary: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for query in &request.sub_queries {
        let text = match request.temporal.as_ref() {
            Some(ranking) => crate::temporal::search_text_for(query, request.now_secs, ranking),
            None => query.trim().to_string(),
        };
        if !text.is_empty() && text != primary && !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

pub(super) fn multi_query_search(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    request: &ContextRequest,
    primary: &str,
    options: &ServiceHybridOptions,
) -> Result<Value, CoreError> {
    let mut report = crate::service_hybrid::search_for_turn(
        conn,
        model,
        primary,
        options,
        request.density_aware && request.annotate_temporal,
    )?;
    let mut others = Vec::new();
    for query in sub_search_texts(request, primary) {
        others.push(service_hybrid_search(conn, model, &query, options)?);
    }
    if !others.is_empty() {
        merge_query_matches(&mut report, others, options.limit.clamp(1, 100) as usize);
    }
    Ok(report)
}

pub fn knowledge_search_ranked(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    request: &ContextRequest,
) -> Result<(Value, Option<crate::temporal::TemporalPlan>), CoreError> {
    let limit = knowledge_fetch_limit(request);
    let Some(base) = request.temporal.as_ref() else {
        let options = knowledge_options(request, limit);
        return Ok((
            multi_query_search(conn, model, request, &request.query, &options)?,
            None,
        ));
    };
    let ranking = base
        .clone()
        .with_as_of(request.as_of.clone())
        .with_scope(knowledge_scope(
            request.workspace_id.as_deref(),
            request.viewer.as_deref(),
        ));
    let (payload, plan) = crate::temporal::prepare_ranked(
        conn,
        &request.query,
        request.now_secs,
        &ranking,
        limit,
        true,
        |call| {
            let mut options = knowledge_options(request, call.fetch_limit);
            options.recency = Some(call.decay);
            options.include_historical = call.include_historical;
            multi_query_search(conn, model, request, &call.search_query, &options)
        },
    )?;
    Ok((payload, Some(plan)))
}

pub fn knowledge_search(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    request: &ContextRequest,
) -> Result<Value, CoreError> {
    let (mut payload, plan) = knowledge_search_ranked(conn, model, request)?;
    if let Some(mut plan) = plan {
        finalize_knowledge(
            &mut plan,
            &mut payload,
            request,
            knowledge_fetch_limit(request),
        );
    }
    Ok(payload)
}

pub fn assemble_context(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    request: &ContextRequest,
) -> Result<Value, CoreError> {
    let mut sections: Vec<Section> = Vec::new();
    if let Some(memories) = request.memories.as_ref() {
        sections.push(memories_section(memories, request.memory_limit));
    }
    if let Some(artifacts) = request.artifacts.as_ref() {
        sections.push(artifacts_section(artifacts));
    }
    let mut hybrid = None;
    if request.knowledge {
        let payload = match request.knowledge_payload.as_ref() {
            Some(prepared) => prepared.clone(),
            None => knowledge_search(conn, model, request)?,
        };
        let parents =
            crate::context_parents::parents_for_payload(conn, &payload, request.knowledge_limit);
        if request.density_aware && request.annotate_temporal {
            let used = estimate_tokens(&assembled_text(&sections));
            let available = (request.budget.max(0) as usize).saturating_sub(used);
            let (section, trace) = evidence::pack(
                conn,
                passages(&payload, request.knowledge_limit, &parents),
                &request.query,
                available,
            );
            hybrid = Some(trace);
            sections.push(section);
        } else {
            sections.push(knowledge_section(
                &payload,
                request.knowledge_limit,
                &parents,
                request.annotate_temporal,
            ));
        }
    }
    if let Some(notes) = request.notes.as_ref() {
        sections.push(Section {
            name: "Garden notes",
            source: "notes",
            content: notes.clone(),
            provenance: vec![serde_json::json!({
                "source": "garden",
                "included": !notes.is_empty(),
            })],
            truncated: false,
        });
    }
    if let Some(recent) = request.recent.as_ref() {
        let options = RecentChatOptions {
            limit: recent.limit.unwrap_or(10),
            include_image_missing_replies: recent.include_image_missing_replies.unwrap_or(true),
            user_email: recent.user_email.clone(),
            conversation_id: recent.conversation_id.clone(),
            workspace_id: recent.workspace_id.clone(),
        };
        let content = recent_chat(conn, &options)?;
        sections.push(Section {
            name: "Recent conversation",
            source: "recent_chat",
            content,
            provenance: vec![serde_json::json!({
                "conversation_id": request.conversation_id.clone(),
                "user_email": request.user_email.clone(),
            })],
            truncated: false,
        });
    }

    sections.retain(|section| !section.content.trim().is_empty());
    let density = request.density_aware;
    apply_budget_with(&mut sections, request.budget, density);

    let used: usize = sections
        .iter()
        .map(|section| section.measured(density))
        .sum();
    let mut trace = Map::new();
    trace.insert("budget_approx_tokens".into(), Value::from(request.budget));
    trace.insert("used_approx_tokens".into(), Value::from(used));
    if let Some(hybrid) = hybrid {
        trace.insert("hybrid".into(), hybrid);
    }
    if density {
        trace.insert("token_estimator".into(), Value::from("density"));
    }
    trace.insert(
        "sections".into(),
        Value::Array(
            sections
                .iter()
                .map(|section| section.as_trace(density))
                .collect(),
        ),
    );

    let mut out = Map::new();
    out.insert("text".into(), Value::String(assembled_text(&sections)));
    out.insert("approx_tokens".into(), Value::from(used));
    out.insert("trace".into(), Value::Object(trace));
    Ok(Value::Object(out))
}
