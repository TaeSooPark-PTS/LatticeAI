use super::*;
use serde_json::json;

fn section(name: &'static str, content: &str) -> Section {
    Section {
        name,
        source: "memory",
        content: content.to_string(),
        provenance: Vec::new(),
        truncated: false,
    }
}

#[test]
fn the_fetch_limit_follows_the_configured_rerank_candidate_count() {
    let configured = |raw: &'static str| {
        crate::rerank::RerankConfig::from_lookup(move |key| {
            (key == crate::rerank::RERANK_CANDIDATES_ENV).then(|| raw.to_string())
        })
    };
    assert_eq!(fetch_limit_for(5, &configured("40")), 40);
    assert_eq!(fetch_limit_for(5, &configured("64")), 64);
    assert_eq!(fetch_limit_for(5, &configured("500")), 64);
    assert_eq!(fetch_limit_for(80, &configured("40")), 80);
    assert_eq!(
        fetch_limit_for(5, &crate::rerank::RerankConfig::default()),
        crate::rerank::DEFAULT_RERANK_CANDIDATES as i64
    );
}

#[test]
fn approx_tokens_rounds_up_on_characters() {
    assert_eq!(approx_tokens(""), 0);
    assert_eq!(approx_tokens("a"), 1);
    assert_eq!(approx_tokens("abcd"), 1);
    assert_eq!(approx_tokens("abcde"), 2);
    assert_eq!(approx_tokens("회의록"), 1);
}

#[test]
fn the_budget_trims_from_the_end_and_re_measures() {
    let mut sections = vec![
        section("first", &"a".repeat(40)),
        section("second", &"b".repeat(40)),
        section("third", &"c".repeat(40)),
    ];
    apply_budget_with(&mut sections, 12, false);
    assert_eq!(sections[0].content.len(), 40);
    assert!(!sections[0].truncated);
    assert_eq!(
        sections[1].content.len(),
        8,
        "cut to the remaining 2 tokens"
    );
    assert!(sections[1].truncated);
    assert_eq!(sections[2].content, "", "no budget left at all");
    assert!(sections[2].truncated);
    let used: usize = sections.iter().map(Section::approx_tokens).sum();
    assert_eq!(used, 12, "a trimmed section costs exactly what it kept");
}

#[test]
fn a_budget_below_one_still_admits_one_token() {
    let mut sections = vec![section("first", "abcdefgh")];
    apply_budget_with(&mut sections, 0, false);
    assert_eq!(sections[0].content, "abcd");
    assert!(sections[0].truncated);
    let mut korean = vec![section("first", "회의 결정 사항입니다")];
    apply_budget_with(&mut korean, 1, false);
    assert_eq!(
        korean[0].content.chars().count(),
        4,
        "characters, not bytes"
    );
}

#[test]
fn the_text_names_each_block_and_skips_blank_ones() {
    let sections = vec![
        section("User memories", "  - one  "),
        section("Knowledge", "   "),
        section("Garden notes", "note"),
    ];
    assert_eq!(
        assembled_text(&sections),
        "[User memories]\n- one\n\n[Garden notes]\nnote"
    );
    assert!(assembled_text(&[]).is_empty());
}

#[test]
fn memories_keep_workspace_rows_only() {
    let payload = json!({"results": [
        {"id": "m1", "kind": "preference", "snippet": "한국어로", "score": 0.9,
         "source": "workspace"},
        {"id": "m2", "kind": null, "snippet": "", "score": 0.0, "source": "workspace"},
        {"id": "m3", "kind": "decision", "snippet": "dropped", "source": "personal"},
    ]});
    let built = memories_section(&payload, 5);
    assert_eq!(built.content, "- (preference) 한국어로\n- (memory) ");
    assert_eq!(built.provenance.len(), 2);
    assert_eq!(built.provenance[1]["kind"], Value::Null);
    assert_eq!(built.provenance[1]["score"], json!(0.0));
    assert_eq!(memories_section(&payload, 1).provenance.len(), 1);
    assert!(memories_section(&json!({}), 5).content.is_empty());
}

#[test]
fn artifacts_drop_pathless_and_non_dict_rows_and_stop_at_ten() {
    let mut rows = vec![
        json!({"path": "a.md", "at": "2026-01-01", "run_id": "r1"}),
        json!({"path": "b.md"}),
        json!({"path": ""}),
        json!("not-a-dict"),
    ];
    for index in 0..12 {
        rows.push(json!({"path": format!("f{index}.md")}));
    }
    let built = artifacts_section(&Value::Array(rows));
    assert_eq!(built.content.lines().count(), 10);
    assert!(built.content.starts_with("- a.md (2026-01-01)\n- b.md\n"));
    assert_eq!(built.provenance[1]["run_id"], Value::Null);
    assert!(artifacts_section(&json!({})).content.is_empty());
}

#[test]
fn knowledge_lines_fall_back_from_title_to_id_to_item() {
    let payload = json!({"matches": [
        {"id": "n1", "title": "Title", "summary": "Body", "score": 0.5,
         "sources": ["keyword"]},
        {"id": "n2", "summary": "", "snippet": "from snippet"},
        {"summary": ""},
    ]});
    let built = knowledge_section(&payload, 5, &BTreeMap::new(), false);
    assert_eq!(built.content, "- Title: Body\n- n2: from snippet\n- item");
    assert_eq!(built.provenance[2]["id"], Value::Null);
    assert_eq!(built.provenance[0]["sources"], json!(["keyword"]));
    assert_eq!(
        knowledge_section(&payload, 1, &BTreeMap::new(), false).content,
        "- Title: Body"
    );
    let long = json!({"matches": [{"id": "x", "summary": "가".repeat(500)}]});
    assert_eq!(
        knowledge_section(&long, 5, &BTreeMap::new(), false)
            .content
            .chars()
            .count(),
        400 + "- x: ".len()
    );
}

#[test]
fn an_absent_seam_is_an_absent_section() {
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("g.sqlite")).unwrap();
    conn.execute_batch(
        "CREATE TABLE conversation_messages(id INTEGER PRIMARY KEY AUTOINCREMENT,
           conversation_id TEXT, role TEXT, content TEXT, user_email TEXT,
           user_nickname TEXT, source TEXT, timestamp TEXT,
           metadata_json TEXT NOT NULL DEFAULT '{}', workspace_id TEXT,
           organization_id TEXT);
         CREATE TABLE nodes_v2(id TEXT PRIMARY KEY, workspace_id TEXT);",
    )
    .unwrap();
    let model = LocalEmbeddingModel::new(384);
    let request = ContextRequest {
        query: "anything".into(),
        budget: 2000,
        memory_limit: 5,
        knowledge_limit: 5,
        notes: Some("   ".into()),
        ..Default::default()
    };
    let out = assemble_context(&conn, &model, &request).unwrap();
    assert_eq!(out["text"], "");
    assert_eq!(out["approx_tokens"], 0);
    assert_eq!(out["trace"]["sections"], json!([]));
    assert_eq!(out["trace"]["budget_approx_tokens"], 2000);
    assert!(format!("{request:?}").contains("knowledge_limit"));
    assert!(format!("{:?}", RecentRequest::default()).contains("limit"));
}

fn knowledge_graph() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("g.sqlite")).unwrap();
    conn.execute_batch(
        "CREATE TABLE nodes(id TEXT PRIMARY KEY, type TEXT, title TEXT, summary TEXT,
                            metadata_json TEXT, updated_at TEXT);
         CREATE TABLE edges(id TEXT PRIMARY KEY, from_node TEXT, to_node TEXT, type TEXT,
                            weight REAL, metadata_json TEXT, created_at TEXT);
         CREATE TABLE nodes_v2(id TEXT PRIMARY KEY, workspace_id TEXT);
         CREATE TABLE chunks(id TEXT PRIMARY KEY, source_node TEXT, text TEXT, metadata_json TEXT);
         CREATE TABLE vector_embeddings(item_id TEXT PRIMARY KEY, item_type TEXT,
                                        source_node TEXT, embedding BLOB, embedding_dim INTEGER,
                                        embedding_model TEXT, metadata_json TEXT,
                                        indexed_at TEXT);
         INSERT INTO nodes VALUES
           ('note','Document','Phoenix launch notes','the phoenix plan','{}','2026-08-11T09:00:00'),
           ('team','Document','Acme only','secret','{}','2026-08-11T09:00:00');
         INSERT INTO nodes_v2 VALUES ('note', NULL), ('team', 'acme');",
    )
    .unwrap();
    (dir, conn)
}

fn match_ids(out: &Value) -> Vec<String> {
    out["trace"]["sections"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|section| section["source"] == "knowledge")
        .and_then(|section| section["provenance"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("id").and_then(Value::as_str).map(str::to_string))
        .collect()
}

#[test]
fn knowledge_assembly_treats_null_workspace_as_personal() {
    let (_dir, conn) = knowledge_graph();
    let model = LocalEmbeddingModel::new(384);
    let personal = assemble_context(
        &conn,
        &model,
        &ContextRequest {
            query: "phoenix".into(),
            budget: 2000,
            knowledge_limit: 5,
            knowledge: true,
            workspace_id: Some("personal".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(match_ids(&personal), vec!["note".to_string()]);
    let named = assemble_context(
        &conn,
        &model,
        &ContextRequest {
            query: "phoenix".into(),
            budget: 2000,
            knowledge_limit: 5,
            knowledge: true,
            workspace_id: Some("acme".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        match_ids(&named).is_empty(),
        "a named workspace must not see the unstamped node"
    );
    let stamped = assemble_context(
        &conn,
        &model,
        &ContextRequest {
            query: "secret".into(),
            budget: 2000,
            knowledge_limit: 5,
            knowledge: true,
            workspace_id: Some("acme".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(match_ids(&stamped), vec!["team".to_string()]);
}

#[test]
fn a_prepared_knowledge_payload_replaces_the_inline_search_in_its_order() {
    let (_dir, conn) = knowledge_graph();
    let model = LocalEmbeddingModel::new(384);
    let mut request = ContextRequest {
        query: "phoenix".into(),
        budget: 2000,
        knowledge_limit: 5,
        knowledge: true,
        ..Default::default()
    };
    let searched = knowledge_search(&conn, &model, &request).unwrap();
    assert_eq!(searched["matches"][0]["id"], json!("note"));
    request.knowledge_payload = Some(json!({"matches": [
        {"id": "reranked", "title": "Promoted", "summary": "cross-encoder pick"},
        {"id": "note", "title": "Phoenix launch notes", "summary": "the phoenix plan"},
    ]}));
    let out = assemble_context(&conn, &model, &request).unwrap();
    assert_eq!(
        match_ids(&out),
        vec!["reranked".to_string(), "note".to_string()]
    );
    assert!(out["text"]
        .as_str()
        .unwrap()
        .contains("Promoted: cross-encoder pick"));
}

#[test]
fn evidence_labels_and_rules_appear_only_when_annotating() {
    let payload = json!({"matches": [
        {"id": "n1", "title": "New", "summary": "port 2", "updated_at": "2026-08-01T00:00:00",
         "temporal": {"status": "active"}},
        {"id": "n0", "title": "Old", "summary": "port 1", "status": "superseded"},
    ]});
    let plain = knowledge_section(&payload, 5, &BTreeMap::new(), false);
    assert_eq!(plain.content, "- New: port 2\n- Old: port 1");
    let labelled = knowledge_section(&payload, 5, &BTreeMap::new(), true);
    assert_eq!(
        labelled.content,
        format!(
            "{EVIDENCE_RULES}\n- [updated: 2026-08-01T00:00:00 | status: active] New: port 2\n- [updated: unknown | status: superseded] Old: port 1"
        )
    );
    assert!(knowledge_section(&json!({}), 5, &BTreeMap::new(), true)
        .content
        .is_empty());
}

#[test]
fn sub_query_matches_merge_by_id_with_a_discount() {
    let mut primary = json!({"matches": [{"id": "a", "score": 0.5, "rank": 1}]});
    let other = json!({"matches": [
        {"id": "a", "score": 0.4, "rank": 1},
        {"id": "b", "score": 1.0, "rank": 2},
    ]});
    merge_query_matches(&mut primary, vec![other], 5);
    assert_eq!(primary["matches"][0]["id"], json!("b"));
    assert_eq!(primary["matches"][0]["score"], json!(0.9));
    assert_eq!(primary["matches"][0]["rank"], json!(1));
    assert_eq!(primary["matches"][1]["score"], json!(0.5));
    assert_eq!(primary["matches"].as_array().map(Vec::len), Some(2));
}

fn hybrid_prompt(matches: Value, budget: i64, query: &str) -> Value {
    let conn = Connection::open_in_memory().unwrap();
    let request = ContextRequest {
        query: query.into(),
        budget,
        knowledge: true,
        knowledge_limit: 8,
        knowledge_payload: Some(json!({"matches":matches})),
        annotate_temporal: true,
        density_aware: true,
        ..Default::default()
    };
    assemble_context(&conn, &LocalEmbeddingModel::default(), &request).unwrap()
}

#[test]
fn hybrid_retains_answer_spans_in_both_comparison_sources() {
    let mut hits = 0;
    let mut cases = 0;
    for (query, filler, term) in [
        (
            "오로라와 은하의 복구시간 비교",
            "배경 설명 문구입니다. ",
            "복구시간",
        ),
        (
            "compare recovery for Aurora and Galaxy",
            "ordinary background text. ",
            "recovery",
        ),
    ] {
        for budget in [260, 512, 2048] {
            let matches = json!([
                {"id":"a","title":"Aurora","summary":format!("{} {term} A=173 {}",filler.repeat(220),filler.repeat(80))},
                {"id":"b","title":"Galaxy","summary":format!("{} {term} B=265",filler.repeat(240))},
            ]);
            let out = hybrid_prompt(matches, budget, query);
            let text = out["text"].as_str().unwrap();
            hits += ["A=173", "B=265"]
                .iter()
                .filter(|mark| text.contains(**mark))
                .count();
            cases += 2;
            assert!(estimate_tokens(text) <= budget as usize);
        }
    }
    assert_eq!(hits, cases, "retained {hits}/{cases} answer spans");
}

#[test]
fn hybrid_includes_a_directed_link_only_when_both_sources_survive() {
    let link = json!({"relationship":{"id":"e1","type":"MAINTAINS","from":"a","to":"b"}});
    let a = json!({"id":"a","title":"Alex","summary":"operator","graph_context":[link,{"relationship":{"id":"e2","type":"HIDDEN","from":"a","to":"secret"}}]});
    let b = json!({"id":"b","title":"Atlas","summary":"service","graph_context":[link]});
    let out = hybrid_prompt(json!([a, b]), 500, "Who maintains Atlas?");
    let text = out["text"].as_str().unwrap();
    assert_eq!(
        text.matches("Alex --MAINTAINS--> Atlas").count(),
        1,
        "{text}"
    );
    assert!(!text.contains("HIDDEN"));
    assert!(
        !hybrid_prompt(json!([a]), 500, "Who maintains Atlas?")["text"]
            .as_str()
            .unwrap()
            .contains("MAINTAINS")
    );
}

#[test]
fn hybrid_never_cites_material_outside_the_context_window() {
    let out = hybrid_prompt(
        json!([{"id":"a","summary":"large".repeat(1000)},{"id":"b","summary":"second"}]),
        32,
        "second",
    );
    let text = out["text"].as_str().unwrap();
    assert!(estimate_tokens(text) <= 32);
    assert!(!text.ends_with("status"));
    assert!(out["trace"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .all(|section| section["provenance"].as_array().unwrap().is_empty()));
}
