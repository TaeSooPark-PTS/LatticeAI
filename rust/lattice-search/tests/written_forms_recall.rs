//! Measures whether a question finds a document that writes the same words in another script:
//! Chinese characters, full-width letters, decomposed syllables or a common short form.

use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_search::keyword::{search_ranked, KeywordRanking};
use lattice_store_api::graph::NodeSpec;

/// Without the word forms 12 of the 28 questions found their document among the first three.
const FLOOR: f64 = 0.95;

const PAIRS: [(&str, &str); 14] = [
    ("契約書 檢討 節次", "계약서 검토는 어떻게 하나요?"),
    ("雇用 保險 加入 案內", "고용보험에 가입하려면?"),
    ("新제품 發賣 計劃", "신제품 발매 계획 알려줘"),
    ("理事會 議事錄", "이사회 의사록 찾아줘"),
    ("女性 勞動者 現況", "여성 노동자 현황은?"),
    ("不動産 賃貸借 期間", "부동산 임대차 기간이 언제까지야?"),
    ("인공지능 활용 지침", "AI 지침 보여줘"),
    ("거래처 양해각서 초안", "MOU 초안 어디 있어?"),
    ("비밀유지계약 만료일", "NDA expiry"),
    ("핵심성과지표 정의", "팀 KPI 정의가 뭐야?"),
    ("ＥＲＰ　서버　이전", "ERP 서버 이전 일정"),
    ("데이터베이스 점검표", "DB 점검은 언제 해?"),
    (
        "\u{1112}\u{116C}\u{110B}\u{1174}\u{1109}\u{1175}\u{11AF} \u{110B}\u{1168}\u{110B}\u{1163}\u{11A8}",
        "회의실 예약",
    ),
    ("부가가치세 신고", "VAT 신고 기한"),
];

fn library(titles: impl Iterator<Item = &'static str>) -> (tempfile::TempDir, Arc<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
    let graph = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
    let node = |id: String, title: String| NodeSpec {
        id,
        node_type: "Document".into(),
        title,
        summary: "담당자가 내용을 정리해 공유했습니다.".into(),
        ..NodeSpec::default()
    };
    let meant = titles
        .enumerate()
        .map(|(at, title)| node(format!("doc-{at}"), title.into()));
    let words = [
        "주간", "회식", "주차", "비품", "택배", "청소", "간식", "우산",
    ];
    let others = words.iter().flat_map(|word| {
        (0..20).map(move |n| node(format!("other-{word}-{n}"), format!("{word} 안내 일정 {n}")))
    });
    let nodes: Vec<NodeSpec> = meant.chain(others).collect();
    graph.upsert_nodes(&nodes).unwrap();
    (dir, store)
}

fn hits(store: &Store, questions: impl Iterator<Item = &'static str>) -> usize {
    questions
        .enumerate()
        .filter(|(at, question)| {
            let out = store
                .with_read_conn(|conn| {
                    search_ranked(conn, question, 3, None, false, KeywordRanking::Relevance)
                })
                .unwrap();
            let wanted = format!("doc-{at}");
            let found = out["matches"]
                .as_array()
                .unwrap()
                .iter()
                .any(|hit| hit["id"] == wanted.as_str());
            if !found {
                eprintln!("missed: {question}");
            }
            found
        })
        .count()
}

#[test]
fn a_question_finds_the_same_words_in_another_script() {
    let (_one, written) = library(PAIRS.iter().map(|(title, _)| *title));
    let (_two, asked) = library(PAIRS.iter().map(|(_, question)| *question));
    let found = hits(&written, PAIRS.iter().map(|(_, question)| *question))
        + hits(&asked, PAIRS.iter().map(|(title, _)| *title));
    let recall = found as f64 / (PAIRS.len() * 2) as f64;
    println!("written forms: recall@3 {recall:.3}");
    assert!(recall >= FLOOR, "{recall}");
}

#[test]
fn technical_terms_match_in_both_directions_with_particles() {
    let pairs = [
        ("검색증강생성", "RAG에서는"),
        ("대규모언어모델", "LLM으로부터"),
        ("광학문자인식", "OCR까지도"),
        ("애플리케이션프로그래밍인터페이스", "API에서만"),
    ];
    let (_dir, written) = library(pairs.iter().map(|(word, _)| *word));
    let (_dir2, asked) = library(pairs.iter().map(|(_, short)| *short));
    assert_eq!(
        hits(&written, pairs.iter().map(|(_, short)| *short)),
        pairs.len()
    );
    assert_eq!(
        hits(&asked, pairs.iter().map(|(word, _)| *word)),
        pairs.len()
    );
}
