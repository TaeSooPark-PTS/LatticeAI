use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::runtime::epoch::{self, ScopedKey};
use lattice_base::store::{open_read_only, Store};
use lattice_graph_store::cag::{
    CagStore, NewAnswer, ANSWER_CAPACITY, ANSWER_TTL_MS, REMEMBERED_RECORDS,
};
use lattice_graph_store::graph_write::seal::NAMED_RECORDS;
use lattice_graph_store::graph_write::{serve_lineage, GraphWriter, SystemClock};
use lattice_graph_store::withdrawals::{follow, holds};
use lattice_graph_store::{prune_outbox, regenerate_lineage, retire_withdrawn};
use lattice_store_api::answers::{AnswerFence, AnswerSlot};
use lattice_store_api::graph::NodeSpec;
use rusqlite::Connection;

const NOW: i64 = 1_800_000_000_000;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn slot(name: &'static str, records: Option<&[&str]>) -> AnswerSlot {
    AnswerSlot {
        name,
        records: records.map(|ids| ids.iter().map(|id| (*id).to_string()).collect()),
    }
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
        self.keep_from(fence, bucket, workspace, &[slot("knowledge", None)], at)
    }

    fn keep_from(
        &self,
        fence: &AnswerFence,
        bucket: &str,
        workspace: Option<&str>,
        slots: &[AnswerSlot],
        at: i64,
    ) -> bool {
        let answer = NewAnswer {
            bucket,
            workspace,
            reader: Some("ann"),
            slots,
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
fn a_withdrawal_ends_only_the_answers_with_a_slot_that_held_the_record() {
    let _turn = turn();
    let rig = Rig::new();
    for id in ["c", "d", "e"] {
        rig.add(id, "w1");
    }
    let fence = rig.follow();
    let kept: [(&str, Option<&str>, Vec<AnswerSlot>); 5] = [
        ("from a", Some("w1"), vec![slot("knowledge", Some(&["a"]))]),
        (
            "from c and d",
            Some("w1"),
            vec![slot("knowledge", Some(&["c"])), slot("trace", Some(&["d"]))],
        ),
        ("from none", Some("w1"), Vec::new()),
        ("unknown", Some("w1"), vec![slot("knowledge", None)]),
        ("anywhere", None, vec![slot("knowledge", Some(&["b"]))]),
    ];
    for (bucket, workspace, slots) in &kept {
        assert!(rig.keep_from(&fence, bucket, *workspace, slots, NOW));
    }
    let held = || kept.each_ref().map(|(bucket, ..)| rig.holds(bucket));
    assert!(rig.writer.delete_node("e").unwrap());
    assert_eq!(held(), [true, true, true, false, true]);
    assert!(rig.writer.delete_node("d").unwrap());
    assert_eq!(held(), [true, false, true, false, true]);
    rig.writer.set_node_sensitivity("a", true, None).unwrap();
    assert_eq!(held(), [false, false, true, false, true]);
    assert!(rig.writer.delete_node("b").unwrap());
    assert_eq!(held(), [false, false, true, false, false]);
    assert!(!rig.keep_from(&fence, "late", Some("w1"), &kept[0].2, NOW));
    assert!(rig.keep_from(
        &fence,
        "c stays",
        Some("w1"),
        &[slot("knowledge", Some(&["c"]))],
        NOW
    ));
}

#[test]
fn a_withdrawal_that_names_too_many_records_ends_the_whole_workspace() {
    let _turn = turn();
    let rig = Rig::new();
    let many: Vec<String> = (0..=NAMED_RECORDS).map(|n| format!("n{n}")).collect();
    for id in &many {
        rig.add(id, "w1");
    }
    let fence = rig.follow();
    for (bucket, workspace, record) in [("one", "w1", "a"), ("two", "w2", "b")] {
        let slots = [slot("knowledge", Some(&[record]))];
        assert!(rig.keep_from(&fence, bucket, Some(workspace), &slots, NOW));
    }
    rig.writer
        .write_txn(|txn| Ok(txn.execute_batch("DELETE FROM nodes_v2 WHERE id LIKE 'n%'")?))
        .unwrap();
    assert!(!rig.holds("one"));
    assert!(rig.holds("two"));
}

#[test]
fn forgetting_which_records_were_withdrawn_ends_the_answers_written_before() {
    let _turn = turn();
    let rig = Rig::new();
    let fence = rig.follow();
    let from_a = [slot("knowledge", Some(&["a"]))];
    assert!(rig.keep_from(&fence, "early", Some("w1"), &from_a, NOW));
    let batches = REMEMBERED_RECORDS / 50 + 1;
    for batch in 0..batches {
        let sql = format!(
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 49) \
             INSERT INTO nodes_v2(id, type, label, workspace_id, created_at, updated_at) \
             SELECT 'x{batch}-' || i, 'Document', 'x', 'w1', '2026', '2026' FROM n; \
             DELETE FROM nodes_v2 WHERE id LIKE 'x{batch}-%';"
        );
        rig.writer
            .write_txn(|txn| Ok(txn.execute_batch(&sql)?))
            .unwrap();
    }
    assert!(!rig.holds("early"));
    let fence = rig.follow();
    assert!(rig.keep_from(&fence, "later", Some("w1"), &from_a, NOW));
    assert!(rig.holds("later"));
    assert!(rig.writer.delete_node("a").unwrap());
    assert!(!rig.holds("later"));
}

/// Random changes of 40 records in two workspaces, with answers kept in between. An answer may be
/// given only while every record behind it is unchanged, and should be given whenever it is.
#[test]
fn no_stale_answer_is_given_whatever_changes_and_no_other_is_lost() {
    let _turn = turn();
    let rig = Rig::new();
    let mut seed = 0x9e37_79b9_u64;
    let mut roll = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % 1_000_003).unwrap() % bound
    };
    let workspace = |record: usize| if record.is_multiple_of(2) { "w1" } else { "w2" };
    let mut version = [0_usize; 40];
    for record in 0..version.len() {
        rig.add(&format!("r{record}"), workspace(record));
    }
    let mut kept: Vec<(String, Vec<(usize, usize)>)> = Vec::new();
    let (mut stale, mut given, mut lost) = (0, 0, 0);
    for step in 0..300 {
        let changed = roll(version.len());
        let id = format!("r{changed}");
        match roll(4) {
            0 => {
                rig.writer.delete_node(&id).unwrap();
                rig.add(&id, workspace(changed));
                version[changed] += 1;
            }
            1 => {
                rig.writer
                    .write_txn(|txn| {
                        txn.execute(
                            "UPDATE nodes_v2 SET visibility = 'v' || ?2 WHERE id = ?1",
                            (&id, step),
                        )?;
                        Ok(())
                    })
                    .unwrap();
                version[changed] += 1;
            }
            _ => {
                let records: Vec<usize> = (0..1 + roll(4)).map(|_| roll(version.len())).collect();
                let ids: Vec<String> = records.iter().map(|record| format!("r{record}")).collect();
                let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
                let bucket = format!("b{step}");
                let workspace = (roll(2) == 0).then_some("w1");
                let slots = [slot("knowledge", Some(&ids))];
                assert!(rig.keep_from(&rig.follow(), &bucket, workspace, &slots, NOW));
                let behind = records.iter().map(|record| (*record, version[*record]));
                kept.push((bucket, behind.collect()));
            }
        }
        for (bucket, behind) in &kept {
            let current = behind.iter().all(|(record, at)| version[*record] == *at);
            match (rig.holds(bucket), current) {
                (true, true) => given += 1,
                (true, false) => stale += 1,
                (false, true) => lost += 1,
                (false, false) => {}
            }
        }
    }
    println!("{given} answers given, {stale} of them stale, {lost} lost without need");
    assert_eq!((stale, lost), (0, 0));
    assert!(given > 1_000, "{given}");
}

#[test]
fn a_file_of_the_layout_before_is_started_anew() {
    let _turn = turn();
    let rig = Rig::new();
    let path = rig.dir.path().join("before.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE cag_scopes(scope TEXT PRIMARY KEY, withdrawn_seq INTEGER NOT NULL); \
             CREATE TABLE cag_answers(id INTEGER PRIMARY KEY, answer TEXT);",
        )
        .unwrap();
    let mut rig = rig;
    rig.cag = CagStore::open(&path).unwrap();
    rig.keep_all();
    assert_eq!(rig.held(), [true; 3]);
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
