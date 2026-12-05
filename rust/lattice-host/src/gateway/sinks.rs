use std::path::PathBuf;
use std::sync::Arc;

use lattice_audit::audit::{append_audit_event, audit_log_path};
use lattice_auth::AuthAuditSink;
use lattice_chat::AuditSink;
use lattice_chat_core::cloud::{EgressAudit, ReviewSink};
use lattice_governance_core::proposals::{NewReviewItem, ProposalStore};
use serde_json::{json, Value};

pub struct PlatformReview {
    store: Arc<dyn ProposalStore>,
}

impl PlatformReview {
    pub fn new(store: Arc<dyn ProposalStore>) -> Self {
        Self { store }
    }
}

impl ReviewSink for PlatformReview {
    fn create(&self, item: &Value) -> Result<String, String> {
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Cloud KG expansion")
            .to_string();
        let summary = item
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let source = item
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("change_proposal")
            .to_string();
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("kg_cloud_expansion")
            .to_string();
        let payload = item.get("payload").cloned().unwrap_or_else(|| json!({}));
        let provenance = item.get("provenance").cloned().unwrap_or_else(|| json!({}));
        let user_email = item
            .get("user_email")
            .and_then(Value::as_str)
            .map(str::to_string);
        let workspace_id = item
            .get("workspace_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let stored = self.store.create(&NewReviewItem {
            title,
            summary,
            source,
            kind,
            payload,
            provenance,
            user_email,
            workspace_id,
        })?;
        stored
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "review item had no id".into())
    }
}

pub struct PlatformEgress {
    path: PathBuf,
}

impl PlatformEgress {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            path: audit_log_path(&data_dir.into()),
        }
    }
}

impl EgressAudit for PlatformEgress {
    fn record(&self, event: &Value) {
        let mut payload = event.as_object().cloned().unwrap_or_default();
        let event_type = payload
            .remove("event")
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "cloud_egress".into());
        append_audit_event(&self.path, &event_type, payload);
    }
}

pub struct PlatformAudit {
    path: PathBuf,
}

impl PlatformAudit {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            path: audit_log_path(&data_dir.into()),
        }
    }
}

impl AuditSink for PlatformAudit {
    fn append(&self, event: &str, fields: &Value) {
        let payload = fields.as_object().cloned().unwrap_or_default();
        append_audit_event(&self.path, event, payload);
    }
}

pub struct PlatformAuthAudit {
    path: PathBuf,
}

impl PlatformAuthAudit {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            path: audit_log_path(&data_dir.into()),
        }
    }
}

impl AuthAuditSink for PlatformAuthAudit {
    fn record(&self, event: &str, fields: &Value) {
        let payload = fields.as_object().cloned().unwrap_or_default();
        append_audit_event(&self.path, event, payload);
    }
}

pub struct EngineTemporalRanker;

impl EngineTemporalRanker {
    fn to_ranking(
        sort: lattice_platform_tools::toolsurface::tools::TemporalSort,
    ) -> lattice_retrieval_engine::temporal::TemporalRanking {
        use lattice_platform_tools::toolsurface::tools::TemporalSort;
        use lattice_retrieval_engine::temporal::{SortBy, TemporalRanking};
        let sort_by = match sort {
            TemporalSort::Auto => SortBy::Auto,
            TemporalSort::Relevance => SortBy::Relevance,
            TemporalSort::Newest => SortBy::Newest,
        };
        TemporalRanking::from_env().with_request(sort_by, false, None, None)
    }
}

impl lattice_platform_tools::toolsurface::tools::TemporalRanker for EngineTemporalRanker {
    fn search_text(
        &self,
        query: &str,
        sort: lattice_platform_tools::toolsurface::tools::TemporalSort,
    ) -> String {
        let ranking = Self::to_ranking(sort);
        lattice_retrieval_engine::temporal::search_text_for(
            query,
            lattice_retrieval_engine::clock::naive_local_now(),
            &ranking,
        )
    }

    fn rank(
        &self,
        query: &str,
        sort: lattice_platform_tools::toolsurface::tools::TemporalSort,
        candidates: Vec<lattice_platform_tools::toolsurface::tools::TemporalCandidate>,
        max_results: usize,
    ) -> Result<lattice_platform_tools::toolsurface::tools::TemporalRanked, String> {
        use lattice_platform_tools::toolsurface::tools::{TemporalRanked, TemporalRankedEntry};
        let ranking = Self::to_ranking(sort);
        let mapped: Vec<_> = candidates
            .iter()
            .map(|c| {
                lattice_retrieval_engine::temporal::external::candidate(
                    c.slot,
                    &c.id,
                    c.score,
                    c.updated_at.as_deref(),
                )
            })
            .collect();
        let ranked = lattice_retrieval_engine::temporal::rank_candidates(
            None,
            query,
            lattice_retrieval_engine::clock::naive_local_now(),
            &ranking,
            mapped,
            max_results,
        )
        .map_err(|err| err.to_string())?;
        let entries = ranked
            .matches
            .iter()
            .filter_map(|entry| {
                let slot = lattice_retrieval_engine::temporal::external::slot_of(entry)?;
                let status = entry.get("status").cloned().unwrap_or(Value::Null);
                Some(TemporalRankedEntry { slot, status })
            })
            .collect();
        Ok(TemporalRanked {
            entries,
            sort: ranked.sort.as_str(),
            report: ranked.report,
        })
    }
}
