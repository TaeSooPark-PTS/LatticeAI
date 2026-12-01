use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lattice_harness_api::ids::{MemoryId, ModelId, RunId, SessionId};
use lattice_harness_api::memory::{
    ConsolidationAction, Consolidator, Episode, EpisodeStep, MemoryKind, MemoryQuery, MemoryRecord,
    MemoryStore, MemoryTier,
};
use lattice_harness_api::ErrorClass;
use lattice_memory::{MemoryConfig, SqliteMemoryStore, DB_FILE_NAME};
use tempfile::TempDir;

fn record(tier: MemoryTier, text: &str, at_ms: u64) -> MemoryRecord {
    MemoryRecord {
        id: MemoryId::new(""),
        tier,
        kind: MemoryKind::Fact,
        text: text.to_string(),
        tags: Vec::new(),
        confidence: 0.6,
        verified: false,
        created_ms: at_ms,
        last_used_ms: at_ms,
        uses: 1,
        session: None,
        source_run: None,
        supersedes: None,
    }
}

fn query(text: &str, tiers: Vec<MemoryTier>, verified_only: bool) -> MemoryQuery {
    MemoryQuery {
        text: text.to_string(),
        tiers,
        top_k: 10,
        min_confidence: 0.0,
        verified_only,
        session: None,
    }
}

fn store_with_clock(dir: &TempDir, now: Arc<AtomicU64>) -> SqliteMemoryStore {
    SqliteMemoryStore::open(MemoryConfig::new(dir.path()))
        .expect("open store")
        .with_clock(Arc::new(move || now.load(Ordering::SeqCst)))
}

fn store(dir: &TempDir) -> SqliteMemoryStore {
    store_with_clock(dir, Arc::new(AtomicU64::new(1_000)))
}

#[tokio::test]
async fn tier_lifecycle_from_working_to_verified_semantic() {
    let dir = TempDir::new().expect("tempdir");
    let memory = store(&dir);
    assert!(dir.path().join(DB_FILE_NAME).is_file());

    let orphan = memory
        .remember(record(MemoryTier::Working, "scratch note", 10))
        .await
        .expect_err("working memory without a session is refused");
    assert_eq!(orphan.class(), ErrorClass::Permanent);

    let session = SessionId::new("s-1");
    let mut working = record(MemoryTier::Working, "current file is main.rs", 10);
    working.session = Some(session.clone());
    let working_id = memory.remember(working).await.expect("working");
    let mut in_session = query("main.rs", vec![MemoryTier::Working], false);
    in_session.session = Some(session.clone());
    assert_eq!(
        memory
            .recall(in_session.clone())
            .await
            .expect("recall")
            .len(),
        1
    );
    let other = query("main.rs", vec![MemoryTier::Working], false);
    assert!(memory.recall(other).await.expect("recall").is_empty());
    assert_eq!(memory.end_session(&session).expect("end"), 1);
    assert!(memory.get(&working_id).expect("get").is_none());
    assert!(memory.recall(in_session).await.expect("recall").is_empty());

    memory
        .record_episode(Episode {
            run_id: RunId::new("run-7"),
            session: None,
            task: "rename the config loader".to_string(),
            success: true,
            steps: vec![EpisodeStep {
                index: 0,
                action: "edit config.rs".to_string(),
                outcome: "ok".to_string(),
                success: true,
            }],
            failure_signature: None,
            model: ModelId::new("local-model"),
            tokens: 120,
            cost_usd: 0.0,
            duration_ms: 900,
        })
        .await
        .expect("episode");
    let episodes = memory
        .recall(query("config loader", vec![MemoryTier::Episodic], false))
        .await
        .expect("recall episodes");
    assert_eq!(episodes.len(), 1);
    assert_eq!(episodes[0].kind, MemoryKind::Trajectory);
    assert!(memory
        .episode(&RunId::new("run-7"))
        .expect("episode")
        .is_some());

    let fact = record(MemoryTier::Semantic, "The build uses cargo workspaces", 20);
    let id = memory.remember(fact).await.expect("semantic");
    let unverified = memory.get(&id).expect("get").expect("stored");
    assert!(!unverified.verified);
    let verified_query = query("cargo build", vec![MemoryTier::Semantic], true);
    assert!(memory
        .recall(verified_query.clone())
        .await
        .expect("recall")
        .is_empty());
    assert_eq!(
        memory
            .recall(query("cargo build", vec![MemoryTier::Semantic], false))
            .await
            .expect("recall")
            .len(),
        1
    );

    memory.touch(vec![id.clone()]).await.expect("touch");
    let report = memory.consolidate(0).await.expect("consolidate");
    assert!(report.actions.contains(&ConsolidationAction::Promote {
        id: id.clone(),
        to: MemoryTier::Semantic,
    }));
    let found = memory.recall(verified_query).await.expect("recall");
    assert_eq!(found.len(), 1);
    assert!(found[0].verified);

    memory.forget(&id).await.expect("forget");
    assert!(memory.get(&id).expect("get").is_none());
    let missing = memory.forget(&id).await.expect_err("already gone");
    assert!(matches!(
        missing,
        lattice_harness_api::HarnessError::NotFound { .. }
    ));
    assert!(memory.touch(vec![id]).await.is_err());
}

#[tokio::test]
async fn duplicate_remember_merges_and_reopen_persists() {
    let dir = TempDir::new().expect("tempdir");
    let first_id;
    {
        let memory = store(&dir);
        first_id = memory
            .remember(record(
                MemoryTier::Procedural,
                "Run   cargo fmt before commit",
                5,
            ))
            .await
            .expect("first");
        let mut again = record(MemoryTier::Procedural, "run cargo fmt BEFORE commit", 9);
        again.tags = vec!["rust".to_string()];
        let second = memory.remember(again).await.expect("second");
        assert_eq!(first_id, second);
    }
    let memory = store(&dir);
    let stored = memory.get(&first_id).expect("get").expect("persisted");
    assert_eq!(stored.uses, 2);
    assert_eq!(stored.last_used_ms, 9);
    assert_eq!(stored.tags, vec!["rust".to_string()]);
}

#[tokio::test]
async fn contradiction_is_quarantined_until_consolidation_supersedes() {
    let dir = TempDir::new().expect("tempdir");
    let memory = store(&dir);
    let mut original = record(MemoryTier::Semantic, "The default port is 8080", 100);
    original.confidence = 0.9;
    let original_id = memory.remember(original).await.expect("original");
    memory.consolidate(0).await.expect("promote original");
    assert!(
        memory
            .get(&original_id)
            .expect("get")
            .expect("row")
            .verified
    );

    let mut incoming = record(MemoryTier::Semantic, "The default port is 9090", 200);
    incoming.confidence = 0.95;
    incoming.supersedes = Some(original_id.clone());
    let incoming_id = memory.remember(incoming).await.expect("incoming");
    let stored = memory.get(&incoming_id).expect("get").expect("row");
    assert!(!stored.verified);
    assert!(stored.supersedes.is_none());
    let quarantined = memory.quarantined().expect("quarantined");
    assert_eq!(quarantined.len(), 1);
    assert_eq!(quarantined[0].conflicts, vec![original_id.clone()]);

    let everything = memory
        .recall(query("default port", Vec::new(), false))
        .await
        .expect("recall");
    assert_eq!(everything.len(), 1);
    assert_eq!(everything[0].id, original_id);

    let report = memory.consolidate(150).await.expect("consolidate");
    assert!(report.actions.iter().any(|action| matches!(
        action,
        ConsolidationAction::Quarantine { id, .. } if id == &incoming_id
    )));
    assert!(!report.actions.iter().any(
        |action| matches!(action, ConsolidationAction::Promote { id, .. } if id == &incoming_id)
    ));
    assert!(
        !memory
            .get(&incoming_id)
            .expect("get")
            .expect("row")
            .verified
    );

    for at in [300, 400] {
        let again = record(MemoryTier::Semantic, "the default port is 9090", at);
        assert_eq!(
            memory.remember(again).await.expect("reinforce"),
            incoming_id
        );
    }
    let report = memory.consolidate(150).await.expect("consolidate");
    assert!(report.actions.contains(&ConsolidationAction::Supersede {
        old: original_id.clone(),
        new_text: "The default port is 9090".to_string(),
    }));
    let verified = memory
        .recall(query("default port", vec![MemoryTier::Semantic], true))
        .await
        .expect("recall");
    assert_eq!(verified.len(), 1);
    assert_eq!(verified[0].id, incoming_id);
    assert_eq!(verified[0].supersedes, Some(original_id));
}

#[tokio::test]
async fn consolidation_is_idempotent_for_the_same_watermark() {
    let dir = TempDir::new().expect("tempdir");
    let memory = store(&dir);
    let mut strong = record(
        MemoryTier::Semantic,
        "Tests live under the tests directory",
        10,
    );
    strong.confidence = 0.9;
    memory.remember(strong).await.expect("strong");
    memory
        .remember(record(
            MemoryTier::Semantic,
            "Always use tabs for indentation",
            11,
        ))
        .await
        .expect("tabs");
    memory
        .remember(record(
            MemoryTier::Semantic,
            "Never use tabs for indentation",
            12,
        ))
        .await
        .expect("no tabs");
    let mut weak = record(MemoryTier::Semantic, "maybe the cache is stale", 13);
    weak.confidence = 0.05;
    memory.remember(weak).await.expect("weak");
    memory
        .remember(record(MemoryTier::Procedural, "lint, then test", 14))
        .await
        .expect("procedure a");
    memory
        .remember(record(MemoryTier::Procedural, "test then lint", 15))
        .await
        .expect("procedure b");

    let first = memory.consolidate(5).await.expect("first");
    let kinds: Vec<&str> = first
        .actions
        .iter()
        .map(|action| match action {
            ConsolidationAction::Promote { .. } => "promote",
            ConsolidationAction::Merge { .. } => "merge",
            ConsolidationAction::Supersede { .. } => "supersede",
            ConsolidationAction::Expire { .. } => "expire",
            ConsolidationAction::Quarantine { .. } => "quarantine",
        })
        .collect();
    assert!(kinds.contains(&"promote"));
    assert!(kinds.contains(&"merge"));
    assert!(kinds.contains(&"expire"));
    assert!(kinds.contains(&"quarantine"));
    let after_first = memory.snapshot().expect("snapshot");

    let second = memory.consolidate(5).await.expect("second");
    assert!(second.actions.is_empty(), "{:?}", second.actions);
    assert_eq!(memory.snapshot().expect("snapshot"), after_first);
}

#[tokio::test]
async fn ordering_uses_record_time_and_touch_never_rewinds() {
    let dir = TempDir::new().expect("tempdir");
    let now = Arc::new(AtomicU64::new(50));
    let memory = store_with_clock(&dir, Arc::clone(&now));
    let newer = memory
        .remember(record(MemoryTier::Episodic, "deploy log alpha", 900))
        .await
        .expect("newer");
    let older = memory
        .remember(record(MemoryTier::Episodic, "deploy log beta", 300))
        .await
        .expect("older");
    let found = memory
        .recall(query("deploy log", vec![MemoryTier::Episodic], false))
        .await
        .expect("recall");
    assert_eq!(found[0].id, newer);
    assert_eq!(found[1].id, older);
    memory.touch(vec![newer.clone()]).await.expect("touch");
    assert_eq!(
        memory.get(&newer).expect("get").expect("row").last_used_ms,
        900
    );
    now.store(5_000, Ordering::SeqCst);
    memory.touch(vec![older.clone()]).await.expect("touch");
    assert_eq!(
        memory.get(&older).expect("get").expect("row").last_used_ms,
        5_000
    );
}

#[tokio::test]
async fn secrets_are_redacted_and_screenshots_refused() {
    let dir = TempDir::new().expect("tempdir");
    let memory = store(&dir);
    let id = memory
        .remember(record(
            MemoryTier::Semantic,
            "The staging api_key=abcd1234 and token ghp_abcdefghijklmnopqrstuvwxyz",
            1,
        ))
        .await
        .expect("remember");
    let stored = memory.get(&id).expect("get").expect("row");
    assert!(!stored.text.contains("abcd1234"));
    assert!(!stored.text.contains("ghp_abc"));
    let refused = memory
        .remember(record(
            MemoryTier::Episodic,
            "screen data:image/png;base64,iVBORw0KGgo=",
            2,
        ))
        .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn verified_only_recall_never_returns_unverified_rows() {
    let dir = TempDir::new().expect("tempdir");
    let memory = store(&dir);
    for (index, text) in ["alpha rule one", "alpha rule two", "alpha rule three"]
        .iter()
        .enumerate()
    {
        let mut entry = record(MemoryTier::Procedural, text, index as u64);
        entry.verified = true;
        entry.confidence = 0.2;
        memory.remember(entry).await.expect("remember");
    }
    let found = memory
        .recall(query("alpha", Vec::new(), true))
        .await
        .expect("recall");
    assert!(found.is_empty());
}
