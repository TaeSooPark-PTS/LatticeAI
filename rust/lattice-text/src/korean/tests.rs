use super::*;

fn stem(word: &str) -> String {
    analyze(word).stem
}

fn parts(word: &str) -> Vec<String> {
    analyze(word).parts
}

#[test]
fn particles_are_removed_one_after_another() {
    for (word, expected) in [
        ("문서에서는", "문서"),
        ("담당자에게도", "담당자"),
        ("서울로", "서울"),
        ("부산으로부터", "부산"),
        ("사람들이", "사람"),
        ("아틀라스의", "아틀라스"),
        ("오리온은요", "오리온"),
        ("김지원과", "김지원"),
        ("팀이", "팀"),
        ("책을", "책"),
        ("회의록입니다", "회의록"),
        ("담당자였다", "담당자"),
    ] {
        assert_eq!(stem(word), expected, "{word}");
    }
}

#[test]
fn a_noun_that_only_looks_like_it_has_a_particle_stays_whole() {
    for word in [
        "검색결과",
        "사업평가",
        "난이도",
        "전문가",
        "우리나라",
        "디자인",
        "재평가",
        "관리자권한",
        "인사고과표",
        "캠페인",
        "회의",
        "어린이",
        "오리온은행",
        "포낙스점검",
    ] {
        assert_eq!(stem(word), word);
    }
    assert_eq!(stem("난이도는"), "난이도");
    assert_eq!(stem("전문가가"), "전문가");
}

#[test]
fn verbs_built_on_a_noun_are_found_by_that_noun() {
    for (word, expected) in [
        ("승인했습니다", "승인"),
        ("검토하는", "검토"),
        ("배포되었다", "배포"),
        ("지연된", "지연"),
        ("요약해줘", "요약"),
        ("공유하려면", "공유"),
        ("취소시켰다", "취소"),
        ("마이그레이션하기로", "마이그레이션"),
        ("자동적으로", "자동적"),
    ] {
        assert_eq!(stem(word), expected, "{word}");
    }
    assert_eq!(parts("자동적으로"), ["자동"]);
}

#[test]
fn other_verbs_share_one_root_across_their_forms() {
    for (forms, root) in [
        (&["빌렸습니다", "빌립니다", "빌리는", "빌린다"][..], "빌리"),
        (&["줄였다", "줄이면서", "줄입니다"][..], "줄이"),
        (&["바꿨다", "바꾸려면", "바꿀까"][..], "바꾸"),
        (&["만들었다", "만들었습니다"][..], "만들"),
    ] {
        for form in forms {
            assert_eq!(stem(form), root, "{form}");
        }
    }
}

#[test]
fn compounds_are_split_at_the_nouns_inside() {
    for (word, expected) in [
        ("보안정책", &["보안", "정책"][..]),
        ("개인정보보호법은", &["개인", "정보", "보호"][..]),
        ("출장비정산", &["출장비", "정산"][..]),
        ("피닉스프로젝트에서", &["피닉스", "프로젝트"][..]),
        ("사용자별", &["사용자"][..]),
        ("재평가", &["평가"][..]),
        ("첨부파일", &["첨부", "파일"][..]),
    ] {
        assert_eq!(parts(word), expected, "{word}");
    }
    for word in ["아버지", "강아지", "포낙스", "문서", "스파게티"] {
        assert!(parts(word).is_empty(), "{word}: {:?}", parts(word));
    }
}

#[test]
fn a_written_form_with_spaces_and_one_without_meet_in_the_same_nouns() {
    let joined = parts("데이터보관기간은");
    let spaced: Vec<String> = ["데이터", "보관", "기간은"].map(stem).to_vec();
    assert_eq!(joined, spaced);
}

#[test]
fn every_text_is_accepted() {
    for text in [
        "",
        "가",
        "을를",
        "abc",
        "가a나",
        "하하하하",
        "는는는는는는는는",
    ] {
        assert!(!analyze(text).stem.is_empty() || text.is_empty());
    }
    assert_eq!(analyze("가a나").stem, "가a나");
}

#[test]
fn a_long_run_without_spaces_is_still_split_at_its_nouns() {
    let unknown = "뷁".repeat(20_000);
    let found = parts(&format!("{unknown}보안정책{unknown}"));
    assert_eq!(found, [unknown.as_str(), "보안", "정책", unknown.as_str()]);
    assert_eq!(stem(&format!("{unknown}하였습니다")), unknown);
    assert_eq!(parts(&"보안정책".repeat(5_000)).len(), 10_000);
}

#[test]
fn fillers_carry_no_subject() {
    assert!(is_filler("알려줘") && is_filler("어떻게"));
    assert!(!is_filler("정책"));
}

#[test]
fn stacked_particles_and_polite_requests_keep_the_subject() {
    for (word, expected) in [
        ("사용자들에게서도", "사용자"),
        ("담당자들한테서만은", "담당자"),
        ("문서에서만이라도", "문서"),
        ("파일들로부터는", "파일"),
        ("보고서에까지도", "보고서"),
        ("회의록뿐만아니라", "회의록"),
        ("관리자께서는", "관리자"),
        ("검토해주시겠어요", "검토"),
        ("저장하셨나요", "저장"),
        ("배포되었나요", "배포"),
        ("업데이트해주세요", "업데이트"),
        ("공유해주실래요", "공유"),
    ] {
        assert_eq!(stem(word), expected, "{word}");
    }
    for noun in [
        "사용자",
        "권한",
        "보고서",
        "바다",
        "전문가",
        "디자인",
        "앞으로",
    ] {
        assert_eq!(stem(noun), noun, "{noun}");
    }
}
