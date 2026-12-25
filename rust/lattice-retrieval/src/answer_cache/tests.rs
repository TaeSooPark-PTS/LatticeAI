use std::collections::BTreeSet;

use lattice_graph_store::graph_write::GraphWriter;
use lattice_store_api::answers::{AnswerSlot, QuestionVector};
use lattice_store_api::graph::NodeSpec;

use super::*;

const ASKED: &str = "알파 프로젝트 예산이 얼마야?";
const REWORDED: &str = "알파 프로젝트의 예산은 얼마야?";
const ANSWER: &str = "예산은 1,200만 원입니다.";
const NEAR: [f64; 3] = [1.0, 0.1, 0.0];

struct Rig {
    _dir: tempfile::TempDir,
    graph: GraphWriter,
    cache: AnswerCache,
    conditions: Vec<String>,
    slots: Vec<AnswerSlot>,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
        let graph = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
        let cache = AnswerCache::open(store, &dir.path().join("cag.sqlite")).unwrap();
        graph
            .upsert_nodes(&[NodeSpec {
                id: "plan".into(),
                node_type: "Document".into(),
                title: "plan".into(),
                workspace_id: Some("w1".into()),
                ..NodeSpec::default()
            }])
            .unwrap();
        Self {
            _dir: dir,
            graph,
            cache,
            conditions: ["model-a", "512", "0.2", "context"]
                .map(String::from)
                .into(),
            slots: vec![AnswerSlot {
                name: "knowledge",
                records: Some(BTreeSet::from(["plan".to_string()])),
            }],
        }
    }

    fn ask(&self) -> AnswerAsk<'_> {
        AnswerAsk {
            fence: self.cache.fence().unwrap(),
            question: ASKED,
            vector: Some(QuestionVector {
                model_id: "embed-a",
                values: &NEAR,
            }),
            workspace: Some("w1"),
            reader: Some("ann"),
            allowed: None,
            slots: &self.slots,
            conditions: &self.conditions,
        }
    }

    fn hit(&self, ask: &AnswerAsk<'_>) -> bool {
        self.cache.recall(ask).is_some()
    }
}

#[test]
fn only_the_same_reader_with_the_same_view_is_answered() {
    let rig = Rig::new();
    let ask = rig.ask();
    assert!(rig.cache.keep(&ask, ANSWER));
    assert_eq!(rig.cache.recall(&ask).unwrap().text, ANSWER);
    let (none, one): (BTreeSet<String>, _) = (BTreeSet::new(), BTreeSet::from(["w1".to_string()]));
    let others = [
        AnswerAsk {
            workspace: Some("w2"),
            ..ask
        },
        AnswerAsk {
            workspace: None,
            ..ask
        },
        AnswerAsk {
            reader: Some("bob"),
            ..ask
        },
        AnswerAsk {
            reader: None,
            ..ask
        },
        AnswerAsk {
            allowed: Some(&none),
            ..ask
        },
        AnswerAsk {
            allowed: Some(&one),
            ..ask
        },
        AnswerAsk {
            workspace: Some("ann"),
            reader: Some("w1"),
            ..ask
        },
    ];
    for other in &others {
        assert!(!rig.hit(other), "{other:?}");
    }
}

#[test]
fn another_model_setting_or_context_is_answered_anew() {
    let rig = Rig::new();
    let ask = rig.ask();
    assert!(rig.cache.keep(&ask, ANSWER));
    for changed in 0..rig.conditions.len() {
        let mut conditions = rig.conditions.clone();
        conditions[changed].push('x');
        assert!(!rig.hit(&AnswerAsk {
            conditions: &conditions,
            ..ask
        }));
    }
    let moved = ["model-a5", "12", "0.2", "context"].map(String::from);
    assert!(!rig.hit(&AnswerAsk {
        conditions: &moved,
        ..ask
    }));
}

#[test]
fn a_reworded_question_needs_a_real_model_that_agrees() {
    let rig = Rig::new();
    let kept = rig.ask();
    assert!(rig.cache.keep(&kept, ANSWER));
    let ask = AnswerAsk {
        question: REWORDED,
        ..kept
    };
    assert!(rig.hit(&ask));
    assert!(!rig.hit(&AnswerAsk {
        vector: None,
        ..ask
    }));
    for (model_id, values) in [
        ("embed-b", &NEAR[..]),
        ("embed-a", &[0.0, 1.0, 0.0]),
        ("embed-a", &NEAR[..2]),
        ("embed-a", &[0.0; 3]),
    ] {
        let vector = Some(QuestionVector { model_id, values });
        assert!(!rig.hit(&AnswerAsk { vector, ..ask }), "{vector:?}");
    }
}

#[test]
fn a_reversed_question_is_never_the_same_however_close_the_vectors_are() {
    let rig = Rig::new();
    for (asked, reversed) in [
        ("환불이 가능한 상품이야?", "환불이 불가능한 상품이야?"),
        ("계약을 해지할 수 있어?", "계약을 해지할 수 없어?"),
        ("Is the refund allowed?", "Is the refund not allowed?"),
        ("3월 매출이 얼마야?", "4월 매출이 얼마야?"),
        ("A가 B보다 비싸?", "B가 A보다 비싸?"),
    ] {
        let ask = AnswerAsk {
            question: asked,
            ..rig.ask()
        };
        assert!(rig.cache.keep(&ask, ANSWER), "{asked}");
        assert!(rig.hit(&ask), "{asked}");
        assert!(
            !rig.hit(&AnswerAsk {
                question: reversed,
                ..ask
            }),
            "{reversed}"
        );
    }
}

#[test]
fn words_of_the_moment_and_empty_texts_are_not_kept() {
    let rig = Rig::new();
    let ask = rig.ask();
    assert!(!rig.cache.keep(
        &AnswerAsk {
            question: "오늘 예산이 얼마야?",
            ..ask
        },
        ANSWER
    ));
    assert!(!rig.cache.keep(
        &AnswerAsk {
            question: " ? ",
            ..ask
        },
        ANSWER
    ));
    assert!(!rig.cache.keep(&ask, "오늘 기준으로 1,200만 원입니다."));
    assert!(!rig.cache.keep(&ask, "  "));
    assert!(!rig.hit(&ask));
}

#[test]
fn a_withdrawal_ends_the_answer_and_one_written_before_it_is_refused() {
    let rig = Rig::new();
    let before = rig.ask();
    assert!(rig.cache.keep(&before, ANSWER));
    assert!(rig.graph.delete_node("plan").unwrap());
    assert!(!rig.hit(&before));
    assert!(!rig.cache.keep(&before, ANSWER));
    let after = rig.ask();
    assert!(rig.cache.keep(&after, ANSWER));
    rig.cache.forget(Some("bob"));
    assert!(rig.hit(&after));
    rig.cache.forget(Some("ann"));
    assert!(!rig.hit(&after));
}
