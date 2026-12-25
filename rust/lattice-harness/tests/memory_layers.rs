use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lattice_harness::memory::{MemoryConfig, Proposal, SqliteMemoryStore, DB_FILE_NAME};
use lattice_harness_api::ids::{MemoryId, ModelId, RunId, SessionId};
use lattice_harness_api::memory::{
    Episode, EpisodeStep, MemoryKind, MemoryQuery, MemoryRecord, MemoryStore, MemoryTier,
};

const TASK: &str = "번역 계약서 정리해 줘";

fn store(folder: &tempfile::TempDir) -> SqliteMemoryStore {
    let now = Arc::new(AtomicU64::new(1_000));
    SqliteMemoryStore::open(MemoryConfig::new(folder.path()))
        .unwrap()
        .with_clock(Arc::new(move || now.fetch_add(1, Ordering::SeqCst)))
}

async fn ran(
    memory: &SqliteMemoryStore,
    run: &str,
    task: &str,
    steps: &[&str],
    cause: Option<&str>,
) {
    let steps = steps.iter().enumerate().map(|(index, action)| EpisodeStep {
        index: index as u32,
        action: (*action).into(),
        outcome: "ok".into(),
        success: true,
    });
    let episode = Episode {
        run_id: RunId::new(run),
        session: None,
        task: task.into(),
        success: cause.is_none(),
        steps: steps.collect(),
        failure_signature: cause.map(str::to_string),
        model: ModelId::new("local"),
        tokens: 1,
        cost_usd: 0.0,
        duration_ms: 1,
    };
    memory.record_episode(episode).await.unwrap();
}

async fn note(memory: &SqliteMemoryStore, session: &str, text: &str) {
    let record = MemoryRecord {
        id: MemoryId::new(""),
        tier: MemoryTier::Working,
        kind: MemoryKind::Preference,
        text: text.into(),
        tags: Vec::new(),
        confidence: 0.6,
        verified: false,
        created_ms: 1,
        last_used_ms: 1,
        uses: 0,
        session: Some(SessionId::new(session)),
        source_run: None,
        supersedes: None,
    };
    memory.remember(record).await.unwrap();
}

async fn used_by_runs(memory: &SqliteMemoryStore, text: &str) -> Vec<String> {
    let query = MemoryQuery {
        text: text.into(),
        tiers: vec![MemoryTier::Semantic, MemoryTier::Procedural],
        top_k: 9,
        min_confidence: 0.5,
        verified_only: true,
        session: None,
    };
    let found = memory.recall(query).await.unwrap();
    found.into_iter().map(|record| record.text).collect()
}

fn waiting(memory: &SqliteMemoryStore) -> Vec<(String, String)> {
    let reviews = memory.pending_reviews().unwrap();
    reviews
        .into_iter()
        .map(|review| (review.text, review.reason))
        .collect()
}

#[tokio::test]
async fn what_worked_twice_waits_for_a_person_before_runs_use_it() {
    let folder = tempfile::tempdir().unwrap();
    let memory = store(&folder);
    ran(
        &memory,
        "1",
        TASK,
        &["read_file", "read_file", "write_file"],
        None,
    )
    .await;
    assert!(memory
        .consolidate_layers(0)
        .await
        .unwrap()
        .actions
        .is_empty());
    ran(
        &memory,
        "2",
        "정리해 줘 번역 계약서",
        &["read_file", "write_file"],
        None,
    )
    .await;
    memory.consolidate_layers(0).await.unwrap();
    let text = "‘정리해 줘 번역 계약서’ 작업은 read_file → write_file 순서로 하면 됩니다.";
    assert_eq!(
        waiting(&memory),
        [(text.to_string(), "episodes_succeeded".to_string())]
    );
    assert!(used_by_runs(&memory, TASK).await.is_empty());

    for run in 3..9 {
        ran(
            &memory,
            &run.to_string(),
            TASK,
            &["read_file", "write_file"],
            None,
        )
        .await;
        memory.consolidate_layers(0).await.unwrap();
        assert_eq!(waiting(&memory).len(), 1);
        assert!(
            used_by_runs(&memory, TASK).await.is_empty(),
            "nobody approved it"
        );
    }
    let id = memory.pending_reviews().unwrap()[0].memory_id.clone();
    memory.approve_review(&id).unwrap();
    assert_eq!(used_by_runs(&memory, TASK).await, [text]);
    memory.consolidate_layers(0).await.unwrap();
    assert!(waiting(&memory).is_empty());
}

#[tokio::test]
async fn a_rejected_lesson_never_comes_back_in_another_wording_or_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let memory = store(&folder);
    for run in ["1", "2"] {
        ran(&memory, run, TASK, &["read_file"], None).await;
    }
    memory.consolidate_layers(0).await.unwrap();
    let id = memory.pending_reviews().unwrap()[0].memory_id.clone();
    memory.reject_review(&id).unwrap();
    memory.forget(&id).await.unwrap();
    drop(memory);
    let memory = store(&folder);
    for run in 3..20 {
        let steps = ["read_file", "search", "write_file"];
        ran(&memory, &run.to_string(), TASK, &steps[..1 + run % 3], None).await;
        memory.consolidate_layers(0).await.unwrap();
        assert!(waiting(&memory).is_empty());
    }
}

#[tokio::test]
async fn trouble_and_notes_are_proposed_only_when_they_repeat() {
    let folder = tempfile::tempdir().unwrap();
    let memory = store(&folder);
    ran(
        &memory,
        "1",
        "send the invoice",
        &[],
        Some("no mail account"),
    )
    .await;
    ran(&memory, "2", "send the invoice", &[], Some("timeout")).await;
    note(&memory, "a", "표는 엑셀로 주는 것을 선호한다").await;
    note(&memory, "a", "표는 엑셀로 주는 것을 선호한다").await;
    memory.consolidate_layers(0).await.unwrap();
    assert!(waiting(&memory).is_empty());

    ran(&memory, "3", "send the invoice", &[], Some("timeout")).await;
    note(&memory, "b", "표는 엑셀로 주는 것을 선호한다").await;
    memory.consolidate_layers(0).await.unwrap();
    let mut reasons: Vec<String> = waiting(&memory)
        .into_iter()
        .map(|(_, reason)| reason)
        .collect();
    reasons.sort();
    assert_eq!(reasons, ["episodes_failed", "notes_repeated"]);
}

#[tokio::test]
async fn a_rejection_from_an_earlier_version_still_counts() {
    let folder = tempfile::tempdir().unwrap();
    let proposal = |text: &str, origin: &str| Proposal {
        text: text.into(),
        tier: MemoryTier::Semantic,
        kind: MemoryKind::Fact,
        tags: vec!["screen".into()],
        reason: "screen_repeated",
        origin: origin.into(),
    };
    let memory = store(&folder);
    let id = memory
        .propose(proposal("회의: 매주 화요일", "a"))
        .await
        .unwrap()
        .unwrap();
    assert!(memory
        .propose(proposal("회의: 매주 화요일", "a"))
        .await
        .unwrap()
        .is_none());
    memory.reject_review(&id).unwrap();
    drop(memory);
    let db = rusqlite::Connection::open(folder.path().join(DB_FILE_NAME)).unwrap();
    db.execute_batch("DROP TABLE memory_rejections; ALTER TABLE memory_reviews DROP COLUMN origin")
        .unwrap();
    drop(db);
    let memory = store(&folder);
    memory.forget(&id).await.unwrap();
    assert!(memory
        .propose(proposal("매주 화요일 회의", "b"))
        .await
        .unwrap()
        .is_none());
    assert!(memory
        .propose(proposal("회의: 매주 수요일", "c"))
        .await
        .unwrap()
        .is_some());
}
