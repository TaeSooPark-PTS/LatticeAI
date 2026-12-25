use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::runtime::epoch::{self, ScopedKey};
use lattice_base::store::{open_read_only, Store};
use lattice_graph_store::cag::{CagStore, NewAnswer, ANSWER_CAPACITY, ANSWER_TTL_MS};
use lattice_graph_store::graph_write::{serve_lineage, GraphWriter, SystemClock};
use lattice_graph_store::withdrawals::{follow, holds};
use lattice_graph_store::{prune_outbox, regenerate_lineage, retire_withdrawn};
use lattice_store_api::answers::AnswerFence;
use lattice_store_api::graph::NodeSpec;
use rusqlite::Connection;

const NOW: i64 = 1_800_000_000_000;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Rig {
    dir: tempfile::TempDir,
    writer: GraphWriter,
    cag: CagStore,
}

fn writer_at(path: &Path) -> GraphWriter {
    GraphWriter::with_parts(
        Arc::new(Store::open(path).unwrap()),
        path.with_extension("blobs"),
        LocalEmbeddingModel::new(384),
        Arc::new(SystemClock),
    )
    .unwrap()
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let writer = writer_at(&dir.path().join("graph.sqlite"));
        let cag = CagStore::open(&dir.path().join("cag.sqlite")).unwrap();
        let rig = Self { dir, writer, cag };
        rig.add("a", "w1");
        rig.add("b", "w2");
        rig
    }

    fn graph(&self) -> Connection {
        open_read_only(&self.dir.path().join("graph.sqlite")).unwrap()
    }

    fn add(&self, id: &str, workspace: &str) {
        self.writer
            .upsert_nodes(&[NodeSpec {
                id: id.into(),
                node_type: "Document".into(),
                title: id.into(),
                workspace_id: Some(workspace.into()),
                ..NodeSpec::default()
            }])
            .unwrap();
    }

    fn follow(&self) -> AnswerFence {
        self.cag.follow(&self.graph()).unwrap().unwrap()
    }

    fn keep(&self, fence: &AnswerFence, bucket: &str, workspace: Option<&str>, at: i64) -> bool {
        let answer = NewAnswer {
            bucket,
            workspace,
            reader: Some("ann"),
            question: "예산은?",
            answer: "120만 원",
            model_id: "m",
            vector: &[0.5, -1.0],
        };
        self.cag.keep(fence, &answer, at).unwrap()
    }

    fn holds(&self, bucket: &str) -> bool {
        !self
            .cag
            .answers(&self.follow(), bucket, NOW)
            .unwrap()
            .is_empty()
    }

    fn keep_all(&self) {
        let fence = self.follow();
        for (bucket, workspace) in [("one", Some("w1")), ("two", Some("w2")), ("any", None)] {
            assert!(self.keep(&fence, bucket, workspace, NOW));
        }
    }

    fn held(&self) -> [bool; 3] {
        ["one", "two", "any"].map(|bucket| self.holds(bucket))
    }
}

#[test]
fn a_kept_answer_comes_back_as_it_was() {
    let _turn = turn();
    let rig = Rig::new();
    rig.keep_all();
    let kept = rig.cag.answers(&rig.follow(), "one", NOW).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (kept[0].question.as_str(), kept[0].answer.as_str()),
        ("예산은?", "120만 원")
    );
    assert_eq!(kept[0].vector, [0.5, -1.0]);
    assert!(rig
        .cag
        .answers(&rig.follow(), "other", NOW)
        .unwrap()
        .is_empty());
}

#[test]
fn deleting_a_document_ends_the_answers_of_its_workspace_only() {
    let _turn = turn();
    let rig = Rig::new();
    rig.keep_all();
    rig.add("c", "w1");
    assert_eq!(rig.held(), [true, true, true]);
    assert!(rig.writer.delete_node("a").unwrap());
    assert_eq!(rig.held(), [false, true, false]);
    rig.keep_all();
    assert_eq!(rig.held(), [true, true, true]);
}

#[test]
fn changing_who_may_see_a_document_ends_the_answers_of_its_workspace() {
    let _turn = turn();
    let rig = Rig::new();
    let changes: [&dyn Fn(); 3] = [
        &|| {
            rig.writer.set_node_sensitivity("a", true, None).unwrap();
        },
        &|| {
            rig.writer
                .write_txn(|txn| {
                    Ok(txn.execute_batch("UPDATE nodes_v2 SET visibility='private' WHERE id='a'")?)
                })
                .unwrap();
        },
        &|| {
            rig.writer
                .write_txn(|txn| {
                    Ok(txn.execute_batch("UPDATE nodes_v2 SET owner_id='bob' WHERE id='a'")?)
                })
                .unwrap();
        },
    ];
    for change in changes {
        rig.keep_all();
        change();
        assert_eq!(rig.held(), [false, true, false]);
    }
}

#[test]
fn an_answer_read_before_a_withdrawal_is_refused_after_it_and_swept_when_kept_before_it() {
    let _turn = turn();
    let rig = Rig::new();
    let fence = rig.follow();
    assert!(rig.keep(&fence, "early", Some("w1"), NOW));
    rig.writer.delete_node("a").unwrap();
    rig.follow();
    assert!(!rig.keep(&fence, "one", Some("w1"), NOW));
    assert!(!rig.keep(&fence, "any", None, NOW));
    assert!(rig.keep(&fence, "two", Some("w2"), NOW));
    assert!(!rig.holds("early"));
    assert!(rig.holds("two"));
    assert_eq!(rig.cag.sweep(NOW).unwrap(), 1);
}

#[test]
fn another_graph_or_a_gap_in_the_log_or_new_access_rules_end_everything() {
    let _turn = turn();
    let rig = Rig::new();
    rig.keep_all();
    let old = rig.follow();
    epoch::advance_policy();
    assert_eq!(rig.held(), [false; 3]);
    assert!(!rig.keep(&old, "one", Some("w1"), NOW));

    rig.keep_all();
    rig.add("c", "w1");
    rig.add("d", "w1");
    rig.writer
        .write_txn(|txn| prune_outbox(txn, u64::MAX))
        .unwrap();
    rig.add("e", "w1");
    assert_eq!(rig.held(), [false; 3]);

    rig.keep_all();
    let old = rig.follow();
    rig.writer.write_txn(|txn| regenerate_lineage(txn)).unwrap();
    assert_eq!(rig.held(), [false; 3]);
    assert!(!rig.keep(&old, "one", Some("w1"), NOW));
}

#[test]
fn withdrawals_made_while_the_store_was_closed_are_caught_up() {
    let _turn = turn();
    let mut rig = Rig::new();
    rig.keep_all();
    rig.cag = CagStore::open(&rig.dir.path().join("other.sqlite")).unwrap();
    rig.writer.delete_node("a").unwrap();
    rig.cag = CagStore::open(&rig.dir.path().join("cag.sqlite")).unwrap();
    assert_eq!(rig.held(), [false, true, false]);
}

#[test]
fn a_damaged_file_is_started_anew() {
    let _turn = turn();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cag.sqlite");
    std::fs::write(&path, vec![7_u8; 8192]).unwrap();
    let cag = CagStore::open(&path).unwrap();
    let writer = writer_at(&dir.path().join("graph.sqlite"));
    let fence = writer
        .store()
        .with_read_conn(|conn| cag.follow(conn))
        .unwrap()
        .unwrap();
    assert!(cag.answers(&fence, "one", NOW).unwrap().is_empty());
}

#[test]
fn answers_expire_after_a_week_and_the_unused_ones_make_room() {
    let _turn = turn();
    let rig = Rig::new();
    let fence = rig.follow();
    assert!(rig.keep(&fence, "old", Some("w1"), NOW - ANSWER_TTL_MS));
    assert!(rig.keep(&fence, "young", Some("w1"), NOW - ANSWER_TTL_MS + 1));
    assert!(!rig.holds("old"));
    assert!(rig.holds("young"));
    let young = rig.cag.answers(&fence, "young", NOW).unwrap()[0].id;
    rig.cag.used(young, NOW).unwrap();
    for number in 0..ANSWER_CAPACITY {
        assert!(rig.keep(&fence, &format!("n{number}"), Some("w1"), NOW - 1));
    }
    assert!(rig.holds("young"));
    assert!(!rig.holds("n0"));
    assert!(rig.holds("n1"));
    assert_eq!(rig.cag.forget(Some("bob")).unwrap(), 0);
    assert_eq!(
        rig.cag.forget(Some("Ann")).unwrap(),
        usize::try_from(ANSWER_CAPACITY).unwrap()
    );
    assert_eq!(rig.cag.forget(None).unwrap(), 0);
}

#[test]
fn a_withdrawal_ends_the_prompts_of_its_workspace_when_the_write_returns() {
    let _turn = turn();
    let rig = Rig::new();
    let of = |workspace: &str| ScopedKey::new(workspace, &["ann", "prefix"]);
    let (one, two, unnamed) = (of("w1"), of("w2"), of("personal"));
    rig.add("c", "w1");
    assert!([&one, &two, &unnamed].iter().all(|key| key.is_current()));
    rig.writer.delete_node("a").unwrap();
    assert!(!one.is_current() && !unnamed.is_current());
    assert!(two.is_current());
}

#[test]
fn a_withdrawal_by_another_process_is_seen_at_the_next_turn() {
    let _turn = turn();
    let rig = Rig::new();
    retire_withdrawn(&rig.graph()).unwrap();
    let key = ScopedKey::new("w1", &["ann", "prefix"]);
    let mut other = Connection::open(rig.dir.path().join("graph.sqlite")).unwrap();
    lattice_graph_store::graph_write::seal::register_graph_writer_functions(&mut other).unwrap();
    other
        .execute("DELETE FROM nodes_v2 WHERE id='a'", [])
        .unwrap();
    assert!(key.is_current());
    retire_withdrawn(&rig.graph()).unwrap();
    assert!(!key.is_current());
}

#[test]
fn a_graph_served_for_the_first_time_ends_the_prompts_of_the_one_before() {
    let _turn = turn();
    let rig = Rig::new();
    let key = ScopedKey::new("w1", &["ann", "prefix"]);
    rig.writer.write_txn(|txn| regenerate_lineage(txn)).unwrap();
    serve_lineage(&rig.graph()).unwrap();
    assert!(!key.is_current());
}

#[test]
fn a_kept_prompt_holds_until_something_of_its_workspace_is_withdrawn() {
    let _turn = turn();
    let rig = Rig::new();
    let kept = follow(&rig.graph()).unwrap().unwrap();
    let may_be_used =
        |workspace: &str| holds(&rig.graph(), kept, epoch::workspace_tag(workspace)).unwrap();
    rig.add("c", "w1");
    assert!(may_be_used("w1") && may_be_used("w2") && may_be_used("personal"));
    rig.writer.delete_node("a").unwrap();
    assert!(!may_be_used("w1") && may_be_used("w2") && !may_be_used("personal"));
    let later = follow(&rig.graph()).unwrap().unwrap();
    assert!(holds(&rig.graph(), later, epoch::workspace_tag("w1")).unwrap());
    rig.writer.write_txn(|txn| regenerate_lineage(txn)).unwrap();
    assert!(!holds(&rig.graph(), later, epoch::workspace_tag("w2")).unwrap());
}
