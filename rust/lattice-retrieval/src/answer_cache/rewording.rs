//! Measures the comparison of questions on pairs with the same and with another meaning.

use super::question::{compare, folded, is_creative, Sameness};

/// The same question in other words.
const SAME: &[(&str, &str)] = &[
    (
        "알파 프로젝트 예산이 얼마야?",
        "알파 프로젝트 예산 얼마예요?",
    ),
    (
        "알파 프로젝트 예산이 얼마야?",
        "알파 프로젝트의 예산은 얼마인가요?",
    ),
    ("알파 프로젝트 예산이 얼마야?", "알파 프로젝트 예산 알려줘"),
    (
        "알파 프로젝트 예산이 얼마야?",
        "알파프로젝트 예산 좀 알려주세요",
    ),
    (
        "알파 프로젝트 예산이 얼마야?",
        "혹시 알파 프로젝트 예산이 얼마인지 알려줄래?",
    ),
    (
        "알파 프로젝트 예산이 얼마야?",
        "알파 프로젝트 예산이 어떻게 돼?",
    ),
    (
        "알파 프로젝트 예산이 얼마야?",
        "알파 프로젝트 예산이 어떻게 되나요?",
    ),
    (
        "알파 프로젝트 예산이 얼마야?",
        "알파 프로젝트 예산이 궁금해요",
    ),
    (
        "내 문서에서 알파 예산이 얼마야?",
        "제 문서에서 알파 예산이 얼마예요?",
    ),
    (
        "내 문서에서 알파 예산이 얼마야?",
        "알파 예산이 내 문서에서 얼마야?",
    ),
    (
        "내 문서에서 알파 예산이 얼마야?",
        "내 문서에서 알파 예산 보여줘",
    ),
    ("계약 마감일이 언제야?", "계약 마감일은 언제인가요?"),
    ("계약 마감일이 언제야?", "계약 마감일 알려줘"),
    ("계약 마감일이 언제야?", "계약 마감일이 언제인지 궁금해"),
    ("계약 담당자가 누구야?", "계약 담당자 알려주세요"),
    ("계약 담당자가 누구야?", "계약의 담당자는 누구입니까?"),
    ("배포 절차가 뭐야?", "배포 절차 알려줘"),
    ("배포 절차가 뭐야?", "배포 절차를 가르쳐주세요"),
    ("배포 절차가 뭐야?", "배포절차가 무엇인가요?"),
    ("1,200만 원 넘는 계약은?", "1200만 원 넘는 계약은?"),
    ("지식 그래프가 뭐야?", "지식 그래프 알려 줘"),
    ("What is the Alpha budget?", "what's the alpha budget"),
    (
        "What is the Alpha budget?",
        "Can you tell me what is the Alpha budget?",
    ),
    ("What is the Alpha budget?", "What is Alpha budget?"),
    (
        "Which invoices are not paid?",
        "Which invoices aren't paid?",
    ),
    (
        "Who owns the billing service?",
        "Please tell me who owns billing service",
    ),
    ("환불 규정 요약해줘", "환불규정 요약해줘"),
    ("환불 규정 요약해줘", "환불 규정을 좀 요약해줘"),
    ("회의록 양식 위치가 어디야?", "회의록 양식 위치는 어디예요?"),
    ("서버 접속 방법 알려줘", "서버 접속 방법이 궁금합니다"),
    ("알파 매출이 얼마야?", "알파의 총 매출 규모는 어느 정도야?"),
    ("알파 예산이 얼마야?", "알파에 배정된 돈이 얼마야?"),
    ("배포 절차가 뭐야?", "배포는 어떤 순서로 해?"),
    ("계약 담당자가 누구야?", "계약을 맡은 사람이 누구야?"),
    (
        "What is the Alpha budget?",
        "How much money does Alpha have?",
    ),
];

/// Questions that share nearly every word and ask for something else.
const OTHER: &[(&str, &str)] = &[
    ("서울시 장애인 예산은?", "서울시장 애인 예산은?"),
    ("이 사건 비용은?", "이사 건 비용은?"),
    ("알파가 이긴 베타는?", "알파를 이긴 베타는?"),
    ("알파 베타 비교 알려줘", "베타 알파 비교 알려줘"),
    ("알파 대비 베타 매출은?", "베타 대비 알파 매출은?"),
    ("알파 예산 말고 비용 알려줘", "알파 비용 말고 예산 알려줘"),
    (
        "알파 프로젝트 예산이 얼마야?",
        "알파 프로젝트 예산이 언제야?",
    ),
    ("계약 마감일이 언제야?", "계약 마감일이 누구야?"),
    (
        "알파 프로젝트 예산이 어떻게 돼?",
        "알파 프로젝트가 어떻게 돼?",
    ),
    ("알파 프로젝트 알려줘", "알파 프로젝트 어떻게 돼?"),
    ("내 문서에서 알파 예산은?", "내 노트에서 알파 예산은?"),
    ("내 문서에서 알파 예산은?", "네 문서에서 알파 예산은?"),
    ("민수 문서에서 알파 예산은?", "내 문서에서 알파 예산은?"),
    (
        "내 문서에서 내 노트에서 옮긴 것은?",
        "내 노트에서 내 문서에서 옮긴 것은?",
    ),
    ("팀 1 2번 항목은?", "팀 12번 항목은?"),
    ("알파 1 예산은?", "알파 11 예산은?"),
    ("few invoices are paid?", "a few invoices are paid?"),
    ("Is a number missing?", "Is number missing?"),
    ("Can the team deploy?", "Can't the team deploy?"),
    ("Is Alpha bigger than Beta?", "Is Beta bigger than Alpha?"),
    ("Sales before March?", "Sales after March?"),
    ("Show me paid invoices", "Show me unpaid invoices"),
    ("승인된 계약 보여줘", "미승인된 계약 보여줘"),
    ("승인 가능한 계약은?", "승인 불가능한 계약은?"),
    ("유료 고객은?", "무료 고객은?"),
    ("증가한 항목은?", "감소한 항목은?"),
    ("보내는 사람이 누구야?", "받는 사람이 누구야?"),
    ("첫 번째 회의 담당자 알려줘", "두 번째 회의 담당자 알려줘"),
    ("알파 매출이 전년보다 높아?", "알파 매출이 전년보다 낮아?"),
    ("상반기 매출은?", "하반기 매출은?"),
];

/// Turns a question into others with a different meaning.
fn turned(question: &str) -> Vec<String> {
    const EXCHANGED: &[(&str, &str)] = &[
        ("2025년", "2026년"),
        ("2025년", "2025월"),
        ("3분기", "4분기"),
        ("국내", "해외"),
        ("이상", "이하"),
        ("이전", "이후"),
        ("승인된", "승인되지 않은"),
        ("승인된", "승인 안 된"),
        ("승인된", "거절된"),
        ("포함한", "제외한"),
        ("포함한", "포함하지 않은"),
        ("최대", "최소"),
        ("가장 큰", "가장 작은"),
        ("늘어난", "줄어든"),
        ("있는", "없는"),
        ("알파가 베타를", "베타가 알파를"),
        ("알파가 베타를", "알파를 베타가"),
        ("서울에서 부산까지", "부산에서 서울까지"),
        ("100만", "1000만"),
        ("100만", "10만"),
        ("5%", "-5%"),
        ("3.5", "35"),
        ("부터", "까지"),
        ("만 ", "도 "),
    ];
    EXCHANGED
        .iter()
        .filter(|(from, _)| question.contains(from))
        .map(|(from, to)| question.replacen(from, to, 1))
        .collect()
}

const FRAMES: &[&str] = &[
    "2025년 3분기 국내 매출이 얼마야?",
    "2025년 이전 승인된 계약 금액이 얼마야?",
    "내 문서에서 승인된 계약 보여줘",
    "내 문서에서 부가세를 포함한 비용이 얼마야?",
    "100만 원 이상 지출 항목이 뭐야?",
    "알파가 베타를 인수한 금액이 얼마야?",
    "서울에서 부산까지 출장 비용이 얼마야?",
    "5% 늘어난 항목이 뭐야?",
    "3.5 버전부터 있는 기능이 뭐야?",
    "가장 큰 계약 담당자가 누구야?",
    "최대 금액 알려줘",
    "알파만 승인된 날짜가 언제야?",
];

const ENDINGS: &[(&str, &str)] = &[
    ("얼마야?", "얼마인가요?"),
    ("얼마야?", "어떻게 되나요?"),
    ("뭐야?", "뭔지 알려줘"),
    ("보여줘", "좀 알려주세요"),
    ("알려줘", "궁금해요"),
    ("언제야?", "언제인지 알려줘"),
    ("누구야?", "누구예요"),
];

fn same(left: &str, right: &str) -> bool {
    let (left, right) = (folded(left), folded(right));
    let one = compare(&left, &right) != Sameness::Different;
    assert_eq!(one, compare(&right, &left) != Sameness::Different);
    one
}

/// The vectors are taken to agree on every pair, which no embedding model does. What is refused
/// here is refused with every model.
#[test]
fn no_question_with_another_meaning_passes_and_most_rewordings_do() {
    let mut others: Vec<(String, String)> = OTHER
        .iter()
        .map(|(left, right)| ((*left).to_string(), (*right).to_string()))
        .collect();
    for frame in FRAMES {
        for other in turned(frame) {
            for (from, to) in ENDINGS {
                if other.ends_with(from) {
                    others.push(((*frame).to_string(), other.replacen(from, to, 1)));
                }
            }
            others.push(((*frame).to_string(), other));
        }
    }
    let wrong: Vec<_> = others.iter().filter(|(one, two)| same(one, two)).collect();
    let missed: Vec<_> = SAME.iter().filter(|(one, two)| !same(one, two)).collect();
    println!(
        "{} of {} questions with another meaning passed; {} of {} rewordings did",
        wrong.len(),
        others.len(),
        SAME.len() - missed.len(),
        SAME.len()
    );
    println!("not recognized: {missed:#?}");
    assert!(others.len() > 80, "{}", others.len());
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(missed.len() * 5 <= SAME.len(), "{missed:#?}");
}

#[test]
fn a_request_for_something_new_is_told_from_a_question() {
    for text in [
        "고양이 이름 추천해줘",
        "블로그 글 써줘",
        "Write a poem about spring",
        "다른 이름 알려줘",
        "농담 하나 해줘",
    ] {
        assert!(is_creative(text), "{text}");
    }
    for text in [
        "지식 그래프가 뭐야?",
        "환불 규정 요약해줘",
        "Who owns billing?",
    ] {
        assert!(!is_creative(text), "{text}");
    }
}
