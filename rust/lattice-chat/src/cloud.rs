pub const CLOUD_API_KEY_ENV: &str = "LATTICEAI_CLOUD_API_KEY";
pub const CLOUD_BASE_URL_ENV: &str = "LATTICEAI_CLOUD_BASE_URL";
pub const CLOUD_MODEL_ENV: &str = "LATTICEAI_CLOUD_MODEL";
pub const DEFAULT_CLOUD_MODEL: &str = "gpt-4o-mini";
pub const DEFAULT_CLOUD_BASE_URL: &str = "https://api.openai.com/v1";

pub const HYBRID_SYSTEM_PROMPT: &str =
    "You are assisting a user whose private Knowledge Graph lives on their machine.      Use only the provided context. If the context is insufficient, say so honestly.";

mod adapter;
mod cli_backend;
mod context;
mod expansion;
pub mod keyref;
mod provider;

pub use adapter::{cloud_egress_event, CloudTurnResult, EgressAudit, OpenAiCompatibleAdapter};
pub use expansion::{
    extract_candidates, ingest_expansion, plan_kg_expansion, plan_kg_expansion_rich, ExpansionPlan,
    ReviewSink,
};
pub use provider::{
    compose_prompt, CloudMode, CloudProvider, CloudStatus, ResolveInput, AGY_DEFAULT_MODEL,
    CLI_TIMEOUT, CLOUD_PROVIDER_FILE, GROK_DEFAULT_MODEL,
};

pub(crate) use context::exportable_matches;
pub use context::{
    build_chat_minimal_context, build_minimal_context, build_minimal_context_with_policy,
    build_minimal_context_with_policy_and_query, extract_keywords, rough_token_estimate,
    MinimalContext,
};

pub(crate) fn hybrid_system_prompt(context: &str) -> String {
    if context.is_empty() {
        return HYBRID_SYSTEM_PROMPT.to_string();
    }
    format!(
        "{HYBRID_SYSTEM_PROMPT} {}",
        lattice_search::context::EVIDENCE_RULES
    )
}

pub fn estimated_prompt_tokens(question: &str, context: &str) -> i64 {
    let question = lattice_base::redact::redact_pii_and_secrets(question);
    let prompt = compose_prompt(&hybrid_system_prompt(context), &question, context);
    rough_token_estimate(&prompt).max(lattice_base::tokens::estimate_tokens(&prompt) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boundary::NetworkMode;
    use crate::cloud::{
        cloud_egress_event, extract_candidates, ingest_expansion, plan_kg_expansion,
        plan_kg_expansion_rich, CloudTurnResult, OpenAiCompatibleAdapter, ReviewSink,
    };
    use lattice_graph_store::cloud_budget::{
        budget_for, record_budget, reset_budget, scope_key, TokenBudget,
    };
    use serde_json::{json, Value};

    #[test]
    fn the_token_estimate_counts_characters_and_never_answers_zero_for_text() {
        assert_eq!(rough_token_estimate(""), 0);
        assert_eq!(rough_token_estimate("a"), 1);
        assert_eq!(rough_token_estimate("abcd"), 1);
        assert_eq!(rough_token_estimate("abcde"), 2);
        assert_eq!(rough_token_estimate("가나다라마"), 2);
    }

    #[test]
    fn keywords_are_deduplicated_case_insensitively_and_capped() {
        assert_eq!(
            extract_keywords("Rust rust 검색 엔진 a", 12),
            vec!["Rust", "검색", "엔진"]
        );
        assert!(extract_keywords("   ", 12).is_empty());
        assert_eq!(extract_keywords("aa bb cc", 2), vec!["aa", "bb"]);
    }

    #[test]
    fn the_budget_refuses_a_fat_turn_and_a_spent_session() {
        let budget = TokenBudget {
            max_tokens_per_turn: 10,
            max_tokens_per_session: 20,
            session_used: 0,
        };
        assert_eq!(budget.check_turn(5), None);
        assert!(budget
            .check_turn(11)
            .unwrap()
            .contains("exceed per-turn limit 10"));
        let spent = TokenBudget {
            session_used: 18,
            ..budget.clone()
        };
        assert!(spent
            .check_turn(5)
            .unwrap()
            .contains("session budget would exceed 20"));
        let mut budget = budget;
        budget.record(-4);
        assert_eq!(budget.session_used, 0);
        budget.record(6);
        assert_eq!(budget.snapshot()["session_remaining"], 14);
    }

    #[test]
    fn budgets_are_process_local_and_keyed_by_scope() {
        let key = scope_key(Some("owner@x"), Some("team"));
        assert_eq!(key, "owner@x|team");
        assert_eq!(scope_key(None, None), "anon|global");
        reset_budget(&key);
        assert_eq!(budget_for(&key).session_used, 0);
        assert_eq!(record_budget(&key, 7).session_used, 7);
        assert_eq!(budget_for(&key).session_used, 7);
        reset_budget(&key);
        assert_eq!(budget_for(&key).session_used, 0);
        reset_budget("");
        assert_eq!(record_budget("", 1).session_used, 1);
        reset_budget("global");
        assert_eq!(budget_for("").session_used, 0);
    }

    #[test]
    fn the_egress_event_records_shape_and_never_content() {
        let event = cloud_egress_event(
            &["n1".into()],
            42,
            NetworkMode::CloudAllowed,
            "openai_compatible",
            Some("gpt"),
            Some("owner@x"),
            None,
            "sent",
            None,
            None,
        );
        assert_eq!(event["event"], "cloud_egress");
        assert_eq!(event["node_count"], 1);
        assert_eq!(event["workspace_id"], Value::Null);
        assert!(event.get("detail").is_none());
        assert!(
            !event.to_string().contains("compact"),
            "the payload text is never recorded"
        );
        let refused = cloud_egress_event(
            &[],
            0,
            NetworkMode::LocalOnly,
            "(refused)",
            None,
            None,
            None,
            "refused_token_guard",
            Some("over budget"),
            None,
        );
        assert_eq!(refused["detail"], "over budget");
    }

    #[test]
    fn the_adapter_builds_the_messages_array_python_builds() {
        let messages = OpenAiCompatibleAdapter::messages("sys", "hello", "ctx");
        assert_eq!(messages.as_array().unwrap().len(), 3);
        assert!(messages[1]["content"]
            .as_str()
            .unwrap()
            .starts_with("Local Knowledge Graph context"));
        let bare = OpenAiCompatibleAdapter::messages("sys", "hello", "");
        assert_eq!(bare.as_array().unwrap().len(), 2);
        assert_eq!(bare[1]["role"], "user");
    }

    #[test]
    fn a_chat_completions_delta_yields_its_text() {
        let payload = json!({"choices": [{"delta": {"content": "hi"}}]});
        assert_eq!(OpenAiCompatibleAdapter::delta_text(&payload), "hi");
        assert_eq!(OpenAiCompatibleAdapter::delta_text(&json!({})), "");
        assert_eq!(
            OpenAiCompatibleAdapter::delta_text(&json!({"choices": [{"delta": {}}]})),
            ""
        );
    }

    #[tokio::test]
    async fn an_unconfigured_adapter_refuses_before_it_dials() {
        let adapter = OpenAiCompatibleAdapter::from_env(
            lattice_egress::http_client::HttpClientSpec::new(
                lattice_egress::http_client::HttpPurpose::LocalService,
            )
            .build()
            .expect("client"),
        )
        .with_api_key("");
        assert!(!adapter.configured());
        let mut pieces: Vec<String> = Vec::new();
        let error = adapter
            .stream("s", "u", "c", None, &mut |piece| {
                pieces.push(piece.to_string());
                true
            })
            .await
            .unwrap_err();
        assert!(error.contains("LATTICEAI_CLOUD_API_KEY"));
        assert!(pieces.is_empty());
    }

    #[test]
    fn the_expansion_plan_grounds_the_turn_on_every_sent_node() {
        let result = CloudTurnResult {
            user_message: "질문".into(),
            answer_text: "답변".into(),
            sent_node_ids: vec!["n1".into(), "n2".into()],
            provider: "openai_compatible".into(),
            model: "gpt".into(),
        };
        let plan = plan_kg_expansion(&result);
        assert_eq!(plan.new_nodes.len(), 1);
        assert_eq!(plan.new_edges.len(), 2);
        assert_eq!(plan.conversation_title, "질문");
        assert_eq!(plan.new_edges[0]["type"], "grounded_on");
        assert!(!plan.auto_commit);
        assert_eq!(
            plan.new_nodes[0]["id"],
            plan_kg_expansion(&result).new_nodes[0]["id"]
        );
        let empty = plan_kg_expansion(&CloudTurnResult::default());
        assert_eq!(empty.conversation_title, "Cloud turn");
    }

    #[test]
    fn candidates_are_extracted_by_type_and_deduplicated() {
        let answer =
            "Decision: ship it\n- [ ] write the test\n1. first step\n**개념어**\nDecision: ship it";
        let candidates = extract_candidates(answer, 8);
        let types: Vec<&str> = candidates
            .iter()
            .map(|c| c["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["Decision", "Task", "Task", "Concept"]);
        assert_eq!(candidates[0]["title"], "ship it");
        assert_eq!(candidates[0]["metadata"]["confidence"], 0.55);
        assert!(extract_candidates("nothing structured", 8).is_empty());
        assert_eq!(extract_candidates(answer, 1).len(), 1, "the limit stops it");
    }

    #[test]
    fn the_rich_plan_links_every_candidate_to_the_turn_and_its_sources() {
        let result = CloudTurnResult {
            user_message: "q".into(),
            answer_text: "Decision: ship it".into(),
            sent_node_ids: vec!["n1".into()],
            ..Default::default()
        };
        let plan = plan_kg_expansion_rich(&result);
        assert_eq!(plan.new_nodes.len(), 2);
        assert_eq!(plan.provenance["candidate_count"], 1);
        assert_eq!(plan.provenance["extraction"], "heuristic_v1");
        assert_eq!(plan.new_edges.len(), 3);
        let turn = plan.new_nodes[0]["id"].as_str().unwrap().to_string();
        assert_eq!(plan.new_nodes[1]["id"], format!("{turn}:cand:0"));
        assert_eq!(plan.to_value()["new_edges"].as_array().unwrap().len(), 3);
    }

    struct RecordingReview {
        fail: bool,
        items: std::sync::Mutex<Vec<Value>>,
    }

    impl ReviewSink for RecordingReview {
        fn create(&self, item: &Value) -> Result<String, String> {
            self.items.lock().unwrap().push(item.clone());
            if self.fail {
                Err("queue is full".into())
            } else {
                Ok("review-1".into())
            }
        }
    }

    #[test]
    fn ingestion_stages_for_review_and_refuses_to_write_the_graph() {
        let plan = plan_kg_expansion(&CloudTurnResult {
            user_message: "q".into(),
            answer_text: "a".into(),
            sent_node_ids: vec!["n1".into()],
            ..Default::default()
        });
        let unbound = ingest_expansion(&plan, None, None, None);
        assert_eq!(unbound["status"], "staged");
        assert_eq!(unbound["reason"], "no store or review_queue bound");

        let sink = RecordingReview {
            fail: false,
            items: std::sync::Mutex::new(Vec::new()),
        };
        let staged = ingest_expansion(&plan, Some(&sink), Some("owner@x"), Some("team"));
        assert_eq!(staged["status"], "queued_for_review");
        assert_eq!(staged["review_item_id"], "review-1");
        let items = sink.items.lock().unwrap();
        assert_eq!(items[0]["kind"], "kg_cloud_expansion");
        assert_eq!(items[0]["provenance"]["source"], "hybrid_cloud");
        assert!(items[0]["summary"]
            .as_str()
            .unwrap()
            .contains("auto_commit=False"));

        let failing = RecordingReview {
            fail: true,
            items: std::sync::Mutex::new(Vec::new()),
        };
        let errored = ingest_expansion(&plan, Some(&failing), None, None);
        assert_eq!(errored["status"], "staged");
        assert_eq!(errored["review_error"], "queue is full");

        let mut committing = plan.clone();
        committing.auto_commit = true;
        let refused = ingest_expansion(&committing, None, None, None);
        assert!(refused["write_error"]
            .as_str()
            .unwrap()
            .contains("GRAPH_MUTATION_OPS"));
        assert_eq!(refused["written_nodes"], 0);
    }
}
