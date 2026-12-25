use std::sync::Arc;

use lattice_base::pytext::parse_iso;
use lattice_base::store::Store;
use lattice_graph_store::as_of::{passages, snapshot, AsOf};
use lattice_graph_store::decision_store::Asker;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::temporal::stamp_temporal_fact;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use serde_json::json;

use super::*;

const ME: Asker<'static> = Asker {
    workspace: "personal",
    person: "me@fixture.local",
};

struct Graph {
    writer: GraphWriter,
    _dir: tempfile::TempDir,
}

fn at(day: &str) -> f64 {
    parse_iso(Some(day)).expect("day")
}

impl Graph {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).expect("store"));
        let writer = GraphWriter::open(store, dir.path().join("blobs")).expect("writer");
        Self { writer, _dir: dir }
    }

    /// A fact with its valid days and the day it was recorded.
    fn fact(
        &self,
        id: &str,
        title: &str,
        days: (&str, Option<&str>),
        learned: &str,
        old: Option<&str>,
    ) {
        let spec: NodeSpec = serde_json::from_value(json!({
            "id": id, "node_type": "Claim", "title": title, "workspace_id": "personal"
        }))
        .expect("node");
        self.writer.upsert_nodes(&[spec]).expect("nodes");
        self.writer
            .write_txn(|txn| {
                stamp_temporal_fact(txn, id, "번역 계약", days.0, days.1, learned, old)
            })
            .expect("stamp");
    }

    fn link(&self, from: &str, to: &str, kind: &str, learned: &str) {
        let spec: EdgeSpec =
            serde_json::from_value(json!({"from_node": from, "to_node": to, "edge_type": kind}))
                .expect("edge");
        self.writer.upsert_edges(&[spec]).expect("edges");
        self.writer
            .write_txn(|txn| {
                txn.execute(
                    "UPDATE edges SET created_at = ?1 WHERE from_node = ?2 AND to_node = ?3",
                    [learned, from, to],
                )?;
                Ok(())
            })
            .expect("recorded");
    }

    fn ask(&self, words: &[&str], valid: &str, known: Option<&str>) -> Reasoning {
        let at = AsOf {
            valid: at(valid),
            asked: true,
            known: known.map(at),
        };
        let terms: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        self.writer
            .store()
            .with_read_conn(|conn| {
                Ok(reason(
                    &snapshot(conn, ME, at)?,
                    &terms,
                    &passages(conn, &terms, at)?,
                ))
            })
            .expect("answer")
    }
}

fn cited(answer: &Reasoning) -> BTreeSet<String> {
    let paths = answer.paths.iter().flat_map(|path| &path.facts);
    let pairs = answer
        .conflicts
        .iter()
        .flat_map(|pair| [&pair.left, &pair.right]);
    answer
        .direct
        .iter()
        .chain(paths)
        .chain(pairs)
        .map(|fact| fact.node_id.clone())
        .collect()
}

#[test]
fn a_question_names_its_day_in_the_words_people_use() {
    let now = at("2026-12-25T09:00:00");
    for (text, day) in [
        ("2026년 12월 24일 기준 계약 금액은?", "2026-12-24T23:59:59"),
        ("12월 24일 기준 계약 금액은?", "2026-12-24T23:59:59"),
        ("12월 26일 기준 계약 금액은?", "2026-12-26T23:59:59"),
        ("12월 31일 당시 계약 금액은?", "2025-12-31T23:59:59"),
        ("2025년 기준 계약 금액은?", "2025-12-31T23:59:59"),
        ("작년 계약 금액은?", "2025-12-31T23:59:59"),
        ("2026년 기준 계약 금액은?", "2026-12-25T09:00:00"),
        ("2027년 3월 1일 기준 계약 금액은?", "2027-03-01T23:59:59"),
    ] {
        let question = read_question(text, now, Zone::UTC);
        assert_eq!(question.valid, Some(at(day)), "{text}");
        assert!(question.terms.contains(&"계약".to_string()), "{text}");
        assert!(!question.terms.contains(&"기준".to_string()), "{text}");
    }
    assert_eq!(read_question("계약 금액은?", now, Zone::UTC).valid, None);
}

#[test]
fn a_replaced_fact_is_cited_only_for_the_days_it_held() {
    let graph = Graph::new();
    graph.fact(
        "old",
        "계약 금액은 1,250만 원",
        ("2026-01-01", None),
        "2026-01-05",
        None,
    );
    graph.fact(
        "new",
        "계약 금액은 1,400만 원",
        ("2026-07-01", None),
        "2026-08-10",
        Some("old"),
    );
    let ids = |valid, known| {
        cited(&graph.ask(&["계약"], valid, known))
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("2026-03-01", None), ["old"]);
    assert_eq!(ids("2026-07-01", None), ["new"]);
    assert_eq!(
        ids("2026-07-20", Some("2026-07-20")),
        ["old"],
        "nobody knew yet"
    );
    assert_eq!(
        ids("2026-07-20", Some("2026-08-20")),
        ["new"],
        "a later correction"
    );
    assert!(ids("2025-12-31", None).is_empty());

    let answer = graph.ask(&["계약"], "2026-09-01", None);
    assert_eq!(answer.left_out[0].why, Why::Replaced);
    assert_eq!(answer.left_out[0].replaced_by.as_deref(), Some("new"));
    let answer = graph.ask(&["계약"], "2026-07-20", Some("2026-07-20"));
    assert_eq!(answer.learned_later[0].node_id, "new");
}

#[test]
fn a_path_crosses_only_what_held_and_joins_the_words_of_the_question() {
    let graph = Graph::new();
    let open = ("2026-01-01", None);
    graph.fact("firm", "한빛번역", open, "2026-01-01", None);
    graph.fact("book", "겨울 도감 번역", open, "2026-01-01", None);
    graph.fact("print", "인쇄 마감은 3월 2일", open, "2026-01-01", None);
    graph.fact(
        "away",
        "새길번역 임시 대행",
        ("2026-01-01", Some("2026-02-01")),
        "2026-01-01",
        None,
    );
    graph.link("firm", "book", "WORKS_ON", "2026-01-01");
    graph.link("book", "print", "HAS", "2026-01-01");
    graph.link("away", "print", "HAS", "2026-01-01");
    let path = |day, known| {
        graph
            .ask(&["한빛번역", "인쇄"], day, known)
            .paths
            .first()
            .map(|path| {
                path.facts
                    .iter()
                    .map(|fact| fact.node_id.clone())
                    .collect::<Vec<_>>()
            })
    };
    assert_eq!(
        path("2026-03-01", None),
        Some(vec!["firm".into(), "book".into(), "print".into()])
    );
    let answer = graph.ask(&["한빛번역", "인쇄"], "2026-03-01", None);
    assert!(!cited(&answer).contains("away"));
    assert!(cited(&graph.ask(&["새길번역"], "2026-01-10", None)).contains("away"));

    graph.link("firm", "book", "WORKS_ON", "2026-06-01");
    let before = path("2026-03-01", Some("2026-05-01")).expect("other paths");
    assert!(
        !before.contains(&"firm".to_string()),
        "the link was not known yet"
    );
}

#[test]
fn claims_that_disagree_at_the_same_time_are_shown_together() {
    let graph = Graph::new();
    let open = ("2026-01-01", None);
    graph.fact("a", "계약 금액은 1,250만 원", open, "2026-01-01", None);
    graph.fact("b", "계약 금액은 1,300만 원", open, "2026-01-02", None);
    graph.fact("c", "계약 금액은 12,500,000원", open, "2026-01-02", None);
    graph.fact("d", "감수 인원은 3명", open, "2026-01-02", None);
    graph.fact("e", "감수는 하지 않는다", open, "2026-01-02", None);
    graph.link("d", "e", "CONTRADICTS", "2026-01-02");
    let pairs = |answer: Reasoning| {
        let mut found: Vec<_> = answer
            .conflicts
            .into_iter()
            .map(|pair| {
                let mut ids = [pair.left.node_id, pair.right.node_id];
                ids.sort();
                (ids.concat(), pair.kind)
            })
            .collect();
        found.sort_by(|left, right| left.0.cmp(&right.0));
        found
    };
    let numbers = ConflictKind::Numbers;
    assert_eq!(
        pairs(graph.ask(&["금액"], "2026-02-01", None)),
        [("ab".to_string(), numbers), ("bc".to_string(), numbers)]
    );
    assert_eq!(
        pairs(graph.ask(&["감수"], "2026-02-01", None)),
        [("de".to_string(), ConflictKind::Stated)]
    );
    graph.fact(
        "f",
        "계약 금액은 1,400만 원",
        ("2026-03-01", None),
        "2026-03-01",
        Some("b"),
    );
    let later = pairs(graph.ask(&["금액"], "2026-04-01", None));
    assert!(later.iter().all(|(ids, _)| !ids.contains('b')), "{later:?}");
}

#[test]
fn ordinary_documents_that_give_other_numbers_for_the_same_thing_disagree() {
    let graph = Graph::new();
    let note = |title: &str, text: &str| {
        let request = serde_json::from_value(json!({
            "source_type": "note", "title": title, "text": text, "workspace_id": "personal",
            "chunks": [{"index": 0, "text": text}]
        }))
        .expect("note");
        graph.writer.ingest_content(&request).expect("ingest");
    };
    let filler = "회의에서 나온 다른 이야기를 길게 적어 둔다. ".repeat(80);
    note(
        "견적서",
        &format!("{filler}한빛번역 주식회사의 번역 계약 금액은 1,250만 원이다. {filler}"),
    );
    note(
        "견적서 2차",
        "한빛-번역 주식회사의 번역 계약 금액은 1,400만 원입니다.",
    );
    note(
        "다른 견적",
        "새길번역 주식회사의 번역 계약 금액은 900만 원이다.",
    );
    let words = ["한빛번역", "계약", "금액"].map(str::to_string);
    let at = AsOf {
        valid: at("2099-01-01"),
        asked: false,
        known: None,
    };
    let answer = graph
        .writer
        .store()
        .with_read_conn(|conn| {
            Ok(reason(
                &snapshot(conn, ME, at)?,
                &words,
                &passages(conn, &words, at)?,
            ))
        })
        .expect("answer");
    assert_eq!(
        answer.direct[0].title, "견적서",
        "found deep inside a long document"
    );
    assert_eq!(
        answer.direct[0].summary,
        "한빛번역 주식회사의 번역 계약 금액은 1,250만 원이다."
    );
    let pairs: Vec<BTreeSet<&str>> = answer
        .conflicts
        .iter()
        .map(|pair| BTreeSet::from([pair.left.title.as_str(), pair.right.title.as_str()]))
        .collect();
    assert_eq!(pairs, [BTreeSet::from(["견적서", "견적서 2차"])]);
}

/// Compares every answer with a plain reading of the days, and asks again after more was written.
#[test]
fn a_past_answer_never_cites_what_had_ended_and_never_changes() {
    let mut state = 7_u64;
    let mut roll = |sides: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % sides
    };
    let day = |number: u64| format!("2026-{:02}-{:02}", number / 28 + 1, number % 28 + 1);
    let graph = Graph::new();
    let mut plain: Vec<(u64, u64, u64)> = Vec::new();
    let mut write = |graph: &Graph, plain: &mut Vec<(u64, u64, u64)>, learned: u64| {
        let from = roll(300);
        let until = from + 1 + roll(60);
        let id = format!("f{}", plain.len());
        graph.fact(
            &id,
            "계약 조건",
            (&day(from), Some(&day(until))),
            &day(learned),
            None,
        );
        if let Some(other) = plain.len().checked_sub(1) {
            graph.link(&id, &format!("f{other}"), "RELATED_TO", &day(learned));
        }
        plain.push((from, until, learned));
    };
    for learned in 0..60 {
        write(&graph, &mut plain, learned * 2);
    }
    let ask = |graph: &Graph, valid: u64, known: u64| {
        graph.ask(&["계약"], &day(valid), Some(&day(known)))
    };
    let mut earlier = Vec::new();
    for valid in (0..330).step_by(7) {
        for known in [30, 90, 119] {
            let answer = ask(&graph, valid, known);
            for id in cited(&answer) {
                let (from, until, learned) = plain[id[1..].parse::<usize>().expect("number")];
                assert!(
                    from <= valid && valid < until && learned <= known,
                    "{id} at {valid}"
                );
            }
            let held = plain.iter().filter(|(from, until, learned)| {
                *from <= valid && valid < *until && *learned <= known
            });
            assert_eq!(answer.direct.len(), held.count().min(MAX_FACTS));
            earlier.push((valid, known, answer));
        }
    }
    for learned in 120..150 {
        write(&graph, &mut plain, learned);
    }
    graph.fact("next", "계약 조건", (&day(10), None), &day(200), Some("f0"));
    for (valid, known, before) in earlier {
        let now = ask(&graph, valid, known);
        assert_eq!(
            (now.direct, now.paths, now.conflicts),
            (before.direct, before.paths, before.conflicts)
        );
    }
}

#[test]
fn a_question_counts_its_days_where_the_person_is() {
    let seoul = Zone::Fixed(9 * 3_600);
    let morning = at("2026-12-24T23:30:00");
    for (text, day) in [
        ("어제 계약 금액은?", "2026-12-24T23:59:59"),
        ("12월 26일 기준 계약 금액은?", "2026-12-26T23:59:59"),
        ("2026년 기준 계약 금액은?", "2026-12-25T08:30:00"),
    ] {
        let question = read_question(text, morning, seoul);
        assert_eq!(question.valid, Some(at(day)), "{text}");
    }
}
