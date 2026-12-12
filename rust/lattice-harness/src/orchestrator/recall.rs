use super::*;

impl Orchestrator {
    pub(super) async fn discover_tools(&self, task: &str) -> Vec<ToolDescriptor> {
        let mut by_name: BTreeMap<String, ToolDescriptor> = BTreeMap::new();
        for descriptor in self.deps.tools.pinned() {
            by_name.insert(descriptor.name.clone(), descriptor);
        }
        if self.config.tool_search_limit > 0 {
            let found = self
                .deps
                .tools
                .search(task, self.config.tool_search_limit)
                .await;
            if let Ok(matches) = found {
                for found in matches {
                    let name = found.descriptor.name.clone();
                    by_name.entry(name).or_insert(found.descriptor);
                }
            }
        }
        by_name.into_values().collect()
    }

    pub(super) async fn recall(
        &self,
        request: &TaskRequest,
        stable: &mut Vec<ContextSegment>,
        volatile: &mut Vec<ContextSegment>,
    ) {
        if let Some(memory) = &self.deps.memory {
            let durable = memory
                .recall(MemoryQuery {
                    text: request.task.clone(),
                    tiers: vec![MemoryTier::Semantic, MemoryTier::Procedural],
                    top_k: self.config.memory_top_k,
                    min_confidence: 0.5,
                    verified_only: true,
                    session: request.session.clone(),
                })
                .await;
            if let Ok(records) = durable {
                for record in records {
                    let category = if record.tier == MemoryTier::Procedural {
                        ContextCategory::ProceduralMemory
                    } else {
                        ContextCategory::SemanticMemory
                    };
                    let source = format!("memory:{}", record.id);
                    stable.push(
                        ContextSegment::new(
                            category,
                            Stability::SessionStable,
                            source,
                            record.text,
                        )
                        .with_priority(120),
                    );
                }
            }
            let episodic = memory
                .recall(MemoryQuery {
                    text: request.task.clone(),
                    tiers: vec![MemoryTier::Episodic],
                    top_k: self.config.memory_top_k,
                    min_confidence: 0.0,
                    verified_only: false,
                    session: request.session.clone(),
                })
                .await;
            if let Ok(records) = episodic {
                for record in records {
                    let source = format!("episode:{}", record.id);
                    volatile.push(
                        ContextSegment::new(
                            ContextCategory::EpisodicMemory,
                            Stability::TurnVolatile,
                            source,
                            record.text,
                        )
                        .with_relevance(record.confidence)
                        .compressible(true),
                    );
                }
            }
        }
        if let (Some(graph), Some(root)) = (&self.deps.code_graph, &request.workspace_root) {
            let map = graph
                .repo_map(RepoMapRequest {
                    root: root.clone(),
                    focus_files: request.focus_files.clone(),
                    focus_symbols: Vec::new(),
                    token_budget: self.config.repo_map_tokens,
                })
                .await;
            if let Ok(map) = map {
                if !map.text.trim().is_empty() {
                    stable.push(
                        ContextSegment::new(
                            ContextCategory::RepoMap,
                            Stability::SessionStable,
                            "repo_map",
                            map.text,
                        )
                        .with_priority(110)
                        .compressible(true),
                    );
                }
            }
        }
        if let Some(retriever) = &self.deps.retriever {
            let query = RetrievalQuery::hybrid(request.task.clone(), self.config.retrieval_top_k)
                .scoped(request.workspace_id.as_deref(), request.viewer.as_deref());
            if let Ok(result) = retriever.retrieve(query).await {
                for chunk in result.chunks {
                    let source = format!("{}#{}", chunk.source, chunk.chunk_id);
                    let text = if chunk.context_header.is_empty() {
                        chunk.text
                    } else {
                        format!("{}\n{}", chunk.context_header, chunk.text)
                    };
                    volatile.push(
                        ContextSegment::new(
                            ContextCategory::Retrieval,
                            Stability::TurnVolatile,
                            source,
                            text,
                        )
                        .with_relevance(chunk.fused_score)
                        .compressible(true),
                    );
                }
            }
        }
    }
}
