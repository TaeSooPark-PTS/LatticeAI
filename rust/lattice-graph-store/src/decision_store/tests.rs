use std::sync::Arc;

use super::*;
use crate::temporal::stamp_temporal_fact;
use lattice_base::store::Store;
use lattice_store_api::graph::IngestContentRequest;

const ME: Asker<'static> = Asker {
    workspace: "personal",
    person: "me@fixture.local",
};
const COLLEAGUE: Asker<'static> = Asker {
    workspace: "personal",
    person: "you@fixture.local",
};

fn writer() -> (tempfile::TempDir, GraphWriter) {
    let dir = tempfile::tempdir().expect("dir");
    let store = Arc::new(Store::open(&dir.path().join("knowledge_graph.sqlite")).expect("store"));
    let writer = GraphWriter::open(store, dir.path().join("blobs")).expect("writer");
    (dir, writer)
}

fn quote_document(writer: &GraphWriter, text: &str) -> String {
    let request = IngestContentRequest {
        source_type: "note".into(),
        title: "한빛번역 견적서".into(),
        text: text.into(),
        source_uri: Some("/vault/quote.md".into()),
        workspace_id: Some("personal".into()),
        ..Default::default()
    };
    writer
        .ingest_content_superseding(&request)
        .expect("ingest")
        .node_id
}

fn new(evidence: &str, quote: &str) -> NewDecision {
    NewDecision {
        title: "번역 업체 선정".into(),
        summary: "한빛번역".into(),
        body: json!({"title": "번역 업체 선정", "expected": {"probability": 70}}),
        review_on: "2027-03-31".into(),
        shared: false,
        evidence: vec![EvidenceAsk {
            node_id: evidence.into(),
            quote: quote.into(),
        }],
        replaces: None,
    }
}

fn read<T>(writer: &GraphWriter, work: impl FnOnce(&Connection) -> Result<T, CoreError>) -> T {
    writer.store().with_read_conn(work).expect("read")
}

#[test]
fn evidence_stays_at_the_revision_of_the_decision() {
    let (_dir, writer) = writer();
    let document = quote_document(&writer, "번역 단가는 장당 1,250만 원이다.");
    let decision = writer
        .record_decision(ME, &new(&document, "1,250만 원"))
        .expect("decision");
    let pin = decision.evidence[0].clone();
    assert!(pin.excerpt.contains("1,250만 원"));
    assert!(!pin.outdated && !pin.recorded_at.is_empty() && pin.valid_from.is_some());
    let states = |now| {
        read(&writer, |conn| {
            evidence_states(conn, &decision.evidence, now)
        })
    };
    assert_eq!(states(f64::MAX), vec![EvidenceState::Same]);

    writer
        .write_txn(|txn| {
            txn.execute(
                "UPDATE chunks SET text = '번역 단가는 장당 1,400만 원이다.' WHERE source_node = ?1",
                [&document],
            )?;
            txn.execute("UPDATE nodes SET summary = '바뀐 요약' WHERE id = ?1", [&document])?;
            Ok(())
        })
        .expect("edit");
    assert_eq!(states(f64::MAX), vec![EvidenceState::Changed]);

    let newer = quote_document(&writer, "새 견적: 1,500만 원");
    assert_ne!(newer, document);
    writer
        .write_txn(|txn| {
            stamp_temporal_fact(
                txn,
                &newer,
                "견적",
                "2027-01-01T00:00:00",
                None,
                "2027-01-01T00:00:00",
                Some(&document),
            )
        })
        .expect("supersede");
    assert_eq!(states(f64::MAX), vec![EvidenceState::Superseded]);
    let later = read(&writer, |conn| {
        load_decision(conn, ME, &decision.decision_id)
    })
    .expect("kept");
    assert_eq!(later.evidence[0], pin);
    assert!(later.intact);
}

#[test]
fn nothing_can_change_or_delete_a_recorded_decision() {
    let (_dir, writer) = writer();
    let document = quote_document(&writer, "근거 문장");
    let decision = writer
        .record_decision(ME, &new(&document, ""))
        .expect("decision");
    writer
        .record_decision_outcome(ME, &decision.decision_id, |_| {
            Ok((json!({}), json!({"came_true": true})))
        })
        .expect("outcome");
    for sql in [
        "UPDATE decision_records SET body_json = '{}'",
        "DELETE FROM decision_records",
        "INSERT OR REPLACE INTO decision_outcomes SELECT decision_id, sequence, '{}', '{}', content_hash, 1, created_at FROM decision_outcomes",
        "INSERT OR REPLACE INTO decision_records SELECT decision_id, workspace_id, owner, shared, '2030-01-01', body_json, evidence_json, replaces, node_id, content_hash, 1, created_at FROM decision_records",
        "UPDATE decision_outcomes SET comparison_json = '{}'",
        "DELETE FROM decision_outcomes",
    ] {
        let refused = writer.write_txn(|txn| Ok(txn.execute(sql, [])?));
        let refused = refused.expect_err(sql).to_string();
        assert!(refused.contains("a recorded"), "{sql}: {refused}");
    }
    let delete = lattice_store_api::mutation::MutationBatch {
        mutations: vec![lattice_store_api::mutation::GraphMutation::DeleteNode {
            node_id: decision.node_id.clone(),
        }],
    };
    use lattice_store_api::mutation::GraphWritePort;
    let refused = writer.commit(&delete).expect_err("refused");
    assert!(
        refused.to_string().contains("cannot be deleted"),
        "{refused}"
    );
    let kept = read(&writer, |conn| {
        load_decision(conn, ME, &decision.decision_id)
    })
    .expect("kept");
    assert_eq!(kept.outcomes.len(), 1);
}

#[test]
fn a_row_that_was_edited_behind_the_guards_is_reported() {
    let (_dir, writer) = writer();
    let document = quote_document(&writer, "근거 문장");
    let decision = writer
        .record_decision(ME, &new(&document, ""))
        .expect("decision");
    writer
        .write_txn(|txn| {
            txn.execute_batch(
                "DROP TRIGGER decision_records_no_update;
                 UPDATE decision_records SET review_on = '2030-01-01';",
            )?;
            Ok(())
        })
        .expect("forged");
    let found = read(&writer, |conn| {
        load_decision(conn, ME, &decision.decision_id)
    })
    .expect("row");
    assert!(!found.intact);
}

#[test]
fn only_the_person_who_decided_adds_to_it_and_others_read_what_is_shared() {
    let (_dir, writer) = writer();
    let document = quote_document(&writer, "근거 문장");
    let private = writer
        .record_decision(ME, &new(&document, ""))
        .expect("private");
    let shared = writer
        .record_decision(
            ME,
            &NewDecision {
                shared: true,
                ..new(&document, "")
            },
        )
        .expect("shared");
    let seen = read(&writer, |conn| list_decisions(conn, COLLEAGUE));
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].decision_id, shared.decision_id);
    assert!(!seen[0].evidence[0].hidden && !seen[0].evidence[0].excerpt.is_empty());
    writer
        .write_txn(|txn| {
            txn.execute(
                "UPDATE nodes_v2 SET visibility = 'private', owner_id = ?1 WHERE id = ?2",
                [ME.person, &document],
            )?;
            Ok(())
        })
        .expect("made private");
    let redacted = read(&writer, |conn| list_decisions(conn, COLLEAGUE));
    assert!(redacted[0].evidence[0].hidden && redacted[0].evidence[0].excerpt.is_empty());
    assert_eq!(read(&writer, |conn| list_decisions(conn, ME)).len(), 2);
    for id in [&private.decision_id, &shared.decision_id] {
        let refused = writer.record_decision_outcome(COLLEAGUE, id, |_| Ok((json!({}), json!({}))));
        assert!(refused.is_err());
    }
}

#[test]
fn a_decision_is_replaced_once_and_the_old_one_stays() {
    let (_dir, writer) = writer();
    let document = quote_document(&writer, "근거 문장");
    let first = writer
        .record_decision(ME, &new(&document, ""))
        .expect("first");
    let next = NewDecision {
        replaces: Some(first.decision_id.clone()),
        ..new(&document, "")
    };
    let second = writer.record_decision(ME, &next).expect("second");
    assert!(writer.record_decision(ME, &next).is_err());
    let old = read(&writer, |conn| load_decision(conn, ME, &first.decision_id)).expect("old");
    assert_eq!(old.replaced_by, Some(second.decision_id));
    let states = read(&writer, |conn| {
        crate::temporal_state::node_temporal_states(conn, &[first.node_id], f64::MAX)
    });
    assert!(states.values().all(|state| state.is_superseded()));
}

#[test]
fn evidence_must_exist_be_visible_and_hold_the_quote() {
    let (_dir, writer) = writer();
    let document = quote_document(&writer, "근거 문장");
    assert!(writer.record_decision(ME, &new("nowhere", "")).is_err());
    assert!(writer
        .record_decision(ME, &new(&document, "없는 말"))
        .is_err());
    let elsewhere = Asker {
        workspace: "team",
        ..ME
    };
    assert!(writer
        .record_decision(elsewhere, &new(&document, ""))
        .is_err());
    let twice = NewDecision {
        evidence: vec![new(&document, "").evidence[0].clone(); 2],
        ..new(&document, "")
    };
    assert!(writer.record_decision(ME, &twice).is_err());
    assert!(read(&writer, |conn| list_decisions(conn, ME)).is_empty());
}
