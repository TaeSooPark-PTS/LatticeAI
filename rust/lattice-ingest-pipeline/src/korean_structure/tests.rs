use super::*;

const LAW: &str = "\
시험법

제1장 총칙

제1조(목적) 이 법은 시험에 필요한 사항을 정함을 목적으로 한다.
제2조(정의) 이 법에서 사용하는 용어의 뜻은 다음과 같다.
  1. \"시험\"이란 다음 각 목의 것을 말한다.
    가. 필기
    나. 실기
  1의2. \"응시자\"란 시험을 보는 사람을 말한다.
  2. 삭제 <2020. 1. 1.>
제2조의2(적용범위) ① 이 법은 모든 시험에 적용한다.
② 제1항에도 불구하고 제2조제1호가목의 시험은
제외한다.

제2장 시행

제3조 삭제 <2019. 12. 31.>
제4조(위임) ① 시험의 방법은 「민법」 제750조 및 제751조제1항에 따른다.
② 제1항의 경우 같은 법 제3조를 준용한다.
  1. 첫째
  2. 둘째
부칙 <제100호, 2018. 1. 1.>
제1조(시행일) 이 법은 공포한 날부터 시행한다.
부칙 <제200호, 2020. 1. 1.>
제1조(시행일) 이 법은 2020년
1. 1.부터 시행한다.
제2조(경과조치) 제4조의 개정규정은 이 법 시행 후 적용한다.
[별표 1] 과태료
1. 일반기준
제1조(가짜) 표 안의 글
";

fn found<'a>(outline: &'a StatuteOutline, citation: &str) -> &'a ClauseNode {
    let path = ClausePath::parse(citation).expect(citation);
    match outline.resolve(&path) {
        Resolution::Found(index) => &outline.nodes[index],
        other => panic!("{citation}: {other:?}"),
    }
}

fn answer(text: &str, citation: &str) -> &'static str {
    let path = ClausePath::parse(citation).expect(citation);
    match StatuteOutline::parse(text).resolve(&path) {
        Resolution::Found(_) => "found",
        Resolution::Unsure(_) => "unsure",
        Resolution::Missing => "missing",
    }
}

#[test]
fn every_level_has_its_exact_text_and_citation() {
    let outline = StatuteOutline::parse(LAW);
    assert_eq!(outline.issues, []);
    for (citation, start, end) in [
        ("제1조", "제1조(목적)", "목적으로 한다."),
        ("제2조제1호", "1. \"시험\"", "나. 실기"),
        ("제2조제1호나목", "나. 실기", "나. 실기"),
        ("제2조제1호의2", "1의2.", "사람을 말한다."),
        ("제2조의2제2항", "② 제1항에도", "제외한다."),
        ("제4조제2항제2호", "2. 둘째", "2. 둘째"),
        (
            "부칙 <제100호> 제1조",
            "제1조(시행일) 이 법은 공포",
            "날부터 시행한다.",
        ),
        (
            "부칙 <제200호, 2020. 1. 1.> 제1조",
            "제1조(시행일) 이 법은 2020년",
            "1. 1.부터 시행한다.",
        ),
    ] {
        let node = found(&outline, citation);
        let text = &LAW[node.span.clone()];
        assert!(
            text.starts_with(start) && text.ends_with(end),
            "{citation}: {text}"
        );
    }
    assert_eq!(
        found(&outline, "제2조의2").title.as_deref(),
        Some("적용범위")
    );
    assert!(found(&outline, "제3조").deleted);
    assert!(found(&outline, "제2조제2호").deleted);
    assert!(!found(&outline, "제4조").deleted);
    let chapters: Vec<&str> = outline
        .nodes
        .iter()
        .filter(|node| node.kind == ClauseKind::Chapter)
        .map(|node| node.citation.as_str())
        .collect();
    assert_eq!(chapters, ["제1장", "제2장"]);
}

#[test]
fn citations_round_trip_and_never_match_another_level() {
    let outline = StatuteOutline::parse(LAW);
    for node in outline
        .nodes
        .iter()
        .filter(|n| n.kind >= ClauseKind::Article)
    {
        assert_eq!(ClausePath::parse(&node.citation).as_ref(), Some(&node.path));
    }
    assert_eq!(answer(LAW, "제4조제1호"), "missing");
    assert_eq!(answer(LAW, "제2조제1항"), "missing");
    assert_eq!(answer(LAW, "제9조"), "missing");
    assert_eq!(answer(LAW, "부칙 제1조"), "unsure");
    assert_eq!(answer(LAW, "부칙 제2조"), "found");
    for wrong in ["", "제3장", "제2조제1호 등", "제1항제2조", "제0조"] {
        assert_eq!(ClausePath::parse(wrong), None, "{wrong}");
    }
}

#[test]
fn a_quote_is_cited_by_the_clause_that_contains_all_of_it() {
    let outline = StatuteOutline::parse(LAW);
    let cite = |quote: &str| {
        let at = LAW.find(quote).expect("quote");
        outline
            .cite(&(at..at + quote.len()))
            .map(|node| node.citation.clone())
    };
    assert_eq!(cite("실기").as_deref(), Some("제2조제1호나목"));
    assert_eq!(cite("필기\n    나. 실기").as_deref(), Some("제2조제1호"));
    assert_eq!(cite("응시자").as_deref(), Some("제2조제1호의2"));
    assert_eq!(cite("일반기준"), None);
    assert_eq!(cite("시험법"), None);
}

#[test]
fn mentions_at_the_start_of_a_wrapped_line_are_not_clauses() {
    let text = "\
제1조(목적) 이 규칙은 상위 법률
제3조(정의)에 따른 사항과
제5조 및 제7조에서 정한 것을
제9조 규정에 의하여 정한다.
제2조(기간) 기간은 2020.
3. 15.부터 센다.
";
    let outline = StatuteOutline::parse(text);
    let citations: Vec<&str> = outline.nodes.iter().map(|n| n.citation.as_str()).collect();
    assert_eq!(citations, ["제1조", "제2조"]);
    assert!(outline.issues.is_empty());
}

#[test]
fn doubtful_numbers_are_never_cited() {
    let lost = "제1조(가) 하나.\n제2조(나) 둘.\n넷의 글이 섞였다.\n제4조(라) 넷.\n";
    assert_eq!(answer(lost, "제1조"), "found");
    assert_eq!(answer(lost, "제2조"), "unsure");
    assert_eq!(answer(lost, "제3조"), "missing");
    let twice = "제1조(가) 옛 글.\n제2조(나) 둘.\n제1조(가) 새 글.\n제2조(나) 둘.\n제3조(다) 셋.\n";
    for citation in ["제1조", "제2조", "제3조"] {
        assert_eq!(answer(twice, citation), "unsure", "{citation}");
    }
    let gap = "제1조(가) ① 하나.\n② 둘.\n1. 가\n3. 다\n④ 넷.\n";
    assert_eq!(answer(gap, "제1조제1항"), "found");
    assert_eq!(answer(gap, "제1조제2항"), "unsure");
    assert_eq!(answer(gap, "제1조제2항제1호"), "unsure");
    assert_eq!(answer(gap, "제1조제4항"), "unsure");
    let verb = "제1조(가) 다음과 같다.\n1. 항목은 다음을 말한\n가. 첫째\n나. 둘째에 해당한\n다. 다만 예외가 있다.\n";
    assert_eq!(answer(verb, "제1조제1호가목"), "found");
    assert_eq!(answer(verb, "제1조제1호나목"), "unsure");
    assert_eq!(answer(verb, "제1조제1호다목"), "unsure");
}

#[test]
fn deleted_ranges_and_contents_pages_are_understood() {
    let text = "\
목차
제1장 총칙
제1조(목적)
제2조(정의)

제1장 총칙
제1조(목적) 글.
제2조(정의) 글.
제3조부터 제5조까지 삭제 <2010. 1. 1.>
제6조(끝) 글.
";
    let outline = StatuteOutline::parse(text);
    assert_eq!(outline.issues, []);
    for citation in ["제3조", "제4조", "제5조"] {
        let node = found(&outline, citation);
        assert!(node.deleted, "{citation}");
        assert!(text[node.span.clone()].starts_with("제3조부터"));
    }
    assert!(text[found(&outline, "제1조").span.clone()].ends_with("글."));
    assert!(!found(&outline, "제6조").deleted);
    let at = text.find("삭제").expect("deleted");
    assert_eq!(outline.cite(&(at..at + 3)), None);
    let leader = "제1조(목적) ········ 3\n제1조(목적) 글.\n";
    assert_eq!(answer(leader, "제1조"), "found");
}

#[test]
fn old_supplements_hold_paragraphs_without_an_article() {
    let text =
        "제1조(목적) 글.\n부      칙\n①(시행일) 이 법은 공포한 날부터 시행한다.\n②(경과조치) 글.\n";
    let outline = StatuteOutline::parse(text);
    let node = found(&outline, "부칙 제2항");
    assert_eq!(node.title.as_deref(), Some("경과조치"));
    assert_eq!(node.citation, "부칙 제2항");
}

fn mentioned(text: &str) -> Vec<String> {
    let outline = StatuteOutline::parse(text);
    references(text, &outline)
        .into_iter()
        .map(|found| match found.law {
            Some(law) => format!("{law} {}", found.path),
            None => found.path.to_string(),
        })
        .collect()
}

#[test]
fn short_mentions_are_filled_in_from_their_place() {
    assert_eq!(
        mentioned(LAW),
        [
            "제2조의2제1항",
            "제2조제1호가목",
            "민법 제750조",
            "민법 제751조제1항",
            "제4조제1항",
            "민법 제3조",
            "제4조",
            "제1조",
        ]
    );
    let text = "\
제1조(가) ① 제5조제1호 및 제2호와 같은 조 제3항을 적용한다.
② 제1항 각 호, 「상법」 제3조 또는 제4조, 같은 법 시행령 제2조, 이 법 제7조를 본다.
③ 별표 제3호, 별지 제4호서식, 법률 제5호, 영 제6조제1항
제2호를 본다.
";
    assert_eq!(
        mentioned(text),
        [
            "제5조제1호",
            "제5조제2호",
            "제5조제3항",
            "제1조제1항",
            "상법 제3조",
            "상법 제4조",
            "상법 시행령 제2조",
            "제7조",
            "영 제6조제1항제2호",
        ]
    );
    assert_eq!(
        mentioned("제1조(가) ① 하나.\n② 제1항\n제1항을 본다.\n"),
        ["제1조제1항", "제1조제1항"]
    );
    assert!(mentioned("앞 조항의 제2항과 가목을 본다. 다목적 회관.").is_empty());
}

#[test]
fn case_numbers_carry_court_date_and_form() {
    let text = "대법원 2019. 1. 17. 선고 2018다12345, 12352 전원합의체 판결, \
헌재 2005. 2. 3. 2001헌가9·10·11, 2004헌가5(병합) 결정, 서울중앙지방법원 2020가합500 판결 \
및 대법원 1996. 5. 10. 선고 96도1234 판결 참조. 차량 12가3456, 2020년3월, 2019호12.";
    let cases = court_cases(text);
    let numbers: Vec<&str> = cases.iter().map(|case| case.number.as_str()).collect();
    assert_eq!(
        numbers,
        [
            "2018다12345",
            "2001헌가9",
            "2001헌가10",
            "2001헌가11",
            "2004헌가5",
            "2020가합500",
            "96도1234"
        ]
    );
    assert_eq!(cases[0].decided, Some((2019, 1, 17)));
    assert_eq!(cases[0].court.as_deref(), Some("대법원"));
    for case in &cases[1..5] {
        assert_eq!(case.court.as_deref(), Some("헌재"));
        assert_eq!(case.decided, Some((2005, 2, 3)));
        assert_eq!(case.disposition, Some(Disposition::Decision));
    }
    assert_eq!(cases[5].court.as_deref(), Some("서울중앙지방법원"));
    assert_eq!(
        (cases[6].year, cases[6].disposition),
        (1996, Some(Disposition::Judgment))
    );
    for case in &cases {
        assert!(case.number.ends_with(&text[case.span.clone()]));
    }
}

const PAPER: &str = "\
제1장 서론
계약의 해석은 중요하다.1) 견해가 나뉜다(김철수, 2010).2)
1) 홍길동, 계약법, 2015, 3면.
이어지는 각주의 글.
2) 대법원 2010다100 판결.

본문이 이어진다.
1) 이것은 목록이다.

참고문헌

1. 국내문헌
[1] 홍길동, 계약법,
서울출판사, 2015.
[2] 김철수, 「해석론」, 2010.
2. 외국문헌
[3] Smith, J., Contracts, 2001.

부록 1
[4] 부록의 글
";

#[test]
fn footnotes_need_a_mark_and_references_keep_their_numbers() {
    let notes = footnotes(PAPER);
    let texts: Vec<(u32, &str)> = notes
        .iter()
        .map(|note| (note.number, &PAPER[note.body.clone()]))
        .collect();
    assert_eq!(
        texts,
        [
            (1, "홍길동, 계약법, 2015, 3면.\n이어지는 각주의 글."),
            (2, "대법원 2010다100 판결."),
        ]
    );
    assert_eq!(&PAPER[notes[0].mark.clone()], "1)");
    let entries = bibliography(PAPER);
    let labels: Vec<(Option<u32>, Option<&str>, &str)> = entries
        .iter()
        .map(|e| (e.label, e.group.as_deref(), e.text.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            (
                Some(1),
                Some("국내문헌"),
                "홍길동, 계약법, 서울출판사, 2015."
            ),
            (Some(2), Some("국내문헌"), "김철수, 「해석론」, 2010."),
            (Some(3), Some("외국문헌"), "Smith, J., Contracts, 2001."),
        ]
    );
    let plain = bibliography("References\n가나다 (2001). 글.\n라마바 (2002). 글.\n");
    assert_eq!(plain.len(), 2);
    let markdown = footnotes("본문이다[^3].\n\n[^3]: 주석의 글\n");
    assert_eq!(markdown.len(), 1);
}

#[test]
fn graph_children_name_parents_and_hash_only_their_own_text() {
    let hash = |text: &str, citation: &str| {
        structure_children(text)
            .into_iter()
            .find(|child| child.payload.get("citation").is_some_and(|c| c == citation))
            .and_then(|child| child.payload.get("text_hash").cloned())
            .expect("clause")
    };
    let changed = LAW.replace("나. 실기", "나. 면접");
    assert_ne!(
        hash(LAW, "제2조제1호나목"),
        hash(&changed, "제2조제1호나목")
    );
    assert_eq!(hash(LAW, "제2조제1호"), hash(&changed, "제2조제1호"));
    let kinds: Vec<String> = structure_children(PAPER)
        .into_iter()
        .map(|c| c.kind)
        .collect();
    for kind in [
        "legal_clause",
        "court_case",
        "footnote",
        "bibliography_entry",
    ] {
        assert!(kinds.iter().any(|known| known == kind), "{kind}");
    }
    assert!(structure_children("").is_empty());
}

#[test]
fn odd_input_keeps_ranges_valid() {
    let pieces = [
        "제1조",
        "제1조(",
        "①",
        "㊿ ",
        "1.",
        "가.",
        "부칙",
        "부칙 <",
        "[별표",
        "제1조의2(가)",
        "\n",
        " ",
        "제 1 장",
        "\u{c}",
        "「",
        "」",
        "2001헌가9·",
        "1)",
        "[^1]",
        "참고문헌\n",
        "다.",
        "제9999조(끝)",
        "같은 조 제2항",
    ];
    let mut seed = 7usize;
    for _ in 0..4_000 {
        let mut text = String::new();
        for _ in 0..12 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            text.push_str(pieces[(seed >> 8) % pieces.len()]);
        }
        let outline = StatuteOutline::parse(&text);
        for (index, node) in outline.nodes.iter().enumerate() {
            assert!(text.get(node.span.clone()).is_some(), "{text:?}");
            assert!(text.get(node.own.clone()).is_some(), "{text:?}");
            assert!(
                node.parent.is_none_or(|parent| parent < index
                    && outline.nodes[parent].span.start <= node.span.start
                    && node.span.end <= outline.nodes[parent].span.end),
                "{text:?}"
            );
        }
        structure_children(&text);
    }
}
