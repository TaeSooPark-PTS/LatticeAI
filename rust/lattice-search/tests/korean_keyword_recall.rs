//! Measures how often the keyword channel finds a document that a Korean question means.
//!
//! Each question is written in another form than its document: with particles and endings,
//! or with a compound joined that the document writes apart. Newer documents about other things
//! share the common words, as they do in a store that has been used for a while.

use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_search::keyword::{search_ranked, KeywordRanking};
use lattice_store_api::graph::NodeSpec;

const DEPTH: usize = 10;
/// Before the word index, the two rankings reached 0.434 and 0.642 on this set.
const FLOOR: f64 = 0.95;

/// Title, text and the questions that ask for it.
const DOCUMENTS: [(&str, &str, &[&str]); 30] = [
    (
        "출장비정산 절차",
        "영수증을 첨부해 귀국 후 7일 안에 제출합니다.",
        &[
            "출장비를 정산하려면 어떻게 하나요?",
            "출장비 정산은 언제까지 해야 하나요?",
        ],
    ),
    (
        "보안 정책",
        "비밀번호는 분기마다 교체하고 화면 잠금은 5분으로 둡니다.",
        &[
            "보안정책에서 비밀번호는 얼마나 자주 바꾸나요?",
            "화면잠금은 몇 분인가요?",
        ],
    ),
    (
        "재택근무 신청",
        "팀장이 승인하면 주 2회까지 집에서 일할 수 있습니다.",
        &["재택 근무를 신청하려고 하는데 누가 승인하나요?"],
    ),
    (
        "서버실 출입 권한",
        "방문자는 이틀 전에 등록해야 합니다.",
        &[
            "서버실에 들어가려면 출입권한이 필요한가요?",
            "방문자등록은 며칠 전에 하나요?",
        ],
    ),
    (
        "데이터 보관 기간",
        "접속 기록은 1년, 거래 기록은 5년 보관합니다.",
        &[
            "데이터보관기간이 얼마나 되나요?",
            "거래기록을 몇 년 보관하나요?",
        ],
    ),
    (
        "고객 문의 응답 기준",
        "영업일 기준 하루 안에 첫 답변을 보냅니다.",
        &["고객문의에 언제까지 답변해야 하나요?"],
    ),
    (
        "장비 대여 규칙",
        "노트북과 카메라는 최대 2주 빌릴 수 있습니다.",
        &[
            "카메라를 빌리려면 규칙이 뭐예요?",
            "장비대여는 최대 며칠인가요?",
        ],
    ),
    (
        "신입사원 온보딩 안내",
        "첫 주에는 계정 발급과 보안 교육을 마칩니다.",
        &["신입 사원이 첫 주에 하는 일은?", "계정발급은 언제 하나요?"],
    ),
    (
        "법인카드 사용 한도",
        "식대는 1인 3만원까지 결제합니다.",
        &["법인 카드로 식대를 얼마까지 결제하나요?"],
    ),
    (
        "회의실 예약 방법",
        "사내 포털에서 30분 단위로 잡습니다.",
        &[
            "회의실을 예약하는 방법 알려줘",
            "회의실예약은 몇 분 단위야?",
        ],
    ),
    (
        "연차 휴가 이월",
        "쓰지 않은 휴가는 다음 해 3월까지 넘길 수 있습니다.",
        &[
            "연차휴가를 이월할 수 있나요?",
            "못 쓴 휴가가 이월되는지 궁금해",
        ],
    ),
    (
        "장애 대응 순서",
        "담당자가 10분 안에 상황을 공유하고 복구를 시작합니다.",
        &[
            "장애대응은 어떤 순서로 하나요?",
            "장애가 났을 때 상황을 공유하는 사람은?",
        ],
    ),
    (
        "계약서 검토 요청",
        "법무팀에 초안을 보내면 사흘 안에 의견을 받습니다.",
        &[
            "계약서를 검토받으려면 어디에 보내나요?",
            "계약서검토에 며칠 걸려?",
        ],
    ),
    (
        "백업 복구 훈련",
        "분기마다 한 번 실제 자료로 되살려 봅니다.",
        &["백업복구훈련을 얼마나 자주 하나요?"],
    ),
    (
        "협력업체 평가 기준",
        "납기와 품질을 반씩 봅니다.",
        &[
            "협력 업체를 평가할 때 기준이 뭐야?",
            "협력업체평가에서 납기의 비중은?",
        ],
    ),
    (
        "전기차 충전소 이용",
        "지하 2층에 있고 밤 10시까지 씁니다.",
        &[
            "전기차충전소는 몇 층에 있나요?",
            "전기차를 충전하는 곳은 어디인가요?",
        ],
    ),
    (
        "건강검진 지원 범위",
        "본인과 배우자 1명까지 비용을 냅니다.",
        &["건강 검진은 배우자도 지원되나요?"],
    ),
    (
        "디자인 시안 보관",
        "완성본은 공유 드라이브의 연도별 폴더에 둡니다.",
        &[
            "디자인시안은 어디에 보관하나요?",
            "시안을 보관하는 폴더가 어디죠?",
        ],
    ),
    (
        "소프트웨어 라이선스 갱신",
        "만료 한 달 전에 구매팀이 비교 견적을 냅니다.",
        &[
            "소프트웨어라이선스를 갱신하는 부서는?",
            "라이선스가 만료되기 전에 누가 견적을 내나요?",
        ],
    ),
    (
        "사무실 이전 일정",
        "11월 둘째 주말에 짐을 옮깁니다.",
        &[
            "사무실이전은 언제인가요?",
            "사무실을 이전하면 짐은 언제 옮기나요?",
        ],
    ),
    (
        "채용 면접 질문지",
        "직무 역량 네 문항과 협업 두 문항으로 이뤄집니다.",
        &["채용면접에서 쓰는 질문지는 몇 문항인가요?"],
    ),
    (
        "환불 처리 기준",
        "배송 전에는 전액, 배송 후에는 7일 안에만 돌려줍니다.",
        &[
            "환불처리는 배송 후 며칠까지 되나요?",
            "배송 전에 환불하면 전액인가요?",
        ],
    ),
    (
        "홍보 영상 제작 일지",
        "촬영은 이틀, 편집은 닷새 걸렸습니다.",
        &[
            "홍보영상을 제작하는 데 며칠 걸렸나요?",
            "영상 편집에는 얼마나 걸렸어?",
        ],
    ),
    (
        "개인정보 파기 절차",
        "담당자 두 명이 함께 확인하고 기록을 남깁니다.",
        &[
            "개인 정보를 파기할 때 몇 명이 확인하나요?",
            "개인정보파기절차가 궁금합니다",
        ],
    ),
    (
        "주차장 이용 안내",
        "정기권은 매월 1일에 추첨합니다.",
        &[
            "주차장을 이용하려면 추첨을 해야 하나요?",
            "주차정기권은 언제 추첨하나요?",
        ],
    ),
    (
        "기술 부채 정리 목록",
        "낡은 배치 작업 다섯 개를 먼저 없앱니다.",
        &["기술부채를 정리하는 순서가 있나요?"],
    ),
    (
        "고양이 예방접종 기록",
        "3차 접종을 4월에 마쳤고 다음은 내년입니다.",
        &[
            "고양이가 예방 접종을 언제 마쳤지?",
            "고양이예방접종 다음 일정은?",
        ],
    ),
    (
        "김장 재료 목록",
        "배추 스무 포기와 고춧가루 3kg을 샀습니다.",
        &[
            "김장할 때 배추를 몇 포기 샀더라?",
            "김장재료에 고춧가루는 얼마나 들어갔지?",
        ],
    ),
    (
        "등산 준비물",
        "아이젠과 여벌 장갑을 꼭 챙깁니다.",
        &[
            "등산준비물로 뭘 챙겨야 하지?",
            "등산을 갈 때 장갑이 필요해?",
        ],
    ),
    (
        "독서 모임 회비",
        "한 달에 만 원씩 걷어 책을 삽니다.",
        &[
            "독서모임에서 회비는 얼마씩 걷나요?",
            "독서모임회비로 책을 사나요?",
        ],
    ),
];

const SUBJECTS: [&str; 20] = [
    "마케팅",
    "물류",
    "인사",
    "재무",
    "영업",
    "생산",
    "품질",
    "연구",
    "전산",
    "총무",
    "구매",
    "교육",
    "홍보",
    "법무",
    "시설",
    "안전",
    "회계",
    "기획",
    "수출",
    "고객",
];
const MATTERS: [&str; 15] = [
    "보고 자료",
    "주간 회의",
    "업무 일정",
    "예산 계획",
    "운영 기준",
    "점검 기록",
    "담당자 변경",
    "신청 현황",
    "승인 요청",
    "비용 정리",
    "자료 공유",
    "평가 결과",
    "개선 방법",
    "관리 절차",
    "이용 안내",
];
const REMARKS: [&str; 5] = [
    "담당자가 필요한 내용을 정리해 공유했습니다.",
    "다음 달까지 확인하고 결과를 등록하기로 했습니다.",
    "비용과 기간을 다시 계산해 보고합니다.",
    "신청을 받은 순서대로 승인하고 기록을 보관합니다.",
    "언제 시작하고 누가 맡는지 회의에서 정합니다.",
];

fn node(id: String, title: String, summary: &str, day: usize) -> NodeSpec {
    NodeSpec {
        id,
        node_type: "Document".into(),
        title,
        summary: summary.into(),
        metadata: serde_json::json!({ "day": day })
            .as_object()
            .cloned()
            .unwrap(),
        ..NodeSpec::default()
    }
}

fn library() -> (tempfile::TempDir, Arc<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
    let graph = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
    let meant: Vec<NodeSpec> = DOCUMENTS
        .iter()
        .enumerate()
        .map(|(at, (title, text, _))| node(format!("doc-{at}"), (*title).into(), text, at))
        .collect();
    let others: Vec<NodeSpec> = SUBJECTS
        .iter()
        .enumerate()
        .flat_map(|(s, subject)| {
            MATTERS.iter().enumerate().flat_map(move |(m, matter)| {
                REMARKS.iter().enumerate().map(move |(r, remark)| {
                    let id = format!("other-{s}-{m}-{r}");
                    node(id, format!("{subject} {matter} {}", r + 1), remark, 100 + r)
                })
            })
        })
        .collect();
    graph.upsert_nodes(&meant).unwrap();
    for batch in others.chunks(100) {
        graph.upsert_nodes(batch).unwrap();
    }
    graph
        .write_txn(|txn| {
            txn.execute(
                "UPDATE nodes SET updated_at = '2020-01-01T00:00:00' WHERE id LIKE 'doc-%'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    (dir, store)
}

fn measure(store: &Store, ranking: KeywordRanking) -> (f64, f64) {
    let (mut asked, mut found, mut reciprocal) = (0.0, 0.0, 0.0);
    for (at, (_, _, questions)) in DOCUMENTS.iter().enumerate() {
        for question in *questions {
            let ids: Vec<String> = store
                .with_read_conn(|conn| {
                    let out = search_ranked(conn, question, DEPTH as i64, None, false, ranking)?;
                    Ok(out["matches"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|hit| hit["id"].as_str().unwrap().to_string())
                        .collect())
                })
                .unwrap();
            asked += 1.0;
            match ids.iter().position(|id| *id == format!("doc-{at}")) {
                Some(rank) => {
                    found += 1.0;
                    reciprocal += 1.0 / (rank as f64 + 1.0);
                }
                None => eprintln!("{ranking:?} missed: {question}"),
            }
        }
    }
    (found / asked, reciprocal / asked)
}

#[test]
fn korean_questions_find_documents_written_in_another_form() {
    let (_dir, store) = library();
    for ranking in [KeywordRanking::Legacy, KeywordRanking::Relevance] {
        let (recall, mrr) = measure(&store, ranking);
        eprintln!("{ranking:?}: recall@{DEPTH}={recall:.4} mrr={mrr:.4}");
        assert!(recall >= FLOOR, "{ranking:?} recall fell to {recall:.4}");
    }
}
