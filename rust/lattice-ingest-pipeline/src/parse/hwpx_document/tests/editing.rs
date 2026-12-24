use super::*;

fn replace(document: &HwpxDocument, id: &str, text: &str) -> BlockPatch {
    BlockPatch::ReplaceText {
        block: id.into(),
        expected: document.block(id).expect("block").text.clone(),
        text: text.into(),
    }
}

fn edited(document: &HwpxDocument, patches: &[BlockPatch]) -> HwpxDocument {
    let proposal = document.propose(patches).expect("proposal");
    let stored = serde_json::to_string(&proposal).expect("json");
    let proposal: HwpxProposal = serde_json::from_str(&stored).expect("proposal");
    let bytes = document.apply(&proposal).expect("applied");
    HwpxDocument::open(&bytes).expect("document")
}

fn xml(document: &HwpxDocument, id: &str) -> String {
    String::from_utf8(document.block_xml(id).expect("block").to_vec()).expect("text")
}

#[test]
fn an_edit_changes_only_its_own_bytes() {
    let bytes = report();
    let document = HwpxDocument::open(&bytes).expect("document");
    let text = "매출은 120억 원\u{FFFC}이다.굵은\n글자";
    let result = edited(&document, &[replace(&document, "section0:2", text)]);
    let old = String::from_utf8(entry(&bytes, "Contents/section0.xml")).expect("text");
    let new = String::from_utf8(entry(result.bytes(), "Contents/section0.xml")).expect("text");
    let paragraph = xml(&document, "section0:2");
    let at = paragraph.rfind(LINES).expect("lines");
    let expected = paragraph[..at].replace("100억", "120억") + &paragraph[at + LINES.len()..];
    assert_eq!(new, old.replace(&paragraph, &expected));
    for name in document.entries() {
        if name != "Contents/section0.xml" {
            assert_eq!(entry(&bytes, name), entry(result.bytes(), name), "{name}");
        }
    }
    assert_eq!(result.entries(), document.entries());
    let changed: Vec<_> = document
        .blocks()
        .iter()
        .zip(result.blocks())
        .filter(|(old, new)| old.sha256 != new.sha256)
        .map(|(old, _)| old.id.as_str())
        .collect();
    assert_eq!(changed, ["section0:2"]);
}

#[test]
fn no_change_gives_the_same_file() {
    let document = HwpxDocument::open(&report()).expect("document");
    let same = document.block("section0:0").expect("block").text.clone();
    for patches in [vec![], vec![replace(&document, "section0:0", &same)]] {
        let proposal = document.propose(&patches).expect("proposal");
        assert!(proposal.changes.is_empty() && proposal.parts.is_empty());
        assert_eq!(
            document.apply(&proposal).expect("applied"),
            document.bytes()
        );
    }
}

#[test]
fn text_reaches_empty_paragraphs_and_keeps_formatting() {
    let document = HwpxDocument::open(&report()).expect("document");
    let result = edited(
        &document,
        &[
            replace(&document, "section0:9", "1 < 2 & \"3\""),
            replace(&document, "section0:12", "빈 문단"),
            replace(&document, "section0:4", "\u{FFFC} 뒤"),
            replace(
                &document,
                "section0:2",
                "매출은 100억 원\u{FFFC}이다.\n새 글자",
            ),
            replace(&document, "section0:15", "앞\u{FFFC}\u{FFFC}책갈피"),
        ],
    );
    assert!(xml(&result, "section0:9").contains("<hp:t>1 &lt; 2 &amp; \"3\"</hp:t>"));
    assert!(xml(&result, "section0:12")
        .contains("<hp:run charPrIDRef=\"9\"><hp:t>빈 문단</hp:t></hp:run>"));
    assert!(xml(&result, "section0:4").contains("</hp:tbl><hp:t> 뒤</hp:t>"));
    assert!(xml(&result, "section0:2").contains("<hp:lineBreak/>새 글자</hp:t>"));
    assert!(xml(&result, "section0:15").contains("<hp:t>앞</hp:t><hp:equation>"));
}

#[test]
fn paragraphs_are_added_and_removed() {
    let document = HwpxDocument::open(&report()).expect("document");
    let insert = |position, text: &str| BlockPatch::InsertParagraph {
        block: "section1:0".into(),
        position,
        expected: "둘째 구역".into(),
        text: text.into(),
    };
    let result = edited(
        &document,
        &[
            insert(Position::After, "뒤 1"),
            insert(Position::After, "뒤 2"),
            insert(Position::Before, ""),
        ],
    );
    let texts: Vec<_> = result
        .blocks()
        .iter()
        .filter(|block| block.id.starts_with("section1"))
        .map(|block| block.text.as_str())
        .collect();
    assert_eq!(texts, ["", "둘째 구역", "뒤 1", "뒤 2"]);
    assert_eq!(
        xml(&result, "section1:2"),
        r#"<hp:p id="0" paraPrIDRef="3" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="5"><hp:t>뒤 1</hp:t></hp:run></hp:p>"#
    );
    let shorter = edited(
        &result,
        &[BlockPatch::DeleteParagraph {
            block: "section1:1".into(),
            expected: "둘째 구역".into(),
        }],
    );
    assert_eq!(shorter.blocks().len(), result.blocks().len() - 1);
}

#[test]
fn a_cell_takes_one_line_for_each_paragraph() {
    let document = HwpxDocument::open(&report()).expect("document");
    let set = |document: &HwpxDocument, col, text: &str| {
        let cell = document.tables()[0]
            .cells
            .iter()
            .find(|cell| (cell.row, cell.col) == (0, col))
            .expect("cell");
        BlockPatch::SetCellText {
            table: 0,
            row: 0,
            col,
            expected: document.text_of(&cell.blocks),
            text: text.into(),
        }
    };
    let result = edited(
        &document,
        &[
            set(&document, 0, "항목"),
            set(&document, 1, "금액\n(천 원)\n세전"),
        ],
    );
    let cells = &result.tables()[0].cells;
    assert_eq!(result.text_of(&cells[0].blocks), "항목");
    assert_eq!(result.text_of(&cells[1].blocks), "금액\n(천 원)\n세전");
    assert_eq!((cells[0].row_span, cells[3].col_span), (2, 2));
}

#[test]
fn unsafe_edits_are_refused() {
    let document = HwpxDocument::open(&report()).expect("document");
    let refused =
        |patches: &[BlockPatch]| document.propose(patches).expect_err("refused").to_string();
    let to = |id: &str, text: &str| refused(&[replace(&document, id, text)]);
    assert!(to("section0:2", "모두 바꿈").contains("over an object"));
    assert!(to("section0:13", "가격을 내려 정함 삭제").contains("tracked"));
    assert!(to("section0:14", "끝").contains("tracked"));
    assert!(to("section0:0", "탭\t").contains("cannot hold"));
    assert!(to("section0:0", "\u{FFFC}").contains("cannot hold"));
    let stale = BlockPatch::ReplaceText {
        block: "section0:0".into(),
        expected: "다른 글".into(),
        text: "x".into(),
    };
    assert!(refused(&[stale]).contains("expected"));
    let twice = replace(&document, "section0:0", "x");
    assert!(refused(&[twice.clone(), twice]).contains("more than once"));
    for (id, reason) in [
        ("section0:0", "cannot be deleted"),
        ("section0:4", "cannot be deleted"),
        ("section0:8", "cannot be deleted"),
        ("section1:0", "cannot be deleted"),
        ("section0:14", "tracked"),
        ("nowhere:1", "no paragraph"),
    ] {
        let expected = document.block(id).map(|block| block.text.clone());
        let patch = BlockPatch::DeleteParagraph {
            block: id.into(),
            expected: expected.unwrap_or_default(),
        };
        assert!(refused(&[patch]).contains(reason), "{id}");
    }
}

#[test]
fn a_proposal_is_bound_to_its_document_and_changes() {
    let document = HwpxDocument::open(&report()).expect("document");
    let proposal = document
        .propose(&[replace(&document, "section1:0", "새 구역")])
        .expect("proposal");
    assert_eq!(proposal.changes[0].before.as_deref(), Some("둘째 구역"));
    assert_eq!(proposal.changes[0].after.as_deref(), Some("새 구역"));
    assert_eq!(proposal.parts[0].name, "Contents/section1.xml");
    assert_eq!(
        proposal.notes,
        [
            ProposalNote::StalePreview {
                part: "Preview/PrvText.txt".into()
            },
            ProposalNote::NotTracked
        ]
    );
    let mut forged = proposal.clone();
    forged.patches = vec![replace(&document, "section1:0", "몰래 바꿈")];
    assert!(matches!(
        document.apply(&forged),
        Err(EditError::OtherResult)
    ));
    assert_ne!(
        forged.sha256().expect("hash"),
        proposal.sha256().expect("hash")
    );
    let other = edited(&document, &proposal.patches);
    assert!(matches!(
        other.apply(&proposal),
        Err(EditError::OtherDocument)
    ));
}

#[test]
fn random_edits_never_touch_anything_else() {
    const PIECES: &[&str] = &[
        "<hp:t>가나</hp:t>",
        "<hp:t>a&amp;b</hp:t>",
        "<hp:t>x<hp:lineBreak/>y</hp:t>",
        "<hp:t><![CDATA[c<d]]></hp:t>",
        "<hp:t/>",
        "<hp:t></hp:t>",
        "</hp:run><hp:run charPrIDRef=\"2\">",
        "</hp:run><hp:run/><hp:run>",
        "<hp:equation/>",
        "<hp:ctrl><hp:bookmark/></hp:ctrl>",
        "<hp:t>p<hp:insertBegin Id=\"1\"/>q<hp:insertEnd Id=\"1\"/>r</hp:t>",
        "<hp:t>&#65;<hp:tab width=\"1\"/>\r\nz</hp:t>",
    ];
    const LETTERS: &[char] = &['가', '나', 'a', '&', '<', '\n', 'x', '>', '\u{A0}', '새'];
    let mut state = 9u64;
    let mut random = |limit: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize % limit
    };
    let mut done = 0;
    for _ in 0..3_000 {
        let mut body = String::new();
        for _ in 0..3 {
            let inside: String = (0..random(5))
                .map(|_| PIECES[random(PIECES.len())])
                .collect();
            body.push_str(&p(&run(&inside)));
        }
        let document = HwpxDocument::open(&package(&[section(&body)], &[])).expect("document");
        let old = document.blocks()[1].text.clone();
        let mut chars: Vec<char> = old.chars().collect();
        let from = random(chars.len() + 1);
        let to = from + random(chars.len() - from + 1);
        let new: Vec<char> = (0..random(4))
            .map(|_| LETTERS[random(LETTERS.len())])
            .collect();
        chars.splice(from..to, new);
        let text: String = chars.into_iter().collect();
        match document.propose(&[replace(&document, "section0:1", &text)]) {
            Ok(proposal) => {
                done += 1;
                let bytes = document.apply(&proposal).expect("applied");
                let result = HwpxDocument::open(&bytes).expect("document");
                assert_eq!(result.blocks()[1].text, text, "{body}");
                for index in [0, 2] {
                    assert_eq!(result.blocks()[index], document.blocks()[index]);
                }
            }
            Err(EditError::OtherResult) => panic!("{old:?} -> {text:?}\n{body}"),
            Err(_) => {}
        }
    }
    assert!(done > 1_500, "{done}");
}

#[test]
fn large_documents_are_edited_quickly() {
    let body = p(&run(&t("문단"))).repeat(20_000);
    let started = std::time::Instant::now();
    let document = HwpxDocument::open(&package(&[section(&body)], &[])).expect("document");
    let patches: Vec<BlockPatch> = (0..5_000)
        .map(|index| replace(&document, &format!("section0:{}", index * 3), "새 문단"))
        .collect();
    let result = edited(&document, &patches);
    assert_eq!(result.blocks()[3].text, "새 문단");
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}
